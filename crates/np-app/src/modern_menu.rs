//! Shared right-click menu types (early slice of legacy `src/modern_menu.h`).
#![allow(dangerous_implicit_autorefs)] // Raw item pointers intentionally mirror the C++ popup tree.

/// Right-click menu appearance, independent of widget themes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum Appearance {
    /// Choose from the Windows app/menu theme and system version.
    #[default]
    FollowSystem = 0,
    SystemLightBlur = 1,
    SystemDarkBlur = 2,
    OpaqueLight = 3,
    OpaqueDark = 4,
}

impl Appearance {
    /// Maps the persisted integer value; unknown values fall back to `FollowSystem`.
    #[must_use]
    pub const fn from_index(value: usize) -> Self {
        match value {
            1 => Self::SystemLightBlur,
            2 => Self::SystemDarkBlur,
            3 => Self::OpaqueLight,
            4 => Self::OpaqueDark,
            _ => Self::FollowSystem,
        }
    }

    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// Delay before a submenu opens, shared with the component preview.
pub const SUBMENU_OPEN_DELAY_MS: u32 = 480;
/// Delay before a submenu closes, shared with the component preview.
pub const SUBMENU_CLOSE_DELAY_MS: u32 = 420;
/// DIP overlap between a submenu and its parent panel.
pub const SUBMENU_OVERLAP_DIP: i32 = 3;
/// DIP padding between a submenu panel and the anchor item.
pub const SUBMENU_PANEL_PADDING_DIP: i32 = 5;
// Port of legacy `src/modern_menu.h/.cpp`.
// Fully owner-drawn layered popup menu with cascaded submenus, keyboard
// navigation, scrolling, quick actions and an inline search field.

use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::OnceLock;

use windows::core::BOOL;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    COLORREF, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, CreatePen, CreateRoundRectRgn,
    CreateSolidBrush, DeleteDC, DeleteObject, FillRect, GetDC, GetMonitorInfoW,
    GetTextExtentPoint32W, IntersectClipRect, IntersectRect, LineTo, MonitorFromPoint, MoveToEx,
    OffsetRect, ReleaseDC, RestoreDC, SaveDC, SelectObject, SetWindowRgn, AC_SRC_ALPHA,
    AC_SRC_OVER, ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION,
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS,
    FF_DONTCARE, FW_NORMAL, HDC, HFONT, HGDIOBJ, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    OUT_DEFAULT_PRECIS, OUT_TT_ONLY_PRECIS, PS_SOLID,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::Win32::System::WindowsProgramming::MulDiv;
use windows::Win32::UI::Controls::{ODS_DISABLED, ODS_GRAYED, ODS_SELECTED};
use windows::Win32::UI::Input::Ime::{
    ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext, ImmSetCandidateWindow,
    ImmSetCompositionWindow, CANDIDATEFORM, CFS_CANDIDATEPOS, CFS_POINT, COMPOSITIONFORM,
    GCS_COMPSTR, GCS_CURSORPOS, GCS_RESULTSTR, HIMC,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_BACK, VK_CONTROL,
    VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SHIFT,
    VK_SPACE, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos,
    GetSystemMetrics, GetWindowLongPtrW, IsWindow, IsWindowVisible, KillTimer, LoadCursorW,
    MsgWaitForMultipleObjectsEx, PeekMessageW, PostMessageW, PostQuitMessage, RegisterClassExW,
    SetCursor, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    TranslateMessage, UpdateLayeredWindow, CREATESTRUCTW, GWLP_USERDATA, HTCLIENT, IDC_ARROW,
    IDC_IBEAM, MA_ACTIVATE, MA_NOACTIVATE, MSG, MWMO_INPUTAVAILABLE, PM_REMOVE, QS_ALLINPUT,
    SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE, SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA,
    WA_INACTIVE, WINDOW_EX_STYLE, WINDOW_STYLE, WM_ACTIVATE, WM_APP, WM_CHAR, WM_ERASEBKGND,
    WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCREATE, WM_NCHITTEST,
    WM_QUIT, WM_SETCURSOR, WM_TIMER, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

use crate::menu_icon_render::{self, ItemView, Palette, TextInputView};
use crate::menu_quick_icon::MenuQuickIcon;
use crate::modern_menu_appearance_rules::{self, is_light_theme, uses_system_blur};

const USER_DEFAULT_SCREEN_DPI: u32 = 96;
const MENU_WINDOW_CLASS: &str = "NeatPane.ModernMenuPopup";
const SUBMENU_OPEN_TIMER: usize = 1;
const SUBMENU_CLOSE_TIMER: usize = 2;
const TEXT_CARET_TIMER: usize = 3;
const TEXT_CARET_BLINK_MS: u32 = 530;
const CANCEL_MESSAGE: u32 = WM_APP + 0x311;
const WM_MOUSELEAVE: u32 = 0x02A3;
const MAXIMUM_INPUT_LENGTH: usize = 96;

static ACTIVE_ROOT_MENU: AtomicIsize = AtomicIsize::new(0);

/// Root menu placement relative to `Options::anchor_rect`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RootPlacement {
    #[default]
    Default,
    AboveAnchorRect,
    BelowAnchorRect,
    LeftOfAnchorRect,
    RightOfAnchorRect,
}

/// Icon font used by one menu row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IconFont {
    #[default]
    FluentRegular,
    FontAwesomeSolid,
}

/// A single owner-drawn menu row.
#[derive(Debug, Clone)]
pub struct MenuItem {
    pub command: u32,
    pub label: String,
    pub glyph: String,
    pub enabled: bool,
    pub checked: bool,
    pub separator: bool,
    pub children: Vec<MenuItem>,
    pub icon_font: IconFont,
    /// Rendered in the Windows 11 style quick-action strip on the root menu.
    pub quick_action: bool,
    pub quick_icon: MenuQuickIcon,
    /// Shares a row with adjacent inline actions.
    pub inline_action: bool,
    /// Non-zero splits inline runs into independent row groups.
    pub inline_group: u32,
    /// Fixed narrow width for short labels; remaining width stays with the main action.
    pub compact_inline_action: bool,
    /// Arranges inline actions by content width with horizontal scrolling.
    pub horizontal_scroll_action: bool,
    /// Draws this row as the in-menu search field; `label` is the placeholder.
    pub text_input: bool,
    pub input_text: String,
}

impl Default for MenuItem {
    fn default() -> Self {
        Self {
            command: 0,
            label: String::new(),
            glyph: String::new(),
            enabled: true,
            checked: false,
            separator: false,
            children: Vec::new(),
            icon_font: IconFont::FluentRegular,
            quick_action: false,
            quick_icon: MenuQuickIcon::FontGlyph,
            inline_action: false,
            inline_group: 0,
            compact_inline_action: false,
            horizontal_scroll_action: false,
            text_input: false,
            input_text: String::new(),
        }
    }
}

/// Hover state passed to `Options::on_hover`.
#[derive(Debug, Clone, Copy, Default)]
pub struct HoverInfo {
    pub command: u32,
    pub item_screen_rect: RECT,
    pub popup_screen_rect: RECT,
    pub depth: i32,
    pub keyboard: bool,
}

/// Callback invoked for an activated command; returns whether to keep the menu open.
pub type CommandHandler = Box<dyn FnMut(u32, &mut Vec<MenuItem>) -> bool>;

/// Callback invoked when the in-menu search text changes.
pub type TextChangedHandler = Box<dyn FnMut(u32, &str, &mut Vec<MenuItem>)>;

/// Callback invoked when the hovered or keyboard-selected row changes.
pub type HoverHandler = Box<dyn FnMut(&HoverInfo)>;

/// Keeps the application's animation scheduler alive while the menu owns the UI thread.
#[derive(Default)]
pub struct EventPump {
    pub scheduled_work_handle: HANDLE,
    pub dispatch_scheduled_work: Option<Box<dyn FnMut()>>,
    pub flush_presentation: Option<Box<dyn FnMut()>>,
}

/// Options for one menu invocation.
pub struct MenuOptions {
    /// Window that receives focus back after the menu closes.
    pub owner: HWND,
    /// Stable Z-order owner; falls back to `owner` when empty.
    pub z_order_owner: HWND,
    pub anchor: POINT,
    pub dpi: u32,
    pub light_theme: bool,
    /// Tray menus use this to stay above the taskbar.
    pub topmost: bool,
    pub appearance: Appearance,
    pub root_placement: RootPlacement,
    pub anchor_rect: RECT,
    /// Returning `true` applies the command and keeps the root menu open.
    pub on_command: Option<CommandHandler>,
    /// Text changes may rebuild the filtered entries in the root item list.
    pub on_text_changed: Option<TextChangedHandler>,
    /// Hover change; `command == 0` means no previewable item.
    pub on_hover: Option<HoverHandler>,
    pub event_pump: EventPump,
}

impl Default for MenuOptions {
    fn default() -> Self {
        Self {
            owner: HWND::default(),
            z_order_owner: HWND::default(),
            anchor: POINT::default(),
            dpi: USER_DEFAULT_SCREEN_DPI,
            light_theme: true,
            topmost: false,
            appearance: Appearance::FollowSystem,
            root_placement: RootPlacement::Default,
            anchor_rect: RECT::default(),
            on_command: None,
            on_text_changed: None,
            on_hover: None,
            event_pump: EventPump::default(),
        }
    }
}

/// Menu invocation result.
#[derive(Debug, Clone, Copy, Default)]
pub struct MenuResult {
    pub command: u32,
    pub item_screen_rect: RECT,
}

fn scale(value: i32, dpi: u32) -> i32 {
    // SAFETY: integer-only Win32 helper.
    unsafe { MulDiv(value, dpi as i32, USER_DEFAULT_SCREEN_DPI as i32) }.max(1)
}

fn is_selectable(item: &MenuItem) -> bool {
    !item.separator && !item.text_input && item.enabled
}

fn resolve_effective_appearance(options: &MenuOptions) -> Appearance {
    modern_menu_appearance_rules::resolve_for_current_windows(
        options.appearance,
        options.light_theme,
    )
}

struct Popup {
    controller: *mut MenuController,
    items: *mut Vec<MenuItem>,
    hwnd: HWND,
    depth: i32,
    parent_item: i32,
    hovered_item: i32,
    keyboard_item: i32,
    scroll_offset: i32,
    horizontal_scroll_offset: i32,
    horizontal_scroll_content_width: i32,
    horizontal_scroll_rect: RECT,
    content_height: i32,
    viewport_height: i32,
    panel_width: i32,
    panel_height: i32,
    window_width: i32,
    window_height: i32,
    panel_screen_origin: POINT,
    item_rects: Vec<RECT>,
    navigation_order: Vec<usize>,
    quick_separator_rect: RECT,
    quick_action_right: i32,
    quick_action_cell_width: i32,
}

impl Popup {
    fn new(controller: *mut MenuController, items: *mut Vec<MenuItem>, depth: i32) -> Self {
        Self {
            controller,
            items,
            hwnd: HWND::default(),
            depth,
            parent_item: -1,
            hovered_item: -1,
            keyboard_item: -1,
            scroll_offset: 0,
            horizontal_scroll_offset: 0,
            horizontal_scroll_content_width: 0,
            horizontal_scroll_rect: RECT::default(),
            content_height: 0,
            viewport_height: 0,
            panel_width: 0,
            panel_height: 0,
            window_width: 0,
            window_height: 0,
            panel_screen_origin: POINT::default(),
            item_rects: Vec::new(),
            navigation_order: Vec::new(),
            quick_separator_rect: RECT::default(),
            quick_action_right: 0,
            quick_action_cell_width: 0,
        }
    }
}

struct MenuController {
    root_items: Vec<MenuItem>,
    options: MenuOptions,
    #[allow(dead_code)]
    effective_appearance: Appearance,
    light_theme: bool,
    blur_enabled: bool,
    palette: Palette,
    metrics: menu_icon_render::Metrics,
    shadow_size: i32,
    panel_padding: i32,
    panel_radius: i32,
    text_font: HFONT,
    fluent_icon_font: HFONT,
    font_awesome_icon_font: HFONT,
    quick_text_font: HFONT,
    quick_fluent_icon_font: HFONT,
    quick_font_awesome_icon_font: HFONT,
    #[allow(clippy::vec_box)]
    popups: Vec<Box<Popup>>,
    active_depth: i32,
    text_input_command: u32,
    text_input_cursor: usize,
    text_input_selection_anchor: usize,
    text_input_composition: String,
    text_input_composition_cursor: usize,
    text_caret_visible: bool,
    done: bool,
    closing: bool,
    superseded: bool,
    result: MenuResult,
}

impl Drop for MenuController {
    fn drop(&mut self) {
        self.close_from_depth(0);
        // SAFETY: the fonts are owned by this controller.
        unsafe {
            for font in [
                self.font_awesome_icon_font,
                self.fluent_icon_font,
                self.quick_font_awesome_icon_font,
                self.quick_fluent_icon_font,
                self.quick_text_font,
                self.text_font,
            ] {
                if !font.0.is_null() {
                    let _ = DeleteObject(HGDIOBJ(font.0));
                }
            }
        }
    }
}

impl MenuController {
    fn new(root_items: &[MenuItem], options: MenuOptions) -> Self {
        let effective_appearance = resolve_effective_appearance(&options);
        let light_theme = is_light_theme(effective_appearance, options.light_theme);
        let blur_enabled = uses_system_blur(effective_appearance);
        let palette = menu_icon_render::resolve_palette(light_theme);
        let metrics = menu_icon_render::resolve_metrics(options.dpi);
        let shadow_size = if blur_enabled {
            0
        } else {
            scale(12, options.dpi)
        };
        let panel_padding = scale(SUBMENU_PANEL_PADDING_DIP, options.dpi);
        let panel_radius = scale(8, options.dpi);

        let text_height = -scale(13, options.dpi);
        let icon_height = -metrics.icon_font_height;
        let quick_text_height = -scale(10, options.dpi);
        let quick_icon_height = -metrics.quick_action_font_height;
        // SAFETY: CreateFontW only reads the NUL-terminated face names.
        unsafe {
            Self {
                root_items: root_items.to_vec(),
                options,
                effective_appearance,
                light_theme,
                blur_enabled,
                palette,
                metrics,
                shadow_size,
                panel_padding,
                panel_radius,
                text_font: create_font(
                    text_height,
                    FW_NORMAL.0 as i32,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    CLEARTYPE_QUALITY,
                    u32::from(DEFAULT_PITCH.0 | FF_DONTCARE.0),
                    w!("Segoe UI"),
                ),
                fluent_icon_font: create_font(
                    icon_height,
                    FW_NORMAL.0 as i32,
                    OUT_TT_ONLY_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    ANTIALIASED_QUALITY,
                    u32::from(DEFAULT_PITCH.0 | FF_DONTCARE.0),
                    w!("FluentSystemIcons-Regular"),
                ),
                font_awesome_icon_font: create_font(
                    icon_height,
                    FW_NORMAL.0 as i32,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    ANTIALIASED_QUALITY,
                    u32::from(DEFAULT_PITCH.0 | FF_DONTCARE.0),
                    w!("Font Awesome 6 Free Solid"),
                ),
                quick_text_font: create_font(
                    quick_text_height,
                    FW_NORMAL.0 as i32,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    CLEARTYPE_QUALITY,
                    u32::from(DEFAULT_PITCH.0 | FF_DONTCARE.0),
                    w!("Segoe UI"),
                ),
                quick_fluent_icon_font: create_font(
                    quick_icon_height,
                    FW_NORMAL.0 as i32,
                    OUT_TT_ONLY_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    ANTIALIASED_QUALITY,
                    u32::from(DEFAULT_PITCH.0 | FF_DONTCARE.0),
                    w!("FluentSystemIcons-Regular"),
                ),
                quick_font_awesome_icon_font: create_font(
                    quick_icon_height,
                    FW_NORMAL.0 as i32,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    ANTIALIASED_QUALITY,
                    u32::from(DEFAULT_PITCH.0 | FF_DONTCARE.0),
                    w!("Font Awesome 6 Free Solid"),
                ),
                popups: Vec::new(),
                active_depth: 0,
                text_input_command: 0,
                text_input_cursor: 0,
                text_input_selection_anchor: 0,
                text_input_composition: String::new(),
                text_input_composition_cursor: 0,
                text_caret_visible: true,
                done: false,
                closing: false,
                superseded: false,
                result: MenuResult::default(),
            }
        }
    }

    fn run(&mut self) -> MenuResult {
        if self.root_items.is_empty() || !register_window_class() {
            return MenuResult::default();
        }

        let root_items = std::ptr::from_mut(&mut self.root_items);
        if !self.open_popup(root_items, 0, -1, self.options.anchor, None) {
            return MenuResult::default();
        }

        let mut root_window = HWND::default();
        if let Some(root) = self.popups.first() {
            if !root.hwnd.is_invalid() {
                root_window = root.hwnd;
                let previous = ACTIVE_ROOT_MENU.swap(root_window.0 as isize, Ordering::SeqCst);
                let previous = HWND(previous as *mut c_void);
                if !previous.is_invalid()
                    && previous != root_window
                    && unsafe { IsWindow(Some(previous)) }.as_bool()
                {
                    // A new context-menu request replaces the existing session.
                    // Hide synchronously so nested modal loops never leave two
                    // Dock menus visible while the old loop processes dismissal.
                    // SAFETY: plain window operations.
                    unsafe {
                        let _ = ShowWindow(previous, SW_HIDE);
                        let _ = PostMessageW(Some(previous), CANCEL_MESSAGE, WPARAM(1), LPARAM(0));
                    }
                }
                // SAFETY: plain window operations.
                unsafe {
                    let _ = SetForegroundWindow(root_window);
                    let _ = SetFocus(Some(root_window));
                }
            }
        }

        let mut quit_received = false;
        while !self.done && !quit_received {
            let scheduled_work = self.options.event_pump.scheduled_work_handle;
            let has_scheduled_work = !scheduled_work.is_invalid();
            let handles = [scheduled_work];
            // SAFETY: the optional handle slice is valid for the call.
            let wait_result = unsafe {
                MsgWaitForMultipleObjectsEx(
                    if has_scheduled_work {
                        Some(&handles[..1])
                    } else {
                        None
                    },
                    u32::MAX,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                )
            };
            if wait_result == windows::Win32::Foundation::WAIT_FAILED {
                break;
            }
            let scheduled_work_was_ready =
                has_scheduled_work && wait_result == windows::Win32::Foundation::WAIT_OBJECT_0;

            let mut processed_messages = 0u32;
            let mut message = MSG::default();
            // SAFETY: standard message pump.
            while !self.done
                && processed_messages < 64
                && unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool()
            {
                if message.message == WM_QUIT {
                    // SAFETY: forwarding the quit to the outer loop.
                    unsafe {
                        PostQuitMessage(message.wParam.0 as i32);
                    }
                    quit_received = true;
                    break;
                }
                // SAFETY: standard message dispatch.
                unsafe {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
                if let Some(flush) = self.options.event_pump.flush_presentation.as_mut() {
                    flush();
                }
                processed_messages += 1;
            }

            // Pointer and window messages stay ahead of animation ticks. A
            // nested menu loop must preserve the same ordering as the main
            // application loop; otherwise a continuously-signalled animation
            // can repeatedly jump ahead of hover and drag feedback.
            if has_scheduled_work && self.options.event_pump.dispatch_scheduled_work.is_some() {
                // SAFETY: plain wait query.
                let ready = scheduled_work_was_ready
                    || unsafe { WaitForSingleObject(scheduled_work, 0) }
                        == windows::Win32::Foundation::WAIT_OBJECT_0;
                if ready {
                    if let Some(dispatch) = self.options.event_pump.dispatch_scheduled_work.as_mut()
                    {
                        dispatch();
                    }
                    if let Some(flush) = self.options.event_pump.flush_presentation.as_mut() {
                        flush();
                    }
                }
            }
        }

        if !root_window.is_invalid() {
            let _ = ACTIVE_ROOT_MENU.compare_exchange(
                root_window.0 as isize,
                0,
                Ordering::SeqCst,
                Ordering::SeqCst,
            );
        }
        self.close_from_depth(0);
        if !self.superseded
            && !self.options.owner.is_invalid()
            && unsafe { IsWindow(Some(self.options.owner)) }.as_bool()
        {
            // SAFETY: plain focus restore.
            unsafe {
                let _ = SetForegroundWindow(self.options.owner);
                let _ = SetFocus(Some(self.options.owner));
            }
        }
        self.result
    }

    fn handle_message(
        &mut self,
        popup: &mut Popup,
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match message {
            WM_MOUSEMOVE => {
                let tracking = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                // SAFETY: valid tracking structure.
                unsafe {
                    let _ = TrackMouseEvent(&tracking as *const _ as *mut _);
                }
                let point = POINT {
                    x: loword_signed(lparam),
                    y: hiword_signed(lparam),
                };
                let index = self.hit_test(popup, point);
                self.set_hovered_item(popup, index, false);
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                if popup.depth == self.active_depth()
                    && popup.hovered_item >= 0
                    && !self.has_open_child(popup)
                {
                    self.set_hovered_item(popup, -1, false);
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let point = POINT {
                    x: loword_signed(lparam),
                    y: hiword_signed(lparam),
                };
                let index = self.hit_test(popup, point);
                let is_text_input = index >= 0
                    && (index as usize) < unsafe { (*popup.items).len() }
                    && unsafe { (*popup.items)[index as usize].text_input };
                if is_text_input {
                    self.focus_text_input_from_point(popup, index, point);
                } else {
                    self.activate_item(popup, index, false);
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = wheel_delta(wparam);
                let mut point = POINT {
                    x: loword_signed(lparam),
                    y: hiword_signed(lparam),
                };
                // SAFETY: plain coordinate conversion.
                unsafe {
                    let _ = ScreenToClient(hwnd, &mut point);
                }
                let mut horizontal_track = popup.horizontal_scroll_rect;
                // SAFETY: valid RECT.
                unsafe {
                    let _ = OffsetRect(&mut horizontal_track, 0, -popup.scroll_offset);
                }
                if point_in_rect(&horizontal_track, point) && self.max_horizontal_scroll(popup) > 0
                {
                    self.scroll_horizontal(popup, if delta > 0 { -1 } else { 1 });
                } else {
                    self.scroll(popup, if delta > 0 { -1 } else { 1 });
                }
                LRESULT(0)
            }
            WM_MOUSEHWHEEL => {
                let delta = wheel_delta(wparam);
                self.scroll_horizontal(popup, if delta > 0 { 1 } else { -1 });
                LRESULT(0)
            }
            WM_KEYDOWN => {
                if !self.handle_text_input_key(wparam.0) {
                    self.handle_key(wparam.0);
                }
                LRESULT(0)
            }
            WM_CHAR => {
                let character = char::from_u32((wparam.0 & 0xFFFF) as u32).unwrap_or('\0');
                if !self.handle_text_input_character(character) {
                    self.select_by_character(character);
                }
                LRESULT(0)
            }
            WM_TIMER => {
                if wparam.0 == TEXT_CARET_TIMER {
                    self.text_caret_visible = !self.text_caret_visible;
                    if let Some(active) = self.active_popup_ptr() {
                        // SAFETY: active popup pointer is valid for this call.
                        self.render(unsafe { &mut *active });
                    }
                } else if wparam.0 == SUBMENU_OPEN_TIMER {
                    // SAFETY: plain timer cleanup.
                    unsafe {
                        let _ = KillTimer(Some(hwnd), SUBMENU_OPEN_TIMER);
                    }
                    if popup.hovered_item >= 0 {
                        self.open_submenu(popup, popup.hovered_item, false);
                    }
                } else if wparam.0 == SUBMENU_CLOSE_TIMER {
                    // SAFETY: plain timer cleanup.
                    unsafe {
                        let _ = KillTimer(Some(hwnd), SUBMENU_CLOSE_TIMER);
                    }
                    self.close_from_depth(popup.depth + 1);
                    if !popup.hwnd.is_invalid() && unsafe { IsWindow(Some(popup.hwnd)) }.as_bool() {
                        self.render(popup);
                    }
                }
                LRESULT(0)
            }
            WM_IME_STARTCOMPOSITION => {
                self.text_input_composition.clear();
                self.text_input_composition_cursor = 0;
                self.reset_text_caret(popup);
                self.update_text_input_ime_position(hwnd);
                LRESULT(0)
            }
            WM_IME_COMPOSITION => {
                self.handle_text_input_ime_composition(hwnd, lparam.0 as u32);
                LRESULT(0)
            }
            WM_IME_ENDCOMPOSITION => {
                self.text_input_composition.clear();
                self.text_input_composition_cursor = 0;
                self.reset_text_caret(popup);
                LRESULT(0)
            }
            WM_ACTIVATE => {
                let activation = (wparam.0 & 0xFFFF) as u32;
                if popup.depth == 0
                    && activation == WA_INACTIVE
                    && !self.closing
                    && !self.is_popup_window(HWND(lparam.0 as *mut c_void))
                {
                    // SAFETY: posting cancellation to our own menu.
                    unsafe {
                        let _ = PostMessageW(Some(hwnd), CANCEL_MESSAGE, WPARAM(0), LPARAM(0));
                    }
                }
                LRESULT(0)
            }
            WM_MOUSEACTIVATE => {
                // Cascaded popup windows deliberately do not take activation away
                // from the root menu. Without this explicit result Windows can
                // deactivate the root before the child receives WM_LBUTTONUP,
                // which drops every command selected from a submenu.
                LRESULT(if popup.depth > 0 {
                    MA_NOACTIVATE as isize
                } else {
                    MA_ACTIVATE as isize
                })
            }
            _ if message == CANCEL_MESSAGE => {
                if wparam.0 != 0 {
                    self.superseded = true;
                }
                self.cancel();
                if wparam.0 != 0 {
                    self.close_from_depth(0);
                }
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_SETCURSOR => {
                let mut point = POINT::default();
                // SAFETY: plain cursor query and hit test.
                unsafe {
                    let _ = GetCursorPos(&mut point);
                    let _ = ScreenToClient(hwnd, &mut point);
                }
                let index = self.hit_test(popup, point);
                let over_text_input = index >= 0
                    && (index as usize) < unsafe { (*popup.items).len() }
                    && unsafe { (*popup.items)[index as usize].text_input };
                // SAFETY: loading a stock cursor.
                unsafe {
                    let cursor = LoadCursorW(
                        None,
                        if over_text_input {
                            IDC_IBEAM
                        } else {
                            IDC_ARROW
                        },
                    )
                    .unwrap_or_default();
                    SetCursor(Some(cursor));
                }
                LRESULT(1)
            }
            WM_NCHITTEST => LRESULT(HTCLIENT as isize),
            _ => {
                // SAFETY: standard message dispatch.
                unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
            }
        }
    }
}

unsafe fn create_font(
    height: i32,
    weight: i32,
    output_precision: windows::Win32::Graphics::Gdi::FONT_OUTPUT_PRECISION,
    clip_precision: windows::Win32::Graphics::Gdi::FONT_CLIP_PRECISION,
    quality: windows::Win32::Graphics::Gdi::FONT_QUALITY,
    pitch_and_family: u32,
    face: PCWSTR,
) -> HFONT {
    CreateFontW(
        height,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        DEFAULT_CHARSET,
        output_precision,
        clip_precision,
        quality,
        pitch_and_family,
        face,
    )
}

fn register_window_class() -> bool {
    static REGISTERED: OnceLock<bool> = OnceLock::new();
    *REGISTERED.get_or_init(|| {
        let window_class = windows::Win32::UI::WindowsAndMessaging::WNDCLASSEXW {
            cbSize: std::mem::size_of::<windows::Win32::UI::WindowsAndMessaging::WNDCLASSEXW>()
                as u32,
            lpfnWndProc: Some(window_proc),
            hInstance: unsafe { windows::Win32::System::LibraryLoader::GetModuleHandleW(None) }
                .map(windows::Win32::Foundation::HINSTANCE::from)
                .unwrap_or_default(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
            lpszClassName: w!("NeatPane.ModernMenuPopup"),
            ..Default::default()
        };
        // SAFETY: standard class registration.
        (unsafe { RegisterClassExW(&window_class) }) != 0
            || unsafe { windows::Win32::Foundation::GetLastError() }
                == windows::Win32::Foundation::ERROR_CLASS_ALREADY_EXISTS
    })
}

fn loword_signed(lparam: LPARAM) -> i32 {
    (lparam.0 as u16) as i16 as i32
}

fn hiword_signed(lparam: LPARAM) -> i32 {
    ((lparam.0 >> 16) as u16) as i16 as i32
}

fn wheel_delta(wparam: WPARAM) -> i32 {
    ((wparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32
}

fn point_in_rect(rect: &RECT, point: POINT) -> bool {
    point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom
}
impl MenuController {
    fn open_popup(
        &mut self,
        items: *mut Vec<MenuItem>,
        depth: i32,
        parent_item: i32,
        anchor: POINT,
        parent: Option<*const Popup>,
    ) -> bool {
        self.close_from_depth(depth);

        let controller = std::ptr::from_mut(self);
        let mut popup = Box::new(Popup::new(controller, items, depth));
        popup.parent_item = parent_item;
        self.calculate_layout(&mut popup);
        self.place_popup(&mut popup, anchor, parent);

        let extended_style = WINDOW_EX_STYLE(
            WS_EX_LAYERED.0
                | WS_EX_TOOLWINDOW.0
                | if self.options.topmost {
                    WS_EX_TOPMOST.0
                } else {
                    0
                }
                | if depth > 0 { WS_EX_NOACTIVATE.0 } else { 0 },
        );
        let owner = if depth > 0 && !self.popups.is_empty() {
            self.popups[0].hwnd
        } else if !self.options.z_order_owner.is_invalid()
            && unsafe { IsWindow(Some(self.options.z_order_owner)) }.as_bool()
        {
            self.options.z_order_owner
        } else {
            self.options.owner
        };
        let popup_ptr: *mut Popup = &mut *popup;
        // SAFETY: the popup outlives its window and is registered below.
        let created = unsafe {
            CreateWindowExW(
                extended_style,
                w!("NeatPane.ModernMenuPopup"),
                w!(""),
                WINDOW_STYLE(WS_POPUP.0),
                popup.panel_screen_origin.x - self.shadow_size,
                popup.panel_screen_origin.y - self.shadow_size,
                popup.window_width,
                popup.window_height,
                if owner.is_invalid() {
                    None
                } else {
                    Some(owner)
                },
                None,
                windows::Win32::System::LibraryLoader::GetModuleHandleW(None)
                    .ok()
                    .map(windows::Win32::Foundation::HINSTANCE::from),
                Some(popup_ptr.cast()),
            )
        };
        let Ok(hwnd) = created else {
            return false;
        };
        popup.hwnd = hwnd;

        self.apply_blur_clip_region(&popup);
        self.apply_window_appearance(hwnd);

        self.popups.push(popup);
        let popup: *mut Popup = std::ptr::from_mut(
            self.popups
                .last_mut()
                .expect("popup was just pushed")
                .as_mut(),
        );
        let popup = unsafe { &mut *popup };
        let input_index = {
            let items = unsafe { &*popup.items };
            items
                .iter()
                .position(|item| item.text_input && item.enabled)
        };
        if let Some(index) = input_index {
            let cursor = unsafe { (*popup.items)[index].input_text.len() };
            self.focus_text_input(popup, index as i32, cursor, false);
        }
        self.render(popup);
        true
    }

    fn calculate_layout(&mut self, popup: &mut Popup) {
        // SAFETY: plain screen DC acquisition.
        let screen_dc = unsafe { GetDC(None) };
        let mut width = self.metrics.minimum_width;
        let mut quick_indices: Vec<usize> = Vec::new();
        let mut regular_indices: Vec<usize> = Vec::new();
        let items_ptr = popup.items;
        let items = unsafe { &*items_ptr };
        let mut inline_widths = vec![0i32; items.len()];
        let mut pending_separator: i32 = -1;
        for (i, item) in items.iter().enumerate() {
            if popup.depth == 0 && item.quick_action && !item.separator && !item.inline_action {
                quick_indices.push(i);
                continue;
            }
            if item.separator {
                if !regular_indices.is_empty() {
                    pending_separator = i as i32;
                }
                continue;
            }
            if pending_separator >= 0 {
                regular_indices.push(pending_separator as usize);
                pending_separator = -1;
            }
            regular_indices.push(i);
            if item.text_input {
                width = width.max(scale(280, self.options.dpi));
                continue;
            }
            if item.inline_action {
                width = width.max(self.metrics.minimum_width + self.metrics.row_height);
                if item.horizontal_scroll_action && !screen_dc.0.is_null() {
                    // SAFETY: measuring text with the menu font.
                    let old_font = unsafe { SelectObject(screen_dc, HGDIOBJ(self.text_font.0)) };
                    let label_size = measure_text(screen_dc, &item.label);
                    if !old_font.0.is_null() {
                        unsafe {
                            SelectObject(screen_dc, old_font);
                        }
                    }
                    inline_widths[i] = self
                        .metrics
                        .row_height
                        .max(label_size.cx + self.metrics.outer_inset * 4);
                }
                continue;
            }
            let view = ItemView {
                label: &item.label,
                glyph: &item.glyph,
                separator: item.separator,
                has_submenu: !item.children.is_empty(),
                checked: item.checked,
                semantic_icon: item.quick_icon,
            };
            let measured = menu_icon_render::measure_item(
                screen_dc,
                Some(self.text_font),
                &view,
                &self.metrics,
            );
            width = width.max(measured.cx);
        }
        if !quick_indices.is_empty() {
            let mut quick_cell_width = self.metrics.quick_action_minimum_width;
            if !screen_dc.0.is_null() {
                // SAFETY: measuring quick-action labels with the quick font.
                let old_font = unsafe { SelectObject(screen_dc, HGDIOBJ(self.quick_text_font.0)) };
                for &index in &quick_indices {
                    let label = items[index].label.split('\t').next().unwrap_or_default();
                    let label_size = measure_text(screen_dc, label);
                    quick_cell_width =
                        quick_cell_width.max(label_size.cx + self.metrics.outer_inset * 4);
                }
                if !old_font.0.is_null() {
                    unsafe {
                        SelectObject(screen_dc, old_font);
                    }
                }
            }
            quick_cell_width = quick_cell_width.min(self.metrics.quick_action_maximum_width);
            width = width
                .max(quick_cell_width * quick_indices.len() as i32 + self.metrics.outer_inset * 2);
            popup.quick_action_cell_width = quick_cell_width;
        }
        if !screen_dc.0.is_null() {
            // SAFETY: releasing the screen DC.
            unsafe {
                let _ = ReleaseDC(None, screen_dc);
            }
        }

        popup.item_rects = vec![RECT::default(); items.len()];
        popup.navigation_order.clear();
        popup.quick_separator_rect = RECT::default();
        popup.horizontal_scroll_rect = RECT::default();
        popup.horizontal_scroll_content_width = 0;
        popup.quick_action_right = 0;
        if quick_indices.is_empty() {
            popup.quick_action_cell_width = 0;
        }
        let mut content_top = self.shadow_size + self.panel_padding;
        if !quick_indices.is_empty() {
            let action_left = self.shadow_size + self.metrics.outer_inset;
            let action_width = popup.quick_action_cell_width * quick_indices.len() as i32;
            popup.quick_action_right = action_left + action_width;
            for (column, &index) in quick_indices.iter().enumerate() {
                let left = action_left + popup.quick_action_cell_width * column as i32;
                let right = left + popup.quick_action_cell_width;
                popup.item_rects[index] = RECT {
                    left,
                    top: content_top,
                    right,
                    bottom: content_top + self.metrics.quick_action_height,
                };
                popup.navigation_order.push(index);
            }
            content_top += self.metrics.quick_action_height;
            if !regular_indices.is_empty() {
                popup.quick_separator_rect = RECT {
                    left: self.shadow_size,
                    top: content_top,
                    right: self.shadow_size + width,
                    bottom: content_top + self.metrics.separator_height,
                };
                content_top += self.metrics.separator_height;
            }
        }
        let mut position = 0usize;
        while position < regular_indices.len() {
            let index = regular_indices[position];
            let item = &items[index];
            if item.inline_action {
                let mut run_end = position;
                while run_end + 1 < regular_indices.len()
                    && items[regular_indices[run_end + 1]].inline_action
                    && (item.inline_group == 0
                        || items[regular_indices[run_end + 1]].inline_group == item.inline_group)
                {
                    run_end += 1;
                }
                let count = (run_end - position + 1) as i32;
                if item.horizontal_scroll_action {
                    let track_left = self.shadow_size + self.panel_padding;
                    let track_right = self.shadow_size + width - self.panel_padding;
                    let mut left = track_left;
                    for &action_index in &regular_indices[position..=run_end] {
                        let action_width = self.metrics.row_height.max(inline_widths[action_index]);
                        popup.item_rects[action_index] = RECT {
                            left,
                            top: content_top,
                            right: left + action_width,
                            bottom: content_top + self.metrics.row_height,
                        };
                        left += action_width;
                        popup.navigation_order.push(action_index);
                    }
                    popup.horizontal_scroll_rect = RECT {
                        left: track_left,
                        top: content_top,
                        right: track_right,
                        bottom: content_top + self.metrics.row_height,
                    };
                    popup.horizontal_scroll_content_width = left - track_left;
                    content_top += self.metrics.row_height;
                    position = run_end + 1;
                    continue;
                }
                let narrow_width = self.metrics.row_height;
                let compact_width = self.metrics.row_height * 2;
                let mut flexible_count = 0;
                let mut fixed_width = 0;
                for i in position..=run_end {
                    let action = &items[regular_indices[i]];
                    if action.label.is_empty() {
                        fixed_width += narrow_width;
                    } else if action.compact_inline_action {
                        fixed_width += compact_width;
                    } else {
                        flexible_count += 1;
                    }
                }
                let flexible_width = if flexible_count > 0 {
                    narrow_width.max((width - fixed_width) / flexible_count)
                } else {
                    (width / count).max(1)
                };
                let mut left = self.shadow_size;
                for (i, &action_index) in regular_indices[position..=run_end].iter().enumerate() {
                    let action = &items[action_index];
                    let flexible = !action.label.is_empty() && !action.compact_inline_action;
                    let requested_width = if action.label.is_empty() {
                        narrow_width
                    } else if action.compact_inline_action {
                        compact_width
                    } else {
                        flexible_width
                    };
                    let action_width = if position + i == run_end {
                        self.shadow_size + width - left
                    } else if flexible {
                        flexible_width
                    } else {
                        requested_width
                    };
                    popup.item_rects[action_index] = RECT {
                        left,
                        top: content_top,
                        right: left + action_width,
                        bottom: content_top + self.metrics.row_height,
                    };
                    left += action_width;
                    popup.navigation_order.push(action_index);
                }
                content_top += self.metrics.row_height;
                position = run_end + 1;
                continue;
            }
            let height = if item.separator {
                self.metrics.separator_height
            } else {
                self.metrics.row_height
            };
            let horizontal_padding = if item.text_input {
                self.panel_padding
            } else {
                0
            };
            popup.item_rects[index] = RECT {
                left: self.shadow_size + horizontal_padding,
                top: content_top,
                right: self.shadow_size + width - horizontal_padding,
                bottom: content_top + height,
            };
            content_top += height;
            if !item.separator && !item.text_input {
                popup.navigation_order.push(index);
            }
            position += 1;
        }
        popup.panel_width = width;
        popup.horizontal_scroll_offset = popup
            .horizontal_scroll_offset
            .clamp(0, max_horizontal_scroll_value(popup));
        popup.content_height = content_top - self.shadow_size - self.panel_padding;

        // SAFETY: plain monitor queries.
        let monitor = unsafe { MonitorFromPoint(self.options.anchor, MONITOR_DEFAULTTONEAREST) };
        let mut monitor_info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: valid monitor info buffer.
        let has_monitor = unsafe { GetMonitorInfoW(monitor, &mut monitor_info) }.as_bool();
        if !has_monitor {
            // SAFETY: plain system metric queries.
            monitor_info.rcWork = RECT {
                left: 0,
                top: 0,
                right: unsafe { GetSystemMetrics(SM_CXSCREEN) },
                bottom: unsafe { GetSystemMetrics(SM_CYSCREEN) },
            };
        }
        let work_height = monitor_info.rcWork.bottom - monitor_info.rcWork.top;
        let mut available_panel_height = work_height - scale(16, self.options.dpi);
        if popup.depth == 0 {
            match self.options.root_placement {
                RootPlacement::AboveAnchorRect => {
                    available_panel_height = available_panel_height
                        .min(self.options.anchor_rect.top - monitor_info.rcWork.top);
                }
                RootPlacement::BelowAnchorRect => {
                    available_panel_height = available_panel_height
                        .min(monitor_info.rcWork.bottom - self.options.anchor_rect.bottom);
                }
                _ => {}
            }
        }
        let max_panel_height =
            (self.metrics.row_height + self.panel_padding * 2).max(available_panel_height);
        popup.panel_height = (popup.content_height + self.panel_padding * 2).min(max_panel_height);
        popup.viewport_height = popup.panel_height - self.panel_padding * 2;
        popup.window_width = popup.panel_width + self.shadow_size * 2;
        popup.window_height = popup.panel_height + self.shadow_size * 2;
    }

    fn place_popup(&mut self, popup: &mut Popup, anchor: POINT, parent: Option<*const Popup>) {
        let mut monitor_point = anchor;
        if parent.is_none() && self.options.root_placement != RootPlacement::Default {
            monitor_point = POINT {
                x: (self.options.anchor_rect.left + self.options.anchor_rect.right) / 2,
                y: (self.options.anchor_rect.top + self.options.anchor_rect.bottom) / 2,
            };
        }
        // SAFETY: plain monitor queries.
        let monitor = unsafe { MonitorFromPoint(monitor_point, MONITOR_DEFAULTTONEAREST) };
        let mut monitor_info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: valid monitor info buffer.
        if !unsafe { GetMonitorInfoW(monitor, &mut monitor_info) }.as_bool() {
            // SAFETY: plain system metric queries.
            monitor_info.rcWork = RECT {
                left: 0,
                top: 0,
                right: unsafe { GetSystemMetrics(SM_CXSCREEN) },
                bottom: unsafe { GetSystemMetrics(SM_CYSCREEN) },
            };
        }

        let mut left = anchor.x;
        let mut top = anchor.y;
        if let Some(parent) = parent {
            // SAFETY: the parent popup outlives its child.
            let parent = unsafe { &*parent };
            left = parent.panel_screen_origin.x + parent.panel_width
                - scale(SUBMENU_OVERLAP_DIP, self.options.dpi);
            if left + popup.panel_width > monitor_info.rcWork.right {
                left = parent.panel_screen_origin.x - popup.panel_width
                    + scale(SUBMENU_OVERLAP_DIP, self.options.dpi);
            }
        } else {
            match self.options.root_placement {
                RootPlacement::AboveAnchorRect => {
                    top = self.options.anchor_rect.top - popup.panel_height;
                }
                RootPlacement::BelowAnchorRect => {
                    top = self.options.anchor_rect.bottom;
                }
                RootPlacement::LeftOfAnchorRect => {
                    left = self.options.anchor_rect.left - popup.panel_width;
                }
                RootPlacement::RightOfAnchorRect => {
                    left = self.options.anchor_rect.right;
                }
                RootPlacement::Default => {
                    if left + popup.panel_width > monitor_info.rcWork.right {
                        left -= popup.panel_width;
                    }
                }
            }
        }

        left = left.clamp(
            monitor_info.rcWork.left,
            monitor_info
                .rcWork
                .left
                .max(monitor_info.rcWork.right - popup.panel_width),
        );
        top = top.clamp(
            monitor_info.rcWork.top,
            monitor_info
                .rcWork
                .top
                .max(monitor_info.rcWork.bottom - popup.panel_height),
        );
        popup.panel_screen_origin = POINT { x: left, y: top };
    }

    fn hit_test(&self, popup: &Popup, mut point: POINT) -> i32 {
        let viewport = RECT {
            left: self.shadow_size,
            top: self.shadow_size + self.panel_padding,
            right: self.shadow_size + popup.panel_width,
            bottom: self.shadow_size + popup.panel_height - self.panel_padding,
        };
        if !point_in_rect(&viewport, point) {
            return -1;
        }
        point.y += popup.scroll_offset;
        let items = unsafe { &*popup.items };
        for (i, item) in items.iter().enumerate() {
            let mut item_point = point;
            if item.horizontal_scroll_action {
                if !point_in_rect(&popup.horizontal_scroll_rect, point) {
                    continue;
                }
                item_point.x += popup.horizontal_scroll_offset;
            }
            if point_in_rect(&popup.item_rects[i], item_point) {
                return i as i32;
            }
        }
        -1
    }

    fn set_hovered_item(&mut self, popup: &mut Popup, mut index: i32, keyboard: bool) {
        if index >= 0
            && (index as usize) < unsafe { (*popup.items).len() }
            && unsafe { (*popup.items)[index as usize].separator }
        {
            index = -1;
        }
        self.active_depth = popup.depth;
        if popup.depth > 0 && (popup.depth - 1) < self.popups.len() as i32 {
            let parent_window = self.popups[(popup.depth - 1) as usize].hwnd;
            // SAFETY: plain timer cleanup.
            unsafe {
                let _ = KillTimer(Some(parent_window), SUBMENU_OPEN_TIMER);
                let _ = KillTimer(Some(parent_window), SUBMENU_CLOSE_TIMER);
            }
        }
        if popup.hovered_item == index && !keyboard {
            return;
        }

        // SAFETY: plain timer cleanup.
        unsafe {
            let _ = KillTimer(Some(popup.hwnd), SUBMENU_OPEN_TIMER);
            let _ = KillTimer(Some(popup.hwnd), SUBMENU_CLOSE_TIMER);
        }
        popup.hovered_item = if keyboard { -1 } else { index };
        popup.keyboard_item = if keyboard { index } else { -1 };
        if self.options.on_hover.is_some() {
            let mut info = HoverInfo {
                depth: popup.depth,
                keyboard,
                popup_screen_rect: RECT {
                    left: popup.panel_screen_origin.x,
                    top: popup.panel_screen_origin.y,
                    right: popup.panel_screen_origin.x + popup.panel_width,
                    bottom: popup.panel_screen_origin.y + popup.panel_height,
                },
                ..HoverInfo::default()
            };
            let items = unsafe { &*popup.items };
            if index >= 0 && (index as usize) < items.len() {
                let hovered = &items[index as usize];
                if hovered.enabled && !hovered.separator && hovered.children.is_empty() {
                    info.command = hovered.command;
                    info.item_screen_rect = popup.item_rects[index as usize];
                    if hovered.horizontal_scroll_action {
                        // SAFETY: valid RECT.
                        unsafe {
                            let _ = OffsetRect(
                                &mut info.item_screen_rect,
                                -popup.horizontal_scroll_offset,
                                0,
                            );
                        }
                    }
                    // SAFETY: valid RECT.
                    unsafe {
                        let _ = OffsetRect(
                            &mut info.item_screen_rect,
                            popup.panel_screen_origin.x - self.shadow_size,
                            popup.panel_screen_origin.y - self.shadow_size - popup.scroll_offset,
                        );
                    }
                }
            }
            if let Some(callback) = self.options.on_hover.as_mut() {
                callback(&info);
            }
        }
        let items = unsafe { &*popup.items };
        let hovered_has_children = index >= 0
            && (index as usize) < items.len()
            && !items[index as usize].children.is_empty()
            && items[index as usize].enabled;
        if hovered_has_children {
            if keyboard {
                self.open_submenu(popup, index, true);
            } else {
                // SAFETY: plain timer setup.
                unsafe {
                    let _ = SetTimer(
                        Some(popup.hwnd),
                        SUBMENU_OPEN_TIMER,
                        SUBMENU_OPEN_DELAY_MS,
                        None,
                    );
                }
            }
        } else if self.has_open_child(popup) {
            if keyboard {
                self.close_from_depth(popup.depth + 1);
            } else {
                // SAFETY: plain timer setup.
                unsafe {
                    let _ = SetTimer(
                        Some(popup.hwnd),
                        SUBMENU_CLOSE_TIMER,
                        SUBMENU_CLOSE_DELAY_MS,
                        None,
                    );
                }
            }
        }
        self.render(popup);
    }

    fn activate_item(&mut self, popup: &mut Popup, index: i32, keyboard: bool) {
        let items = unsafe { &mut *popup.items };
        if index < 0 || index as usize >= items.len() {
            return;
        }
        if !is_selectable(&items[index as usize]) {
            return;
        }
        if !items[index as usize].children.is_empty() {
            self.open_submenu(popup, index, keyboard);
            return;
        }

        let item = &items[index as usize];
        let command = item.command;
        let mut rect = popup.item_rects[index as usize];
        if item.horizontal_scroll_action {
            // SAFETY: valid RECT.
            unsafe {
                let _ = OffsetRect(&mut rect, -popup.horizontal_scroll_offset, 0);
            }
        }
        // SAFETY: valid RECT.
        unsafe {
            let _ = OffsetRect(
                &mut rect,
                popup.panel_screen_origin.x - self.shadow_size,
                popup.panel_screen_origin.y - self.shadow_size - popup.scroll_offset,
            );
        }
        let handled = match self.options.on_command.as_mut() {
            Some(callback) => callback(command, &mut self.root_items),
            None => false,
        };
        if handled {
            self.refresh_after_command(popup);
            return;
        }

        self.result.command = command;
        self.result.item_screen_rect = rect;
        self.done = true;
    }

    fn open_submenu(&mut self, popup: &mut Popup, index: i32, keyboard: bool) {
        // SAFETY: plain timer cleanup.
        unsafe {
            let _ = KillTimer(Some(popup.hwnd), SUBMENU_CLOSE_TIMER);
        }
        let items = unsafe { &mut *popup.items };
        if index < 0 || index as usize >= items.len() {
            return;
        }
        if !items[index as usize].enabled || items[index as usize].children.is_empty() {
            return;
        }
        if popup.depth + 1 < self.popups.len() as i32
            && self.popups[(popup.depth + 1) as usize].parent_item == index
        {
            if keyboard {
                self.active_depth = popup.depth + 1;
            }
            return;
        }

        let item = &mut items[index as usize];
        let mut row = popup.item_rects[index as usize];
        if item.horizontal_scroll_action {
            // SAFETY: valid RECT.
            unsafe {
                let _ = OffsetRect(&mut row, -popup.horizontal_scroll_offset, 0);
            }
        }
        // SAFETY: valid RECT.
        unsafe {
            let _ = OffsetRect(
                &mut row,
                popup.panel_screen_origin.x - self.shadow_size,
                popup.panel_screen_origin.y - self.shadow_size - popup.scroll_offset,
            );
        }
        let anchor = POINT {
            x: row.right,
            y: row.top - self.panel_padding,
        };
        let children = std::ptr::from_mut(&mut item.children);
        let parent_ptr: *const Popup = popup;
        if self.open_popup(children, popup.depth + 1, index, anchor, Some(parent_ptr)) && keyboard {
            self.active_depth = popup.depth + 1;
            if !self.popups.is_empty() {
                let child: *mut Popup =
                    std::ptr::from_mut(self.popups.last_mut().expect("child popup").as_mut());
                self.select_next(unsafe { &mut *child }, 1, true);
            }
        }
    }

    fn has_open_child(&self, popup: &Popup) -> bool {
        popup.depth + 1 < self.popups.len() as i32
    }

    fn is_popup_window(&self, hwnd: HWND) -> bool {
        if hwnd.is_invalid() {
            return false;
        }
        self.popups.iter().any(|popup| popup.hwnd == hwnd)
    }

    fn handle_key(&mut self, key: usize) {
        let Some(popup) = self.active_popup_ptr() else {
            return;
        };
        let popup = unsafe { &mut *popup };
        let key = key as u16;
        if key == VK_DOWN.0 {
            self.select_next(popup, 1, false);
        } else if key == VK_UP.0 {
            self.select_next(popup, -1, false);
        } else if key == VK_HOME.0 {
            self.select_boundary(popup, false);
        } else if key == VK_END.0 {
            self.select_boundary(popup, true);
        } else if key == VK_RIGHT.0 {
            let index = self.current_item(popup);
            if index >= 0 {
                self.open_submenu(popup, index, true);
            }
        } else if key == VK_LEFT.0 {
            if popup.depth > 0 {
                let closing_depth = popup.depth;
                self.close_from_depth(closing_depth);
                self.active_depth = (closing_depth - 1).max(0);
                if let Some(parent) = self.active_popup_ptr() {
                    self.render(unsafe { &mut *parent });
                }
            }
        } else if key == VK_RETURN.0 {
            let index = self.current_item(popup);
            self.activate_item(popup, index, true);
        } else if key == VK_SPACE.0 {
            let has_enabled_input = unsafe {
                (*popup.items)
                    .iter()
                    .any(|item| item.text_input && item.enabled)
            };
            if !has_enabled_input {
                let index = self.current_item(popup);
                self.activate_item(popup, index, true);
            }
        } else if key == VK_ESCAPE.0 {
            if popup.depth > 0 {
                let closing_depth = popup.depth;
                self.close_from_depth(closing_depth);
                self.active_depth = (closing_depth - 1).max(0);
            } else {
                self.cancel();
            }
        }
    }

    fn current_item(&self, popup: &Popup) -> i32 {
        if popup.keyboard_item >= 0 {
            popup.keyboard_item
        } else {
            popup.hovered_item
        }
    }

    fn select_next(&mut self, popup: &mut Popup, direction: i32, from_boundary: bool) {
        let count = popup.navigation_order.len() as i32;
        if count == 0 {
            return;
        }
        let current = self.current_item(popup);
        let found = popup
            .navigation_order
            .iter()
            .position(|&index| index as i32 == current);
        let mut position = match found {
            Some(position) if !from_boundary => position as i32,
            _ => {
                if direction > 0 {
                    -1
                } else {
                    count
                }
            }
        };
        for _ in 0..count {
            position = (position + direction + count) % count;
            let index = popup.navigation_order[position as usize];
            if is_selectable(unsafe { &(*popup.items)[index] }) {
                self.ensure_visible(popup, index);
                self.set_hovered_item(popup, index as i32, true);
                return;
            }
        }
    }

    fn select_boundary(&mut self, popup: &mut Popup, end: bool) {
        let count = popup.navigation_order.len() as i32;
        for step in 0..count {
            let position = if end { count - 1 - step } else { step };
            let index = popup.navigation_order[position as usize];
            if is_selectable(unsafe { &(*popup.items)[index] }) {
                self.ensure_visible(popup, index);
                self.set_hovered_item(popup, index as i32, true);
                return;
            }
        }
    }

    fn select_by_character(&mut self, character: char) {
        let Some(popup) = self.active_popup_ptr() else {
            return;
        };
        let popup = unsafe { &mut *popup };
        if !character.is_alphanumeric() {
            return;
        }
        let target = character.to_lowercase().next().unwrap_or(character);
        let count = popup.navigation_order.len() as i32;
        if count == 0 {
            return;
        }
        let current = self.current_item(popup);
        let found = popup
            .navigation_order
            .iter()
            .position(|&index| index as i32 == current);
        let start = match found {
            Some(position) => (position as i32 + 1) % count,
            None => 0,
        };
        for step in 0..count {
            let index = popup.navigation_order[((start + step) % count) as usize];
            let item = unsafe { &(*popup.items)[index] };
            let label = item.label.trim_start_matches(['&']).trim_start();
            let label_first = label
                .chars()
                .next()
                .map(|value| value.to_lowercase().next());
            if is_selectable(item) && !label.is_empty() && label_first.flatten() == Some(target) {
                self.ensure_visible(popup, index);
                self.set_hovered_item(popup, index as i32, true);
                return;
            }
        }
    }

    fn ensure_visible(&self, popup: &mut Popup, index: usize) {
        let row = popup.item_rects[index];
        let viewport_top = self.shadow_size + self.panel_padding;
        let viewport_bottom = viewport_top + popup.viewport_height;
        if row.top - popup.scroll_offset < viewport_top {
            popup.scroll_offset = row.top - viewport_top;
        } else if row.bottom - popup.scroll_offset > viewport_bottom {
            popup.scroll_offset = row.bottom - viewport_bottom;
        }
        popup.scroll_offset = popup.scroll_offset.clamp(0, max_scroll_value(popup));
        if unsafe { (*popup.items)[index].horizontal_scroll_action } {
            let viewport_left = popup.horizontal_scroll_rect.left;
            let viewport_right = popup.horizontal_scroll_rect.right;
            if row.left - popup.horizontal_scroll_offset < viewport_left {
                popup.horizontal_scroll_offset = row.left - viewport_left;
            } else if row.right - popup.horizontal_scroll_offset > viewport_right {
                popup.horizontal_scroll_offset = row.right - viewport_right;
            }
            popup.horizontal_scroll_offset = popup
                .horizontal_scroll_offset
                .clamp(0, max_horizontal_scroll_value(popup));
        }
    }

    fn scroll(&mut self, popup: &mut Popup, direction: i32) {
        let old_offset = popup.scroll_offset;
        popup.scroll_offset = (popup.scroll_offset + direction * self.metrics.row_height * 2)
            .clamp(0, max_scroll_value(popup));
        if popup.scroll_offset != old_offset {
            self.close_from_depth(popup.depth + 1);
            self.render(popup);
        }
    }

    fn max_horizontal_scroll(&self, popup: &Popup) -> i32 {
        max_horizontal_scroll_value(popup)
    }

    fn scroll_horizontal(&mut self, popup: &mut Popup, direction: i32) {
        let old_offset = popup.horizontal_scroll_offset;
        popup.horizontal_scroll_offset = (popup.horizontal_scroll_offset
            + direction * self.metrics.row_height * 2)
            .clamp(0, max_horizontal_scroll_value(popup));
        if popup.horizontal_scroll_offset != old_offset {
            self.close_from_depth(popup.depth + 1);
            popup.hovered_item = -1;
            popup.keyboard_item = -1;
            self.render(popup);
        }
    }

    fn active_depth(&self) -> i32 {
        self.active_depth
            .clamp(0, (self.popups.len() as i32 - 1).max(0))
    }

    fn active_popup_ptr(&self) -> Option<*mut Popup> {
        if self.popups.is_empty() {
            return None;
        }
        let depth = self.active_depth();
        self.popups
            .get(depth as usize)
            .map(|popup| std::ptr::from_ref(popup.as_ref()).cast_mut())
    }

    fn close_from_depth(&mut self, depth: i32) {
        self.closing = true;
        while self.popups.len() as i32 > depth {
            let window = self.popups.last().map(|popup| popup.hwnd);
            if let Some(hwnd) = window {
                if !hwnd.is_invalid() && unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                    // SAFETY: destroying our own popup window.
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                }
            }
            self.popups.pop();
        }
        self.active_depth = self.active_depth.min((self.popups.len() as i32 - 1).max(0));
        let has_focused_input = self.active_popup_ptr().is_some_and(|popup| {
            self.find_focused_text_input(unsafe { &mut *popup })
                .is_some()
        });
        if !has_focused_input {
            self.text_input_command = 0;
            self.text_input_cursor = 0;
            self.text_input_selection_anchor = 0;
            self.text_input_composition.clear();
            self.text_input_composition_cursor = 0;
        }
        self.closing = false;
    }

    fn cancel(&mut self) {
        self.done = true;
        self.result = MenuResult::default();
    }

    fn refresh_popup(&mut self, popup: &mut Popup) {
        self.close_from_depth(popup.depth + 1);
        popup.hovered_item = -1;
        popup.keyboard_item = -1;
        popup.scroll_offset = 0;
        self.calculate_layout(popup);
        if !popup.hwnd.is_invalid() && unsafe { IsWindow(Some(popup.hwnd)) }.as_bool() {
            // SAFETY: plain window placement.
            unsafe {
                let _ = SetWindowPos(
                    popup.hwnd,
                    None,
                    popup.panel_screen_origin.x - self.shadow_size,
                    popup.panel_screen_origin.y - self.shadow_size,
                    popup.window_width,
                    popup.window_height,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
            }
            self.apply_blur_clip_region(popup);
            self.render(popup);
        }
    }

    fn first_detached_popup_depth(&self) -> i32 {
        if self.popups.is_empty()
            || self.popups[0].items != std::ptr::from_ref(&self.root_items).cast_mut()
        {
            return 0;
        }
        for i in 1..self.popups.len() {
            let parent = &self.popups[i - 1];
            let child = &self.popups[i];
            if parent.items.is_null()
                || child.parent_item < 0
                || child.parent_item as usize >= unsafe { (*parent.items).len() }
            {
                return i as i32;
            }
            let parent_item = unsafe { &(*parent.items)[child.parent_item as usize] };
            if std::ptr::from_ref(&parent_item.children).cast_mut() != child.items {
                return i as i32;
            }
        }
        -1
    }

    fn refresh_after_command(&mut self, command_popup: &mut Popup) {
        let detached_depth = self.first_detached_popup_depth();
        if detached_depth > 0 {
            // A callback may rebuild rootItems. Any cascaded popup then points
            // into the destroyed old tree and must not be rendered. Keep the
            // root menu open, but rebuild it and discard all stale child popups.
            self.close_from_depth(1);
            if !self.popups.is_empty() {
                let root: *mut Popup =
                    std::ptr::from_mut(self.popups.first_mut().expect("root popup").as_mut());
                self.refresh_popup(unsafe { &mut *root });
            }
            return;
        }
        self.refresh_popup(command_popup);
    }
}

fn max_scroll_value(popup: &Popup) -> i32 {
    (popup.content_height - popup.viewport_height).max(0)
}

fn max_horizontal_scroll_value(popup: &Popup) -> i32 {
    let viewport_width = popup.horizontal_scroll_rect.right - popup.horizontal_scroll_rect.left;
    (popup.horizontal_scroll_content_width - viewport_width).max(0)
}

fn measure_text(dc: HDC, text: &str) -> SIZE {
    let mut result = SIZE::default();
    if !text.is_empty() {
        let wide: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: the DC and text buffer are valid.
        unsafe {
            let _ = GetTextExtentPoint32W(dc, &wide, &mut result);
        }
    }
    result
}
impl MenuController {
    fn is_text_input_focused(&self, popup: &Popup, item: &MenuItem) -> bool {
        item.text_input
            && item.enabled
            && item.command == self.text_input_command
            && popup.depth == self.active_depth()
    }

    fn find_focused_text_input(&self, popup: &Popup) -> Option<usize> {
        if popup.items.is_null() || self.text_input_command == 0 {
            return None;
        }
        let items = unsafe { &*popup.items };
        items.iter().position(|item| {
            item.text_input && item.enabled && item.command == self.text_input_command
        })
    }

    fn focus_text_input(&mut self, popup: &mut Popup, index: i32, cursor: usize, render: bool) {
        if index < 0 || index as usize >= unsafe { (*popup.items).len() } {
            return;
        }
        let (text_input, enabled, command, text_length) = {
            let item = unsafe { &(*popup.items)[index as usize] };
            (
                item.text_input,
                item.enabled,
                item.command,
                item.input_text.encode_utf16().count(),
            )
        };
        if !text_input || !enabled {
            return;
        }
        self.active_depth = popup.depth;
        self.text_input_command = command;
        self.text_input_cursor = cursor.min(text_length);
        self.text_input_selection_anchor = self.text_input_cursor;
        self.text_input_composition.clear();
        self.text_input_composition_cursor = 0;
        self.reset_text_caret(popup);
        if render {
            self.render(popup);
        }
        if !self.popups.is_empty() {
            let focus = self.popups[0].hwnd;
            self.update_text_input_ime_position(focus);
        }
    }

    fn text_input_horizontal_offset(
        &self,
        dc: HDC,
        text: &str,
        cursor: usize,
        available_width: i32,
    ) -> i32 {
        let units: Vec<u16> = text.encode_utf16().collect();
        let safe_cursor = cursor.min(units.len());
        let mut prefix = SIZE::default();
        if safe_cursor > 0 {
            // SAFETY: the prefix lies within the text buffer.
            unsafe {
                let _ = GetTextExtentPoint32W(dc, &units[..safe_cursor], &mut prefix);
            }
        }
        (prefix.cx - available_width + self.metrics.outer_inset * 2).max(0)
    }

    fn focus_text_input_from_point(&mut self, popup: &mut Popup, index: i32, point: POINT) {
        if index < 0 || index as usize >= unsafe { (*popup.items).len() } {
            return;
        }
        let mut row = popup.item_rects[index as usize];
        // SAFETY: valid RECT.
        unsafe {
            let _ = OffsetRect(&mut row, 0, -popup.scroll_offset);
        }
        let mut field = row;
        field.left += self.metrics.outer_inset;
        field.right -= self.metrics.outer_inset;
        let mut glyph_bounds = field;
        glyph_bounds.left += self.metrics.left_padding / 2;
        glyph_bounds.right = glyph_bounds.left + self.metrics.icon_column_width;
        let text_left = glyph_bounds.right + self.metrics.text_gap;
        let text_right = field.right - self.metrics.right_padding;

        // SAFETY: plain screen DC.
        let dc = unsafe { GetDC(None) };
        let mut position = unsafe {
            (*popup.items)[index as usize]
                .input_text
                .encode_utf16()
                .count()
        };
        if !dc.0.is_null() {
            let input_text = unsafe { (*popup.items)[index as usize].input_text.clone() };
            let units: Vec<u16> = input_text.encode_utf16().collect();
            // SAFETY: measuring with the menu text font.
            let old_font = unsafe { SelectObject(dc, HGDIOBJ(self.text_font.0)) };
            let offset = self.text_input_horizontal_offset(
                dc,
                &input_text,
                self.text_input_cursor,
                (text_right - text_left).max(1),
            );
            let target = (point.x - text_left + offset).max(0);
            for i in 0..=units.len() {
                let mut prefix = SIZE::default();
                if i > 0 {
                    // SAFETY: the prefix lies within the text buffer.
                    unsafe {
                        let _ = GetTextExtentPoint32W(dc, &units[..i], &mut prefix);
                    }
                }
                if prefix.cx >= target {
                    position = i;
                    break;
                }
            }
            if !old_font.0.is_null() {
                unsafe {
                    SelectObject(dc, old_font);
                }
            }
            // SAFETY: releasing the screen DC.
            unsafe {
                let _ = ReleaseDC(None, dc);
            }
        }
        self.focus_text_input(popup, index, position, true);
    }

    fn reset_text_caret(&mut self, popup: &Popup) {
        self.text_caret_visible = true;
        if !popup.hwnd.is_invalid() && unsafe { IsWindow(Some(popup.hwnd)) }.as_bool() {
            // SAFETY: plain timer replacement.
            unsafe {
                let _ = KillTimer(Some(popup.hwnd), TEXT_CARET_TIMER);
                let _ = SetTimer(
                    Some(popup.hwnd),
                    TEXT_CARET_TIMER,
                    TEXT_CARET_BLINK_MS,
                    None,
                );
            }
        }
    }

    fn text_selection_start(&self, item: &MenuItem) -> usize {
        let length = item.input_text.encode_utf16().count();
        self.text_input_cursor
            .min(length)
            .min(self.text_input_selection_anchor.min(length))
    }

    fn text_selection_end(&self, item: &MenuItem) -> usize {
        let length = item.input_text.encode_utf16().count();
        self.text_input_cursor
            .min(length)
            .max(self.text_input_selection_anchor.min(length))
    }

    fn replace_text_selection(&mut self, item: &mut MenuItem, text: &str) -> bool {
        let start = self.text_selection_start(item);
        let end = self.text_selection_end(item);
        let mut units: Vec<u16> = item.input_text.encode_utf16().collect();
        let retained_length = units.len().saturating_sub(end - start);
        let available = MAXIMUM_INPUT_LENGTH.saturating_sub(retained_length);
        let replacement: Vec<u16> = text.encode_utf16().take(available).collect();
        if start == end && replacement.is_empty() {
            return false;
        }
        units.splice(start..end, replacement.iter().copied());
        item.input_text = String::from_utf16_lossy(&units);
        self.text_input_cursor = start + replacement.len();
        self.text_input_selection_anchor = self.text_input_cursor;
        self.text_input_composition.clear();
        self.text_input_composition_cursor = 0;
        true
    }

    fn notify_text_input_changed(&mut self, popup: &mut Popup, index: usize) {
        let (command, text) = {
            let item = unsafe { &(*popup.items)[index] };
            (item.command, item.input_text.clone())
        };
        if let Some(callback) = self.options.on_text_changed.as_mut() {
            callback(command, &text, &mut self.root_items);
        }
        self.refresh_popup(popup);
        self.reset_text_caret(popup);
        if !self.popups.is_empty() {
            let focus = self.popups[0].hwnd;
            self.update_text_input_ime_position(focus);
        }
    }

    fn handle_text_input_character(&mut self, character: char) -> bool {
        let Some(popup) = self.active_popup_ptr() else {
            return false;
        };
        let popup = unsafe { &mut *popup };
        let Some(index) = self.find_focused_text_input(popup) else {
            return false;
        };
        if character == '\u{8}'
            || character < ' '
            || character == '\u{7F}'
            || (unsafe { GetKeyState(VK_CONTROL.0 as i32) } as u16 & 0x8000) != 0
        {
            return true;
        }
        let text: String = character.to_string();
        let changed = {
            let item = unsafe { &mut (*popup.items)[index] };
            self.replace_text_selection(item, &text)
        };
        if changed {
            self.notify_text_input_changed(popup, index);
        }
        true
    }

    fn copy_text_selection(&self, item: &MenuItem, cut: bool, popup: &Popup) -> bool {
        let start = self.text_selection_start(item);
        let end = self.text_selection_end(item);
        if start == end {
            return false;
        }
        // SAFETY: clipboard operations with explicit release.
        unsafe {
            if OpenClipboard(Some(popup.hwnd)).is_err() {
                return false;
            }
            let _ = EmptyClipboard();
            let units: Vec<u16> = item.input_text.encode_utf16().collect();
            let selected = &units[start..end];
            let bytes = (selected.len() + 1) * std::mem::size_of::<u16>();
            let mut copied = false;
            if let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, bytes) {
                let destination = GlobalLock(memory);
                if !destination.is_null() {
                    let destination = destination.cast::<u16>();
                    std::ptr::copy_nonoverlapping(selected.as_ptr(), destination, selected.len());
                    *destination.add(selected.len()) = 0;
                    let _ = GlobalUnlock(memory);
                    if SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(memory.0))).is_ok()
                    {
                        copied = true;
                    } else {
                        let _ = windows::Win32::Foundation::GlobalFree(Some(memory));
                    }
                } else {
                    let _ = windows::Win32::Foundation::GlobalFree(Some(memory));
                }
            }
            let _ = CloseClipboard();
            copied && cut
        }
    }

    fn read_clipboard_text(&self, owner: HWND) -> String {
        let mut result = String::new();
        // SAFETY: clipboard operations with explicit release.
        unsafe {
            if OpenClipboard(Some(owner)).is_err() {
                return result;
            }
            if let Ok(data) = GetClipboardData(u32::from(CF_UNICODETEXT.0)) {
                let pointer = GlobalLock(HGLOBAL(data.0));
                if !pointer.is_null() {
                    let mut length = 0usize;
                    let text = pointer.cast::<u16>();
                    while *text.add(length) != 0 {
                        length += 1;
                    }
                    let units = std::slice::from_raw_parts(text, length);
                    result = String::from_utf16_lossy(units);
                    let _ = GlobalUnlock(HGLOBAL(data.0));
                }
            }
            let _ = CloseClipboard();
        }
        result
    }

    fn handle_text_input_key(&mut self, key: usize) -> bool {
        let Some(popup) = self.active_popup_ptr() else {
            return false;
        };
        let popup = unsafe { &mut *popup };
        let Some(index) = self.find_focused_text_input(popup) else {
            return false;
        };
        if !self.text_input_composition.is_empty() {
            return true;
        }

        let control = (unsafe { GetKeyState(VK_CONTROL.0 as i32) } as u16 & 0x8000) != 0;
        let shift = (unsafe { GetKeyState(VK_SHIFT.0 as i32) } as u16 & 0x8000) != 0;
        let text_length = unsafe { (*popup.items)[index].input_text.encode_utf16().count() };
        self.text_input_cursor = self.text_input_cursor.min(text_length);
        self.text_input_selection_anchor = self.text_input_selection_anchor.min(text_length);
        let mut changed = false;
        let key = key as u16;

        if control && key == b'A' as u16 {
            self.text_input_selection_anchor = 0;
            self.text_input_cursor = text_length;
        } else if control && (key == b'C' as u16 || key == b'X' as u16) {
            let should_cut = key == b'X' as u16;
            let cut = {
                let item = unsafe { &(*popup.items)[index] };
                self.copy_text_selection(item, should_cut, popup)
            };
            if cut {
                let item = unsafe { &mut (*popup.items)[index] };
                changed = self.replace_text_selection(item, "");
            }
        } else if control && key == b'V' as u16 {
            let text = self.read_clipboard_text(popup.hwnd);
            let item = unsafe { &mut (*popup.items)[index] };
            changed = self.replace_text_selection(item, &text);
        } else if key == VK_BACK.0 {
            let item = unsafe { &(*popup.items)[index] };
            if self.text_selection_start(item) != self.text_selection_end(item) {
                let item = unsafe { &mut (*popup.items)[index] };
                changed = self.replace_text_selection(item, "");
            } else if self.text_input_cursor > 0 {
                self.text_input_selection_anchor = self.text_input_cursor - 1;
                let item = unsafe { &mut (*popup.items)[index] };
                changed = self.replace_text_selection(item, "");
            }
        } else if key == VK_DELETE.0 {
            let item = unsafe { &(*popup.items)[index] };
            if self.text_selection_start(item) != self.text_selection_end(item) {
                let item = unsafe { &mut (*popup.items)[index] };
                changed = self.replace_text_selection(item, "");
            } else if self.text_input_cursor < text_length {
                self.text_input_selection_anchor = self.text_input_cursor + 1;
                let item = unsafe { &mut (*popup.items)[index] };
                changed = self.replace_text_selection(item, "");
            }
        } else if key == VK_LEFT.0 || key == VK_RIGHT.0 || key == VK_HOME.0 || key == VK_END.0 {
            if key == VK_HOME.0 {
                self.text_input_cursor = 0;
            } else if key == VK_END.0 {
                self.text_input_cursor = text_length;
            } else {
                let (selection_start, selection_end) = {
                    let item = unsafe { &(*popup.items)[index] };
                    (
                        self.text_selection_start(item),
                        self.text_selection_end(item),
                    )
                };
                if !shift && selection_start != selection_end {
                    self.text_input_cursor = if key == VK_LEFT.0 {
                        selection_start
                    } else {
                        selection_end
                    };
                } else if key == VK_LEFT.0 && self.text_input_cursor > 0 {
                    self.text_input_cursor -= 1;
                } else if key == VK_RIGHT.0 && self.text_input_cursor < text_length {
                    self.text_input_cursor += 1;
                }
            }
            if !shift {
                self.text_input_selection_anchor = self.text_input_cursor;
            }
        } else if key == VK_ESCAPE.0 && text_length > 0 {
            self.text_input_cursor = text_length;
            self.text_input_selection_anchor = 0;
            let item = unsafe { &mut (*popup.items)[index] };
            changed = self.replace_text_selection(item, "");
        } else {
            return false;
        }

        if changed {
            self.notify_text_input_changed(popup, index);
        } else {
            self.reset_text_caret(popup);
            self.render(popup);
            if !self.popups.is_empty() {
                let focus = self.popups[0].hwnd;
                self.update_text_input_ime_position(focus);
            }
        }
        true
    }

    fn read_ime_string(
        &self,
        context: HIMC,
        index: windows::Win32::UI::Input::Ime::IME_COMPOSITION_STRING,
    ) -> String {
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

    fn handle_text_input_ime_composition(&mut self, hwnd: HWND, flags: u32) {
        let Some(popup) = self.active_popup_ptr() else {
            return;
        };
        let popup = unsafe { &mut *popup };
        let Some(index) = self.find_focused_text_input(popup) else {
            return;
        };
        // SAFETY: plain IME context acquisition.
        let context = unsafe { ImmGetContext(hwnd) };
        if context.0.is_null() {
            return;
        }
        let mut changed = false;
        if flags & GCS_RESULTSTR.0 != 0 {
            let result = self.read_ime_string(context, GCS_RESULTSTR);
            let item = unsafe { &mut (*popup.items)[index] };
            changed = self.replace_text_selection(item, &result);
        }
        if flags & (GCS_COMPSTR.0 | GCS_CURSORPOS.0) != 0 {
            self.text_input_composition = self.read_ime_string(context, GCS_COMPSTR);
            // SAFETY: plain IME cursor query.
            let cursor = unsafe { ImmGetCompositionStringW(context, GCS_CURSORPOS, None, 0) };
            let composition_length = self.text_input_composition.encode_utf16().count();
            self.text_input_composition_cursor = if cursor >= 0 {
                (cursor as usize).min(composition_length)
            } else {
                composition_length
            };
        } else if flags == 0 {
            self.text_input_composition.clear();
            self.text_input_composition_cursor = 0;
        }
        // SAFETY: releasing the IME context.
        unsafe {
            let _ = ImmReleaseContext(hwnd, context);
        }
        if changed {
            self.notify_text_input_changed(popup, index);
        } else {
            self.reset_text_caret(popup);
            self.render(popup);
        }
        self.update_text_input_ime_position(hwnd);
    }

    fn update_text_input_ime_position(&mut self, focus_window: HWND) {
        let Some(popup) = self.active_popup_ptr() else {
            return;
        };
        if focus_window.is_invalid() || !unsafe { IsWindow(Some(focus_window)) }.as_bool() {
            return;
        }
        let popup = unsafe { &*popup };
        let Some(index) = self.find_focused_text_input(popup) else {
            return;
        };

        let item = unsafe { &(*popup.items)[index] };
        let units: Vec<u16> = item.input_text.encode_utf16().collect();
        let cursor = self.text_input_cursor.min(units.len());
        let anchor = self.text_input_selection_anchor.min(units.len());
        let start = cursor.min(anchor);
        let end = cursor.max(anchor);
        let mut display_units = units.clone();
        let mut display_cursor = cursor;
        if !self.text_input_composition.is_empty() {
            let composition: Vec<u16> = self.text_input_composition.encode_utf16().collect();
            let composition_start = start;
            display_units = units[..start].to_vec();
            display_units.extend_from_slice(&composition);
            display_units.extend_from_slice(&units[end..]);
            display_cursor =
                composition_start + self.text_input_composition_cursor.min(composition.len());
        }

        let mut row = popup.item_rects[index];
        // SAFETY: valid RECT.
        unsafe {
            let _ = OffsetRect(&mut row, 0, -popup.scroll_offset);
        }
        let mut field = row;
        field.left += self.metrics.outer_inset;
        field.right -= self.metrics.outer_inset;
        let text_left = field.left
            + self.metrics.left_padding / 2
            + self.metrics.icon_column_width
            + self.metrics.text_gap;
        let text_right = field.right - self.metrics.right_padding;
        // SAFETY: plain screen DC.
        let dc = unsafe { GetDC(None) };
        let mut advance = 0;
        let mut horizontal_offset = 0;
        if !dc.0.is_null() {
            // SAFETY: measuring with the menu text font.
            let old_font = unsafe { SelectObject(dc, HGDIOBJ(self.text_font.0)) };
            if display_cursor > 0 {
                let mut prefix = SIZE::default();
                // SAFETY: the prefix lies within the display buffer.
                unsafe {
                    let _ =
                        GetTextExtentPoint32W(dc, &display_units[..display_cursor], &mut prefix);
                }
                advance = prefix.cx;
            }
            let display = String::from_utf16_lossy(&display_units);
            horizontal_offset = self.text_input_horizontal_offset(
                dc,
                &display,
                display_cursor,
                (text_right - text_left).max(1),
            );
            if !old_font.0.is_null() {
                unsafe {
                    SelectObject(dc, old_font);
                }
            }
            // SAFETY: releasing the screen DC.
            unsafe {
                let _ = ReleaseDC(None, dc);
            }
        }
        let mut caret = POINT {
            x: popup.panel_screen_origin.x - self.shadow_size
                + (text_left + advance - horizontal_offset)
                    .clamp(text_left, text_right.max(text_left) - 1),
            y: popup.panel_screen_origin.y - self.shadow_size + field.bottom,
        };
        // SAFETY: plain coordinate conversion.
        unsafe {
            let _ = ScreenToClient(focus_window, &mut caret);
        }
        // SAFETY: IME candidate/composition placement with explicit release.
        unsafe {
            let context = ImmGetContext(focus_window);
            if context.0.is_null() {
                return;
            }
            let composition = COMPOSITIONFORM {
                dwStyle: CFS_POINT,
                ptCurrentPos: caret,
                rcArea: RECT::default(),
            };
            let _ = ImmSetCompositionWindow(context, &composition);
            let candidate = CANDIDATEFORM {
                dwIndex: 0,
                dwStyle: CFS_CANDIDATEPOS,
                ptCurrentPos: POINT {
                    x: caret.x,
                    y: caret.y + self.metrics.row_height,
                },
                rcArea: RECT::default(),
            };
            let _ = ImmSetCandidateWindow(context, &candidate);
            let _ = ImmReleaseContext(focus_window, context);
        }
    }
}
impl MenuController {
    fn render(&mut self, popup: &mut Popup) {
        if popup.hwnd.is_invalid() || popup.window_width <= 0 || popup.window_height <= 0 {
            return;
        }

        let mut bitmap_info = BITMAPINFO::default();
        bitmap_info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bitmap_info.bmiHeader.biWidth = popup.window_width;
        bitmap_info.bmiHeader.biHeight = -popup.window_height;
        bitmap_info.bmiHeader.biPlanes = 1;
        bitmap_info.bmiHeader.biBitCount = 32;
        bitmap_info.bmiHeader.biCompression = BI_RGB.0;

        let mut raw_pixels: *mut c_void = std::ptr::null_mut();
        // SAFETY: standard DIB section creation.
        let bitmap = unsafe {
            CreateDIBSection(None, &bitmap_info, DIB_RGB_COLORS, &mut raw_pixels, None, 0)
        };
        // SAFETY: plain memory DC creation.
        let memory_dc = unsafe { CreateCompatibleDC(None) };
        let Ok(bitmap) = bitmap else {
            if !memory_dc.0.is_null() {
                unsafe {
                    let _ = DeleteDC(memory_dc);
                }
            }
            return;
        };
        if memory_dc.0.is_null() || raw_pixels.is_null() {
            if !memory_dc.0.is_null() {
                unsafe {
                    let _ = DeleteDC(memory_dc);
                }
            }
            unsafe {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
            }
            return;
        }

        // SAFETY: GDI objects are released on every path below.
        unsafe {
            let old_bitmap = SelectObject(memory_dc, HGDIOBJ(bitmap.0));
            let pixels = raw_pixels.cast::<u32>();
            std::ptr::write_bytes(
                pixels,
                0,
                popup.window_width as usize * popup.window_height as usize,
            );

            let panel = RECT {
                left: self.shadow_size,
                top: self.shadow_size,
                right: self.shadow_size + popup.panel_width,
                bottom: self.shadow_size + popup.panel_height,
            };
            let background = CreateSolidBrush(self.palette.background);
            FillRect(memory_dc, &panel, background);
            if !background.0.is_null() {
                let _ = DeleteObject(HGDIOBJ(background.0));
            }

            let viewport = RECT {
                left: panel.left,
                top: panel.top + self.panel_padding,
                right: panel.right,
                bottom: panel.bottom - self.panel_padding,
            };
            let saved_dc = SaveDC(memory_dc);
            let _ = IntersectClipRect(
                memory_dc,
                viewport.left,
                viewport.top,
                viewport.right,
                viewport.bottom,
            );
            let items = &*popup.items;
            for (i, item) in items.iter().enumerate() {
                let mut row = popup.item_rects[i];
                if row.right <= row.left || row.bottom <= row.top {
                    continue;
                }
                let _ = OffsetRect(&mut row, 0, -popup.scroll_offset);
                if item.horizontal_scroll_action {
                    let _ = OffsetRect(&mut row, -popup.horizontal_scroll_offset, 0);
                }
                let mut clipped = RECT::default();
                if !IntersectRect(&mut clipped, &row, &viewport).as_bool() {
                    continue;
                }
                if item.horizontal_scroll_action {
                    let mut horizontal_clip = popup.horizontal_scroll_rect;
                    let _ = OffsetRect(&mut horizontal_clip, 0, -popup.scroll_offset);
                    if !IntersectRect(&mut clipped, &clipped, &horizontal_clip).as_bool() {
                        continue;
                    }
                }

                let saved_row_dc = SaveDC(memory_dc);
                let _ = IntersectClipRect(
                    memory_dc,
                    clipped.left,
                    clipped.top,
                    clipped.right,
                    clipped.bottom,
                );
                let view = ItemView {
                    label: &item.label,
                    glyph: &item.glyph,
                    separator: item.separator,
                    has_submenu: !item.children.is_empty(),
                    checked: item.checked,
                    semantic_icon: item.quick_icon,
                };
                let mut state = 0u32;
                if !item.enabled {
                    state |= ODS_DISABLED.0 | ODS_GRAYED.0;
                }
                if i as i32 == popup.hovered_item || i as i32 == popup.keyboard_item {
                    state |= ODS_SELECTED.0;
                }
                let icon_font = if item.icon_font == IconFont::FontAwesomeSolid {
                    self.font_awesome_icon_font
                } else {
                    self.fluent_icon_font
                };
                if item.text_input {
                    let focused = self.is_text_input_focused(popup, item);
                    let text_length = item.input_text.encode_utf16().count();
                    let input_view = TextInputView {
                        text: &item.input_text,
                        cursor: if focused {
                            self.text_input_cursor
                        } else {
                            text_length
                        },
                        selection_anchor: if focused {
                            self.text_input_selection_anchor
                        } else {
                            text_length
                        },
                        composition_text: if focused {
                            &self.text_input_composition
                        } else {
                            ""
                        },
                        composition_cursor: if focused {
                            self.text_input_composition_cursor
                        } else {
                            0
                        },
                        focused,
                        caret_visible: focused && self.text_caret_visible,
                    };
                    menu_icon_render::draw_text_input(
                        memory_dc,
                        Some(self.text_font),
                        Some(icon_font),
                        &view,
                        &input_view,
                        &row,
                        &self.palette,
                        &self.metrics,
                    );
                } else if popup.depth == 0 && item.quick_action && !item.inline_action {
                    let quick_icon_font = if item.icon_font == IconFont::FontAwesomeSolid {
                        self.quick_font_awesome_icon_font
                    } else {
                        self.quick_fluent_icon_font
                    };
                    menu_icon_render::draw_quick_action(
                        memory_dc,
                        Some(self.quick_text_font),
                        Some(quick_icon_font),
                        item.quick_icon,
                        &view,
                        &row,
                        state,
                        &self.palette,
                        &self.metrics,
                    );
                    if row.right < popup.quick_action_right {
                        let vertical_separator = RECT {
                            left: row.right - 1,
                            top: row.top + self.metrics.outer_inset * 2,
                            right: row.right,
                            bottom: row.bottom - self.metrics.outer_inset * 2,
                        };
                        let separator_brush = CreateSolidBrush(self.palette.separator);
                        if !separator_brush.0.is_null() {
                            FillRect(memory_dc, &vertical_separator, separator_brush);
                            let _ = DeleteObject(HGDIOBJ(separator_brush.0));
                        }
                    }
                } else if item.inline_action {
                    menu_icon_render::draw_inline_action(
                        memory_dc,
                        Some(self.text_font),
                        Some(icon_font),
                        &view,
                        &row,
                        state,
                        &self.palette,
                        &self.metrics,
                    );
                } else {
                    menu_icon_render::draw_item(
                        memory_dc,
                        Some(self.text_font),
                        Some(icon_font),
                        &view,
                        &row,
                        state,
                        &self.palette,
                        &self.metrics,
                    );
                }
                let _ = RestoreDC(memory_dc, saved_row_dc);
            }
            if max_horizontal_scroll_value(popup) > 0 {
                if popup.horizontal_scroll_offset > 0 {
                    self.draw_horizontal_scroll_indicator(memory_dc, popup, true);
                }
                if popup.horizontal_scroll_offset < max_horizontal_scroll_value(popup) {
                    self.draw_horizontal_scroll_indicator(memory_dc, popup, false);
                }
            }
            if popup.quick_separator_rect.right > popup.quick_separator_rect.left {
                let mut separator = popup.quick_separator_rect;
                let _ = OffsetRect(&mut separator, 0, -popup.scroll_offset);
                let mut clipped = RECT::default();
                if IntersectRect(&mut clipped, &separator, &viewport).as_bool() {
                    let separator_view = ItemView {
                        label: "",
                        glyph: "",
                        separator: true,
                        has_submenu: false,
                        checked: false,
                        semantic_icon: MenuQuickIcon::FontGlyph,
                    };
                    menu_icon_render::draw_item(
                        memory_dc,
                        Some(self.text_font),
                        Some(self.fluent_icon_font),
                        &separator_view,
                        &separator,
                        0,
                        &self.palette,
                        &self.metrics,
                    );
                }
            }
            let _ = RestoreDC(memory_dc, saved_dc);

            if popup.scroll_offset > 0 {
                self.draw_scroll_indicator(memory_dc, popup, true);
            }
            if popup.scroll_offset < max_scroll_value(popup) {
                self.draw_scroll_indicator(memory_dc, popup, false);
            }

            self.apply_alpha_mask(popup, pixels, &panel);

            let destination = POINT {
                x: popup.panel_screen_origin.x - self.shadow_size,
                y: popup.panel_screen_origin.y - self.shadow_size,
            };
            let size = SIZE {
                cx: popup.window_width,
                cy: popup.window_height,
            };
            let was_visible = IsWindowVisible(popup.hwnd).as_bool();
            let source = POINT::default();
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let presented = UpdateLayeredWindow(
                popup.hwnd,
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
            if presented && !was_visible {
                let _ = ShowWindow(popup.hwnd, SW_SHOWNOACTIVATE);
            }

            if !old_bitmap.0.is_null() {
                SelectObject(memory_dc, old_bitmap);
            }
            let _ = DeleteDC(memory_dc);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
        }
    }

    fn draw_scroll_indicator(&self, dc: HDC, popup: &Popup, top: bool) {
        let center_x = self.shadow_size + popup.panel_width / 2;
        let center_y = if top {
            self.shadow_size + scale(5, self.options.dpi)
        } else {
            self.shadow_size + popup.panel_height - scale(5, self.options.dpi)
        };
        // SAFETY: pen lifetime is confined to this function.
        unsafe {
            let pen = CreatePen(
                PS_SOLID,
                1,
                if self.light_theme {
                    menu_icon_render::rgb(95, 95, 95)
                } else {
                    menu_icon_render::rgb(190, 190, 190)
                },
            );
            let old_pen = SelectObject(dc, HGDIOBJ(pen.0));
            let half = scale(3, self.options.dpi);
            let _ = MoveToEx(
                dc,
                center_x - half,
                center_y + if top { half / 2 } else { -half / 2 },
                None,
            );
            let _ = LineTo(
                dc,
                center_x,
                center_y + if top { -half / 2 } else { half / 2 },
            );
            let _ = LineTo(
                dc,
                center_x + half,
                center_y + if top { half / 2 } else { -half / 2 },
            );
            SelectObject(dc, old_pen);
            let _ = DeleteObject(HGDIOBJ(pen.0));
        }
    }

    fn draw_horizontal_scroll_indicator(&self, dc: HDC, popup: &Popup, left: bool) {
        let mut track = popup.horizontal_scroll_rect;
        // SAFETY: valid RECT.
        unsafe {
            let _ = OffsetRect(&mut track, 0, -popup.scroll_offset);
        }
        let indicator_width = scale(14, self.options.dpi);
        let mut background = track;
        if left {
            background.right = background.left + indicator_width;
        } else {
            background.left = background.right - indicator_width;
        }
        // SAFETY: brush lifetime is confined to this function.
        unsafe {
            let brush = CreateSolidBrush(self.palette.background);
            if !brush.0.is_null() {
                FillRect(dc, &background, brush);
                let _ = DeleteObject(HGDIOBJ(brush.0));
            }
        }

        let center_x = (background.left + background.right) / 2;
        let center_y = (background.top + background.bottom) / 2;
        let half = scale(3, self.options.dpi);
        // SAFETY: pen lifetime is confined to this function.
        unsafe {
            let pen = CreatePen(
                PS_SOLID,
                1,
                if self.light_theme {
                    menu_icon_render::rgb(95, 95, 95)
                } else {
                    menu_icon_render::rgb(190, 190, 190)
                },
            );
            if pen.0.is_null() {
                return;
            }
            let old_pen = SelectObject(dc, HGDIOBJ(pen.0));
            let _ = MoveToEx(
                dc,
                center_x + if left { half / 2 } else { -half / 2 },
                center_y - half,
                None,
            );
            let _ = LineTo(
                dc,
                center_x + if left { -half / 2 } else { half / 2 },
                center_y,
            );
            let _ = LineTo(
                dc,
                center_x + if left { half / 2 } else { -half / 2 },
                center_y + half,
            );
            SelectObject(dc, old_pen);
            let _ = DeleteObject(HGDIOBJ(pen.0));
        }
    }

    fn apply_alpha_mask(&self, popup: &Popup, pixels: *mut u32, panel: &RECT) {
        let center_x = (panel.left + panel.right) as f32 * 0.5;
        let center_y = (panel.top + panel.bottom) as f32 * 0.5;
        let half_width = (panel.right - panel.left) as f32 * 0.5;
        let half_height = (panel.bottom - panel.top) as f32 * 0.5;
        let radius = self.panel_radius as f32;
        let shadow = self.shadow_size as f32;
        const OPAQUE_PANEL_ALPHA: f32 = 255.0;
        let blur_panel_alpha = if self.light_theme { 70.0 } else { 76.0 };
        const BLUR_HOVER_ALPHA: f32 = 146.0;
        const BLUR_CONTENT_ALPHA: f32 = 246.0;
        const SHADOW_ALPHA: f32 = 34.0;
        let border_color = if self.light_theme {
            menu_icon_render::rgb(215, 215, 215)
        } else {
            menu_icon_render::rgb(73, 73, 73)
        };
        let border_blue = u32::from(color_blue(border_color));
        let border_green = u32::from(color_green(border_color));
        let border_red = u32::from(color_red(border_color));
        let background_rgb = dib_color(self.palette.background);
        let hover_rgb = dib_color(self.palette.hover_background);

        for y in 0..popup.window_height {
            for x in 0..popup.window_width {
                let qx = ((x as f32 + 0.5) - center_x).abs() - (half_width - radius);
                let qy = ((y as f32 + 0.5) - center_y).abs() - (half_height - radius);
                let outside = qx.max(0.0).hypot(qy.max(0.0));
                let distance = outside + qx.max(qy).min(0.0) - radius;
                let pixel = unsafe {
                    &mut *pixels.add(y as usize * popup.window_width as usize + x as usize)
                };
                let rgb = *pixel & 0x00FF_FFFF;
                let surface_alpha = if self.blur_enabled {
                    if rgb == background_rgb {
                        blur_panel_alpha
                    } else if rgb == hover_rgb {
                        BLUR_HOVER_ALPHA
                    } else {
                        BLUR_CONTENT_ALPHA
                    }
                } else {
                    OPAQUE_PANEL_ALPHA
                };

                // Analytic one-pixel coverage replaces the hard binary mask.
                // It keeps the layered window's rounded edge smooth at 100%
                // DPI while preserving a crisp, anti-aliased one-pixel border.
                let panel_coverage = (0.5 - distance).clamp(0.0, 1.0);
                let border_coverage = panel_coverage * (distance + 1.5).clamp(0.0, 1.0);
                let outside_distance = distance.max(0.0);
                let mut local_shadow_alpha = 0.0;
                if outside_distance < shadow {
                    let strength = 1.0 - outside_distance / shadow;
                    local_shadow_alpha =
                        SHADOW_ALPHA * strength * strength * (1.0 - panel_coverage);
                }

                let mut blue = (*pixel & 0xFF) as f32;
                let mut green = ((*pixel >> 8) & 0xFF) as f32;
                let mut red = ((*pixel >> 16) & 0xFF) as f32;
                blue += (border_blue as f32 - blue) * border_coverage;
                green += (border_green as f32 - green) * border_coverage;
                red += (border_red as f32 - red) * border_coverage;

                let local_panel_alpha = surface_alpha * panel_coverage;
                let alpha = (local_panel_alpha
                    + local_shadow_alpha * (1.0 - local_panel_alpha / 255.0))
                    .clamp(0.0, 255.0);
                let premultiplied_blue = (blue * local_panel_alpha / 255.0) as u32;
                let premultiplied_green = (green * local_panel_alpha / 255.0) as u32;
                let premultiplied_red = (red * local_panel_alpha / 255.0) as u32;
                *pixel = premultiplied_blue
                    | (premultiplied_green << 8)
                    | (premultiplied_red << 16)
                    | ((alpha as u32) << 24);
            }
        }
    }

    fn apply_blur_clip_region(&self, popup: &Popup) {
        if !self.blur_enabled || popup.hwnd.is_invalid() {
            return;
        }

        // DWM applies Acrylic to the whole HWND, including the transparent
        // margin reserved for our analytic shadow. Restrict composition to
        // the actual rounded panel so that margin does not become a large,
        // square tinted backdrop around the menu.
        let diameter = self.panel_radius * 2;
        // SAFETY: plain region creation.
        unsafe {
            let panel_region = CreateRoundRectRgn(
                self.shadow_size,
                self.shadow_size,
                self.shadow_size + popup.panel_width + 1,
                self.shadow_size + popup.panel_height + 1,
                diameter,
                diameter,
            );
            if panel_region.0.is_null() {
                return;
            }
            if SetWindowRgn(popup.hwnd, Some(panel_region), true) == 0 {
                let _ = DeleteObject(HGDIOBJ(panel_region.0));
            }
        }
    }

    fn apply_window_appearance(&self, window: HWND) {
        if window.is_invalid() {
            return;
        }
        let functions = window_appearance_functions();
        let dark_mode = BOOL::from(!self.light_theme);
        if let Some(setter) = functions.set_window_attribute {
            // SAFETY: valid attribute buffer.
            unsafe {
                let _ = setter(
                    window,
                    DWMWA_USE_IMMERSIVE_DARK_MODE,
                    (&dark_mode as *const BOOL).cast(),
                    std::mem::size_of::<BOOL>() as u32,
                );
            }
        }
        // Opaque menus already draw their rounded panel and shadow into the
        // layered bitmap. Letting DWM decorate the complete HWND would add a
        // second outline around the transparent shadow margin.
        let corner: i32 = if self.blur_enabled {
            DWMWCP_ROUND
        } else {
            DWMWCP_DONOTROUND
        };
        if let Some(setter) = functions.set_window_attribute {
            // SAFETY: valid attribute buffer.
            unsafe {
                let _ = setter(
                    window,
                    DWMWA_WINDOW_CORNER_PREFERENCE,
                    (&corner as *const i32).cast(),
                    std::mem::size_of::<i32>() as u32,
                );
            }
        }
        if !self.blur_enabled {
            if let Some(setter) = functions.set_window_attribute {
                let nc_rendering: i32 = DWMNCRP_DISABLED;
                let border_color: u32 = DWMWA_COLOR_NONE;
                // SAFETY: valid attribute buffers.
                unsafe {
                    let _ = setter(
                        window,
                        DWMWA_NCRENDERING_POLICY,
                        (&nc_rendering as *const i32).cast(),
                        std::mem::size_of::<i32>() as u32,
                    );
                    let _ = setter(
                        window,
                        DWMWA_BORDER_COLOR,
                        (&border_color as *const u32).cast(),
                        std::mem::size_of::<u32>() as u32,
                    );
                }
            }
            return;
        }

        let backdrop: i32 = DWMSBT_TRANSIENTWINDOW;
        if let Some(setter) = functions.set_window_attribute {
            // SAFETY: valid attribute buffer.
            unsafe {
                let _ = setter(
                    window,
                    DWMWA_SYSTEMBACKDROP_TYPE,
                    (&backdrop as *const i32).cast(),
                    std::mem::size_of::<i32>() as u32,
                );
            }
        }
        let glass_margins = Margins {
            cx_left_width: -1,
            cx_right_width: -1,
            cy_top_height: -1,
            cy_bottom_height: -1,
        };
        if let Some(extend) = functions.extend_frame {
            // SAFETY: valid margins buffer.
            unsafe {
                let _ = extend(window, &glass_margins);
            }
        }

        let Some(set_composition) = functions.set_composition_attribute else {
            return;
        };

        let tint = self.palette.background;
        let tint_alpha: u32 = if self.light_theme { 0x58 } else { 0x60 };
        let mut accent = AccentPolicy {
            state: ACCENT_ACRYLIC_BLUR_BEHIND,
            flags: 2,
            gradient_color: (tint_alpha << 24)
                | (u32::from(color_blue(tint)) << 16)
                | (u32::from(color_green(tint)) << 8)
                | u32::from(color_red(tint)),
            animation_id: 0,
        };
        let mut data = WindowCompositionAttributeData {
            attribute: WCA_ACCENT_POLICY,
            data: (&mut accent as *mut AccentPolicy).cast(),
            size: std::mem::size_of::<AccentPolicy>(),
        };
        // SAFETY: valid accent policy and attribute data.
        unsafe {
            if set_composition(window, &mut data) == 0 {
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
                let _ = set_composition(window, &mut fallback_data);
            }
        }
    }
}

fn color_blue(color: COLORREF) -> u8 {
    ((color.0 >> 16) & 0xFF) as u8
}

fn color_green(color: COLORREF) -> u8 {
    ((color.0 >> 8) & 0xFF) as u8
}

fn color_red(color: COLORREF) -> u8 {
    (color.0 & 0xFF) as u8
}

fn dib_color(color: COLORREF) -> u32 {
    u32::from(color_blue(color))
        | (u32::from(color_green(color)) << 8)
        | (u32::from(color_red(color)) << 16)
}

const DWMWA_NCRENDERING_POLICY: u32 = 2;
const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
const DWMWA_BORDER_COLOR: u32 = 34;
const DWMWA_SYSTEMBACKDROP_TYPE: u32 = 38;
const DWMWCP_DONOTROUND: i32 = 1;
const DWMWCP_ROUND: i32 = 2;
const DWMNCRP_DISABLED: i32 = 1;
const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;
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
    FUNCTIONS.get_or_init(|| {
        // SAFETY: resolving optional system entry points; failures stay None.
        unsafe {
            use windows::core::PCSTR;
            use windows::Win32::System::LibraryLoader::{
                GetModuleHandleW, GetProcAddress, LoadLibraryW,
            };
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
                    GetProcAddress(
                        module,
                        PCSTR(c"DwmExtendFrameIntoClientArea".as_ptr().cast()),
                    )
                    .map(|address| {
                        std::mem::transmute::<
                            unsafe extern "system" fn() -> isize,
                            DwmExtendFrameIntoClientAreaFn,
                        >(address)
                    })
                }),
                set_composition_attribute: user32.and_then(|module| {
                    GetProcAddress(
                        module,
                        PCSTR(c"SetWindowCompositionAttribute".as_ptr().cast()),
                    )
                    .map(|address| {
                        std::mem::transmute::<
                            unsafe extern "system" fn() -> isize,
                            SetWindowCompositionAttributeFn,
                        >(address)
                    })
                }),
            }
        }
    })
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: the window stores its owning popup in GWLP_USERDATA.
    let mut popup = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Popup;
    if message == WM_NCCREATE {
        let create = lparam.0 as *const CREATESTRUCTW;
        if !create.is_null() {
            popup = (*create).lpCreateParams.cast::<Popup>();
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, popup as isize);
            if !popup.is_null() {
                (*popup).hwnd = hwnd;
            }
        }
    }
    if !popup.is_null() && !(*popup).controller.is_null() {
        return (*(*popup).controller).handle_message(&mut *popup, hwnd, message, wparam, lparam);
    }
    // SAFETY: standard message dispatch.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// Shows a modern popup menu and returns after it closes.
pub fn show(items: &[MenuItem], options: MenuOptions) -> MenuResult {
    let mut controller = Box::new(MenuController::new(items, options));
    controller.run()
}

/// Whether a modern popup menu is currently running in this process.
#[must_use]
pub fn is_active() -> bool {
    let root = HWND(ACTIVE_ROOT_MENU.load(Ordering::SeqCst) as *mut c_void);
    !root.is_invalid() && unsafe { IsWindow(Some(root)) }.as_bool()
}

/// Closes the currently active menu without activating a command.
pub fn dismiss_active() {
    let root = HWND(ACTIVE_ROOT_MENU.load(Ordering::SeqCst) as *mut c_void);
    if !root.is_invalid() && unsafe { IsWindow(Some(root)) }.as_bool() {
        // Popup transitions can begin reentrantly from the Dock's control
        // timer while this menu owns a nested message loop. Hide immediately
        // so the replacement popup never appears underneath a stale menu;
        // the posted cancellation then unwinds show() safely.
        // SAFETY: plain window operations.
        unsafe {
            let _ = ShowWindow(root, SW_HIDE);
            let _ = PostMessageW(Some(root), CANCEL_MESSAGE, WPARAM(0), LPARAM(0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_options() -> MenuOptions {
        MenuOptions {
            dpi: 96,
            anchor: POINT { x: 200, y: 200 },
            ..MenuOptions::default()
        }
    }

    fn item(label: &str) -> MenuItem {
        MenuItem {
            label: label.to_owned(),
            ..MenuItem::default()
        }
    }

    #[test]
    fn layout_reserves_quick_action_strip_and_separator() {
        let mut items = vec![
            MenuItem {
                quick_action: true,
                ..item("Paste")
            },
            MenuItem {
                quick_action: true,
                ..item("Copy")
            },
            item("Open"),
        ];
        let mut controller = Box::new(MenuController::new(&items, test_options()));
        let controller_ptr = std::ptr::from_mut(controller.as_mut());
        let mut popup = Box::new(Popup::new(
            controller_ptr,
            std::ptr::from_mut(&mut items),
            0,
        ));
        controller.calculate_layout(&mut popup);
        assert!(popup.quick_action_cell_width > 0);
        assert!(popup.quick_separator_rect.bottom > popup.quick_separator_rect.top);
        assert!(popup.item_rects[0].right > popup.item_rects[0].left);
        assert_eq!(popup.navigation_order, vec![0, 1, 2]);
        assert!(popup.panel_width >= controller.metrics.minimum_width);
        assert_eq!(
            popup.window_width,
            popup.panel_width + controller.shadow_size * 2
        );
    }

    #[test]
    fn separators_are_skipped_by_navigation_order() {
        let mut items = vec![
            item("One"),
            MenuItem {
                separator: true,
                ..MenuItem::default()
            },
            item("Two"),
            MenuItem {
                text_input: true,
                ..item("Search")
            },
        ];
        let mut controller = Box::new(MenuController::new(&items, test_options()));
        let controller_ptr = std::ptr::from_mut(controller.as_mut());
        let mut popup = Box::new(Popup::new(
            controller_ptr,
            std::ptr::from_mut(&mut items),
            0,
        ));
        controller.calculate_layout(&mut popup);
        assert_eq!(popup.navigation_order, vec![0, 2]);
        assert!(popup.panel_width >= scale(280, 96));
    }

    #[test]
    fn hit_test_accounts_for_scroll_offset() {
        let mut items = vec![item("One"), item("Two")];
        let mut controller = Box::new(MenuController::new(&items, test_options()));
        let controller_ptr = std::ptr::from_mut(controller.as_mut());
        let mut popup = Box::new(Popup::new(
            controller_ptr,
            std::ptr::from_mut(&mut items),
            0,
        ));
        controller.calculate_layout(&mut popup);
        let first = popup.item_rects[0];
        let point = POINT {
            x: (first.left + first.right) / 2,
            y: (first.top + first.bottom) / 2,
        };
        assert_eq!(controller.hit_test(&popup, point), 0);
        popup.scroll_offset = controller.metrics.row_height;
        assert_eq!(controller.hit_test(&popup, point), 1);
    }

    #[test]
    fn root_placement_offsets_submenu_like_the_legacy_menu() {
        let mut items = vec![item("One")];
        let options = MenuOptions {
            root_placement: RootPlacement::BelowAnchorRect,
            anchor_rect: RECT {
                left: 100,
                top: 100,
                right: 200,
                bottom: 140,
            },
            ..test_options()
        };
        let mut controller = Box::new(MenuController::new(&items, options));
        let controller_ptr = std::ptr::from_mut(controller.as_mut());
        let mut popup = Box::new(Popup::new(
            controller_ptr,
            std::ptr::from_mut(&mut items),
            0,
        ));
        controller.calculate_layout(&mut popup);
        controller.place_popup(&mut popup, POINT { x: 150, y: 120 }, None);
        assert_eq!(popup.panel_screen_origin.y, 140);
    }

    #[test]
    fn replace_text_selection_uses_utf16_units() {
        let mut controller = Box::new(MenuController::new(&[], test_options()));
        let mut entry = MenuItem {
            text_input: true,
            input_text: "abc".to_owned(),
            ..MenuItem::default()
        };
        controller.text_input_cursor = 3;
        controller.text_input_selection_anchor = 1;
        assert!(controller.replace_text_selection(&mut entry, "Z"));
        assert_eq!(entry.input_text, "aZ");
        assert_eq!(controller.text_input_cursor, 2);
    }

    #[test]
    fn active_menu_state_is_process_global() {
        ACTIVE_ROOT_MENU.store(0, Ordering::SeqCst);
        assert!(!is_active());
        dismiss_active();
    }
}
