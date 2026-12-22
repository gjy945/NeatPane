//! Context-menu command ids and shared helpers.
//!
//! Port of the legacy `src/constants.h` context command block plus the shared
//! actions of `src/app/app_item_menu.cpp`.

use windows::core::PCWSTR;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND, POINT};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::Shell::{
    SHGetPathFromIDListW, SHObjectProperties, ShellExecuteExW, SHELLEXECUTEINFOW, SHOP_FILEPATH,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::menu_quick_icon::MenuQuickIcon;
use crate::modern_menu::{IconFont, MenuItem};

// ── Right-click menu command ids ───────────────────────────
pub const CONTEXT_OPEN_COMMAND: u32 = 41001;
pub const CONTEXT_RENAME_COMMAND: u32 = 41002;
pub const CONTEXT_CUT_COMMAND: u32 = 41003;
pub const CONTEXT_COPY_COMMAND: u32 = 41004;
pub const CONTEXT_PASTE_COMMAND: u32 = 41005;
pub const CONTEXT_DELETE_COMMAND: u32 = 41006;
pub const CONTEXT_REFRESH_COMMAND: u32 = 41007;
pub const CONTEXT_SORT_BY_NAME_COMMAND: u32 = 41008;
pub const CONTEXT_SORT_BY_TYPE_COMMAND: u32 = 41009;
pub const CONTEXT_MORE_COMMAND: u32 = 41010;
pub const CONTEXT_REVEAL_LOCATION_COMMAND: u32 = 41049;
pub const CONTEXT_COPY_PATH_COMMAND: u32 = 41052;
pub const CONTEXT_RUN_AS_ADMINISTRATOR_COMMAND: u32 = 41053;
pub const CONTEXT_PROPERTIES_COMMAND: u32 = 41054;
pub const CONTEXT_NEW_MENU: u32 = 41400;
pub const CONTEXT_SETTINGS_COMMAND: u32 = 41401;
pub const CONTEXT_GRID_ADJUSTMENT_MENU: u32 = 41402;
pub const CONTEXT_GRID_ADJUSTMENT_DONE: u32 = 41403;
pub const CONTEXT_FONT_SIZE_SMALL: u32 = 41404;
pub const CONTEXT_FONT_SIZE_MEDIUM: u32 = 41405;
pub const CONTEXT_FONT_SIZE_LARGE: u32 = 41406;
pub const CONTEXT_DISPLAY_APPEARANCE_MORE: u32 = 41424;
pub const CONTEXT_FONT_WEIGHT_BOLD: u32 = 41427;
pub const CONTEXT_FONT_WEIGHT_MEDIUM: u32 = 41428;
pub const CONTEXT_FONT_WEIGHT_FINE: u32 = 41429;
pub const CONTEXT_PAGE_PREV: u32 = 41407;
pub const CONTEXT_PAGE_NEXT: u32 = 41408;
pub const CONTEXT_PAGE_ADD: u32 = 41409;
pub const CONTEXT_PIN_FIRST_PAGE: u32 = 41410;
pub const CONTEXT_PIN_LAST_PAGE: u32 = 41411;
pub const CONTEXT_GRID_RECOMMENDED_169_FIRST: u32 = 41414;
pub const CONTEXT_GRID_RECOMMENDED_169_LAST: u32 = 41418;
pub const CONTEXT_GRID_RECOMMENDED_1610_FIRST: u32 = 41419;
pub const CONTEXT_GRID_RECOMMENDED_1610_LAST: u32 = 41423;
pub const CONTEXT_GRID_ADD_ROW: u32 = 41012;
pub const CONTEXT_GRID_REMOVE_ROW: u32 = 41013;
pub const CONTEXT_GRID_ADD_COLUMN: u32 = 41014;
pub const CONTEXT_GRID_REMOVE_COLUMN: u32 = 41015;
pub const CONTEXT_SPACING_INCREASE: u32 = 41016;
pub const CONTEXT_SPACING_DECREASE: u32 = 41017;
pub const CONTEXT_SPACING_PRESET_FIRST: u32 = 41150;
pub const CONTEXT_ADD_COLLECTION_WIDGET: u32 = 41018;
pub const CONTEXT_ADD_FILE_CATEGORY_WIDGET: u32 = 41022;
pub const CONTEXT_ADD_FOLDER_MAPPING_WIDGET: u32 = 41026;
pub const CONTEXT_ADD_COLLECTION_GROUP_WIDGET: u32 = 41047;
pub const CONTEXT_ADD_FILE_GROUP_WIDGET: u32 = 41048;
pub const CONTEXT_PREVIEW_COLLECTION_WIDGET: u32 = 41430;
pub const CONTEXT_PREVIEW_FILE_CATEGORY_WIDGET: u32 = 41431;
pub const CONTEXT_PREVIEW_FOLDER_MAPPING_WIDGET: u32 = 41432;
pub const CONTEXT_PREVIEW_COLLECTION_GROUP_WIDGET: u32 = 41433;
pub const CONTEXT_PREVIEW_FILE_GROUP_WIDGET: u32 = 41434;
pub const CONTEXT_PREVIEW_LUA_WIDGET_FIRST: u32 = 41440;
pub const CONTEXT_ADD_LUA_WIDGET_FIRST: u32 = 41450;
pub const CONTEXT_ADD_LUA_WIDGET_SEARCH: u32 = 41490;
pub const CONTEXT_ADD_LUA_WIDGET_FILTER_ALL: u32 = 41491;
pub const CONTEXT_ADD_LUA_WIDGET_FILTER_BUILTIN: u32 = 41492;
pub const CONTEXT_ADD_LUA_WIDGET_FILTER_INSTALLED: u32 = 41493;
pub const CONTEXT_ADD_LUA_WIDGET_FILTER_DEVELOPMENT: u32 = 41494;
pub const CONTEXT_ADD_LUA_WIDGET_EMPTY: u32 = 41496;
pub const CONTEXT_ADD_LUA_WIDGET_PAGE_STATUS: u32 = 41497;
pub const CONTEXT_ADD_LUA_WIDGET_PREVIOUS_PAGE: u32 = 41498;
pub const CONTEXT_ADD_LUA_WIDGET_NEXT_PAGE: u32 = 41499;
pub const CONTEXT_PAGE_JUMP_FIRST: u32 = 41500;
pub const CONTEXT_PAGE_JUMP_LAST: u32 = 41550;
pub const CONTEXT_SORT_BY_NAME_DESC_COMMAND: u32 = 41033;
pub const CONTEXT_SORT_BY_TYPE_DESC_COMMAND: u32 = 41034;
pub const CONTEXT_WIDGET_OPEN: u32 = 41019;
pub const CONTEXT_WIDGET_RENAME: u32 = 41020;
pub const CONTEXT_WIDGET_DELETE: u32 = 41021;
pub const CONTEXT_WIDGET_MANUAL_COLLECT: u32 = 41023;
pub const CONTEXT_WIDGET_TOGGLE_AUTO_COLLECT: u32 = 41024;
pub const CONTEXT_WIDGET_TOGGLE_LIST_MODE: u32 = 41025;
pub const CONTEXT_WIDGET_OPEN_FOLDER: u32 = 41027;
pub const CONTEXT_WIDGET_SORT_BY_NAME: u32 = 41029;
pub const CONTEXT_WIDGET_SORT_BY_TYPE: u32 = 41030;
pub const CONTEXT_WIDGET_SORT_BY_DATE: u32 = 41031;
pub const CONTEXT_WIDGET_EDIT: u32 = 41032;
pub const CONTEXT_WIDGET_TOGGLE_TITLE: u32 = 41033;
pub const CONTEXT_WIDGET_SORT_BY_NAME_DESC: u32 = 41035;
pub const CONTEXT_WIDGET_SORT_BY_TYPE_DESC: u32 = 41036;
pub const CONTEXT_WIDGET_SORT_BY_DATE_DESC: u32 = 41037;
pub const CONTEXT_WIDGET_SHOW_ON_HOVER_ON: u32 = 41038;
pub const CONTEXT_WIDGET_TOGGLE_COLLECTION_MODE: u32 = 41039;
pub const CONTEXT_WIDGET_SHOW_ON_HOVER_OFF: u32 = 41041;
pub const CONTEXT_WIDGET_TOGGLE_DATE_GROUP: u32 = 41042;
pub const CONTEXT_WIDGET_PRIVACY_MODE_ON: u32 = 41043;
pub const CONTEXT_WIDGET_PRIVACY_MODE_OFF: u32 = 41044;
pub const CONTEXT_WIDGET_TOGGLE_FILE_CATEGORIES: u32 = 41045;
pub const CONTEXT_WIDGET_TOGGLE_SEARCH_BOX: u32 = 41046;
pub const CONTEXT_WIDGET_KEEP_WHEN_HIDDEN_ON: u32 = 41050;
pub const CONTEXT_WIDGET_KEEP_WHEN_HIDDEN_OFF: u32 = 41051;
pub const CONTEXT_WIDGET_TOGGLE_ITEM_TITLES: u32 = 41052;
pub const CONTEXT_WIDGET_STYLE_FOLLOW_GLOBAL: u32 = 41053;
pub const CONTEXT_WIDGET_STYLE_PRESET_FIRST: u32 = 41060;
pub const CONTEXT_WIDGET_STYLE_PRESET_LAST: u32 = 41066;
pub const CONTEXT_WIDGET_STYLE_CUSTOMIZE: u32 = 41067;
pub const CONTEXT_WIDGET_COPY_STYLE_FIRST: u32 = 41100;
pub const CONTEXT_WIDGET_COPY_STYLE_LAST: u32 = 41163;
pub const CONTEXT_LUA_WIDGET_MENU_FIRST: u32 = 41600;
pub const CONTEXT_LUA_WIDGET_MENU_LAST: u32 = 41799;
pub const CONTEXT_DOCK_REMOVE_FREQUENT_ITEM: u32 = 41809;
pub const CONTEXT_DOCK_CLOSE_APPLICATION: u32 = 41810;

/// Builds one enabled/disabled menu row with a glyph.
pub(crate) fn menu_row(
    command: u32,
    label: &str,
    enabled: bool,
    glyph: &str,
    font: IconFont,
) -> MenuItem {
    MenuItem {
        command,
        label: label.to_owned(),
        glyph: glyph.to_owned(),
        enabled,
        icon_font: font,
        ..Default::default()
    }
}

/// Builds one menu separator.
pub(crate) fn menu_separator() -> MenuItem {
    MenuItem {
        separator: true,
        ..Default::default()
    }
}

/// Marks a row as a Windows 11 quick action with the given icon.
pub(crate) fn with_quick_action(mut item: MenuItem, icon: MenuQuickIcon) -> MenuItem {
    item.quick_action = true;
    item.quick_icon = icon;
    item
}

/// Reads the filesystem path of a desktop item through its absolute PIDL.
pub(crate) fn desktop_item_path(item: &crate::types::DesktopItem) -> Option<String> {
    let mut buffer = [0u16; 260];
    let pidl = item.absolute_pidl.get();
    if pidl.is_null() {
        return None;
    }
    // SAFETY: the PIDL belongs to the desktop item and the buffer is writable.
    if !unsafe { SHGetPathFromIDListW(pidl.cast_const(), &mut buffer) }.as_bool() {
        return None;
    }
    let length = buffer
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..length]))
}

/// Legacy `IsAdministratorRunnablePath`.
pub(crate) fn is_administrator_runnable_path(path: &str) -> bool {
    if path.is_empty() {
        return false;
    }
    let attributes = unsafe {
        windows::Win32::Storage::FileSystem::GetFileAttributesW(PCWSTR(
            path.encode_utf16()
                .chain(std::iter::once(0))
                .collect::<Vec<u16>>()
                .as_ptr(),
        ))
    };
    if attributes == windows::Win32::Storage::FileSystem::INVALID_FILE_ATTRIBUTES
        || (attributes & windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY.0) != 0
    {
        return false;
    }
    let extension = std::path::Path::new(path)
        .extension()
        .map(|extension| format!(".{}", extension.to_string_lossy()))
        .unwrap_or_default();
    crate::app::shell_item_action_rules::is_administrator_runnable_extension(&extension)
}

/// Legacy `CopyPathsToClipboard`.
pub(crate) fn copy_paths_to_clipboard(owner: HWND, paths: &[String]) {
    let mut text = String::new();
    for path in paths {
        if path.is_empty() {
            continue;
        }
        if !text.is_empty() {
            text.push_str("\r\n");
        }
        text.push_str(path);
    }
    if text.is_empty() || !unsafe { OpenClipboard(Some(owner)) }.is_ok() {
        return;
    }
    // SAFETY: the clipboard is open for this thread.
    unsafe {
        let _ = EmptyClipboard();
    }
    let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_count = units.len() * std::mem::size_of::<u16>();
    // SAFETY: plain movable global allocation.
    let Ok(memory) = (unsafe { GlobalAlloc(GMEM_MOVEABLE, byte_count) }) else {
        unsafe {
            let _ = CloseClipboard();
        }
        return;
    };
    if memory.is_invalid() {
        unsafe {
            let _ = CloseClipboard();
        }
        return;
    }
    // SAFETY: the allocation is writable for `byte_count` bytes.
    let target = unsafe { GlobalLock(memory) };
    if target.is_null() {
        unsafe {
            let _ = GlobalFree(Some(memory));
            let _ = CloseClipboard();
        }
        return;
    }
    // SAFETY: both buffers have the same byte length.
    unsafe {
        std::ptr::copy_nonoverlapping(units.as_ptr().cast::<u8>(), target.cast::<u8>(), byte_count);
        let _ = GlobalUnlock(memory);
    }
    // SAFETY: ownership transfers to the clipboard on success.
    if unsafe { SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(memory.0))) }.is_err() {
        unsafe {
            let _ = GlobalFree(Some(memory));
        }
    }
    unsafe {
        let _ = CloseClipboard();
    }
}

/// Widens a string into a NUL-terminated UTF-16 buffer.
fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Legacy `RunPathAsAdministrator`.
pub(crate) fn run_path_as_administrator(owner: HWND, path: &str) {
    if !is_administrator_runnable_path(path) {
        return;
    }
    let verb = wide_z("runas");
    let file = wide_z(path);
    let mut execute_info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: windows::Win32::UI::Shell::SEE_MASK_FLAG_NO_UI,
        hwnd: owner,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: the structure points at live NUL-terminated strings.
    unsafe {
        let _ = ShellExecuteExW(&mut execute_info);
    }
}

/// Legacy `ShowPathProperties`.
pub(crate) fn show_path_properties(owner: HWND, path: &str) {
    if path.is_empty() {
        return;
    }
    let file = wide_z(path);
    // SAFETY: the path is NUL-terminated.
    unsafe {
        let _ = SHObjectProperties(
            Some(owner),
            SHOP_FILEPATH,
            PCWSTR(file.as_ptr()),
            PCWSTR::null(),
        );
    }
}

/// Legacy `IsWindowsAppLightThemeEnabled`.
pub(crate) fn is_windows_app_light_theme_enabled() -> bool {
    let mut value: u32 = 1;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: the key path and buffers are valid for the query.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            windows::core::w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    if status != windows::Win32::Foundation::ERROR_SUCCESS {
        return true;
    }
    value != 0
}

/// Resolves the menu DPI from the monitor under the anchor point.
pub(crate) fn menu_dpi_for_point(point: POINT, fallback: HWND) -> u32 {
    use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTONEAREST};
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
    let mut dpi = 96u32;
    let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) };
    if !monitor.is_invalid() {
        let mut dpi_x = 0u32;
        let mut dpi_y = 0u32;
        // SAFETY: the monitor handle is valid for this thread.
        if unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }.is_ok()
            && dpi_y > 0
        {
            dpi = dpi_y;
        }
    }
    if dpi == 96 && !fallback.0.is_null() {
        let window_dpi = unsafe { GetDpiForWindow(fallback) };
        if window_dpi > 0 {
            dpi = window_dpi;
        }
    }
    dpi
}
