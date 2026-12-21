//! Port of the legacy `src/app/dock_platform_helpers.h`.
//!
//! Registry, Steam, Shell property and window-identity helpers shared by the
//! Dock launcher, window tracking and window control modules.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, HWND, LPARAM, PROPERTYKEY, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{DeleteObject, HBITMAP};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::Storage::FileSystem::{
    GetFullPathNameW, FILE_ATTRIBUTE_NORMAL, FILE_FLAGS_AND_ATTRIBUTES,
};
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PROPVARIANT};
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD,
    RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::System::WindowsProgramming::GetPrivateProfileStringW;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::{
    IShellItem2, SHCreateItemFromParsingName, SHGetFileInfoW, SHParseDisplayName, SHFILEINFOW,
    SHGFI_PIDL, SHGFI_SYSICONINDEX, SHGFI_USEFILEATTRIBUTES,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, GetAncestor, GetClassLongPtrW, GetClassNameW, GetWindow, GetWindowLongPtrW,
    GetWindowPlacement, GetWindowThreadProcessId, IsHungAppWindow, IsIconic, IsWindow,
    IsWindowVisible, PostMessageW, SendMessageTimeoutW, ShowWindowAsync, SystemParametersInfoW,
    GA_ROOT, GA_ROOTOWNER, GCLP_HICON, GCLP_HICONSM, GWL_EXSTYLE, GW_OWNER, HICON, ICON_BIG,
    ICON_SMALL, ICON_SMALL2, SC_CLOSE, SC_MINIMIZE, SMTO_ABORTIFHUNG, SMTO_BLOCK,
    SPI_GETMOUSEHOVERTIME, SW_MINIMIZE, SW_RESTORE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    WINDOWPLACEMENT, WM_CLOSE, WM_GETICON, WM_SYSCOMMAND,
};

use crate::app::desktop_app::{DockAppIdentity, DockAppIdentityKind};
use crate::constants::{DOCK_WINDOW_PREVIEW_HOVER_FALLBACK_MS, ICON_BITMAP_SIZE};
use crate::dock_window_rules::{
    is_task_window_style_eligible, needs_dock_close_system_command_fallback,
    needs_dock_minimize_system_command_fallback, resolve_dock_restore_show_command,
    resolve_dock_window_icon_source, DockWindowIconSource,
};
use crate::utils::{
    create_alpha_bitmap_from_icon, get_high_resolution_shell_icon_bitmap, to_upper_invariant,
};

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

/// Legacy `NormalizeDockExecutablePath`.
pub fn normalize_dock_executable_path(path: &str) -> String {
    let mut path = path.to_string();
    if path.len() >= 2 && path.starts_with('"') && path.ends_with('"') {
        path = path[1..path.len() - 1].to_string();
    }

    let wide = wide_z(&path);
    // SAFETY: the source string is NUL-terminated; a null destination queries
    // the required buffer size.
    let expanded_length = unsafe { ExpandEnvironmentStringsW(PCWSTR(wide.as_ptr()), None) };
    if expanded_length > 1 {
        let mut expanded = vec![0u16; expanded_length as usize];
        // SAFETY: the destination buffer holds `expanded_length` units.
        if unsafe { ExpandEnvironmentStringsW(PCWSTR(wide.as_ptr()), Some(&mut expanded)) } > 0 {
            path = format_wide(&expanded);
        }
    }

    let path_wide = wide_z(&path);
    let mut full_path = vec![0u16; 32768];
    // SAFETY: the source is NUL-terminated and the destination is writable.
    let full_length =
        unsafe { GetFullPathNameW(PCWSTR(path_wide.as_ptr()), Some(&mut full_path), None) };
    if full_length > 0 && (full_length as usize) < full_path.len() {
        path = String::from_utf16_lossy(&full_path[..full_length as usize]);
    }

    path = path.replace('/', "\\");
    to_upper_invariant(&path)
}

/// Legacy `ReadDockRegistryString`.
pub fn read_dock_registry_string(root: HKEY, sub_key: &str, value_name: &str) -> String {
    let sub_key = wide_z(sub_key);
    let value_name = wide_z(value_name);
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ;
    let mut size: u32 = 0;
    // SAFETY: the key/value names are NUL-terminated; a null buffer queries
    // the required byte size.
    let status = unsafe {
        RegGetValueW(
            root,
            PCWSTR(sub_key.as_ptr()),
            PCWSTR(value_name.as_ptr()),
            flags,
            None,
            None,
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS || size < 2 {
        return String::new();
    }

    let mut value = vec![0u16; (size / 2) as usize];
    // SAFETY: the destination buffer holds `size` bytes.
    let status = unsafe {
        RegGetValueW(
            root,
            PCWSTR(sub_key.as_ptr()),
            PCWSTR(value_name.as_ptr()),
            flags,
            None,
            Some(value.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS {
        return String::new();
    }
    format_wide(&value)
}

/// Legacy `ReadDockTextFile`.
pub fn read_dock_text_file(path: &Path) -> String {
    match std::fs::read(path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(_) => String::new(),
    }
}

/// Legacy `ReadDockVdfQuotedValues`.
pub fn read_dock_vdf_quoted_values(text: &str, key: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let token = format!("\"{key}\"").into_bytes();
    let mut values = Vec::new();
    let mut position = 0usize;
    while let Some(offset) = bytes[position..]
        .windows(token.len())
        .position(|window| window == token.as_slice())
    {
        let found = position + offset;
        let mut cursor = found + token.len();
        while cursor < bytes.len() && matches!(bytes[cursor], b' ' | b'\t' | b'\r' | b'\n') {
            cursor += 1;
        }
        if cursor >= bytes.len() || bytes[cursor] != b'"' {
            position = found + token.len();
            continue;
        }

        cursor += 1;
        let mut value: Vec<u8> = Vec::new();
        while cursor < bytes.len() {
            let current = bytes[cursor];
            cursor += 1;
            if current == b'"' {
                break;
            }
            if current == b'\\' && cursor < bytes.len() {
                let escaped = bytes[cursor];
                if escaped == b'\\' || escaped == b'"' {
                    value.push(escaped);
                    cursor += 1;
                    continue;
                }
            }
            value.push(current);
        }
        if !value.is_empty() {
            values.push(String::from_utf8_lossy(&value).into_owned());
        }
        position = cursor;
    }
    values
}

/// Legacy `ParseDockSteamAppId`.
pub fn parse_dock_steam_app_id(shortcut_path: &str) -> String {
    let mut url = [0u16; 2048];
    let shortcut_path = wide_z(shortcut_path);
    // SAFETY: reads the `URL` value from the shortcut INI file.
    unsafe {
        GetPrivateProfileStringW(
            windows::core::w!("InternetShortcut"),
            windows::core::w!("URL"),
            windows::core::w!(""),
            Some(&mut url),
            PCWSTR(shortcut_path.as_ptr()),
        );
    }
    let upper = to_upper_invariant(&format_wide(&url));
    for prefix in ["STEAM://RUNGAMEID/", "STEAM://RUN/"] {
        if !upper.starts_with(prefix) {
            continue;
        }
        let end = prefix.len().saturating_add(
            upper[prefix.len()..]
                .bytes()
                .take_while(u8::is_ascii_digit)
                .count(),
        );
        if end == prefix.len() {
            return String::new();
        }
        if end < upper.len() {
            let terminator = upper.as_bytes()[end];
            if !matches!(terminator, b'/' | b'?' | b'#' | b' ' | b'\t') {
                return String::new();
            }
        }
        return upper[prefix.len()..end].to_string();
    }
    String::new()
}

/// Legacy `FindDockSteamAppInstallDirectory`.
pub fn find_dock_steam_app_install_directory(app_id: &str) -> String {
    let mut steam_path =
        read_dock_registry_string(HKEY_CURRENT_USER, "Software\\Valve\\Steam", "SteamPath");
    if steam_path.is_empty() {
        steam_path = read_dock_registry_string(
            HKEY_LOCAL_MACHINE,
            "Software\\WOW6432Node\\Valve\\Steam",
            "InstallPath",
        );
    }
    if steam_path.is_empty() {
        return String::new();
    }

    let mut libraries = vec![PathBuf::from(&steam_path)];
    let library_folders = read_dock_text_file(
        &Path::new(&steam_path)
            .join("steamapps")
            .join("libraryfolders.vdf"),
    );
    for path in read_dock_vdf_quoted_values(&library_folders, "path") {
        libraries.push(PathBuf::from(path));
    }

    let mut visited: HashSet<String> = HashSet::new();
    for library in libraries {
        let normalized_library = normalize_dock_executable_path(&library.to_string_lossy());
        if !visited.insert(normalized_library) {
            continue;
        }

        let manifest = library
            .join("steamapps")
            .join(format!("appmanifest_{app_id}.acf"));
        if !std::fs::metadata(&manifest)
            .map(|metadata| metadata.is_file())
            .unwrap_or(false)
        {
            continue;
        }
        let manifest_text = read_dock_text_file(&manifest);
        let install_dirs = read_dock_vdf_quoted_values(&manifest_text, "installdir");
        let Some(install_dir) = install_dirs.first() else {
            continue;
        };
        if install_dir.is_empty() {
            continue;
        }
        return normalize_dock_executable_path(
            &library
                .join("steamapps")
                .join("common")
                .join(install_dir)
                .to_string_lossy(),
        );
    }
    String::new()
}

/// Legacy `IsDockSteamAppRunning`.
pub fn is_dock_steam_app_running(app_id: &str) -> bool {
    if app_id.is_empty() {
        return false;
    }
    let sub_key = wide_z(&format!("Software\\Valve\\Steam\\Apps\\{app_id}"));
    let mut running: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: the key name is NUL-terminated and the buffer is writable.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(sub_key.as_ptr()),
            windows::core::w!("Running"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut running as *mut u32).cast()),
            Some(&mut size),
        )
    };
    status == ERROR_SUCCESS && running != 0
}

/// Legacy `IsDockPathInsideDirectory`.
pub fn is_dock_path_inside_directory(path: &str, directory: &str) -> bool {
    if path.is_empty()
        || directory.is_empty()
        || path.len() <= directory.len()
        || !path.starts_with(directory)
    {
        return false;
    }
    directory.ends_with('\\') || path.as_bytes()[directory.len()] == b'\\'
}

/// Legacy `ReadDockStringProperty`.
pub fn read_dock_string_property(
    property_store: Option<&IPropertyStore>,
    property_key: &PROPERTYKEY,
) -> String {
    let Some(property_store) = property_store else {
        return String::new();
    };
    let mut value = PROPVARIANT::default();
    let mut result = String::new();
    // SAFETY: the key is valid and the out-parameter is initialized.
    if unsafe { property_store.GetValue(std::ptr::from_ref(property_key)) }.is_ok() {
        // SAFETY: `GetValue` succeeded, so the union holds an initialized value.
        let inner = unsafe { &*value.Anonymous.Anonymous };
        // SAFETY: `vt` selects the live arm of the union.
        let is_wide_string = unsafe { inner.vt == VT_LPWSTR && !inner.Anonymous.pwszVal.is_null() };
        if is_wide_string {
            // SAFETY: the pointer is a live NUL-terminated string owned by the
            // propvariant, which is cleared below.
            result = String::from_utf16_lossy(unsafe { inner.Anonymous.pwszVal.as_wide() });
        }
    }
    // SAFETY: the propvariant was initialized by `GetValue` or by `default`.
    unsafe {
        let _ = PropVariantClear(&mut value);
    }
    result
}

/// Legacy `ReadDockAppUserModelId`.
pub fn read_dock_app_user_model_id(property_store: Option<&IPropertyStore>) -> String {
    to_upper_invariant(&read_dock_string_property(
        property_store,
        &PKEY_AppUserModel_ID,
    ))
}

/// Legacy `ReadDockShellItemStringProperty`.
pub fn read_dock_shell_item_string_property(path: &str, property_key: &PROPERTYKEY) -> String {
    if path.is_empty() {
        return String::new();
    }
    let path = wide_z(path);
    // SAFETY: the parsing name is NUL-terminated.
    let shell_item: windows::core::Result<IShellItem2> =
        unsafe { SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None) };
    let Ok(shell_item) = shell_item else {
        return String::new();
    };
    // SAFETY: COM call on a live interface with a valid property key.
    let value = unsafe { shell_item.GetString(std::ptr::from_ref(property_key)) };
    let mut result = String::new();
    if let Ok(value) = value {
        if !value.is_null() {
            // SAFETY: the value is a COM-allocated NUL-terminated string.
            result = String::from_utf16_lossy(unsafe { value.as_wide() });
        }
        // SAFETY: the string is owned by the caller according to the API.
        unsafe { CoTaskMemFree(Some(value.0.cast())) };
    }
    result
}

/// Legacy `QueryDockWindowExecutablePath`.
pub fn query_dock_window_executable_path(window: HWND) -> String {
    let mut process_id: u32 = 0;
    // SAFETY: the window handle is only read.
    unsafe { GetWindowThreadProcessId(window, Some(&mut process_id)) };
    if process_id == 0 {
        return String::new();
    }

    // SAFETY: opens a query-limited handle to the owning process.
    let Ok(process) =
        (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id) })
    else {
        return String::new();
    };
    let mut path = vec![0u16; 32768];
    let mut path_length = path.len() as u32;
    // SAFETY: the process handle is open and the buffer is writable.
    let queried = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut path_length,
        )
    }
    .is_ok();
    // SAFETY: the handle is owned here.
    unsafe {
        let _ = CloseHandle(process);
    }
    if !queried {
        return String::new();
    }
    normalize_dock_executable_path(&String::from_utf16_lossy(&path[..path_length as usize]))
}

/// Legacy `QueryDockWindowAppUserModelId`.
pub fn query_dock_window_app_user_model_id(window: HWND) -> String {
    // SAFETY: COM call on a window handle; failures fall through.
    if let Ok(property_store) = unsafe { SHGetPropertyStoreForWindow::<IPropertyStore>(window) } {
        let app_user_model_id = read_dock_app_user_model_id(Some(&property_store));
        if !app_user_model_id.is_empty() {
            return app_user_model_id;
        }
    }

    let mut process_id: u32 = 0;
    // SAFETY: the window handle is only read.
    unsafe { GetWindowThreadProcessId(window, Some(&mut process_id)) };
    if process_id == 0 {
        return String::new();
    }
    // SAFETY: opens a query-limited handle to the owning process.
    let Ok(process) =
        (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id) })
    else {
        return String::new();
    };
    let mut length: u32 = 0;
    // SAFETY: a null buffer queries the required length.
    let status = unsafe { GetApplicationUserModelId(process, &mut length, None) };
    let mut app_user_model_id = String::new();
    if status == ERROR_INSUFFICIENT_BUFFER && length > 1 {
        let mut value = vec![0u16; length as usize];
        // SAFETY: the buffer holds `length` units.
        if unsafe {
            GetApplicationUserModelId(process, &mut length, Some(PWSTR(value.as_mut_ptr())))
        } == ERROR_SUCCESS
        {
            app_user_model_id = to_upper_invariant(&format_wide(&value));
        }
    }
    // SAFETY: the handle is owned here.
    unsafe {
        let _ = CloseHandle(process);
    }
    app_user_model_id
}

/// Legacy `CreateDockShellIconBitmap`.
pub fn create_dock_shell_icon_bitmap(
    parsing_name: &str,
    mut system_icon_index: Option<&mut i32>,
) -> Option<(HBITMAP, SIZE)> {
    if let Some(index) = system_icon_index.as_mut() {
        **index = -1;
    }
    if parsing_name.is_empty() {
        return None;
    }

    let parsing_name = wide_z(parsing_name);
    let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
    let mut attributes: u32 = 0;
    // SAFETY: the parsing name is NUL-terminated and `pidl` receives an
    // allocated shell item list.
    if unsafe {
        SHParseDisplayName(
            PCWSTR(parsing_name.as_ptr()),
            None,
            &mut pidl,
            0,
            Some(&mut attributes),
        )
    }
    .is_err()
        || pidl.is_null()
    {
        return None;
    }

    let mut info = SHFILEINFOW::default();
    let mut fallback_index = -1;
    // SAFETY: the PIDL is valid and the info buffer is writable.
    if unsafe {
        SHGetFileInfoW(
            PCWSTR(pidl.cast()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut info),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_PIDL | SHGFI_SYSICONINDEX,
        )
    } != 0
    {
        fallback_index = info.iIcon;
    }
    if let Some(index) = system_icon_index.as_mut() {
        **index = fallback_index;
    }

    let bitmap = get_high_resolution_shell_icon_bitmap(pidl, fallback_index, false);
    // SAFETY: the PIDL is owned here.
    unsafe { CoTaskMemFree(Some(pidl.cast())) };
    bitmap
}

/// Legacy `QueryDockGenericExecutableIconIndex`.
pub fn query_dock_generic_executable_icon_index() -> i32 {
    static INDEX: OnceLock<i32> = OnceLock::new();
    *INDEX.get_or_init(|| {
        let name = wide_z("NeatPane.GenericExecutable.exe");
        let mut info = SHFILEINFOW::default();
        // SAFETY: the file name is NUL-terminated and the info buffer is
        // writable; `SHGFI_USEFILEATTRIBUTES` skips filesystem access.
        let result = unsafe {
            SHGetFileInfoW(
                PCWSTR(name.as_ptr()),
                FILE_ATTRIBUTE_NORMAL,
                Some(&mut info),
                std::mem::size_of::<SHFILEINFOW>() as u32,
                SHGFI_SYSICONINDEX | SHGFI_USEFILEATTRIBUTES,
            )
        };
        if result != 0 {
            info.iIcon
        } else {
            -1
        }
    })
}

/// Legacy `CreateDockWindowProvidedIconBitmap`.
pub fn create_dock_window_provided_icon_bitmap(window: HWND) -> Option<(HBITMAP, SIZE)> {
    if window.0.is_null() || !unsafe { IsWindow(Some(window)) }.as_bool() {
        return None;
    }

    let mut icon: usize = 0;
    for icon_index in [ICON_BIG, ICON_SMALL2, ICON_SMALL] {
        let mut icon_result: usize = 0;
        // SAFETY: the window was validated and the result pointer is writable.
        let sent = unsafe {
            SendMessageTimeoutW(
                window,
                WM_GETICON,
                WPARAM(icon_index as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                80,
                Some(&mut icon_result),
            )
        }
        .0 != 0;
        if sent && icon_result != 0 {
            icon = icon_result;
            break;
        }
    }
    if icon == 0 {
        // SAFETY: class long query on a validated window.
        icon = unsafe { GetClassLongPtrW(window, GCLP_HICON) };
    }
    if icon == 0 {
        // SAFETY: class long query on a validated window.
        icon = unsafe { GetClassLongPtrW(window, GCLP_HICONSM) };
    }
    if icon == 0 {
        return None;
    }
    create_alpha_bitmap_from_icon(
        Some(HICON(icon as *mut core::ffi::c_void)),
        ICON_BITMAP_SIZE,
        ICON_BITMAP_SIZE,
    )
}

/// Legacy `CreateDockWindowIconBitmap`.
pub fn create_dock_window_icon_bitmap(
    window: HWND,
    executable_path: &str,
    app_user_model_id: &str,
) -> Option<(HBITMAP, SIZE)> {
    // Prefer stable high-resolution application identity icons. Some classic
    // Win32 hosts (for example Creo's xtop.exe) expose only the generic
    // executable icon through the Shell, so that result is allowed to fall
    // through to the window-provided icon below.
    if !app_user_model_id.is_empty() {
        let parsing_name = format!("shell:AppsFolder\\{app_user_model_id}");
        if let Some(bitmap) = create_dock_shell_icon_bitmap(&parsing_name, None) {
            return Some(bitmap);
        }
    }

    let mut executable_icon_index = -1i32;
    let executable_bitmap =
        create_dock_shell_icon_bitmap(executable_path, Some(&mut executable_icon_index));
    let generic_executable_icon_index = query_dock_generic_executable_icon_index();
    let executable_icon_is_generic = executable_icon_index >= 0
        && generic_executable_icon_index >= 0
        && executable_icon_index == generic_executable_icon_index;
    if resolve_dock_window_icon_source(
        false,
        executable_bitmap.is_some(),
        executable_icon_is_generic,
        false,
    ) == DockWindowIconSource::Executable
    {
        return executable_bitmap;
    }

    let window_bitmap = create_dock_window_provided_icon_bitmap(window);
    let source = resolve_dock_window_icon_source(
        false,
        executable_bitmap.is_some(),
        executable_icon_is_generic,
        window_bitmap.is_some(),
    );
    if source == DockWindowIconSource::Window {
        if let Some((bitmap, _)) = executable_bitmap {
            // SAFETY: the bitmap is owned here.
            unsafe {
                let _ = DeleteObject(bitmap.into());
            }
        }
        return window_bitmap;
    }
    if let Some((bitmap, _)) = window_bitmap {
        // SAFETY: the bitmap is owned here.
        unsafe {
            let _ = DeleteObject(bitmap.into());
        }
    }
    executable_bitmap
}

/// Legacy `DockWindowMatchesAppIdentity`.
pub fn dock_window_matches_app_identity(window: HWND, identity: &DockAppIdentity) -> bool {
    if window.0.is_null() || !unsafe { IsWindow(Some(window)) }.as_bool() {
        return false;
    }
    // SAFETY: window handle query.
    let window = unsafe { GetAncestor(window, GA_ROOT) };
    let executable_path = query_dock_window_executable_path(window);
    match identity.kind {
        DockAppIdentityKind::Executable => {
            !identity.executable_path.is_empty() && executable_path == identity.executable_path
        }
        DockAppIdentityKind::Applications => {
            !identity.app_user_model_id.is_empty()
                && query_dock_window_app_user_model_id(window) == identity.app_user_model_id
        }
        DockAppIdentityKind::Steam => {
            (!identity.app_user_model_id.is_empty()
                && query_dock_window_app_user_model_id(window) == identity.app_user_model_id)
                || is_dock_path_inside_directory(
                    &executable_path,
                    &identity.steam_install_directory,
                )
        }
        DockAppIdentityKind::None => false,
    }
}

/// Legacy `DockWindowsShareActivationGroup`.
pub fn dock_windows_share_activation_group(first: HWND, second: HWND) -> bool {
    if first.0.is_null()
        || second.0.is_null()
        || !unsafe { IsWindow(Some(first)) }.as_bool()
        || !unsafe { IsWindow(Some(second)) }.as_bool()
    {
        return false;
    }
    // SAFETY: both windows were validated.
    let (first_root, second_root, first_owner, second_owner) = unsafe {
        (
            GetAncestor(first, GA_ROOT),
            GetAncestor(second, GA_ROOT),
            GetAncestor(first, GA_ROOTOWNER),
            GetAncestor(second, GA_ROOTOWNER),
        )
    };
    first_root == second_root
        || first_root == second_owner
        || first_owner == second_root
        || first_owner == second_owner
}

/// Legacy `DockWindowsShareApplicationIdentity`.
pub fn dock_windows_share_application_identity(first: HWND, second: HWND) -> bool {
    if first.0.is_null()
        || second.0.is_null()
        || !unsafe { IsWindow(Some(first)) }.as_bool()
        || !unsafe { IsWindow(Some(second)) }.as_bool()
    {
        return false;
    }
    // SAFETY: both windows were validated.
    let (first, second) = unsafe { (GetAncestor(first, GA_ROOT), GetAncestor(second, GA_ROOT)) };
    if first == second {
        return true;
    }

    let first_app_user_model_id = query_dock_window_app_user_model_id(first);
    let second_app_user_model_id = query_dock_window_app_user_model_id(second);
    if !first_app_user_model_id.is_empty() && !second_app_user_model_id.is_empty() {
        return first_app_user_model_id == second_app_user_model_id;
    }

    let first_executable = query_dock_window_executable_path(first);
    !first_executable.is_empty() && first_executable == query_dock_window_executable_path(second)
}

/// Legacy `IsDockTaskWindow`.
pub fn is_dock_task_window(window: HWND) -> bool {
    if window.0.is_null() {
        return false;
    }
    // SAFETY: window handle queries only.
    if unsafe { GetAncestor(window, GA_ROOT) } != window {
        return false;
    }
    // SAFETY: window state query.
    if !unsafe { IsWindowVisible(window) }.as_bool() && !unsafe { IsIconic(window) }.as_bool() {
        return false;
    }

    let mut class_name = [0u16; 64];
    // SAFETY: the class name buffer is writable.
    let length = unsafe { GetClassNameW(window, &mut class_name) };
    let class_name = String::from_utf16_lossy(&class_name[..length.max(0) as usize]);
    if [
        "Progman",
        "WorkerW",
        "Shell_TrayWnd",
        "Shell_SecondaryTrayWnd",
    ]
    .iter()
    .any(|name| class_name.eq_ignore_ascii_case(name))
    {
        return false;
    }

    // SAFETY: window style queries.
    let extended_style = unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) };
    let has_owner = unsafe { GetWindow(window, GW_OWNER) }.is_ok();
    is_task_window_style_eligible(extended_style, has_owner)
}

/// Legacy `DockRestoreShowCommand`.
pub fn dock_restore_show_command(window: HWND) -> i32 {
    let mut placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // SAFETY: the placement structure is initialized and writable.
    if window.0.is_null() || unsafe { GetWindowPlacement(window, &mut placement) }.is_err() {
        return SW_RESTORE.0;
    }
    resolve_dock_restore_show_command(placement.flags.0, placement.showCmd as i32)
}

/// Legacy `RequestDockWindowMinimize`.
pub fn request_dock_window_minimize(window: HWND) -> bool {
    if window.0.is_null() || !unsafe { IsWindow(Some(window)) }.as_bool() {
        return false;
    }
    // SAFETY: the window was validated.
    let accepted = unsafe { ShowWindowAsync(window, SW_MINIMIZE) }.as_bool();
    if needs_dock_minimize_system_command_fallback(accepted) {
        // SAFETY: default system-command handling for elevated windows.
        unsafe {
            DefWindowProcW(
                window,
                WM_SYSCOMMAND,
                WPARAM(SC_MINIMIZE as usize),
                LPARAM(0),
            );
        }
    }
    accepted || unsafe { IsIconic(window) }.as_bool()
}

/// Legacy `ShouldSkipSynchronousWindowActivation`.
pub fn should_skip_synchronous_window_activation(window: HWND) -> bool {
    if window.0.is_null() || !unsafe { IsWindow(Some(window)) }.as_bool() {
        return true;
    }
    // SAFETY: window handle query.
    let mut root = unsafe { GetAncestor(window, GA_ROOT) };
    if root.0.is_null() {
        root = window;
    }
    // SAFETY: window state query.
    unsafe { IsHungAppWindow(root) }.as_bool()
}

/// Legacy `RequestDockWindowClose`.
pub fn request_dock_window_close(window: HWND) -> bool {
    if window.0.is_null() || !unsafe { IsWindow(Some(window)) }.as_bool() {
        return false;
    }
    // SAFETY: posts a close request to the validated window.
    let accepted = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) }.is_ok();
    if needs_dock_close_system_command_fallback(accepted) {
        // SAFETY: default system-command handling for elevated windows.
        unsafe {
            DefWindowProcW(window, WM_SYSCOMMAND, WPARAM(SC_CLOSE as usize), LPARAM(0));
        }
    }
    accepted || !unsafe { IsWindow(Some(window)) }.as_bool()
}

/// Legacy `DockWindowPreviewIdentityKey`.
pub fn dock_window_preview_identity_key(identity: &DockAppIdentity) -> String {
    match identity.kind {
        DockAppIdentityKind::Executable => {
            if identity.executable_path.is_empty() {
                String::new()
            } else {
                format!("EXE:{}", identity.executable_path)
            }
        }
        DockAppIdentityKind::Applications => {
            if identity.app_user_model_id.is_empty() {
                String::new()
            } else {
                format!("AUMID:{}", identity.app_user_model_id)
            }
        }
        DockAppIdentityKind::Steam => {
            if !identity.steam_app_id.is_empty() {
                format!("STEAM:{}", identity.steam_app_id)
            } else if identity.steam_install_directory.is_empty() {
                String::new()
            } else {
                format!("STEAM_PATH:{}", identity.steam_install_directory)
            }
        }
        DockAppIdentityKind::None => String::new(),
    }
}

/// Legacy `DockWindowPreviewTargetToken`.
pub fn dock_window_preview_target_token(identity_key: &str) -> String {
    identity_key.to_string()
}

/// Legacy `QueryDockWindowPreviewHoverTime`.
pub fn query_dock_window_preview_hover_time() -> u32 {
    let mut hover_time: u32 = DOCK_WINDOW_PREVIEW_HOVER_FALLBACK_MS;
    // SAFETY: `hover_time` is a writable UINT for `SPI_GETMOUSEHOVERTIME`.
    if unsafe {
        SystemParametersInfoW(
            SPI_GETMOUSEHOVERTIME,
            0,
            Some((&mut hover_time as *mut u32).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_err()
    {
        hover_time = DOCK_WINDOW_PREVIEW_HOVER_FALLBACK_MS;
    }
    hover_time.max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_vdf_quoted_values() {
        let text = "\"path\"\t\t\"D:\\\\Steam\\\\Library\"\n\
                    \"path\" \"C:\\\\Games\"\n\
                    \"installdir\" \"Portal 2\"";
        assert_eq!(
            read_dock_vdf_quoted_values(text, "path"),
            vec!["D:\\Steam\\Library".to_string(), "C:\\Games".to_string()]
        );
        assert_eq!(
            read_dock_vdf_quoted_values(text, "installdir"),
            vec!["Portal 2".to_string()]
        );
        assert!(read_dock_vdf_quoted_values(text, "missing").is_empty());
    }

    #[test]
    fn vdf_quoted_values_handle_escapes() {
        let text = "\"path\" \"A\\\\B\"\n\"path\" \"Foo\\\"Bar\"\n\"path\" \"\"";
        assert_eq!(
            read_dock_vdf_quoted_values(text, "path"),
            vec!["A\\B".to_string(), "Foo\"Bar".to_string()]
        );
    }

    #[test]
    fn parses_steam_shortcut_urls() {
        let path = std::env::temp_dir().join(format!(
            "neatpane_dock_platform_{}_{}.url",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        let path_text = path.to_string_lossy().into_owned();

        std::fs::write(&path, "[InternetShortcut]\r\nURL=steam://rungameid/730\r\n").unwrap();
        assert_eq!(parse_dock_steam_app_id(&path_text), "730");

        std::fs::write(&path, "[InternetShortcut]\r\nURL=Steam://Run/440?foo\r\n").unwrap();
        assert_eq!(parse_dock_steam_app_id(&path_text), "440");

        std::fs::write(
            &path,
            "[InternetShortcut]\r\nURL=https://store.steampowered.com/app/730\r\n",
        )
        .unwrap();
        assert_eq!(parse_dock_steam_app_id(&path_text), "");

        std::fs::write(
            &path,
            "[InternetShortcut]\r\nURL=steam://rungameid/730abc\r\n",
        )
        .unwrap();
        assert_eq!(parse_dock_steam_app_id(&path_text), "");

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn detects_paths_inside_directories() {
        assert!(is_dock_path_inside_directory(
            "C:\\Games\\App\\app.exe",
            "C:\\Games\\App"
        ));
        assert!(is_dock_path_inside_directory(
            "C:\\Games\\App",
            "C:\\Games\\"
        ));
        assert!(!is_dock_path_inside_directory(
            "C:\\Games\\App",
            "C:\\Games\\App"
        ));
        assert!(!is_dock_path_inside_directory(
            "C:\\Games\\AppX",
            "C:\\Games\\App"
        ));
        assert!(!is_dock_path_inside_directory("", "C:\\Games"));
        assert!(!is_dock_path_inside_directory("C:\\Games", ""));
    }

    #[test]
    fn normalizes_executable_paths() {
        assert_eq!(
            normalize_dock_executable_path("\"C:/Windows/System32/../System32/NOTEPAD.EXE\""),
            "C:\\WINDOWS\\SYSTEM32\\NOTEPAD.EXE"
        );
    }

    #[test]
    fn builds_preview_identity_keys() {
        let mut identity = DockAppIdentity {
            kind: DockAppIdentityKind::Executable,
            executable_path: "C:\\APP\\APP.EXE".to_string(),
            ..Default::default()
        };
        assert_eq!(
            dock_window_preview_identity_key(&identity),
            "EXE:C:\\APP\\APP.EXE"
        );
        assert_eq!(
            dock_window_preview_target_token(&dock_window_preview_identity_key(&identity)),
            "EXE:C:\\APP\\APP.EXE"
        );

        identity.kind = DockAppIdentityKind::Applications;
        identity.app_user_model_id = "MICROSOFT.WINDOWS.NOTEPAD_8WEKYB3D8BBWE!APP".to_string();
        assert_eq!(
            dock_window_preview_identity_key(&identity),
            "AUMID:MICROSOFT.WINDOWS.NOTEPAD_8WEKYB3D8BBWE!APP"
        );

        identity.kind = DockAppIdentityKind::Steam;
        identity.steam_app_id = "730".to_string();
        assert_eq!(dock_window_preview_identity_key(&identity), "STEAM:730");
        identity.steam_app_id.clear();
        identity.steam_install_directory = "D:\\STEAM\\COMMON\\CS2".to_string();
        assert_eq!(
            dock_window_preview_identity_key(&identity),
            "STEAM_PATH:D:\\STEAM\\COMMON\\CS2"
        );

        identity.kind = DockAppIdentityKind::None;
        assert_eq!(dock_window_preview_identity_key(&identity), "");
        assert_eq!(dock_window_preview_target_token(""), "");
    }
}
