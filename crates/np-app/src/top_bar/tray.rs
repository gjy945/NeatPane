//! Windows 11 XAML system tray bridge for the dropdown tray panel.
//!
//! The Windows 11 tray is a XAML island (`TopLevelWindowForOverflowXamlIsland`)
//! that only realizes its buttons while shown. We briefly show it off-screen
//! (never visible to the user), enumerate the `NotifyItemIcon` buttons through
//! UI Automation, then hide it again. Left-click on an in-bar tile invokes the
//! cached `IUIAutomationInvokePattern`; if the element went stale we re-realize
//! the island off-screen and invoke the fresh element by name.

use std::collections::HashSet;
use std::ffi::c_void;
use std::path::Path;
use std::time::Duration;

use windows::core::{BSTR, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap;
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern,
    TreeScope_Descendants, UIA_ButtonControlTypeId, UIA_ControlTypePropertyId, UIA_InvokePatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowW, GetClassNameW, GetWindowRect, SetWindowPos, ShowWindow, SWP_NOACTIVATE,
    SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE,
};

pub const TRAY_PANEL_COLUMNS: usize = 4;
const TRAY_PANEL_PAD_DIP: i32 = 12;
const TRAY_TILE_W_DIP: i32 = 88;
const TRAY_TILE_H_DIP: i32 = 72;
const TRAY_TILE_GAP_DIP: i32 = 6;

fn panel_px(value: i32, dpi: u32) -> i32 {
    // SAFETY: pure arithmetic.
    unsafe { windows::Win32::System::WindowsProgramming::MulDiv(value, dpi.max(96) as i32, 96) }.max(1)
}

/// Outer panel size in physical pixels for `count` tray items.
pub fn tray_panel_size_px(count: usize, dpi: u32) -> (i32, i32) {
    let rows = (count.max(1) + TRAY_PANEL_COLUMNS - 1) / TRAY_PANEL_COLUMNS;
    let cols = count.max(1).min(TRAY_PANEL_COLUMNS) as i32;
    let width = panel_px(TRAY_PANEL_PAD_DIP * 2, dpi)
        + cols * panel_px(TRAY_TILE_W_DIP, dpi)
        + (cols - 1).max(0) * panel_px(TRAY_TILE_GAP_DIP, dpi);
    let height = panel_px(TRAY_PANEL_PAD_DIP * 2, dpi)
        + rows as i32 * panel_px(TRAY_TILE_H_DIP, dpi)
        + (rows as i32 - 1).max(0) * panel_px(TRAY_TILE_GAP_DIP, dpi);
    (width.max(panel_px(120, dpi)), height.max(panel_px(60, dpi)))
}

/// Tile rects inside the dropdown panel (physical pixels).
pub fn layout_tray_tiles(width: i32, height: i32, dpi: u32, count: usize) -> Vec<RECT> {
    let pad = panel_px(TRAY_PANEL_PAD_DIP, dpi);
    let tile_w = panel_px(TRAY_TILE_W_DIP, dpi);
    let tile_h = panel_px(TRAY_TILE_H_DIP, dpi);
    let gap = panel_px(TRAY_TILE_GAP_DIP, dpi);
    let cols = count.max(1).min(TRAY_PANEL_COLUMNS);
    let rows = (count + cols - 1) / cols;
    let grid_w = cols as i32 * tile_w + (cols as i32 - 1) * gap;
    let grid_h = rows as i32 * tile_h + (rows as i32 - 1) * gap;
    let start_x = (width - grid_w) / 2;
    let start_y = pad.max((height - grid_h) / 2);
    let mut tiles = Vec::with_capacity(count);
    for index in 0..count {
        let col = (index % cols) as i32;
        let row = (index / cols) as i32;
        let x = start_x + col * (tile_w + gap);
        let y = start_y + row * (tile_h + gap);
        tiles.push(RECT {
            left: x,
            top: y,
            right: x + tile_w,
            bottom: y + tile_h,
        });
    }
    tiles
}

/// One tray icon discovered in the Windows 11 overflow island.
pub struct TrayItem {
    pub name: String,
    pub element: IUIAutomationElement,
    pub icon: Option<ID2D1Bitmap>,
    pub monogram: String,
    /// Stable UIA runtime id of the tray button; used as the icon uid when
    /// deduplicating items on refresh.
    pub icon_uid: String,
    /// Owner exe path (when matched) or normalized name; used together with
    /// `icon_uid` as the dedup key.
    pub owner_key: String,
}

/// True for placeholder rows the shell exposes when nothing is running, e.g.
/// "没有正在运行的虚拟机".
pub fn is_placeholder_tray_name(name: &str) -> bool {
    let normalized = normalize_tray_name(name);
    if normalized.is_empty() {
        return true;
    }
    normalized.contains("没有正在")
        || normalized.contains("没有运行")
        || normalized.contains("无正在运行")
        || normalized.contains("暂无可显示")
        || normalized.contains("暂无正在运行")
        || normalized.starts_with("no running")
        || normalized.starts_with("nothing")
}

fn runtime_id_string(element: &IUIAutomationElement) -> String {
    use windows::Win32::System::Ole::{
        SafeArrayDestroy, SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound,
    };
    // SAFETY: UIA returns a newly allocated SAFEARRAY owned by the caller.
    let Ok(array) = (unsafe { element.GetRuntimeId() }) else {
        return String::new();
    };
    if array.is_null() {
        return String::new();
    }
    let mut parts = Vec::new();
    // SAFETY: array is a live SAFEARRAY of 4-byte integers.
    unsafe {
        let lower = SafeArrayGetLBound(array, 1).unwrap_or(0);
        let upper = SafeArrayGetUBound(array, 1).unwrap_or(-1);
        for index in lower..=upper {
            let mut value = 0i32;
            if SafeArrayGetElement(
                array,
                &index as *const i32,
                (&mut value as *mut i32).cast(),
            )
            .is_ok()
            {
                parts.push(value.to_string());
            }
        }
        let _ = SafeArrayDestroy(array);
    }
    parts.join(".")
}

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe extern "system" fn find_overflow_proc(hwnd: HWND, lparam: LPARAM) -> windows::core::BOOL {
    let result = &mut *(lparam.0 as *mut Option<HWND>);
    if result.is_some() {
        return false.into();
    }
    let mut class = [0u16; 128];
    // SAFETY: class buffer is writable.
    let length = unsafe { GetClassNameW(hwnd, &mut class) }.max(0) as usize;
    let name = String::from_utf16_lossy(&class[..length]);
    if name.contains("Overflow") {
        *result = Some(hwnd);
        return false.into();
    }
    true.into()
}

fn find_overflow_window() -> Option<HWND> {
    let class = wide_z("TopLevelWindowForOverflowXamlIsland");
    // SAFETY: class name is NUL-terminated.
    if let Ok(hwnd) = unsafe { FindWindowW(PCWSTR(class.as_ptr()), None) } {
        if !hwnd.0.is_null() {
            return Some(hwnd);
        }
    }
    let mut found: Option<HWND> = None;
    // SAFETY: enumerates top-level windows into a stack-owned option.
    unsafe {
        let _ = EnumWindows(
            Some(find_overflow_proc),
            LPARAM((&mut found as *mut Option<HWND>) as isize),
        );
    }
    found
}

/// Realizes the overflow XAML island off-screen, enumerates its tray buttons
/// and hides it again. The window is moved to (-4000,-4000) before showing so
/// the user never sees the native panel.
pub fn enumerate_tray_items() -> Result<Vec<TrayItem>, String> {
    let overflow = find_overflow_window().ok_or_else(|| "tray overflow island not found".to_owned())?;
    let mut original = RECT::default();
    // SAFETY: plain window rect query.
    let _ = unsafe { GetWindowRect(overflow, &mut original) };
    let width = (original.right - original.left).max(200);
    let height = (original.bottom - original.top).max(120);
    // SAFETY: moves the shell's overflow window off-screen without activating.
    unsafe {
        let _ = SetWindowPos(
            overflow,
            None,
            -4000,
            -4000,
            width,
            height,
            SWP_NOACTIVATE | SWP_NOZORDER,
        );
        let _ = ShowWindow(overflow, SW_SHOWNOACTIVATE);
    }
    // XAML needs a moment to realize its button tree after being shown.
    std::thread::sleep(Duration::from_millis(380));
    let result = (|| -> Result<Vec<TrayItem>, String> {
        // SAFETY: standard COM activation on the UI thread.
        let automation: IUIAutomation =
            unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
                .map_err(|error| format!("CUIAutomation: {error}"))?;
        // SAFETY: element lookup on a live window handle.
        let root: IUIAutomationElement = unsafe { automation.ElementFromHandle(overflow) }
            .map_err(|error| format!("ElementFromHandle: {error}"))?;
        let variant = windows::Win32::System::Variant::VARIANT::from(UIA_ButtonControlTypeId.0);
        // SAFETY: property condition creation on live automation objects.
        let condition = unsafe {
            automation.CreatePropertyCondition(UIA_ControlTypePropertyId, &variant)
        }
        .map_err(|error| format!("CreatePropertyCondition: {error}"))?;
        // SAFETY: descendant search under the overflow island.
        let elements = unsafe { root.FindAll(TreeScope_Descendants, &condition) }
            .map_err(|error| format!("FindAll: {error}"))?;
        let count = unsafe { elements.Length() }.unwrap_or(0);
        let mut items = Vec::new();
        let mut seen_uids: HashSet<String> = HashSet::new();
        for index in 0..count {
            let Ok(element) = (unsafe { elements.GetElement(index) }) else {
                continue;
            };
            let automation_id = unsafe { element.CurrentAutomationId() }
                .map(|value: BSTR| value.to_string())
                .unwrap_or_default();
            if automation_id != "NotifyItemIcon" {
                continue;
            }
            let name = unsafe { element.CurrentName() }
                .map(|value: BSTR| value.to_string())
                .unwrap_or_default();
            let name = name
                .trim()
                .trim_start_matches('\u{200b}')
                .trim()
                .to_string();
            if name.is_empty() || is_placeholder_tray_name(&name) {
                continue;
            }
            let icon_uid = runtime_id_string(&element);
            let dedup = if icon_uid.is_empty() {
                format!("name:{}", normalize_tray_name(&name))
            } else {
                format!("uid:{icon_uid}")
            };
            if !seen_uids.insert(dedup) {
                continue;
            }
            items.push(TrayItem {
                monogram: monogram_for(&name),
                name,
                element,
                icon: None,
                icon_uid,
                owner_key: String::new(),
            });
        }
        Ok(items)
    })();
    // SAFETY: hide the overflow island and restore its original placement.
    unsafe {
        let _ = ShowWindow(overflow, SW_HIDE);
        if original.right > original.left && original.bottom > original.top {
            let _ = SetWindowPos(
                overflow,
                None,
                original.left,
                original.top,
                original.right - original.left,
                original.bottom - original.top,
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
        }
    }
    result
}

/// Invokes a tray item through UI Automation (`InvokePattern`).
pub fn invoke_element(element: &IUIAutomationElement) -> Result<(), String> {
    let pattern = unsafe {
        element.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
    }
    .map_err(|error| format!("InvokePattern: {error}"))?;
    // SAFETY: pattern belongs to the live element.
    unsafe { pattern.Invoke() }.map_err(|error| format!("Invoke: {error}"))
}

/// Normalizes a tray tooltip/name into a short matching key.
pub fn normalize_tray_name(name: &str) -> String {
    let first = name
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .trim_start_matches('\u{200b}')
        .trim();
    let base = first.split(" - ").next().unwrap_or(first);
    let base = base.split(':').next().unwrap_or(base);
    base.trim().to_lowercase()
}

/// Short human-readable label for a tray tooltip (first line, base name).
pub fn tray_display_label(name: &str) -> String {
    let first = name
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .trim_start_matches('\u{200b}')
        .trim();
    let base = first.split(" - ").next().unwrap_or(first).trim();
    let base = base.split(':').next().unwrap_or(base).trim();
    if base.is_empty() {
        first.to_owned()
    } else {
        base.to_owned()
    }
}

/// First meaningful character for monogram tiles when no icon matches.
pub fn monogram_for(name: &str) -> String {
    let base = normalize_tray_name(name);
    base.chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_else(|| "•".to_owned())
}

/// Pure matcher: finds an executable path whose keys match the tray name.
pub fn resolve_icon_path(name: &str, candidates: &[(String, Vec<String>)]) -> Option<String> {
    let normalized = normalize_tray_name(name);
    if normalized.is_empty() {
        return None;
    }
    for (path, keys) in candidates {
        for key in keys {
            if key.chars().count() < 2 {
                continue;
            }
            if is_generic_key(key) {
                continue;
            }
            let key_chars = key.chars().count();
            if normalized == *key
                || (key_chars >= 3 && normalized.starts_with(key.as_str()))
                || (normalized.chars().count() >= 3 && key.starts_with(&normalized))
            {
                return Some(path.clone());
            }
        }
    }
    None
}

fn is_generic_key(key: &str) -> bool {
    matches!(
        key,
        "windows" | "microsoft" | "system" | "host" | "service" | "app" | "update" | "setup"
            | "launcher" | "runtime" | "helper" | "broker" | "server" | "client"
    )
}

/// Known Windows tray entries whose icons are not tied to a visible process.
pub fn known_icon_path(name: &str) -> Option<String> {
    let normalized = normalize_tray_name(name);
    if normalized.contains("安全中心") || normalized.contains("security") {
        let path = Path::new("C:\\Windows\\System32\\SecurityHealthSystray.exe");
        if path.exists() {
            return Some(path.to_string_lossy().into_owned());
        }
    }
    None
}

fn query_process_path(process_id: u32) -> String {
    // SAFETY: opens a query-limited process handle.
    let Ok(process) = (unsafe {
        OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id)
    }) else {
        return String::new();
    };
    let mut buffer = vec![0u16; 32768];
    let mut length = buffer.len() as u32;
    // SAFETY: process handle is open and buffer is writable.
    let ok = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buffer.as_mut_ptr()),
            &mut length,
        )
    }
    .is_ok();
    // SAFETY: handle is owned here.
    unsafe {
        let _ = CloseHandle(process);
    }
    if !ok {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..length as usize])
}

fn read_version_string(path: &str, key: &str) -> Option<String> {
    let wide = wide_z(path);
    let mut ignored = 0u32;
    // SAFETY: path is NUL-terminated.
    let size = unsafe { GetFileVersionInfoSizeW(PCWSTR(wide.as_ptr()), Some(&mut ignored)) };
    if size == 0 {
        return None;
    }
    let mut data = vec![0u8; size as usize];
    // SAFETY: buffer has the requested size.
    if unsafe { GetFileVersionInfoW(PCWSTR(wide.as_ptr()), None, size, data.as_mut_ptr().cast()) }
        .is_err()
    {
        return None;
    }
    let mut translation: *mut c_void = std::ptr::null_mut();
    let mut translation_len = 0u32;
    let query = wide_z("\\VarFileInfo\\Translation");
    // SAFETY: version data is valid and out pointers are writable.
    let ok = unsafe {
        VerQueryValueW(
            data.as_ptr().cast(),
            PCWSTR(query.as_ptr()),
            &mut translation,
            &mut translation_len,
        )
    };
    if !ok.as_bool() || translation.is_null() || translation_len < 4 {
        return None;
    }
    // SAFETY: translation block has at least 4 bytes (lang + codepage).
    let (language, codepage) = unsafe {
        (
            *(translation as *const u16),
            *((translation as *const u16).add(1)),
        )
    };
    let sub = wide_z(&format!(
        "\\StringFileInfo\\{language:04x}{codepage:04x}\\{key}"
    ));
    let mut value: *mut c_void = std::ptr::null_mut();
    let mut value_len = 0u32;
    // SAFETY: version data is valid and out pointers are writable.
    let ok = unsafe {
        VerQueryValueW(
            data.as_ptr().cast(),
            PCWSTR(sub.as_ptr()),
            &mut value,
            &mut value_len,
        )
    };
    if !ok.as_bool() || value.is_null() || value_len == 0 {
        return None;
    }
    // SAFETY: value_len is measured in UTF-16 units for string values.
    let slice = unsafe { std::slice::from_raw_parts(value as *const u16, value_len as usize) };
    let text = String::from_utf16_lossy(slice)
        .trim_matches('\0')
        .trim()
        .to_owned();
    (!text.is_empty()).then_some(text)
}

/// Returns `(exe_path, match_keys)` for all running processes, using the file
/// stem plus the executable's FileDescription/ProductName (which match
/// localized tray names such as `微信`).
pub fn process_icon_candidates() -> Vec<(String, Vec<String>)> {
    let mut result: Vec<(String, Vec<String>)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    // SAFETY: Toolhelp snapshot handle is closed below.
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return result;
    };
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: entry is initialized with its size.
    if unsafe { Process32FirstW(snapshot, &mut entry) }.is_ok() {
        loop {
            let path = query_process_path(entry.th32ProcessID);
            if !path.is_empty() && seen.insert(path.to_lowercase()) {
                let mut keys = Vec::new();
                let stem = Path::new(&path)
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or("")
                    .to_lowercase();
                if !stem.is_empty() {
                    keys.push(stem);
                }
                if let Some(description) = read_version_string(&path, "FileDescription") {
                    keys.push(description.to_lowercase());
                }
                if let Some(product) = read_version_string(&path, "ProductName") {
                    keys.push(product.to_lowercase());
                }
                result.push((path, keys));
            }
            // SAFETY: plain snapshot iteration.
            if unsafe { Process32NextW(snapshot, &mut entry) }.is_err() {
                break;
            }
        }
    }
    // SAFETY: snapshot handle is owned here.
    unsafe {
        let _ = CloseHandle(snapshot);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_names_normalize_and_match_icons() {
        assert_eq!(
            normalize_tray_name(" Tailscale: Connected. Click for options."),
            "tailscale"
        );
        assert_eq!(normalize_tray_name("magpie\n今天：460M token"), "magpie");
        assert_eq!(normalize_tray_name("\u{200b} 微信"), "微信");
        assert_eq!(
            normalize_tray_name("Windows 安全中心 - 不需要执行操作。"),
            "windows 安全中心"
        );
        let candidates = vec![
            ("C:\\Apps\\Weixin.exe".to_owned(), vec!["weixin".to_owned(), "微信".to_owned()]),
            ("C:\\Apps\\Tailscale.exe".to_owned(), vec!["tailscale".to_owned()]),
            ("C:\\Apps\\magpie.exe".to_owned(), vec!["magpie".to_owned()]),
        ];
        assert_eq!(
            resolve_icon_path(" Tailscale: Connected.", &candidates).as_deref(),
            Some("C:\\Apps\\Tailscale.exe")
        );
        assert_eq!(
            resolve_icon_path(" 微信", &candidates).as_deref(),
            Some("C:\\Apps\\Weixin.exe")
        );
        assert_eq!(
            resolve_icon_path("magpie\n今天：460M", &candidates).as_deref(),
            Some("C:\\Apps\\magpie.exe")
        );
        assert_eq!(resolve_icon_path("蓝牙设备", &candidates), None);
    }

    #[test]
    fn dropdown_panel_sizes_and_tiles_are_within_bounds() {
        let (w, h) = tray_panel_size_px(13, 96);
        assert!(w > 380 && h > 230);
        let tiles = layout_tray_tiles(w, h, 96, 13);
        assert_eq!(tiles.len(), 13);
        for tile in &tiles {
            assert!(tile.left >= 0 && tile.top >= 0);
            assert!(tile.right <= w && tile.bottom <= h);
            assert_eq!(tile.right - tile.left, 88);
            assert_eq!(tile.bottom - tile.top, 72);
        }
        for pair in tiles.windows(2) {
            assert!(pair[0].right <= pair[1].left || pair[0].bottom <= pair[1].top);
        }
    }

    #[test]
    fn placeholder_and_empty_tray_names_are_filtered() {
        assert!(is_placeholder_tray_name("没有正在运行的虚拟机"));
        assert!(is_placeholder_tray_name("  没有正在运行的应用 "));
        assert!(is_placeholder_tray_name(""));
        assert!(is_placeholder_tray_name("\u{200b}"));
        assert!(!is_placeholder_tray_name(" 微信"));
        assert!(!is_placeholder_tray_name("Tailscale: Connected."));
    }

    #[test]
    fn display_labels_are_short_base_names() {
        assert_eq!(
            tray_display_label("Windows 安全中心 - 不需要执行操作。"),
            "Windows 安全中心"
        );
        assert_eq!(
            tray_display_label("Tailscale: Connected. Click for options."),
            "Tailscale"
        );
        assert_eq!(tray_display_label("magpie\n今天：460M token"), "magpie");
        assert_eq!(tray_display_label("\u{200b} 微信"), "微信");
    }

    #[test]
    fn monograms_are_uppercase_or_cjk() {
        assert_eq!(monogram_for("magpie"), "M");
        assert_eq!(monogram_for(" 微信"), "微");
        assert_eq!(monogram_for("\u{200b} Claude"), "C");
        assert_eq!(monogram_for("???"), "•");
    }
}
