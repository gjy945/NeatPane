//! Port of the legacy `src/utils.h` / `src/utils.cpp`.
//!
//! Wide strings are represented as Rust `String` throughout this crate; the
//! individual helpers keep the original conversion rules and API calls.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Mutex;

use windows::core::{Interface, BOOL, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, FALSE, GENERIC_WRITE, HANDLE, HWND, LPARAM, POINT, RECT, SIZE, TRUE, WIN32_ERROR,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteFactory5, IDWriteFontCollection, IDWriteFontCollection1,
    IDWriteInMemoryFontFileLoader, IDWriteTextFormat, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Gdi::{
    AddFontMemResourceEx, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC,
    GetDIBits, GetMonitorInfoW, GetObjectW, InflateRect, IntersectRect, ReleaseDC, SelectObject,
    UnionRect, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HDC, HMONITOR,
    MONITORINFOEXW,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, GetFileSizeEx, MoveFileExW, SetFilePointerEx, WriteFile, FILE_ATTRIBUTE_NORMAL,
    FILE_END, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, MOVEFILE_REPLACE_EXISTING,
    MOVEFILE_WRITE_THROUGH, OPEN_ALWAYS,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_READ, KEY_WOW64_64KEY, KEY_WRITE,
    REG_DWORD, REG_OPTION_NON_VOLATILE, REG_VALUE_TYPE,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Controls::IImageList;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::Common::{ITEMIDLIST, STRRET};
use windows::Win32::UI::Shell::{
    IShellFolder, IShellItemImageFactory, SHCreateItemFromIDList, SHGetFileInfoW, SHGetImageList,
    StrRetToBufW, SHFILEINFOW, SHGDNF, SHGFI_ADDOVERLAYS, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_PIDL,
    SHIL_EXTRALARGE, SHIL_JUMBO, SHIL_LARGE, SIIGBF_ICONONLY, SIIGBF_RESIZETOFIT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CharUpperBuffW, CreateIconFromResourceEx, DestroyIcon, DrawIconEx, EnumWindows, FindWindowExW,
    FindWindowW, GetShellWindow, GetSystemMetrics, GetWindowThreadProcessId,
    LookupIconIdFromDirectoryEx, RemovePropW, SendMessageTimeoutW, ShowWindow, DI_NORMAL, HICON,
    LR_DEFAULTCOLOR, MONITORINFOF_PRIMARY, SMTO_NORMAL, SM_CXSMICON, SM_CYSMICON, SW_SHOW,
};

use crate::constants::{
    CELL_WIDTH, DESKTOP_ICON_CLSID_CONTROL_PANEL, DESKTOP_ICON_CLSID_NETWORK,
    DESKTOP_ICON_CLSID_RECYCLE_BIN, DESKTOP_ICON_CLSID_THIS_PC, DESKTOP_ICON_CLSID_USER_FILES,
    HIDDEN_BY_NEATPANE_PROP, ICON_BITMAP_SIZE, MIN_CELL_HEIGHT,
};
use crate::data_paths::get_data_file_path;
use crate::desktop_window_discovery_rules::is_explorer_desktop_view_process;
use crate::resource::{IDR_FA_FONT, IDR_FLUENT_REGULAR_FONT};
use crate::types::{DefViewSearch, DesktopWindows, GridPage, MonitorEnumContext};

// ============================================================================
// 窗口枚举回调函数
// ============================================================================

/// Enumerates every top-level window in Z-order.
pub fn enum_top_level_windows() -> Vec<HWND> {
    unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: the caller passes a live vector for the enumeration.
        let windows = unsafe { &mut *(lparam.0 as *mut Vec<HWND>) };
        windows.push(hwnd);
        TRUE
    }
    let mut windows: Vec<HWND> = Vec::new();
    // SAFETY: the vector outlives the synchronous enumeration.
    let _ = unsafe {
        EnumWindows(
            Some(collect),
            LPARAM((&mut windows as *mut Vec<HWND>) as isize),
        )
    };
    windows
}

/// `EnumWindows` callback locating the Explorer `SHELLDLL_DefView` window.
///
/// # Safety
/// `lparam` must point to a live `DefViewSearch` for the duration of the call.
pub unsafe extern "system" fn find_def_view_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let search = lparam.0 as *mut DefViewSearch;
    if search.is_null() {
        return TRUE;
    }

    let def_view = unsafe {
        FindWindowExW(
            Some(hwnd),
            None,
            PCWSTR(wide_z("SHELLDLL_DefView").as_ptr()),
            PCWSTR::null(),
        )
    };
    let Ok(def_view) = def_view else {
        return TRUE;
    };
    if def_view.0.is_null() {
        return TRUE;
    }

    let mut candidate_process_id = 0u32;
    unsafe { GetWindowThreadProcessId(def_view, Some(&mut candidate_process_id)) };
    // ShellContextMenuSite creates a short-lived DefView in this process to
    // support cascaded verbs; only the Explorer process owns the real desktop.
    if !is_explorer_desktop_view_process(candidate_process_id, unsafe {
        (*search).shell_process_id
    }) {
        return TRUE;
    }

    unsafe {
        (*search).def_view = def_view;
        (*search).parent = hwnd;
    }
    FALSE
}

/// `EnumDisplayMonitors` callback building `GridPage` entries.
///
/// # Safety
/// `lparam` must point to a live `MonitorEnumContext` for the duration of the call.
pub unsafe extern "system" fn enum_grid_page_monitor_proc(
    monitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let context = lparam.0 as *mut MonitorEnumContext;
    if context.is_null() {
        return TRUE;
    }

    let mut monitor_info = MONITORINFOEXW::default();
    monitor_info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: `monitor_info` is a properly sized writable buffer.
    if !unsafe { GetMonitorInfoW(monitor, (&mut monitor_info.monitorInfo) as *mut _ as *mut _) }
        .as_bool()
    {
        return TRUE;
    }

    let context = unsafe { &mut *context };
    let device = format_wide(&monitor_info.szDevice);
    let monitor_id = if device.is_empty() {
        format!("Monitor{}", context.pages.len())
    } else {
        device
    };
    let mut page = GridPage {
        id: monitor_id.clone(),
        monitor_id,
        is_primary: (monitor_info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0,
        ..GridPage::new()
    };
    let mut dpi_x = 0u32;
    let mut dpi_y = 0u32;
    // SAFETY: outputs are writable; failure leaves zeros as in the legacy code.
    let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
    page.dpi_x = dpi_x;
    page.dpi_y = dpi_y;
    let rc_monitor = monitor_info.monitorInfo.rcMonitor;
    let rc_work = monitor_info.monitorInfo.rcWork;
    page.bounds = RECT {
        left: rc_monitor.left - context.virtual_left,
        top: rc_monitor.top - context.virtual_top,
        right: rc_monitor.right - context.virtual_left,
        bottom: rc_monitor.bottom - context.virtual_top,
    };
    page.work_area = RECT {
        left: rc_work.left - context.virtual_left,
        top: rc_work.top - context.virtual_top,
        right: rc_work.right - context.virtual_left,
        bottom: rc_work.bottom - context.virtual_top,
    };

    context.pages.push(page);
    TRUE
}

// ============================================================================
// 资源加载函数
// ============================================================================

// 旧版通过 `resource.rc` 把字体与图标编译进 exe；Rust 侧没有资源脚本，
// 直接 `include_bytes!` 内嵌同一批文件，效果一致。
const FA_FONT_BYTES: &[u8] = include_bytes!("../assets/fonts/fa-solid-900.ttf");
const FLUENT_FONT_BYTES: &[u8] = include_bytes!("../assets/fonts/FluentSystemIcons-Regular.ttf");
const APP_ICON_BYTES: &[u8] = include_bytes!("../assets/icons/icon.ico");
const APP_ICON_SMALL_BYTES: &[u8] = include_bytes!("../assets/icons/icon_small.ico");

fn icon_from_ico_bytes(ico: &'static [u8], cx: i32, cy: i32) -> Option<HICON> {
    // SAFETY: `ico` is the full ICO directory+image data; the offset returned by
    // `LookupIconIdFromDirectoryEx` is a byte offset into it, so the remaining
    // slice is a single icon image for `CreateIconFromResourceEx`.
    unsafe {
        let offset = LookupIconIdFromDirectoryEx(ico.as_ptr(), true, cx, cy, LR_DEFAULTCOLOR);
        let offset = usize::try_from(offset).ok()?;
        if offset >= ico.len() {
            return None;
        }
        CreateIconFromResourceEx(&ico[offset..], true, 0x0003_0000, cx, cy, LR_DEFAULTCOLOR).ok()
    }
}

/// Loads the application icon (32x32) from the embedded ICO data.
pub fn load_app_icon() -> Option<HICON> {
    icon_from_ico_bytes(APP_ICON_BYTES, 32, 32)
}

/// Loads the tray icon at the system small-icon size from embedded ICO data.
pub fn load_app_icon_small() -> Option<HICON> {
    // SAFETY: plain metric query.
    let cx = unsafe { GetSystemMetrics(SM_CXSMICON) };
    let cy = unsafe { GetSystemMetrics(SM_CYSMICON) };
    icon_from_ico_bytes(APP_ICON_SMALL_BYTES, cx, cy)
}

fn embedded_font_bytes(resource_id: u32) -> Option<&'static [u8]> {
    match resource_id {
        IDR_FA_FONT => Some(FA_FONT_BYTES),
        IDR_FLUENT_REGULAR_FONT => Some(FLUENT_FONT_BYTES),
        _ => None,
    }
}

unsafe fn load_embedded_font(resource_id: u32) -> Option<HANDLE> {
    let bytes = embedded_font_bytes(resource_id)?;
    let count = 0u32;
    let font_handle = AddFontMemResourceEx(bytes.as_ptr().cast(), bytes.len() as u32, None, &count);
    if font_handle.0.is_null() {
        None
    } else {
        Some(font_handle)
    }
}

pub fn load_font_awesome() -> Option<HANDLE> {
    unsafe { load_embedded_font(IDR_FA_FONT) }
}

pub fn load_fluent_system_icons_regular() -> Option<HANDLE> {
    unsafe { load_embedded_font(IDR_FLUENT_REGULAR_FONT) }
}

fn embedded_font_data(resource_id: u32) -> Option<(*const c_void, u32)> {
    let bytes = embedded_font_bytes(resource_id)?;
    Some((bytes.as_ptr().cast(), bytes.len() as u32))
}

fn build_memory_font_collection(
    factory: &IDWriteFactory,
    font_data: *const c_void,
    font_size: u32,
) -> Option<IDWriteFontCollection1> {
    let factory5: IDWriteFactory5 = factory.cast().ok()?;

    // SAFETY: the COM calls match the interface declarations.
    unsafe {
        let loader: IDWriteInMemoryFontFileLoader = factory5.CreateInMemoryFontFileLoader().ok()?;
        factory5.RegisterFontFileLoader(&loader).ok()?;

        let font_file = loader
            .CreateInMemoryFontFileReference(&factory5, font_data, font_size, None)
            .ok()?;

        let builder = factory5.CreateFontSetBuilder().ok()?;
        builder.AddFontFile(&font_file).ok()?;
        let font_set = builder.CreateFontSet().ok()?;
        factory5.CreateFontCollectionFromFontSet(&font_set).ok()
    }
}

thread_local! {
    static FA_FONT_DATA: RefCell<Option<(*const c_void, u32)>> = const { RefCell::new(None) };
    static FLUENT_FONT_DATA: RefCell<Option<(*const c_void, u32)>> = const { RefCell::new(None) };
    static FA_FONT_COLLECTION: RefCell<Option<IDWriteFontCollection1>> = const { RefCell::new(None) };
    static FLUENT_FONT_COLLECTION: RefCell<Option<IDWriteFontCollection1>> = const { RefCell::new(None) };
}

/// Creates the centered Font Awesome text format backed by the embedded font.
pub fn create_fa_text_format(
    factory: Option<&IDWriteFactory>,
    font_size: f32,
) -> Option<IDWriteTextFormat> {
    let factory = factory?;

    let font_data = FA_FONT_DATA.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_none() {
            *slot = embedded_font_data(IDR_FA_FONT);
        }
        *slot
    });

    let collection = if let Some((data, size)) = font_data {
        let existing = FA_FONT_COLLECTION.with(|slot| slot.borrow().clone());
        if existing.is_some() {
            existing
        } else {
            let built = build_memory_font_collection(factory, data, size);
            if built.is_some() {
                FA_FONT_COLLECTION.with(|slot| *slot.borrow_mut() = built.clone());
            }
            built
        }
    } else {
        None
    };

    // SAFETY: `CreateTextFormat` with NUL-terminated literals is valid.
    let collection =
        collection.and_then(|collection| collection.cast::<IDWriteFontCollection>().ok());
    let format = unsafe {
        factory.CreateTextFormat(
            PCWSTR(wide_z("Font Awesome 6 Free Solid").as_ptr()),
            collection.as_ref(),
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            font_size,
            PCWSTR(wide_z("").as_ptr()),
        )
    }
    .ok()?;

    // SAFETY: `format` is a live COM interface.
    unsafe {
        let _ = format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
    }
    Some(format)
}

/// Creates the centered Fluent Regular text format backed by the embedded font.
pub fn create_fluent_text_format(
    factory: Option<&IDWriteFactory>,
    font_size: f32,
) -> Option<IDWriteTextFormat> {
    let factory = factory?;

    let font_data = FLUENT_FONT_DATA.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_none() {
            *slot = embedded_font_data(IDR_FLUENT_REGULAR_FONT);
        }
        *slot
    });

    if let Some((data, size)) = font_data {
        let missing = FLUENT_FONT_COLLECTION.with(|slot| slot.borrow().is_none());
        if missing {
            if let Some(built) = build_memory_font_collection(factory, data, size) {
                FLUENT_FONT_COLLECTION.with(|slot| *slot.borrow_mut() = Some(built));
            }
        }
    }
    let collection = FLUENT_FONT_COLLECTION.with(|slot| slot.borrow().clone());

    // SAFETY: `CreateTextFormat` with NUL-terminated literals is valid.
    let collection =
        collection.and_then(|collection| collection.cast::<IDWriteFontCollection>().ok());
    let format = unsafe {
        factory.CreateTextFormat(
            PCWSTR(wide_z("FluentSystemIcons-Regular").as_ptr()),
            collection.as_ref(),
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            font_size,
            PCWSTR(wide_z("").as_ptr()),
        )
    }
    .ok()?;

    // SAFETY: `format` is a live COM interface.
    unsafe {
        let _ = format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
    }
    Some(format)
}

// ============================================================================
// 桌面窗口管理
// ============================================================================

/// Locates the Explorer desktop host windows (`Progman`, `DefView`, ListView).
pub fn find_desktop_windows() -> DesktopWindows {
    // SAFETY: NUL-terminated class names.
    let progman = unsafe { FindWindowW(PCWSTR(wide_z("Progman").as_ptr()), PCWSTR::null()) }
        .unwrap_or_default();
    let mut result = DesktopWindows {
        progman,
        ..DesktopWindows::default()
    };

    if !result.progman.0.is_null() {
        let mut unused = 0usize;
        // SAFETY: sends the documented 0x052C message to Progman.
        unsafe {
            SendMessageTimeoutW(
                result.progman,
                0x052C,
                windows::Win32::Foundation::WPARAM(0),
                LPARAM(0),
                SMTO_NORMAL,
                1000,
                Some(&mut unused),
            );
        }
    }

    let mut search = DefViewSearch::default();
    let mut shell_process_window = result.progman;
    if shell_process_window.0.is_null() {
        // SAFETY: returns the shell window handle or null.
        shell_process_window = unsafe { GetShellWindow() };
    }
    if shell_process_window.0.is_null() {
        // SAFETY: NUL-terminated class name.
        shell_process_window =
            unsafe { FindWindowW(PCWSTR(wide_z("Shell_TrayWnd").as_ptr()), PCWSTR::null()) }
                .unwrap_or_default();
    }
    if !shell_process_window.0.is_null() {
        // SAFETY: out pointer is valid.
        unsafe {
            GetWindowThreadProcessId(shell_process_window, Some(&mut search.shell_process_id))
        };
    }

    if !result.progman.0.is_null() {
        // SAFETY: NUL-terminated class name.
        let direct_def_view = unsafe {
            FindWindowExW(
                Some(result.progman),
                None,
                PCWSTR(wide_z("SHELLDLL_DefView").as_ptr()),
                PCWSTR::null(),
            )
        }
        .unwrap_or_default();
        let mut candidate_process_id = 0u32;
        if !direct_def_view.0.is_null() {
            // SAFETY: out pointer is valid.
            unsafe { GetWindowThreadProcessId(direct_def_view, Some(&mut candidate_process_id)) };
        }
        if is_explorer_desktop_view_process(candidate_process_id, search.shell_process_id) {
            search.def_view = direct_def_view;
            search.parent = result.progman;
        }
    }

    if search.def_view.0.is_null() {
        // SAFETY: callback writes into `search` for the duration of the call.
        unsafe {
            let _ = EnumWindows(
                Some(find_def_view_proc),
                LPARAM((&mut search as *mut DefViewSearch) as isize),
            );
        }
    }

    result.def_view = search.def_view;
    result.host = if !search.parent.0.is_null() {
        search.parent
    } else {
        result.progman
    };

    if !result.def_view.0.is_null() {
        // SAFETY: NUL-terminated class name.
        result.list_view = unsafe {
            FindWindowExW(
                Some(result.def_view),
                None,
                PCWSTR(wide_z("SysListView32").as_ptr()),
                PCWSTR::null(),
            )
        }
        .unwrap_or_default();
    }

    result
}

/// Shows the Explorer desktop ListView and removes our hidden property.
pub fn restore_explorer_icon_layer_now() {
    let windows = find_desktop_windows();
    if !windows.list_view.0.is_null() {
        // SAFETY: handle checked above.
        unsafe {
            if windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(windows.list_view)).as_bool()
            {
                let _ = ShowWindow(windows.list_view, SW_SHOW);
                let prop = wide_z(HIDDEN_BY_NEATPANE_PROP);
                let _ = RemovePropW(windows.list_view, PCWSTR(prop.as_ptr()));
            }
        }
    }
}

// ============================================================================
// 字符串与路径工具函数
// ============================================================================

#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn str_ret_to_string(folder: &IShellFolder, child: *const ITEMIDLIST, flags: SHGDNF) -> String {
    let mut strret = STRRET::default();
    // SAFETY: COM call with valid pointers.
    if unsafe { folder.GetDisplayNameOf(child, flags, &mut strret) }.is_err() {
        return String::new();
    }

    let mut buffer = vec![0u16; 260 * 4];
    // SAFETY: STRRET and buffer valid for the call duration.
    if unsafe { StrRetToBufW(&mut strret, Some(child), &mut buffer) }.is_err() {
        return String::new();
    }
    format_wide(&buffer)
}

/// Uppercases using the locale-invariant `CharUpperBuffW`.
pub fn to_upper_invariant(value: &str) -> String {
    let mut units: Vec<u16> = value.encode_utf16().collect();
    // SAFETY: buffer is valid and writable.
    unsafe { CharUpperBuffW(&mut units) };
    String::from_utf16_lossy(&units)
}

/// Extracts the `{CLSID}` text (uppercased) from a shell parsing name.
pub fn extract_clsid_text(parsing_name: &str) -> String {
    let units: Vec<u16> = parsing_name.encode_utf16().collect();
    let open = units.iter().position(|&unit| unit == u16::from(b'{'));
    let Some(open) = open else {
        return String::new();
    };
    let close = units
        .iter()
        .enumerate()
        .skip(open)
        .find(|&(_, &unit)| unit == u16::from(b'}'))
        .map(|(index, _)| index);
    let Some(close) = close else {
        return String::new();
    };
    if close <= open {
        return String::new();
    }
    let text = String::from_utf16_lossy(&units[open..=close]);
    to_upper_invariant(&text)
}

/// Removes trailing path separators, preserving drive roots such as `C:\`.
pub fn trim_trailing_path_separators(mut path: String) -> String {
    while path.len() > 3 && (path.ends_with('\\') || path.ends_with('/')) {
        path.pop();
    }
    path
}

/// Case-insensitive ordinal path comparison ignoring trailing separators.
pub fn paths_equal_insensitive(left: &str, right: &str) -> bool {
    let left = trim_trailing_path_separators(left.to_string());
    let right = trim_trailing_path_separators(right.to_string());
    if left.is_empty() || right.is_empty() {
        return false;
    }
    let left: Vec<u16> = left.encode_utf16().collect();
    let right: Vec<u16> = right.encode_utf16().collect();
    // SAFETY: both slices are valid UTF-16 buffers.
    let result =
        unsafe { windows::Win32::Globalization::CompareStringOrdinal(&left, &right, true) };
    result == windows::Win32::Globalization::CSTR_EQUAL
}

/// Resolves the shell CLSID of a desktop icon.
pub fn resolve_desktop_icon_clsid(
    parsing_name: &str,
    item_path: &str,
    user_profile_path: &str,
) -> String {
    let clsid = extract_clsid_text(parsing_name);
    if !clsid.is_empty() {
        return clsid;
    }
    if paths_equal_insensitive(item_path, user_profile_path) {
        return DESKTOP_ICON_CLSID_USER_FILES.to_string();
    }
    String::new()
}

// ============================================================================
// 桌面图标注册表操作
// ============================================================================

pub fn try_read_desktop_icon_registry_value(
    root: HKEY,
    sub_key: &str,
    clsid: &str,
    value: &mut u32,
) -> bool {
    let sub_key_w = wide_z(sub_key);
    let mut key = HKEY::default();
    // SAFETY: registry handles and out pointer are valid.
    let opened = unsafe {
        RegOpenKeyExW(
            root,
            PCWSTR(sub_key_w.as_ptr()),
            Some(0),
            KEY_READ | KEY_WOW64_64KEY,
            &mut key,
        )
    } == WIN32_ERROR(0)
        || unsafe {
            RegOpenKeyExW(
                root,
                PCWSTR(sub_key_w.as_ptr()),
                Some(0),
                KEY_READ,
                &mut key,
            )
        } == WIN32_ERROR(0);
    if !opened {
        return false;
    }

    let mut value_type = REG_VALUE_TYPE(0);
    let mut data = 0u32;
    let mut data_size = std::mem::size_of::<u32>() as u32;
    let clsid_w = wide_z(clsid);
    // SAFETY: `key` is open and output pointers are valid.
    let status = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(clsid_w.as_ptr()),
            None,
            Some(&mut value_type),
            Some((std::ptr::addr_of_mut!(data)).cast::<u8>()),
            Some(&mut data_size),
        )
    };
    // SAFETY: closes the opened key.
    let _ = unsafe { RegCloseKey(key) };

    if status == WIN32_ERROR(0)
        && value_type == REG_DWORD
        && data_size == std::mem::size_of::<u32>() as u32
    {
        *value = data;
        true
    } else {
        false
    }
}

pub fn try_write_desktop_icon_registry_value(
    root: HKEY,
    sub_key: &str,
    clsid: &str,
    value: u32,
) -> bool {
    let sub_key_w = wide_z(sub_key);
    let mut key = HKEY::default();
    // SAFETY: registry handles and out pointer are valid.
    let created = unsafe {
        RegCreateKeyExW(
            root,
            PCWSTR(sub_key_w.as_ptr()),
            Some(0),
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE | KEY_WOW64_64KEY,
            None,
            &mut key,
            None,
        )
    } == WIN32_ERROR(0)
        || unsafe {
            RegCreateKeyExW(
                root,
                PCWSTR(sub_key_w.as_ptr()),
                Some(0),
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                None,
                &mut key,
                None,
            )
        } == WIN32_ERROR(0);
    if !created {
        return false;
    }
    let clsid_w = wide_z(clsid);
    // SAFETY: `key` is open and data pointer valid.
    let status = unsafe {
        let bytes = std::slice::from_raw_parts(
            (&value as *const u32).cast::<u8>(),
            std::mem::size_of::<u32>(),
        );
        RegSetValueExW(key, PCWSTR(clsid_w.as_ptr()), None, REG_DWORD, Some(bytes))
    };
    // SAFETY: closes the opened key.
    let _ = unsafe { RegCloseKey(key) };
    status == WIN32_ERROR(0)
}

pub fn write_desktop_icon_registry_value(clsid: &str, visible: bool) {
    let value = u32::from(!visible);
    try_write_desktop_icon_registry_value(
        HKEY_CURRENT_USER,
        "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\HideDesktopIcons\\NewStartPanel",
        clsid,
        value,
    );
}

pub fn are_explorer_hidden_items_visible() -> bool {
    let mut key = HKEY::default();
    // SAFETY: registry open with valid NUL-terminated path.
    let sub_key = wide_z("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced");
    if unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub_key.as_ptr()),
            Some(0),
            KEY_QUERY_VALUE,
            &mut key,
        )
    } != WIN32_ERROR(0)
    {
        return false;
    }

    let mut value = 0u32;
    let mut value_type = REG_VALUE_TYPE(0);
    let mut value_size = std::mem::size_of::<u32>() as u32;
    let name = wide_z("Hidden");
    // SAFETY: key is open and outputs are valid.
    let status = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name.as_ptr()),
            None,
            Some(&mut value_type),
            Some((std::ptr::addr_of_mut!(value)).cast::<u8>()),
            Some(&mut value_size),
        )
    };
    // SAFETY: closes the opened key.
    let _ = unsafe { RegCloseKey(key) };

    status == WIN32_ERROR(0)
        && value_type == REG_DWORD
        && value_size == std::mem::size_of::<u32>() as u32
        && value == 1
}

pub fn calculate_widget_cell_scale(cell_width: i32, cell_height: i32) -> f32 {
    (cell_width.max(1) as f32 / CELL_WIDTH as f32)
        .min(cell_height.max(1) as f32 / MIN_CELL_HEIGHT as f32)
        .max(0.1)
}

pub fn scale_widget_cu(value: f32, cell_scale: f32) -> i32 {
    (value * cell_scale).round().max(1.0) as i32
}

pub fn scale_widget_font_cu(value: f32, cell_scale: f32) -> f32 {
    (value * cell_scale).max(9.0)
}

pub fn try_read_desktop_icon_registry_value_any_root(clsid: &str, value: &mut u32) -> bool {
    let keys = [
        "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\HideDesktopIcons\\NewStartPanel",
        "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\HideDesktopIcons\\ClassicStartMenu",
    ];
    for key in keys {
        if try_read_desktop_icon_registry_value(HKEY_CURRENT_USER, key, clsid, value) {
            return true;
        }
    }
    for key in keys {
        if try_read_desktop_icon_registry_value(HKEY_LOCAL_MACHINE, key, clsid, value) {
            return true;
        }
    }
    false
}

pub fn is_visible_by_desktop_icon_settings(
    desktop_icon_clsid: &str,
    settings_icon_visibility: &HashMap<String, bool>,
) -> bool {
    let clsid = to_upper_invariant(desktop_icon_clsid);
    if clsid.is_empty() {
        return true;
    }
    if let Some(&visible) = settings_icon_visibility.get(&clsid) {
        return visible;
    }
    let mut value = 0u32;
    if try_read_desktop_icon_registry_value_any_root(&clsid, &mut value) {
        return value == 0;
    }
    match clsid.as_str() {
        DESKTOP_ICON_CLSID_THIS_PC
        | DESKTOP_ICON_CLSID_USER_FILES
        | DESKTOP_ICON_CLSID_NETWORK
        | DESKTOP_ICON_CLSID_CONTROL_PANEL => false,
        DESKTOP_ICON_CLSID_RECYCLE_BIN => true,
        _ => false,
    }
}

// ============================================================================
// 位图与图标创建/操作函数
// ============================================================================

/// Creates a top-down 32bpp DIB section and returns its pixel data pointer.
pub fn create_top_down_32bpp_dib(
    reference_dc: Option<HDC>,
    width: i32,
    height: i32,
) -> Option<(windows::Win32::Graphics::Gdi::HBITMAP, *mut c_void)> {
    if width <= 0 || height <= 0 {
        return None;
    }

    let mut bitmap_info = BITMAPINFO::default();
    bitmap_info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bitmap_info.bmiHeader.biWidth = width;
    bitmap_info.bmiHeader.biHeight = -height;
    bitmap_info.bmiHeader.biPlanes = 1;
    bitmap_info.bmiHeader.biBitCount = 32;
    bitmap_info.bmiHeader.biCompression = BI_RGB.0;

    let mut bits: *mut c_void = std::ptr::null_mut();
    // SAFETY: BITMAPINFO is valid and `bits` is a writable out pointer.
    let bitmap = unsafe {
        CreateDIBSection(
            reference_dc,
            &bitmap_info,
            DIB_RGB_COLORS,
            &mut bits,
            None,
            0,
        )
    };
    match bitmap {
        Ok(bitmap) => Some((bitmap, bits)),
        Err(_) => None,
    }
}

/// Premultiplies BGRA pixels when any pixel has color exceeding alpha.
pub fn premultiply_bgra_pixels(pixels: &mut [u32], width: i32, height: i32) {
    if width <= 0 || height <= 0 {
        return;
    }
    let count = (width as usize)
        .saturating_mul(height as usize)
        .min(pixels.len());
    let mut needs_premultiply = false;
    for &pixel in &pixels[..count] {
        let a = ((pixel >> 24) & 0xff) as u8;
        if a == 0 || a == 255 {
            continue;
        }
        let r = ((pixel >> 16) & 0xff) as u8;
        let g = ((pixel >> 8) & 0xff) as u8;
        let b = (pixel & 0xff) as u8;
        if r > a || g > a || b > a {
            needs_premultiply = true;
            break;
        }
    }

    for pixel in &mut pixels[..count] {
        let value = *pixel;
        let a = ((value >> 24) & 0xff) as u8;
        let mut r = ((value >> 16) & 0xff) as u8;
        let mut g = ((value >> 8) & 0xff) as u8;
        let mut b = (value & 0xff) as u8;

        if a == 0 {
            *pixel = 0;
            continue;
        }
        if needs_premultiply && a < 255 {
            r = ((i32::from(r) * i32::from(a) + 127) / 255) as u8;
            g = ((i32::from(g) * i32::from(a) + 127) / 255) as u8;
            b = ((i32::from(b) * i32::from(a) + 127) / 255) as u8;
            *pixel =
                (u32::from(a) << 24) | (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
        }
    }
}

/// Copies a bitmap into a top-down 32bpp DIB with an alpha channel.
pub fn copy_bitmap_to_alpha_dib(
    source: Option<windows::Win32::Graphics::Gdi::HBITMAP>,
) -> Option<(windows::Win32::Graphics::Gdi::HBITMAP, SIZE)> {
    let source = source?;
    let mut source_info = BITMAP::default();
    // SAFETY: source is a bitmap handle and `source_info` is writable.
    let got = unsafe {
        GetObjectW(
            source.into(),
            std::mem::size_of::<BITMAP>() as i32,
            Some((&mut source_info as *mut BITMAP).cast()),
        )
    };
    if got == 0 || source_info.bmWidth <= 0 || source_info.bmHeight <= 0 {
        return None;
    }

    let width = source_info.bmWidth;
    let height = source_info.bmHeight;
    // SAFETY: returns a screen DC that is released below.
    let screen_dc = unsafe { GetDC(None) };
    if screen_dc.0.is_null() {
        return None;
    }

    let mut bitmap_info = BITMAPINFO::default();
    bitmap_info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bitmap_info.bmiHeader.biWidth = width;
    bitmap_info.bmiHeader.biHeight = -height;
    bitmap_info.bmiHeader.biPlanes = 1;
    bitmap_info.bmiHeader.biBitCount = 32;
    bitmap_info.bmiHeader.biCompression = BI_RGB.0;

    let mut pixels = vec![0u32; (width as usize).saturating_mul(height as usize)];
    // SAFETY: buffers match the requested bitmap dimensions.
    let lines = unsafe {
        GetDIBits(
            screen_dc,
            source,
            0,
            height as u32,
            (!pixels.is_empty()).then(|| pixels.as_mut_ptr().cast()),
            &mut bitmap_info,
            DIB_RGB_COLORS,
        )
    };
    if lines == 0 {
        // SAFETY: releases the acquired screen DC.
        unsafe {
            let _ = ReleaseDC(None, screen_dc);
        };
        return None;
    }

    let mut has_alpha = false;
    let mut has_visible_pixels = false;
    for &pixel in &pixels {
        if ((pixel >> 24) & 0xff) != 0 {
            has_alpha = true;
        }
        if (pixel & 0x00ff_ffff) != 0 {
            has_visible_pixels = true;
        }
    }
    if !has_alpha && has_visible_pixels {
        for pixel in &mut pixels {
            *pixel |= 0xff00_0000;
        }
    }

    premultiply_bgra_pixels(&mut pixels, width, height);

    let mut size = SIZE::default();
    let copy = create_top_down_32bpp_dib(Some(screen_dc), width, height).map(|(copy, bits)| {
        if !bits.is_null() {
            // SAFETY: the DIB provides width*height u32 pixels.
            unsafe {
                std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u32>(), pixels.len());
            }
            size = SIZE {
                cx: width,
                cy: height,
            };
        }
        (copy, size)
    });
    // SAFETY: releases the acquired screen DC.
    unsafe {
        let _ = ReleaseDC(None, screen_dc);
    };
    let (copy, size) = copy?;
    if size.cx == 0 {
        return Some((copy, size));
    }
    Some((copy, size))
}

/// Renders an icon into a top-down 32bpp DIB with alpha.
pub fn create_alpha_bitmap_from_icon(
    icon: Option<windows::Win32::UI::WindowsAndMessaging::HICON>,
    width: i32,
    height: i32,
) -> Option<(windows::Win32::Graphics::Gdi::HBITMAP, SIZE)> {
    let icon = icon?;
    if icon.0.is_null() || width <= 0 || height <= 0 {
        return None;
    }
    // SAFETY: returns a screen DC that is released below.
    let screen_dc = unsafe { GetDC(None) };
    if screen_dc.0.is_null() {
        return None;
    }

    let Some((bitmap, bits)) = create_top_down_32bpp_dib(Some(screen_dc), width, height) else {
        unsafe {
            let _ = ReleaseDC(None, screen_dc);
        };
        return None;
    };
    if bits.is_null() {
        // SAFETY: release resources acquired above.
        unsafe {
            let _ = DeleteObject(bitmap.into());
            let _ = ReleaseDC(None, screen_dc);
        }
        return None;
    }

    let count = (width as usize).saturating_mul(height as usize);
    let pixels = bits.cast::<u32>();
    // SAFETY: the DIB provides `count` pixels.
    unsafe { std::ptr::write_bytes(pixels, 0, count) };

    // SAFETY: DC and bitmap handles are valid.
    unsafe {
        let memory_dc = CreateCompatibleDC(Some(screen_dc));
        let old_bitmap = SelectObject(memory_dc, bitmap.into());
        let _ = DrawIconEx(memory_dc, 0, 0, icon, width, height, 0, None, DI_NORMAL);
        SelectObject(memory_dc, old_bitmap);
        let _ = DeleteDC(memory_dc);
    }

    let mut has_alpha = false;
    let mut has_visible_pixels = false;
    // SAFETY: pixels buffer has `count` entries.
    let pixel_slice = unsafe { std::slice::from_raw_parts_mut(pixels, count) };
    for &pixel in pixel_slice.iter() {
        if ((pixel >> 24) & 0xff) != 0 {
            has_alpha = true;
        }
        if (pixel & 0x00ff_ffff) != 0 {
            has_visible_pixels = true;
        }
    }
    if !has_alpha && has_visible_pixels {
        for pixel in pixel_slice.iter_mut() {
            if (*pixel & 0x00ff_ffff) != 0 {
                *pixel |= 0xff00_0000;
            }
        }
    }
    premultiply_bgra_pixels(pixel_slice, width, height);

    // SAFETY: releases the acquired screen DC.
    unsafe {
        let _ = ReleaseDC(None, screen_dc);
    };
    Some((
        bitmap,
        SIZE {
            cx: width,
            cy: height,
        },
    ))
}

/// Gets a high-resolution shell icon bitmap for an absolute PIDL.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn get_high_resolution_shell_icon_bitmap(
    pidl: *const ITEMIDLIST,
    fallback_index: i32,
    full_quality: bool,
) -> Option<(windows::Win32::Graphics::Gdi::HBITMAP, SIZE)> {
    if !pidl.is_null() {
        // SAFETY: pidl is valid for the duration of the call.
        if let Ok(factory) = unsafe { SHCreateItemFromIDList::<IShellItemImageFactory>(pidl) } {
            let size = SIZE {
                cx: ICON_BITMAP_SIZE,
                cy: ICON_BITMAP_SIZE,
            };
            let flags = if full_quality {
                SIIGBF_RESIZETOFIT
            } else {
                SIIGBF_ICONONLY
            };
            // SAFETY: COM call on a live interface.
            if let Ok(bitmap) = unsafe { factory.GetImage(size, flags) } {
                if !bitmap.0.is_null() {
                    if let Some(alpha) = copy_bitmap_to_alpha_dib(Some(bitmap)) {
                        // SAFETY: `bitmap` is owned by us.
                        unsafe {
                            let _ = DeleteObject(bitmap.into());
                        };
                        return Some(alpha);
                    }
                    // SAFETY: `bitmap` is owned by us.
                    unsafe {
                        let _ = DeleteObject(bitmap.into());
                    };
                }
            }
        }
    }

    // SAFETY: returns the requested system image list interface.
    let mut image_list = unsafe { SHGetImageList::<IImageList>(SHIL_JUMBO as i32) };
    if image_list.is_err() {
        image_list = unsafe { SHGetImageList::<IImageList>(SHIL_EXTRALARGE as i32) };
    }
    if image_list.is_err() {
        image_list = unsafe { SHGetImageList::<IImageList>(SHIL_LARGE as i32) };
    }

    if let Ok(image_list) = &image_list {
        if fallback_index >= 0 {
            const ILD_TRANSPARENT: u32 = 0x0000_0001;
            const ILD_PRESERVEALPHA: u32 = 0x0000_1000;
            // SAFETY: COM call on a live interface.
            if let Ok(icon) =
                unsafe { image_list.GetIcon(fallback_index, ILD_TRANSPARENT | ILD_PRESERVEALPHA) }
            {
                if !icon.0.is_null() {
                    let result = create_alpha_bitmap_from_icon(
                        Some(icon),
                        ICON_BITMAP_SIZE,
                        ICON_BITMAP_SIZE,
                    );
                    // SAFETY: icon returned by GetIcon is owned here.
                    unsafe {
                        let _ = DestroyIcon(icon);
                    };
                    if let Some(bitmap) = result {
                        return Some(bitmap);
                    }
                }
            }
        }
    }

    let mut icon_info = SHFILEINFOW::default();
    // SAFETY: PIDL passed as LPCWSTR per SHGFI_PIDL.
    let _ = unsafe {
        SHGetFileInfoW(
            PCWSTR(pidl as *const u16),
            windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut icon_info),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_PIDL | SHGFI_ICON | SHGFI_LARGEICON | SHGFI_ADDOVERLAYS,
        )
    };
    if !icon_info.hIcon.0.is_null() {
        let result = create_alpha_bitmap_from_icon(
            Some(icon_info.hIcon),
            ICON_BITMAP_SIZE,
            ICON_BITMAP_SIZE,
        );
        // SAFETY: icon returned by SHGetFileInfoW is owned here.
        unsafe {
            let _ = DestroyIcon(icon_info.hIcon);
        };
        return result;
    }
    None
}

// ============================================================================
// RECT 几何工具函数
// ============================================================================

pub const fn make_rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

pub fn rects_intersect(a: &RECT, b: &RECT) -> bool {
    let mut tmp = RECT::default();
    // SAFETY: rect references are valid.
    unsafe { IntersectRect(&mut tmp, a, b) }.as_bool()
}

pub const fn normalize_rect(a: POINT, b: POINT) -> RECT {
    make_rect(
        if a.x < b.x { a.x } else { b.x },
        if a.y < b.y { a.y } else { b.y },
        if a.x > b.x { a.x } else { b.x },
        if a.y > b.y { a.y } else { b.y },
    )
}

pub const fn is_rect_empty_rect(rect: &RECT) -> bool {
    rect.right <= rect.left || rect.bottom <= rect.top
}

pub fn inflate_copy(mut rect: RECT, amount: i32) -> RECT {
    // SAFETY: `rect` is a valid stack value.
    let _ = unsafe { InflateRect(&mut rect, amount, amount) };
    rect
}

pub fn union_copy(a: &RECT, b: &RECT) -> RECT {
    if is_rect_empty_rect(a) {
        return *b;
    }
    if is_rect_empty_rect(b) {
        return *a;
    }
    let mut result = RECT::default();
    // SAFETY: rect references are valid.
    let _ = unsafe { UnionRect(&mut result, a, b) };
    result
}

// ============================================================================
// UTF-8/Wide 字符串转换与 JSON 处理
// ============================================================================

/// Converts a string to UTF-8 (identity for Rust `String` values).
pub fn wide_to_utf8(value: &str) -> String {
    value.to_string()
}

/// Converts a UTF-8 string to wide (identity for Rust `String` values).
pub fn utf8_to_wide(value: &str) -> String {
    value.to_string()
}

/// Escapes a string for JSON output in UTF-8.
pub fn json_escape_utf8(value: &str) -> String {
    let input = wide_to_utf8(value);
    let mut output = String::with_capacity(input.len() + 16);
    for ch in input.chars() {
        match ch {
            '\\' => output.push_str("\\\\"),
            '"' => output.push_str("\\\""),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            _ => output.push(ch),
        }
    }
    output
}

/// Parses a JSON string value starting at `quote`.
pub fn parse_json_string_at(text: &str, quote: usize, value: &mut String, end: &mut usize) -> bool {
    let bytes = text.as_bytes();
    if quote >= bytes.len() || bytes[quote] != b'"' {
        return false;
    }

    let mut output = Vec::new();
    let mut i = quote + 1;
    while i < bytes.len() {
        let ch = bytes[i];
        if ch == b'"' {
            *value = String::from_utf8_lossy(&output).into_owned();
            *end = i + 1;
            return true;
        }
        if ch == b'\\' && i + 1 < bytes.len() {
            i += 1;
            let escaped = bytes[i];
            match escaped {
                b'n' => output.push(b'\n'),
                b'r' => output.push(b'\r'),
                b't' => output.push(b'\t'),
                other => output.push(other),
            }
        } else {
            output.push(ch);
        }
        i += 1;
    }
    false
}

// ============================================================================
// 诊断日志写入（按文件大小轮转）
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiagnosticLogLevel {
    Debug,
    #[default]
    Info,
    Warning,
    Error,
}

static DIAGNOSTIC_LOG_MUTEX: Mutex<()> = Mutex::new(());

pub fn write_diagnostic_log_entry(message: &str, level: DiagnosticLogLevel) {
    let _guard = DIAGNOSTIC_LOG_MUTEX
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

    const MAXIMUM_LOG_BYTES: i64 = 1024 * 1024;
    let filename = get_data_file_path("NeatPane.log");
    let previous_filename = {
        let mut previous = filename.clone().into_os_string();
        previous.push(".1");
        std::path::PathBuf::from(previous)
    };

    let open =
        |path: &std::path::Path,
         disposition: windows::Win32::Storage::FileSystem::FILE_CREATION_DISPOSITION| {
            let wide: Vec<u16> = path
                .to_string_lossy()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let handle = unsafe {
                CreateFileW(
                    PCWSTR(wide.as_ptr()),
                    GENERIC_WRITE.0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                    None,
                    disposition,
                    FILE_ATTRIBUTE_NORMAL,
                    None,
                )
            };
            handle.ok()
        };

    // SAFETY: diagnostic log path is a valid NUL-terminated conversion.
    let Some(mut file) = open(&filename, OPEN_ALWAYS) else {
        return;
    };

    let mut size = 0i64;
    // SAFETY: handle is open and `size` is writable.
    let size_ok = unsafe { GetFileSizeEx(file, &mut size) }.is_ok();
    if size_ok && size >= MAXIMUM_LOG_BYTES {
        // SAFETY: handle is open.
        let _ = unsafe { CloseHandle(file) };
        let filename_w: Vec<u16> = filename
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let previous_w: Vec<u16> = previous_filename
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: paths are NUL-terminated.
        let moved = unsafe {
            MoveFileExW(
                PCWSTR(filename_w.as_ptr()),
                PCWSTR(previous_w.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        }
        .is_ok();
        let reopened = if moved {
            open(
                &filename,
                windows::Win32::Storage::FileSystem::CREATE_ALWAYS,
            )
        } else {
            open(&filename, OPEN_ALWAYS)
        };
        let Some(handle) = reopened else {
            return;
        };
        file = handle;
    }

    let level_name = match level {
        DiagnosticLogLevel::Debug => "DEBUG",
        DiagnosticLogLevel::Info => "INFO",
        DiagnosticLogLevel::Warning => "WARN",
        DiagnosticLogLevel::Error => "ERROR",
    };

    // SAFETY: `GetLocalTime` has no preconditions.
    let now = unsafe { GetLocalTime() };
    let line = format!(
        "[{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}] [{}] {}\r\n",
        now.wYear,
        now.wMonth,
        now.wDay,
        now.wHour,
        now.wMinute,
        now.wSecond,
        now.wMilliseconds,
        level_name,
        message
    );
    let units: Vec<u16> = line.encode_utf16().collect();

    // SAFETY: handle is open.
    let _ = unsafe { SetFilePointerEx(file, 0, None, FILE_END) };
    let bytes: &[u8] =
        unsafe { std::slice::from_raw_parts(units.as_ptr().cast::<u8>(), units.len() * 2) };
    // SAFETY: handle is open and byte slice is valid.
    let _ = unsafe { WriteFile(file, Some(bytes), None, None) };
    // SAFETY: handle is open.
    let _ = unsafe { CloseHandle(file) };
}

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn format_wide(units: &[u16]) -> String {
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::POINT;

    #[test]
    fn clsid_extraction_and_path_helpers() {
        assert_eq!(
            extract_clsid_text("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}\\x"),
            "{20D04FE0-3AEA-1069-A2D8-08002B30309D}"
        );
        assert_eq!(extract_clsid_text("no braces"), "");
        assert_eq!(extract_clsid_text("} {"), "");
        assert_eq!(extract_clsid_text("{"), "");
        assert_eq!(
            trim_trailing_path_separators("C:\\folder\\\\\\".to_string()),
            "C:\\folder"
        );
        assert_eq!(trim_trailing_path_separators("C:\\".to_string()), "C:\\");
        assert!(paths_equal_insensitive("C:\\Temp\\", "c:\\temp"));
        assert!(!paths_equal_insensitive("", ""));
        assert_eq!(
            resolve_desktop_icon_clsid("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}", "x", "y"),
            "{20D04FE0-3AEA-1069-A2D8-08002B30309D}"
        );
        assert_eq!(
            resolve_desktop_icon_clsid("plain", "C:\\Users\\me", "c:\\users\\me\\"),
            DESKTOP_ICON_CLSID_USER_FILES
        );
        assert_eq!(resolve_desktop_icon_clsid("plain", "a", "b"), "");
    }

    #[test]
    fn widget_scaling_helpers() {
        assert!((calculate_widget_cell_scale(92, 116) - 1.0).abs() < 1e-6);
        assert!((calculate_widget_cell_scale(46, 58) - 0.5).abs() < 1e-6);
        assert_eq!(calculate_widget_cell_scale(0, 0), 0.1);
        assert_eq!(scale_widget_cu(1.2, 1.0), 1);
        assert_eq!(scale_widget_cu(10.4, 1.0), 10);
        assert_eq!(scale_widget_font_cu(5.0, 1.0), 9.0);
        assert_eq!(scale_widget_font_cu(12.0, 1.0), 12.0);
    }

    #[test]
    fn geometry_helpers() {
        assert_eq!(
            make_rect(1, 2, 3, 4),
            RECT {
                left: 1,
                top: 2,
                right: 3,
                bottom: 4
            }
        );
        assert!(rects_intersect(
            &make_rect(0, 0, 10, 10),
            &make_rect(5, 5, 15, 15)
        ));
        assert!(!rects_intersect(
            &make_rect(0, 0, 10, 10),
            &make_rect(10, 0, 20, 10)
        ));
        assert_eq!(
            normalize_rect(POINT { x: 10, y: 5 }, POINT { x: 2, y: 9 }),
            make_rect(2, 5, 10, 9)
        );
        assert!(is_rect_empty_rect(&make_rect(5, 5, 5, 10)));
        assert_eq!(
            inflate_copy(make_rect(10, 10, 20, 20), 2),
            make_rect(8, 8, 22, 22)
        );
        assert_eq!(
            union_copy(&make_rect(0, 0, 0, 0), &make_rect(1, 2, 3, 4)),
            make_rect(1, 2, 3, 4)
        );
    }

    #[test]
    fn json_helpers() {
        assert_eq!(json_escape_utf8("a\"b\\c\n\r\t"), "a\\\"b\\\\c\\n\\r\\t");
        let mut value = String::new();
        let mut end = 0;
        assert!(parse_json_string_at(
            "\"hello\\nworld\" tail",
            0,
            &mut value,
            &mut end
        ));
        assert_eq!(value, "hello\nworld");
        assert_eq!(end, 14);
        assert!(!parse_json_string_at("x\"abc\"", 0, &mut value, &mut end));
        assert!(!parse_json_string_at(
            "\"unterminated",
            0,
            &mut value,
            &mut end
        ));
    }

    #[test]
    fn premultiply_pixels() {
        let mut pixels = [0x80ff_0000u32, 0x0000_0000, 0xffff_ffff];
        premultiply_bgra_pixels(&mut pixels, 3, 1);
        assert_eq!(pixels[0], 0x8080_0000);
        assert_eq!(pixels[1], 0);
        assert_eq!(pixels[2], 0xffff_ffff);
    }
}
