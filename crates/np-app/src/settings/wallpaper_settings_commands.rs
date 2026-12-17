//! Port of the wallpaper / store / rotation WebView2 commands from the
//! legacy `src/settings_window.cpp` (`RegisterWebCommands` around the
//! wallpaper suite) plus the deferred folder pickers and rotation helpers.

use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;

use windows::core::{BOOL, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HWND, LPARAM, WPARAM};
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesExW, GetFileExInfoStandard, WIN32_FILE_ATTRIBUTE_DATA,
};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
    TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    REG_VALUE_TYPE,
};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId, Sleep};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, IShellItem, ShellExecuteW, FOF_ALLOWUNDO,
    FOF_NOCONFIRMATION, FOF_NOERRORUI, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST,
    FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FO_DELETE, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, PostMessageW, SetForegroundWindow, SetTimer, ShowWindow, SW_RESTORE,
    SW_SHOW, SW_SHOWNORMAL, WM_APP,
};

use crate::constants::ROTATION_APPLY_MESSAGE;
use crate::data_paths::{get_data_directory_path, get_data_file_path};
use crate::json_value::JsonValue;
use crate::l10n;
use crate::settings::web_settings_commands::{
    bool_str, format_g6, json_str, local_read_version_text,
};
use crate::settings_window::SettingsWindow;
use crate::shell_file_operation_worker::{
    ShellFileOperationRequest, ShellFileOperationStep, ShellFileOperationWorker,
};
use crate::utils::{write_diagnostic_log_entry, DiagnosticLogLevel};
use crate::wallpaper::local_folder_wallpaper_source::LocalFolderWallpaperSource;
use crate::wallpaper::set_desktop_wallpaper::{
    get_system_desktop_wallpaper, set_system_desktop_wallpaper,
};
use crate::wallpaper::online_wallpaper_sources::{
    begin_wallhaven_enrichment, detail_event_json, download_direct, enrich_wallhaven_uploaders,
    is_direct_store_id, meta_json, query_page, result_event_json, OnlineConfig, OnlineQuery,
};
use crate::wallpaper::sucrose_store_wallpaper_source::SucroseStoreWallpaperSource;
use crate::wallpaper::thumbnail_cache_service::{
    compute_thumbnail_cache_key, get_default_thumbnail_cache_directory, ThumbnailCacheService,
};
use crate::wallpaper::video_wallpaper_player::DynamicWallpaperManager;
use crate::wallpaper::wallpaper_engine_source::WallpaperEngineSource;
use crate::wallpaper::wallpaper_folder_settings::{
    wallpaper_folder_settings_default_file_name, wallpaper_folder_settings_load,
    wallpaper_folder_settings_save, WallpaperFolderConfig,
};
use crate::wallpaper::wallpaper_playback_settings::{
    normalize_fps_limit, wallpaper_playback_settings_default_file_name,
    wallpaper_playback_settings_load, wallpaper_playback_settings_save,
    WallpaperPlaybackSettings,
};
use crate::wallpaper::wallpaper_rotator::{
    RotationCandidate, RotationDeliverFn, WallpaperRotationSettings, WallpaperRotator,
};
use crate::wallpaper::wallpaper_source::{IWallpaperSource, WallpaperItem, WallpaperKind};
use crate::wallpaper::web_wallpaper_host::{
    current_web_wallpaper, is_web_wallpaper_playing, start_web_wallpaper, stop_web_wallpaper,
};

/// Legacy `kFolderPickerTimerId`.
pub(crate) const SETTINGS_FOLDER_PICKER_TIMER_ID: usize = 3;
/// Legacy `kSteamPickerTimerId`.
pub(crate) const SETTINGS_STEAM_PICKER_TIMER_ID: usize = 4;
/// 多选壁纸文件对话框定时器。
pub(crate) const SETTINGS_FILE_PICKER_TIMER_ID: usize = 5;
/// Settings-window message carrying a `(event, payload)` pair produced on a
/// background thread; the window procedure forwards it to the WebView on the
/// UI thread (legacy `WebSettingsBridge::PostEvent` cross-thread path).
pub(crate) const SETTINGS_EVENT_POST_MESSAGE: u32 = WM_APP + 0x40;

/// One queued WebView event, freed by the settings window procedure.
pub(crate) struct SettingsEventPacket {
    pub(crate) name: String,
    pub(crate) json: String,
}

/// Posts a WebView event through the settings window's message queue so the
/// WebView dispatch always happens on the UI thread.
pub(crate) fn post_settings_event(hwnd: HWND, name: &str, json: String) {
    if hwnd.0.is_null() {
        return;
    }
    let packet = Box::into_raw(Box::new(SettingsEventPacket {
        name: name.to_owned(),
        json,
    }));
    // SAFETY: the packet is owned by the window procedure after a successful
    // post and freed here when posting fails.
    let posted = unsafe {
        PostMessageW(
            Some(hwnd),
            SETTINGS_EVENT_POST_MESSAGE,
            WPARAM(packet as usize),
            LPARAM(0),
        )
    };
    if posted.is_err() {
        // SAFETY: posting failed, so the allocation was never handed over.
        unsafe { drop(Box::from_raw(packet)) };
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn lower_extension(path: &str) -> String {
    Path::new(path)
        .extension()
        .map(|extension| extension.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

fn is_image_extension(extension: &str) -> bool {
    matches!(extension, "jpg" | "jpeg" | "png" | "bmp" | "webp")
}

/// Clears the persisted `active` flag without forgetting the wallpaper path.
///
/// `wallpaper.state` and the library's "使用中" marker both key off this flag;
/// leaving it set after `wallpaper.stop` (or after switching to a still image)
/// kept the stopped video reported as playing and made a restart resurrect it.
fn deactivate_video_playback() {
    let path = get_data_file_path(wallpaper_playback_settings_default_file_name());
    let mut playback = WallpaperPlaybackSettings::default();
    if !wallpaper_playback_settings_load(&path.to_string_lossy(), &mut playback) {
        return;
    }
    if !playback.active {
        return;
    }
    playback.active = false;
    let _ = wallpaper_playback_settings_save(&path.to_string_lossy(), &playback);
}

fn file_modified_time(path: &str) -> i64 {
    let path_wide = wide(path);
    let mut data = WIN32_FILE_ATTRIBUTE_DATA::default();
    // SAFETY: the path is NUL-terminated and the struct is plain data.
    let read = unsafe {
        GetFileAttributesExW(
            PCWSTR(path_wide.as_ptr()),
            GetFileExInfoStandard,
            &mut data as *mut _ as *mut c_void,
        )
    };
    if read.is_err() {
        return 0;
    }
    ((i64::from(data.ftLastWriteTime.dwHighDateTime)) << 32)
        | i64::from(data.ftLastWriteTime.dwLowDateTime)
}

fn shell_execute(operation: &str, file: &str, parameters: Option<&str>, directory: Option<&str>) {
    let operation = wide(operation);
    let file = wide(file);
    let parameters = parameters.map(wide);
    let directory = directory.map(wide);
    let parameters_ptr = parameters
        .as_ref()
        .map_or(PCWSTR::null(), |value| PCWSTR(value.as_ptr()));
    let directory_ptr = directory
        .as_ref()
        .map_or(PCWSTR::null(), |value| PCWSTR(value.as_ptr()));
    // SAFETY: all wide strings outlive the call.
    unsafe {
        ShellExecuteW(
            None,
            PCWSTR(operation.as_ptr()),
            PCWSTR(file.as_ptr()),
            parameters_ptr,
            directory_ptr,
            SW_SHOWNORMAL,
        );
    }
}

fn reveal_in_explorer(path: &str) {
    let parameters = format!("/select,\"{path}\"");
    shell_execute("open", "C:\\Windows\\explorer.exe", Some(&parameters), None);
}

fn process_running(exe_name: &str) -> bool {
    // SAFETY: the snapshot handle is closed before returning.
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return false;
    };
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = false;
    // SAFETY: `entry` is writable and sized as required.
    if unsafe { Process32FirstW(snapshot, &mut entry) }.is_ok() {
        loop {
            let length = entry
                .szExeFile
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(entry.szExeFile.len());
            if String::from_utf16_lossy(&entry.szExeFile[..length])
                .eq_ignore_ascii_case(exe_name)
            {
                found = true;
                break;
            }
            // SAFETY: `entry` is writable and sized as required.
            if unsafe { Process32NextW(snapshot, &mut entry) }.is_err() {
                break;
            }
        }
    }
    // SAFETY: the handle came from `CreateToolhelp32Snapshot`.
    let _ = unsafe { CloseHandle(snapshot) };
    found
}

fn we_process_ids() -> Vec<u32> {
    let mut pids = Vec::new();
    // SAFETY: the snapshot handle is closed before returning.
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return pids;
    };
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: `entry` is writable and sized as required.
    if unsafe { Process32FirstW(snapshot, &mut entry) }.is_ok() {
        loop {
            let length = entry
                .szExeFile
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..length]);
            if name.eq_ignore_ascii_case("wallpaper64.exe")
                || name.eq_ignore_ascii_case("wallpaper32.exe")
            {
                pids.push(entry.th32ProcessID);
            }
            // SAFETY: `entry` is writable and sized as required.
            if unsafe { Process32NextW(snapshot, &mut entry) }.is_err() {
                break;
            }
        }
    }
    // SAFETY: the handle came from `CreateToolhelp32Snapshot`.
    let _ = unsafe { CloseHandle(snapshot) };
    pids
}

struct WeWindowSearch {
    pids: Vec<u32>,
    titled: HWND,
    visible: HWND,
}

unsafe extern "system" fn find_we_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: the caller passes a live `WeWindowSearch` pointer.
    let search = unsafe { &mut *(lparam.0 as *mut WeWindowSearch) };
    let mut pid = 0u32;
    // SAFETY: `pid` is writable.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if !search.pids.contains(&pid) {
        return BOOL(1);
    }
    let mut title = [0u16; 128];
    // SAFETY: the buffer is writable and NUL-terminated after the call.
    let length = unsafe { GetWindowTextW(hwnd, &mut title) };
    if length > 0 && String::from_utf16_lossy(&title[..length as usize]).contains("Wallpaper Engine")
    {
        search.titled = hwnd;
        return BOOL(0);
    }
    if search.visible.0.is_null()
        && unsafe { IsWindowVisible(hwnd) }.as_bool()
        && unsafe { GetWindowTextLengthW(hwnd) } > 0
    {
        search.visible = hwnd;
    }
    BOOL(1)
}

fn find_we_window() -> HWND {
    let pids = we_process_ids();
    if pids.is_empty() {
        return HWND::default();
    }
    let mut search = WeWindowSearch {
        pids,
        titled: HWND::default(),
        visible: HWND::default(),
    };
    // SAFETY: the callback only touches the search struct for the duration
    // of the enumeration.
    let _ = unsafe {
        EnumWindows(
            Some(find_we_window_proc),
            LPARAM((&mut search as *mut WeWindowSearch) as isize),
        )
    };
    if !search.titled.0.is_null() {
        search.titled
    } else {
        search.visible
    }
}

fn raise_window(hwnd: HWND) {
    // SAFETY: plain window operations on a window found by enumeration.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        } else {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        let target = GetWindowThreadProcessId(hwnd, None);
        let current = GetCurrentThreadId();
        let _ = AttachThreadInput(current, target, true);
        let _ = SetForegroundWindow(hwnd);
        let _ = AttachThreadInput(current, target, false);
    }
}

struct SteamWindowSearch {
    found: bool,
}

unsafe extern "system" fn find_steam_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: the caller passes a live `SteamWindowSearch` pointer.
    let search = unsafe { &mut *(lparam.0 as *mut SteamWindowSearch) };
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return BOOL(1);
    }
    let mut title = [0u16; 128];
    // SAFETY: the buffer is writable and NUL-terminated after the call.
    let length = unsafe { GetWindowTextW(hwnd, &mut title) };
    if length > 0 && String::from_utf16_lossy(&title[..length as usize]).contains("Steam") {
        search.found = true;
        return BOOL(0);
    }
    BOOL(1)
}

fn steam_window_ready() -> bool {
    let mut search = SteamWindowSearch { found: false };
    // SAFETY: the callback only touches the search struct for the duration
    // of the enumeration.
    let _ = unsafe {
        EnumWindows(
            Some(find_steam_window_proc),
            LPARAM((&mut search as *mut SteamWindowSearch) as isize),
        )
    };
    search.found
}

fn read_registry_string(sub_key: &str, value_name: &str) -> String {
    let sub_key = wide(sub_key);
    let mut key = HKEY::default();
    // SAFETY: both names are NUL-terminated and `key` receives the handle.
    if unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub_key.as_ptr()),
            None,
            KEY_READ,
            &mut key,
        )
    } != ERROR_SUCCESS
    {
        return String::new();
    }
    let value_name = wide(value_name);
    let mut value_type = REG_VALUE_TYPE::default();
    let mut size = 0u32;
    // SAFETY: all out-pointers are writable.
    let query = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(value_name.as_ptr()),
            None,
            Some(&mut value_type),
            None,
            Some(&mut size),
        )
    };
    if query != ERROR_SUCCESS || size == 0 {
        // SAFETY: `key` was opened above and is closed exactly once here.
        let _ = unsafe { RegCloseKey(key) };
        return String::new();
    }
    let mut buffer = vec![0u8; size as usize];
    // SAFETY: the buffer is exactly `size` bytes.
    let query = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(value_name.as_ptr()),
            None,
            Some(&mut value_type),
            Some(buffer.as_mut_ptr()),
            Some(&mut size),
        )
    };
    // SAFETY: `key` was opened above and is closed exactly once here.
    let _ = unsafe { RegCloseKey(key) };
    if query != ERROR_SUCCESS {
        return String::new();
    }
    let units: Vec<u16> = buffer
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    let length = units.iter().position(|&unit| unit == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..length])
}

fn read_custom_steam_path() -> String {
    let path = get_data_file_path("steam_path.txt");
    let Ok(bytes) = std::fs::read(&path) else {
        return String::new();
    };
    String::from_utf8_lossy(&bytes)
        .trim_end_matches(['\n', '\r'])
        .to_string()
}

fn try_find_we_root_from_steam_dir(steam_dir: &str) -> String {
    let mut dir = Path::new(steam_dir).to_path_buf();
    let ends_with_case = |path: &Path, suffix: &str| {
        path.to_string_lossy()
            .to_lowercase()
            .ends_with(&suffix.to_lowercase())
    };
    while !dir.as_os_str().is_empty() {
        if ends_with_case(&dir, "\\common") || ends_with_case(&dir, "\\steamapps") {
            match dir.parent() {
                Some(parent) => dir = parent.to_path_buf(),
                None => break,
            }
        } else {
            break;
        }
    }
    let we = dir.join("steamapps").join("common").join("wallpaper_engine");
    if we.join("wallpaper64.exe").exists() || we.join("wallpaper32.exe").exists() {
        return we.to_string_lossy().into_owned();
    }
    let vdf = dir.join("steamapps").join("libraryfolders.vdf");
    if let Ok(content) = std::fs::read(&vdf) {
        let content = String::from_utf8_lossy(&content);
        let mut rest = content.as_ref();
        while let Some(found) = rest.find("\"path\"") {
            rest = &rest[found + 6..];
            let Some(start_quote) = rest.find('"') else {
                break;
            };
            rest = &rest[start_quote + 1..];
            let Some(end_quote) = rest.find('"') else {
                break;
            };
            let raw_library = &rest[..end_quote];
            rest = &rest[end_quote + 1..];
            // VDF escaping: double backslash / double slash -> single
            // backslash.
            let mut library = String::with_capacity(raw_library.len());
            let mut chars = raw_library.chars().peekable();
            while let Some(character) = chars.next() {
                let doubled = (character == '\\' && chars.peek() == Some(&'\\'))
                    || (character == '/' && chars.peek() == Some(&'/'));
                if doubled {
                    chars.next();
                    library.push('\\');
                } else {
                    library.push(character);
                }
            }
            let we_lib = Path::new(&library)
                .join("steamapps")
                .join("common")
                .join("wallpaper_engine");
            if we_lib.join("wallpaper64.exe").exists() || we_lib.join("wallpaper32.exe").exists() {
                return we_lib.to_string_lossy().into_owned();
            }
        }
    }
    String::new()
}

fn launch_wallpaper_engine_thread(
    exe: String,
    root: String,
    steam_running: bool,
    we_running: bool,
    closing: Arc<AtomicBool>,
) {
    // Wallpaper Engine already running: bring its main window forward.
    if we_running {
        for _ in 0..10 {
            if closing.load(Ordering::SeqCst) {
                return;
            }
            let hwnd = find_we_window();
            if !hwnd.0.is_null() {
                raise_window(hwnd);
                write_diagnostic_log_entry(
                    "[webui] WE window raised (was running)",
                    DiagnosticLogLevel::Info,
                );
                return;
            }
            // SAFETY: plain sleep.
            unsafe { Sleep(1000) };
        }
        write_diagnostic_log_entry(
            "[webui] WE window not found (was running)",
            DiagnosticLogLevel::Warning,
        );
        return;
    }

    if !steam_running {
        // Steam is not running: start it first (WE needs the Steam runtime).
        let mut steam_exe = read_registry_string("Software\\Valve\\Steam", "SteamExePath");
        if steam_exe.is_empty() {
            let mut dir = read_registry_string("Software\\Valve\\Steam", "SteamPath");
            dir = dir.replace('/', "\\");
            while dir.ends_with('\\') {
                dir.pop();
            }
            if !dir.is_empty() {
                steam_exe = format!("{dir}\\steam.exe");
            }
        }
        if !steam_exe.is_empty() && Path::new(&steam_exe).exists() {
            shell_execute("open", &steam_exe, None, None);
        }
        let mut steam_ready = false;
        for _ in 0..45 {
            if closing.load(Ordering::SeqCst) {
                return;
            }
            // SAFETY: plain sleep.
            unsafe { Sleep(1000) };
            if !process_running("steam.exe") {
                continue;
            }
            if steam_window_ready() {
                steam_ready = true;
                break;
            }
        }
        write_diagnostic_log_entry(
            &format!(
                "[webui] steam ready: {}",
                if steam_ready { "yes" } else { "timeout" }
            ),
            DiagnosticLogLevel::Info,
        );
    }

    shell_execute("open", &exe, None, Some(&root));
    write_diagnostic_log_entry(
        &format!(
            "[webui] launch WE: {exe} (steam pre-started: {})",
            if steam_running { "no-need" } else { "yes" }
        ),
        DiagnosticLogLevel::Info,
    );
    for _ in 0..20 {
        if closing.load(Ordering::SeqCst) {
            return;
        }
        let hwnd = find_we_window();
        if !hwnd.0.is_null() {
            // SAFETY: plain sleep.
            unsafe { Sleep(500) };
            raise_window(hwnd);
            write_diagnostic_log_entry(
                "[webui] WE window raised (cold start)",
                DiagnosticLogLevel::Info,
            );
            return;
        }
        // SAFETY: plain sleep.
        unsafe { Sleep(1000) };
    }
    write_diagnostic_log_entry(
        "[webui] WE window not found (cold start)",
        DiagnosticLogLevel::Warning,
    );
}

fn collect_add_candidate(candidates: &mut Vec<RotationCandidate>, path: &str, title: &str) {
    if path.is_empty() || !Path::new(path).is_file() {
        return;
    }
    let extension = lower_extension(path);
    let is_video = matches!(extension.as_str(), "mp4" | "webm" | "mkv" | "gif");
    let is_image = is_image_extension(&extension);
    let is_html = extension == "html";
    if !is_video && !is_image && !is_html {
        return;
    }
    candidates.push(RotationCandidate {
        path: path.to_owned(),
        title: title.to_owned(),
    });
}

impl SettingsWindow {
    /// Legacy `SettingsWindow::RegisterWebCommands` wallpaper/store/rotation
    /// part. Called before the general settings commands are registered.
    pub(crate) fn register_wallpaper_web_commands(&mut self) {
        if self.web_ui_.is_none() {
            return;
        }
        // The store source is created once on the UI thread; background
        // threads only use the shared `Arc`.
        self.ensure_store_source();
        let this = self as *mut SettingsWindow;
        let Some(ui) = self.web_ui_.as_ref() else {
            return;
        };

        // ── ui.classic / ui.web ────────────────────────────────────────
        ui.register_command(
            "ui.classic",
            Box::new(move |_args| {
                write_diagnostic_log_entry(
                    "[settings] classic UI disabled (all settings migrated to web)",
                    DiagnosticLogLevel::Info,
                );
                "{\"ok\":false,\"error\":\"classic disabled\"}".to_owned()
            }),
        );
        ui.register_command(
            "ui.web",
            Box::new(move |_args| {
                let settings = unsafe { &mut *this };
                if let Some(web_ui) = settings.web_ui_.as_mut() {
                    web_ui.set_visible(true);
                }
                write_diagnostic_log_entry(
                    "[settings] switch to web (Fluent)",
                    DiagnosticLogLevel::Info,
                );
                "{}".to_owned()
            }),
        );

        // ── host.info ─────────────────────────────────────────────────
        ui.register_command(
            "host.info",
            Box::new(move |_args| {
                let settings = unsafe { &*this };
                let mut languages = String::new();
                for language in l10n::available_languages() {
                    if !languages.is_empty() {
                        languages.push(',');
                    }
                    languages.push_str(&format!(
                        "{{\"code\":{},\"name\":{}}}",
                        json_str(&language.code),
                        json_str(&language.display_name)
                    ));
                }
                let dark = crate::ui_theme::current_theme_mode() == crate::ui_theme::ThemeMode::Dark;
                format!(
                    "{{\"version\":{},\"languages\":[{}],\"language\":{},\"dark\":{}}}",
                    json_str(&local_read_version_text()),
                    languages,
                    json_str(&settings.general_settings_.language),
                    bool_str(dark)
                )
            }),
        );

        // ── wallpaper.list ────────────────────────────────────────────
        ui.register_command(
            "wallpaper.list",
            Box::new(move |args| {
                let settings = unsafe { &mut *this };
                let mut source = "local".to_owned();
                if let Some(value) = args.find("source") {
                    if value.is_string() {
                        source = value.string.clone();
                    }
                }
                let we = source == "we";
                let mut offset = 0i32;
                let mut limit = 60i32;
                if let Some(value) = args.find("offset") {
                    if value.is_number() {
                        offset = (value.number as i32).max(0);
                    }
                }
                if let Some(value) = args.find("limit") {
                    if value.is_number() {
                        limit = (value.number as i32).clamp(1, 200);
                    }
                }
                if source == "store" {
                    return settings.handle_store_list(args);
                }

                let (target_items, running, triggered) = if we {
                    (
                        settings.wallpaper_items_we_.clone(),
                        settings.web_scan_running_we_.clone(),
                        settings.web_scan_triggered_we_.clone(),
                    )
                } else {
                    (
                        settings.wallpaper_items_.clone(),
                        settings.web_scan_running_local_.clone(),
                        settings.web_scan_triggered_local_.clone(),
                    )
                };

                let snapshot = target_items
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .clone();
                if snapshot.is_empty()
                    && !running.load(Ordering::SeqCst)
                    && !triggered.load(Ordering::SeqCst)
                {
                    if !we {
                        settings.ensure_wallpaper_folders_loaded();
                    }
                    running.store(true, Ordering::SeqCst);
                    triggered.store(true, Ordering::SeqCst);
                    if let Some(handle) = settings.wallpaper_scan_thread_.take() {
                        let _ = handle.join();
                    }
                    let folders = settings.wallpaper_folders_.clone();
                    let closing = settings.settings_closing_.clone();
                    let items_sink = target_items.clone();
                    let running_flag = running.clone();
                    let hwnd_raw = settings.hwnd_.0 as isize;
                    settings.wallpaper_scan_thread_ = Some(thread::spawn(move || {
                        if closing.load(Ordering::SeqCst) {
                            return;
                        }
                        let items = if we {
                            let mut source = WallpaperEngineSource;
                            source.scan()
                        } else {
                            let mut source = LocalFolderWallpaperSource::new(&folders);
                            source.scan()
                        };
                        if closing.load(Ordering::SeqCst) {
                            return;
                        }
                        write_diagnostic_log_entry(
                            &format!(
                                "[webui] scan finished ({}), items={}",
                                if we { "we" } else { "local" },
                                items.len()
                            ),
                            DiagnosticLogLevel::Info,
                        );
                        *items_sink
                            .lock()
                            .unwrap_or_else(|error| error.into_inner()) = items;
                        running_flag.store(false, Ordering::SeqCst);
                        let hwnd = HWND(hwnd_raw as *mut c_void);
                        post_settings_event(
                            hwnd,
                            "scan.done",
                            if we {
                                "{\"source\":\"we\"}".to_owned()
                            } else {
                                "{\"source\":\"local\"}".to_owned()
                            },
                        );
                    }));
                }

                let mut search_filter = String::new();
                if let Some(value) = args.find("search") {
                    if value.is_string() {
                        search_filter = value.string.to_ascii_lowercase();
                    }
                }
                let mut filtered: Vec<(i32, &WallpaperItem)> =
                    Vec::with_capacity(snapshot.len());
                for (index, item) in snapshot.iter().enumerate() {
                    if search_filter.is_empty()
                        || item.title.to_ascii_lowercase().contains(&search_filter)
                    {
                        filtered.push((index as i32, item));
                    }
                }

                let total = filtered.len() as i32;
                let from = offset.min(total);
                let to = (from + limit).min(total);
                let mut items_json = String::new();
                for (index, item) in &filtered[from as usize..to as usize] {
                    if !items_json.is_empty() {
                        items_json.push(',');
                    }
                    items_json.push_str(&format!(
                        "{{\"index\":{},\"title\":{},\"path\":{},\"source\":{},\"isVideo\":{},\"needsEngine\":{}}}",
                        index,
                        json_str(&item.title),
                        json_str(&item.path),
                        json_str(&item.source_id),
                        bool_str(item.is_video),
                        bool_str(item.requires_engine())
                    ));
                }
                format!(
                    "{{\"items\":[{}],\"count\":{},\"offset\":{},\"scanning\":{},\"hasFolders\":{},\"loaded\":{}}}",
                    items_json,
                    total,
                    from,
                    bool_str(running.load(Ordering::SeqCst)),
                    bool_str(
                        !settings.wallpaper_folders_.folders.is_empty()
                            || !settings.wallpaper_folders_.files.is_empty()
                    ),
                    bool_str(total > 0)
                )
            }),
        );

        // ── wallpaper.thumb ───────────────────────────────────────────
        ui.register_command(
            "wallpaper.thumb",
            Box::new(move |args| {
                let settings = unsafe { &mut *this };
                let mut index = -1i32;
                if let Some(value) = args.find("index") {
                    if value.is_number() {
                        index = value.number as i32;
                    }
                }
                let mut source = "local".to_owned();
                if let Some(value) = args.find("source") {
                    if value.is_string() {
                        source = value.string.clone();
                    }
                }
                let we = source == "we";
                let item = {
                    let items = if we {
                        settings.wallpaper_items_we_.clone()
                    } else {
                        settings.wallpaper_items_.clone()
                    };
                    let items = items.lock().unwrap_or_else(|error| error.into_inner());
                    if index < 0 || index as usize >= items.len() {
                        return "{\"thumb\":\"\"}".to_owned();
                    }
                    items[index as usize].clone()
                };
                if settings.wallpaper_thumb_cache_.is_none() {
                    settings.wallpaper_thumb_cache_ = Some(ThumbnailCacheService::new(
                        get_default_thumbnail_cache_directory(),
                    ));
                }
                let source_path = if item.preview_path.is_empty() {
                    item.path.clone()
                } else {
                    item.preview_path.clone()
                };
                if source_path.is_empty() {
                    return "{\"thumb\":\"\"}".to_owned();
                }
                let mtime = file_modified_time(&source_path);
                let key = compute_thumbnail_cache_key(&source_path, mtime);
                let mut png = Vec::new();
                let Some(cache) = settings.wallpaper_thumb_cache_.as_ref() else {
                    return "{\"thumb\":\"\"}".to_owned();
                };
                if !cache.get_or_build(&source_path, 320, &mut png) {
                    return "{\"thumb\":\"\"}".to_owned();
                }
                format!("{{\"thumb\":\"https://tidy.thumbs/{key}.png\"}}")
            }),
        );

        // ── wallpaper.folder ──────────────────────────────────────────
        ui.register_command(
            "wallpaper.folder",
            Box::new(move |args| {
                let settings = unsafe { &mut *this };
                settings.ensure_wallpaper_folders_loaded();
                settings.folder_picker_replace_ = args
                    .find("replace")
                    .is_some_and(|value| value.is_boolean() && value.boolean);
                settings.folder_picker_requested_ = true;
                // SAFETY: plain timer on the settings window.
                unsafe {
                    SetTimer(
                        Some(settings.hwnd_),
                        SETTINGS_FOLDER_PICKER_TIMER_ID,
                        1,
                        None,
                    );
                }
                "{\"ok\":true}".to_owned()
            }),
        );

        // ── wallpaper.file ────────────────────────────────────────────
        ui.register_command(
            "wallpaper.file",
            Box::new(move |_args| {
                let settings = unsafe { &mut *this };
                settings.ensure_wallpaper_folders_loaded();
                settings.file_picker_requested_ = true;
                // SAFETY: plain timer on the settings window.
                unsafe {
                    SetTimer(
                        Some(settings.hwnd_),
                        SETTINGS_FILE_PICKER_TIMER_ID,
                        1,
                        None,
                    );
                }
                "{\"ok\":true}".to_owned()
            }),
        );

        // ── wallpaper.folders ─────────────────────────────────────────
        ui.register_command(
            "wallpaper.folders",
            Box::new(move |_args| {
                let settings = unsafe { &mut *this };
                settings.ensure_wallpaper_folders_loaded();
                let mut folders = String::new();
                for folder in &settings.wallpaper_folders_.folders {
                    if !folders.is_empty() {
                        folders.push(',');
                    }
                    folders.push_str(&format!("{{\"path\":{}}}", json_str(&folder.path)));
                }
                let mut files = String::new();
                for file in &settings.wallpaper_folders_.files {
                    if !files.is_empty() {
                        files.push(',');
                    }
                    files.push_str(&json_str(file));
                }
                format!("{{\"folders\":[{folders}],\"files\":[{files}]}}")
            }),
        );

        // ── wallpaper.removeFile ──────────────────────────────────────
        ui.register_command(
            "wallpaper.removeFile",
            Box::new(move |args| {
                let Some(path) = args.find("path") else {
                    return json_str("missing path");
                };
                if !path.is_string() {
                    return json_str("missing path");
                }
                let settings = unsafe { &mut *this };
                settings.ensure_wallpaper_folders_loaded();
                let target = path.string.clone();
                settings
                    .wallpaper_folders_
                    .files
                    .retain(|file| file != &target);
                let path = get_data_file_path(wallpaper_folder_settings_default_file_name());
                wallpaper_folder_settings_save(
                    &path.to_string_lossy(),
                    &settings.wallpaper_folders_,
                );
                settings
                    .wallpaper_items_
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .clear();
                settings
                    .web_scan_triggered_local_
                    .store(false, Ordering::SeqCst);
                "{}".to_owned()
            }),
        );

        // ── wallpaper.removeFolder ────────────────────────────────────
        ui.register_command(
            "wallpaper.removeFolder",
            Box::new(move |args| {
                let Some(path) = args.find("path") else {
                    return json_str("missing path");
                };
                if !path.is_string() {
                    return json_str("missing path");
                }
                let settings = unsafe { &mut *this };
                settings.ensure_wallpaper_folders_loaded();
                let target = path.string.clone();
                settings
                    .wallpaper_folders_
                    .folders
                    .retain(|folder| folder.path != target);
                let path = get_data_file_path(wallpaper_folder_settings_default_file_name());
                wallpaper_folder_settings_save(
                    &path.to_string_lossy(),
                    &settings.wallpaper_folders_,
                );
                settings
                    .wallpaper_items_
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .clear();
                settings
                    .web_scan_triggered_local_
                    .store(false, Ordering::SeqCst);
                "{}".to_owned()
            }),
        );

        // ── wallpaper.rescanLocal ─────────────────────────────────────
        ui.register_command(
            "wallpaper.rescanLocal",
            Box::new(move |_args| {
                let settings = unsafe { &mut *this };
                if settings.web_scan_running_local_.load(Ordering::SeqCst) {
                    return "{}".to_owned();
                }
                settings.ensure_wallpaper_folders_loaded();
                settings
                    .wallpaper_items_
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .clear();
                settings
                    .web_scan_running_local_
                    .store(true, Ordering::SeqCst);
                settings
                    .web_scan_triggered_local_
                    .store(true, Ordering::SeqCst);
                if let Some(handle) = settings.wallpaper_scan_thread_.take() {
                    let _ = handle.join();
                }
                let folders = settings.wallpaper_folders_.clone();
                let closing = settings.settings_closing_.clone();
                let items_sink = settings.wallpaper_items_.clone();
                let running_flag = settings.web_scan_running_local_.clone();
                let hwnd_raw = settings.hwnd_.0 as isize;
                settings.wallpaper_scan_thread_ = Some(thread::spawn(move || {
                    if closing.load(Ordering::SeqCst) {
                        running_flag.store(false, Ordering::SeqCst);
                        return;
                    }
                    let mut source = LocalFolderWallpaperSource::new(&folders);
                    let items = source.scan();
                    if closing.load(Ordering::SeqCst) {
                        running_flag.store(false, Ordering::SeqCst);
                        return;
                    }
                    write_diagnostic_log_entry(
                        &format!("[webui] scan finished (local), items={}", items.len()),
                        DiagnosticLogLevel::Info,
                    );
                    *items_sink
                        .lock()
                        .unwrap_or_else(|error| error.into_inner()) = items;
                    running_flag.store(false, Ordering::SeqCst);
                    let hwnd = HWND(hwnd_raw as *mut c_void);
                    post_settings_event(hwnd, "scan.done", "{\"source\":\"local\"}".to_owned());
                }));
                "{}".to_owned()
            }),
        );

        // ── wallpaper.deleteFile ──────────────────────────────────────
        ui.register_command(
            "wallpaper.deleteFile",
            Box::new(move |args| {
                let Some(path) = args.find("path") else {
                    return format!("{{\"error\":{}}}", json_str("缺少文件路径"));
                };
                if !path.is_string() {
                    return format!("{{\"error\":{}}}", json_str("缺少文件路径"));
                }
                let settings = unsafe { &mut *this };
                settings.ensure_wallpaper_folders_loaded();
                let target = path.string.clone();
                let canonical = std::fs::canonicalize(&target)
                    .unwrap_or_else(|_| std::path::PathBuf::from(&target));
                let in_folder = settings.wallpaper_folders_.folders.iter().any(|folder| {
                    let root = std::fs::canonicalize(&folder.path)
                        .unwrap_or_else(|_| std::path::PathBuf::from(&folder.path));
                    canonical.starts_with(&root)
                });
                let listed_file = settings.wallpaper_folders_.files.iter().any(|file| {
                    let candidate = std::fs::canonicalize(file)
                        .unwrap_or_else(|_| std::path::PathBuf::from(file));
                    candidate == canonical
                });
                let allowed = in_folder || listed_file;
                if !allowed {
                    return format!("{{\"error\":{}}}", json_str("该文件不在已配置的壁纸目录中"));
                }
                if !canonical.is_file() {
                    return format!("{{\"error\":{}}}", json_str("文件不存在或已被删除"));
                }
                let shell_path = {
                    let raw = canonical.to_string_lossy();
                    if let Some(rest) = raw.strip_prefix("\\\\?\\UNC\\") {
                        format!("\\\\{rest}")
                    } else if let Some(rest) = raw.strip_prefix("\\\\?\\") {
                        rest.to_owned()
                    } else {
                        raw.into_owned()
                    }
                };
                let flags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI).0 as u16;
                let request = ShellFileOperationRequest {
                    steps: vec![ShellFileOperationStep {
                        function: FO_DELETE,
                        sources: vec![shell_path],
                        destination: String::new(),
                        flags,
                    }],
                };
                if !ShellFileOperationWorker::execute(&request) {
                    write_diagnostic_log_entry(
                        &format!("[webui] local wallpaper recycle failed: {target}"),
                        DiagnosticLogLevel::Warning,
                    );
                    return format!("{{\"error\":{}}}", json_str("无法将文件移入回收站"));
                }
                if listed_file {
                    settings.wallpaper_folders_.files.retain(|file| {
                        let candidate = std::fs::canonicalize(file)
                            .unwrap_or_else(|_| std::path::PathBuf::from(file));
                        candidate != canonical
                    });
                    let config_path = get_data_file_path(wallpaper_folder_settings_default_file_name());
                    wallpaper_folder_settings_save(
                        &config_path.to_string_lossy(),
                        &settings.wallpaper_folders_,
                    );
                }
                settings
                    .wallpaper_items_
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .retain(|item| item.path != target);
                write_diagnostic_log_entry(
                    &format!("[webui] local wallpaper recycled: {target}"),
                    DiagnosticLogLevel::Info,
                );
                "{}".to_owned()
            }),
        );

        // ── wallpaper.state ───────────────────────────────────────────
        ui.register_command(
            "wallpaper.state",
            Box::new(move |_args| {
                let settings = unsafe { &*this };
                let path = get_data_file_path(wallpaper_playback_settings_default_file_name());
                let mut playback = WallpaperPlaybackSettings::default();
                let _ = wallpaper_playback_settings_load(
                    &path.to_string_lossy(),
                    &mut playback,
                );
                let (current_path, current_kind) = if is_web_wallpaper_playing() {
                    (current_web_wallpaper(), "web")
                } else if playback.active && !playback.path.is_empty() {
                    (playback.path.clone(), "video")
                } else {
                    let path = get_system_desktop_wallpaper();
                    let kind = if path.is_empty() { "none" } else { "image" };
                    (path, kind)
                };
                format!(
                    "{{\"playing\":{},\"paused\":{},\"active\":{},\"currentPath\":{},\"currentKind\":\"{}\",\"volume\":{},\"muted\":{},\"fpsLimit\":{},\"quality\":{},\"powerSaving\":{},\"pauseOnFullscreen\":{},\"pauseOnBattery\":{},\"rules\":{{\"focus\":{},\"maximize\":{},\"fullscreen\":{},\"audio\":{},\"sleep\":{},\"battery\":{},\"screensaver\":{},\"batterySaver\":{}}}}}",
                    bool_str(DynamicWallpaperManager::is_playing()),
                    bool_str(DynamicWallpaperManager::is_paused()),
                    bool_str(playback.active),
                    json_str(&current_path),
                    current_kind,
                    format_g6(f64::from(settings.wallpaper_volume_)),
                    bool_str(settings.wallpaper_muted_),
                    playback.fps_limit,
                    playback.quality,
                    bool_str(playback.power_saving),
                    bool_str(playback.pause_on_fullscreen),
                    bool_str(playback.pause_on_battery),
                    playback.rule_focus,
                    playback.rule_maximize,
                    playback.rule_fullscreen,
                    playback.rule_audio,
                    playback.rule_sleep,
                    playback.rule_battery,
                    playback.rule_screen_saver,
                    playback.rule_battery_saver
                )
            }),
        );

        // ── wallpaper.apply ───────────────────────────────────────────
        ui.register_command(
            "wallpaper.apply",
            Box::new(move |args| {
                let Some(path) = args.find("path") else {
                    return json_str("missing path");
                };
                if !path.is_string() {
                    return json_str("missing path");
                }
                let settings = unsafe { &mut *this };
                let wallpaper_path = path.string.clone();
                let source = args
                    .find("source")
                    .filter(|value| value.is_string())
                    .map(|value| value.string.clone())
                    .unwrap_or_else(|| "local_folder".to_owned());
                let extension = lower_extension(&wallpaper_path);
                if is_image_extension(&extension) {
                    // Stop dynamic wallpapers first: the video window is
                    // attached to WorkerW and would cover the new image.
                    DynamicWallpaperManager::stop();
                    stop_web_wallpaper();
                    let ok = set_system_desktop_wallpaper(&wallpaper_path, "");
                    if ok {
                        deactivate_video_playback();
                    }
                    write_diagnostic_log_entry(
                        &format!(
                            "[settings] web apply image: {} {}",
                            wallpaper_path,
                            if ok { "OK" } else { "FAIL" }
                        ),
                        if ok {
                            DiagnosticLogLevel::Info
                        } else {
                            DiagnosticLogLevel::Error
                        },
                    );
                    return if ok {
                        "{}".to_owned()
                    } else {
                        json_str("无法设置为桌面壁纸")
                    };
                }
                if extension == "html" {
                    DynamicWallpaperManager::stop();
                    let ok = start_web_wallpaper(&wallpaper_path);
                    if ok {
                        // Persist playback state so the HTML wallpaper
                        // survives a restart (same as the video branch).
                        let playback_path =
                            get_data_file_path(wallpaper_playback_settings_default_file_name());
                        let mut playback = WallpaperPlaybackSettings::default();
                        let _ = wallpaper_playback_settings_load(
                            &playback_path.to_string_lossy(),
                            &mut playback,
                        );
                        playback.active = true;
                        playback.path = wallpaper_path.clone();
                        playback.source_id = "sucrose_store".to_owned();
                        let _ = wallpaper_playback_settings_save(
                            &playback_path.to_string_lossy(),
                            &playback,
                        );
                    }
                    write_diagnostic_log_entry(
                        &format!(
                            "[settings] web apply html: {} {}",
                            wallpaper_path,
                            if ok { "OK" } else { "FAIL" }
                        ),
                        if ok {
                            DiagnosticLogLevel::Info
                        } else {
                            DiagnosticLogLevel::Error
                        },
                    );
                    return if ok {
                        "{}".to_owned()
                    } else {
                        json_str("无法启动 Web 壁纸")
                    };
                }
                DynamicWallpaperManager::apply_async(
                    Some(settings.instance_),
                    None,
                    &wallpaper_path,
                    &source,
                    settings.wallpaper_volume_,
                    settings.wallpaper_muted_,
                );
                stop_web_wallpaper();
                write_diagnostic_log_entry(
                    &format!("[settings] web apply: {wallpaper_path}"),
                    DiagnosticLogLevel::Info,
                );
                "{}".to_owned()
            }),
        );

        // ── wallpaper.stop ────────────────────────────────────────────
        ui.register_command(
            "wallpaper.stop",
            Box::new(move |_args| {
                DynamicWallpaperManager::stop();
                stop_web_wallpaper();
                // Clear the persisted "active" flag as well: otherwise the
                // state query and the wallpaper library keep reporting the
                // stopped video as playing/in use, and a restart would bring
                // it back.
                deactivate_video_playback();
                "{}".to_owned()
            }),
        );

        // ── app.exit ──────────────────────────────────────────────────
        ui.register_command(
            "app.exit",
            Box::new(move |_args| {
                let settings = unsafe { &mut *this };
                write_diagnostic_log_entry(
                    "[settings] exit confirmed via web UI",
                    DiagnosticLogLevel::Info,
                );
                if let Some(callback) = settings.exit_callback_.as_mut() {
                    callback();
                }
                "{}".to_owned()
            }),
        );

        // ── wallpaper.volume ──────────────────────────────────────────
        ui.register_command(
            "wallpaper.volume",
            Box::new(move |args| {
                let settings = unsafe { &mut *this };
                if let Some(value) = args.find("volume") {
                    if value.is_number() {
                        settings.wallpaper_volume_ =
                            (value.number as f32).clamp(0.0, 1.0);
                        if settings.wallpaper_volume_ > 0.001 {
                            settings.wallpaper_muted_ = false;
                        }
                    }
                }
                if let Some(value) = args.find("muted") {
                    if value.is_boolean() {
                        settings.wallpaper_muted_ = value.boolean;
                    }
                }
                DynamicWallpaperManager::set_volume(
                    settings.wallpaper_volume_,
                    settings.wallpaper_muted_,
                );
                // Dragging the slider fires every frame; only write the
                // playback file once, when the slider is released (or mute is
                // toggled), so the drag stays smooth.
                let persist = args
                    .find("persist")
                    .is_some_and(|value| value.is_boolean() && value.boolean);
                if persist {
                    let path =
                        get_data_file_path(wallpaper_playback_settings_default_file_name());
                    let mut playback = WallpaperPlaybackSettings::default();
                    let _ =
                        wallpaper_playback_settings_load(&path.to_string_lossy(), &mut playback);
                    playback.volume = settings.wallpaper_volume_;
                    playback.muted = settings.wallpaper_muted_;
                    let _ = wallpaper_playback_settings_save(&path.to_string_lossy(), &playback);
                }
                "{}".to_owned()
            }),
        );

        // ── wallpaper.rules ───────────────────────────────────────────
        ui.register_command(
            "wallpaper.rules",
            Box::new(move |args| {
                let path = get_data_file_path(wallpaper_playback_settings_default_file_name());
                let mut playback = WallpaperPlaybackSettings::default();
                let _ = wallpaper_playback_settings_load(&path.to_string_lossy(), &mut playback);
                if let Some(rules) = args.find("rules") {
                    if rules.is_object() {
                        let read_rule = |key: &str, out: &mut i32| {
                            if let Some(value) = rules.find(key) {
                                if value.is_number() {
                                    let number = value.number as i32;
                                    if (0..=3).contains(&number) {
                                        *out = number;
                                    }
                                }
                            }
                        };
                        read_rule("focus", &mut playback.rule_focus);
                        read_rule("maximize", &mut playback.rule_maximize);
                        read_rule("fullscreen", &mut playback.rule_fullscreen);
                        read_rule("audio", &mut playback.rule_audio);
                        read_rule("sleep", &mut playback.rule_sleep);
                        read_rule("battery", &mut playback.rule_battery);
                        read_rule("screensaver", &mut playback.rule_screen_saver);
                        read_rule("batterySaver", &mut playback.rule_battery_saver);
                    }
                }
                if let Some(value) = args.find("pauseOnFullscreen") {
                    if value.is_boolean() {
                        playback.pause_on_fullscreen = value.boolean;
                    }
                }
                if let Some(value) = args.find("pauseOnBattery") {
                    if value.is_boolean() {
                        playback.pause_on_battery = value.boolean;
                    }
                }
                if let Some(value) = args.find("fpsLimit") {
                    if value.is_number() {
                        playback.fps_limit = normalize_fps_limit(value.number as i32);
                    }
                }
                if let Some(value) = args.find("quality") {
                    if value.is_number() {
                        playback.quality = (value.number as i32).clamp(0, 2);
                    }
                }
                if let Some(value) = args.find("powerSaving") {
                    if value.is_boolean() {
                        playback.power_saving = value.boolean;
                    }
                }
                let _ = wallpaper_playback_settings_save(&path.to_string_lossy(), &playback);
                DynamicWallpaperManager::save_playback_prefs(
                    playback.fps_limit,
                    playback.quality,
                    playback.power_saving,
                    playback.pause_on_fullscreen,
                    playback.pause_on_battery,
                    playback.rule_focus,
                    playback.rule_maximize,
                    playback.rule_fullscreen,
                    playback.rule_audio,
                    playback.rule_sleep,
                    playback.rule_battery,
                    playback.rule_screen_saver,
                    playback.rule_battery_saver,
                );
                "{}".to_owned()
            }),
        );

        // ── rotation.read ─────────────────────────────────────────────
        ui.register_command(
            "rotation.read",
            Box::new(move |_args| {
                let settings = unsafe { &mut *this };
                let mut rotation = WallpaperRotationSettings::default();
                let _ = WallpaperRotator::load_settings(&mut rotation);
                let count = settings
                    .collect_rotation_candidates(
                        rotation.include_local,
                        rotation.include_downloads,
                        rotation.include_workshop,
                    )
                    .len();
                format!(
                    "{{\"enabled\":{},\"intervalMinutes\":{},\"includeLocal\":{},\"includeDownloads\":{},\"includeWorkshop\":{},\"order\":{},\"running\":{},\"candidates\":{}}}",
                    bool_str(rotation.enabled),
                    rotation.interval_minutes,
                    bool_str(rotation.include_local),
                    bool_str(rotation.include_downloads),
                    bool_str(rotation.include_workshop),
                    rotation.order,
                    bool_str(settings.wallpaper_rotator_.is_running()),
                    count
                )
            }),
        );

        // ── rotation.write ────────────────────────────────────────────
        ui.register_command(
            "rotation.write",
            Box::new(move |args| {
                let settings = unsafe { &mut *this };
                let mut rotation = WallpaperRotationSettings::default();
                let _ = WallpaperRotator::load_settings(&mut rotation);
                let read_bool = |key: &str, out: &mut bool| {
                    if let Some(value) = args.find(key) {
                        if value.is_boolean() {
                            *out = value.boolean;
                        }
                    }
                };
                read_bool("enabled", &mut rotation.enabled);
                read_bool("includeLocal", &mut rotation.include_local);
                read_bool("includeDownloads", &mut rotation.include_downloads);
                read_bool("includeWorkshop", &mut rotation.include_workshop);
                if let Some(value) = args.find("intervalMinutes") {
                    if value.is_number() {
                        rotation.interval_minutes =
                            (value.number as i32).clamp(1, 24 * 60);
                    }
                }
                if let Some(value) = args.find("order") {
                    if value.is_number() {
                        rotation.order = if value.number == 1.0 { 1 } else { 0 };
                    }
                }
                let _ = WallpaperRotator::save_settings(&rotation);
                write_diagnostic_log_entry(
                    &format!(
                        "[settings] rotation write: enabled={} interval={}min",
                        if rotation.enabled { "true" } else { "false" },
                        rotation.interval_minutes
                    ),
                    DiagnosticLogLevel::Info,
                );
                if rotation.enabled {
                    let candidates = settings.collect_rotation_candidates(
                        rotation.include_local,
                        rotation.include_downloads,
                        rotation.include_workshop,
                    );
                    if candidates.is_empty() {
                        return json_str("轮换候选为空, 请先添加壁纸");
                    }
                    settings.resume_rotation_if_enabled();
                } else {
                    settings.wallpaper_rotator_.stop();
                }
                "{}".to_owned()
            }),
        );

        // ── rotation.advance ──────────────────────────────────────────
        ui.register_command(
            "rotation.advance",
            Box::new(move |_args| {
                let settings = unsafe { &*this };
                if !settings.wallpaper_rotator_.is_running() {
                    return json_str("轮换未开启");
                }
                settings.wallpaper_rotator_.advance_now();
                "{}".to_owned()
            }),
        );

        // ── store.list ────────────────────────────────────────────────
        ui.register_command(
            "store.list",
            Box::new(move |args| {
                let settings = unsafe { &mut *this };
                settings.handle_store_list(args)
            }),
        );

        // ── store.load ────────────────────────────────────────────────
        ui.register_command(
            "store.load",
            Box::new(move |args| {
                let settings = unsafe { &mut *this };
                let source = settings.ensure_store_source();
                let force = args
                    .find("force")
                    .filter(|value| value.is_boolean())
                    .map(|value| value.boolean)
                    .unwrap_or(false);
                let closing = settings.settings_closing_.clone();
                let hwnd_raw = settings.hwnd_.0 as isize;
                thread::spawn(move || {
                    if closing.load(Ordering::SeqCst) {
                        return;
                    }
                    let hwnd = HWND(hwnd_raw as *mut c_void);
                    write_diagnostic_log_entry(
                        "[webui] store index load start",
                        DiagnosticLogLevel::Info,
                    );
                    let ok = if force {
                        source.force_refresh_index()
                    } else {
                        source.ensure_index_loaded();
                        !source.entries().is_empty()
                    };
                    if closing.load(Ordering::SeqCst) {
                        return;
                    }
                    let items = source.entries();
                    write_diagnostic_log_entry(
                        &format!("[webui] store index load end, entries={}", items.len()),
                        DiagnosticLogLevel::Info,
                    );
                    if !ok || items.is_empty() {
                        write_diagnostic_log_entry(
                            "[webui] store index load FAILED",
                            DiagnosticLogLevel::Error,
                        );
                        post_settings_event(
                            hwnd,
                            "store.error",
                            "{\"msg\":\"在线壁纸索引加载失败（需访问 GitHub，国内网络可能较慢或受限，请稍后重试）\"}".to_owned(),
                        );
                        return;
                    }
                    post_settings_event(hwnd, "store.ready", "{}".to_owned());
                });
                "{}".to_owned()
            }),
        );

        // ── online.meta / online.config / online.config.save ──────────
        ui.register_command(
            "online.meta",
            Box::new(move |_args| {
                let path = get_data_file_path("NeatPane.onlineWallpapers.json")
                    .to_string_lossy()
                    .into_owned();
                meta_json(&OnlineConfig::load(&path))
            }),
        );
        ui.register_command(
            "online.config",
            Box::new(move |_args| {
                let path = get_data_file_path("NeatPane.onlineWallpapers.json")
                    .to_string_lossy()
                    .into_owned();
                OnlineConfig::load(&path).to_json()
            }),
        );
        ui.register_command(
            "online.config.save",
            Box::new(move |args| {
                let key = args
                    .find("key")
                    .filter(|value| value.is_string())
                    .map(|value| value.string.clone())
                    .unwrap_or_default();
                let value = args
                    .find("value")
                    .filter(|value| value.is_string())
                    .map(|value| value.string.clone())
                    .unwrap_or_default();
                let path = get_data_file_path("NeatPane.onlineWallpapers.json")
                    .to_string_lossy()
                    .into_owned();
                let mut config = OnlineConfig::load(&path);
                match key.as_str() {
                    "wallhaven" => config.wallhaven_key = value,
                    "unsplash" => config.unsplash_key = value,
                    _ => return json_str("unknown key"),
                }
                config.save(&path);
                config.to_json()
            }),
        );

        // ── online.query ──────────────────────────────────────────────
        ui.register_command(
            "online.query",
            Box::new(move |args| {
                let settings = unsafe { &mut *this };
                let text = |key: &str| {
                    args.find(key)
                        .filter(|value| value.is_string())
                        .map(|value| value.string.clone())
                        .unwrap_or_default()
                };
                let provider = text("provider");
                let provider = if provider.is_empty() {
                    "wallhaven".to_owned()
                } else {
                    provider
                };
                let seq = args
                    .find("seq")
                    .filter(|value| value.is_number())
                    .map(|value| value.number.max(0.0) as u64)
                    .unwrap_or(0);
                let page = args
                    .find("page")
                    .filter(|value| value.is_number())
                    .map(|value| value.number as i32)
                    .unwrap_or(1)
                    .max(1);
                let force = args
                    .find("force")
                    .is_some_and(|value| value.is_boolean() && value.boolean);
                let query = OnlineQuery {
                    provider: provider.clone(),
                    search: text("search"),
                    category: text("category"),
                    sort: text("sort"),
                    page,
                    force,
                };
                let path = get_data_file_path("NeatPane.onlineWallpapers.json")
                    .to_string_lossy()
                    .into_owned();
                let config = OnlineConfig::load(&path);
                let sucrose = if provider == "sucrose" {
                    Some(settings.ensure_store_source())
                } else {
                    None
                };
                let closing = settings.settings_closing_.clone();
                let hwnd_raw = settings.hwnd_.0 as isize;
                let enrich_generation = if provider == "wallhaven" {
                    Some(begin_wallhaven_enrichment())
                } else {
                    None
                };
                thread::spawn(move || {
                    if closing.load(Ordering::SeqCst) {
                        return;
                    }
                    let result = query_page(&provider, &query, &config, sucrose);
                    if closing.load(Ordering::SeqCst) {
                        return;
                    }
                    if !result.error.is_empty() {
                        write_diagnostic_log_entry(
                            &format!("[online] query failed provider={} err={}", provider, result.error),
                            DiagnosticLogLevel::Warning,
                        );
                    }
                    let payload = result_event_json(seq, &provider, query.page, &result);
                    let hwnd = HWND(hwnd_raw as *mut c_void);
                    post_settings_event(hwnd, "online.result", payload);
                    if let Some(generation) = enrich_generation {
                        if result.error.is_empty() {
                        let ids: Vec<String> = result
                            .items
                            .iter()
                            .filter_map(|item| {
                                item.store_id
                                    .strip_prefix("wallhaven-")
                                    .map(str::to_owned)
                            })
                            .collect();
                        if !ids.is_empty() {
                            let api_key = config.wallhaven_key.clone();
                            let closing = closing.clone();
                            enrich_wallhaven_uploaders(
                                generation,
                                ids,
                                api_key,
                                &|id, uploader| {
                                    if closing.load(Ordering::SeqCst) {
                                        return;
                                    }
                                    let store_id = format!("wallhaven-{id}");
                                    let payload = detail_event_json(
                                        seq,
                                        &[(store_id, uploader.to_owned())],
                                    );
                                    post_settings_event(
                                        HWND(hwnd_raw as *mut c_void),
                                        "online.details",
                                        payload,
                                    );
                                },
                            );
                        }
                        }
                    }
                });
                "{}".to_owned()
            }),
        );

        // ── store.apply ───────────────────────────────────────────────        // ── store.apply ───────────────────────────────────────────────
        ui.register_command(
            "store.apply",
            Box::new(move |args| {
                let settings = unsafe { &mut *this };
                let dir = args
                    .find("dir")
                    .filter(|value| value.is_string())
                    .map(|value| value.string.clone());
                let media = args
                    .find("media")
                    .filter(|value| value.is_string())
                    .map(|value| value.string.clone());
                let (Some(dir), Some(media)) = (dir, media) else {
                    return json_str("missing dir/media");
                };
                if is_direct_store_id(&dir) {
                    let closing = settings.settings_closing_.clone();
                    let hwnd_raw = settings.hwnd_.0 as isize;
                    let download_dir = get_data_directory_path()
                        .join("Store")
                        .join("wallpapers")
                        .to_string_lossy()
                        .into_owned();
                    thread::spawn(move || {
                        if closing.load(Ordering::SeqCst) {
                            return;
                        }
                        let hwnd = HWND(hwnd_raw as *mut c_void);
                        let session_key = format!("{dir}|{media}");
                        let key = session_key.clone();
                        let last_percent = Arc::new(std::sync::atomic::AtomicI32::new(-1));
                        let local = download_direct(
                            &dir,
                            &media,
                            &download_dir,
                            Some(&move |received: usize, total: usize| {
                                let percent = if total > 0 {
                                    ((received as f64 / total as f64) * 100.0) as i32
                                } else {
                                    -2
                                };
                                if last_percent.swap(percent, Ordering::Relaxed) == percent {
                                    return;
                                }
                                post_settings_event(
                                    hwnd,
                                    "store.progress",
                                    format!(
                                        "{{\"key\":{},\"received\":{},\"total\":{}}}",
                                        json_str(&key),
                                        received,
                                        total
                                    ),
                                );
                            }),
                        );
                        if closing.load(Ordering::SeqCst) {
                            return;
                        }
                        if local.is_empty() {
                            post_settings_event(
                                hwnd,
                                "store.applyFailed",
                                format!("{{\"key\":{}}}", json_str(&session_key)),
                            );
                            return;
                        }
                        post_settings_event(
                            hwnd,
                            "store.downloaded",
                            format!(
                                "{{\"key\":{},\"path\":{}}}",
                                json_str(&session_key),
                                json_str(&local)
                            ),
                        );
                    });
                    return "{}".to_owned();
                }
                let source = settings.ensure_store_source();
                let closing = settings.settings_closing_.clone();
                let hwnd_raw = settings.hwnd_.0 as isize;
                let session_key = format!("{dir}|{media}");
                thread::spawn(move || {
                    if closing.load(Ordering::SeqCst) {
                        return;
                    }
                    let hwnd = HWND(hwnd_raw as *mut c_void);
                    let mut media = media;
                    if media.is_empty() {
                        media = source.discover_media(&dir);
                        if media.is_empty() {
                            post_settings_event(
                                hwnd,
                                "store.applyFailed",
                                format!("{{\"key\":{}}}", json_str(&session_key)),
                            );
                            return;
                        }
                    }
                    let lower = media.to_lowercase();
                    let is_html = lower.len() > 5 && lower.ends_with(".html");
                    let local = if is_html {
                        let key = session_key.clone();
                        // 进度按 1% 节流：下载回调按块触发，逐块转发会淹没 UI 线程。
                        let last_percent = Arc::new(std::sync::atomic::AtomicI32::new(-1));
                        source.download_all(
                            &dir,
                            &media,
                            Some(&move |done: usize, total: usize| {
                                let percent = if total > 0 {
                                    ((done as f64 / total as f64) * 100.0) as i32
                                } else {
                                    -2
                                };
                                if last_percent.swap(percent, Ordering::Relaxed) == percent {
                                    return;
                                }
                                post_settings_event(
                                    hwnd,
                                    "store.progress",
                                    format!(
                                        "{{\"key\":{},\"received\":{},\"total\":{}}}",
                                        json_str(&key),
                                        done,
                                        total
                                    ),
                                );
                            }),
                        )
                    } else {
                        let key = session_key.clone();
                        let media_for_download = media.clone();
                        let last_percent = Arc::new(std::sync::atomic::AtomicI32::new(-1));
                        source.download(
                            &dir,
                            &media_for_download,
                            Some(&move |received: usize, total: usize| {
                                let percent = if total > 0 {
                                    ((received as f64 / total as f64) * 100.0) as i32
                                } else {
                                    -2
                                };
                                if last_percent.swap(percent, Ordering::Relaxed) == percent {
                                    return;
                                }
                                post_settings_event(
                                    hwnd,
                                    "store.progress",
                                    format!(
                                        "{{\"key\":{},\"received\":{},\"total\":{}}}",
                                        json_str(&key),
                                        received,
                                        total
                                    ),
                                );
                            }),
                        )
                    };
                    if closing.load(Ordering::SeqCst) {
                        return;
                    }
                    if local.is_empty() {
                        post_settings_event(
                            hwnd,
                            "store.applyFailed",
                            format!("{{\"key\":{}}}", json_str(&session_key)),
                        );
                        return;
                    }
                    post_settings_event(
                        hwnd,
                        "store.downloaded",
                        format!(
                            "{{\"key\":{},\"path\":{}}}",
                            json_str(&session_key),
                            json_str(&local)
                        ),
                    );
                });
                "{}".to_owned()
            }),
        );

        // ── store.downloads ───────────────────────────────────────────
        ui.register_command(
            "store.downloads",
            Box::new(move |_args| {
                let settings = unsafe { &mut *this };
                let source = settings.ensure_store_source();
                let items = source.list_downloaded();
                let data_dir = get_data_directory_path();
                let mut output = String::new();
                for item in items {
                    if !output.is_empty() {
                        output.push(',');
                    }
                    let mut thumb_url = String::new();
                    if !item.preview.is_empty() {
                        let lower = item.preview.to_lowercase();
                        let is_static_image = lower.contains(".jpg")
                            || lower.contains(".jpeg")
                            || lower.contains(".png")
                            || lower.contains(".bmp")
                            || lower.contains(".webp");
                        if is_static_image {
                            let mtime = file_modified_time(&item.preview);
                            if settings.wallpaper_thumb_cache_.is_none() {
                                settings.ensure_wallpaper_folders_loaded();
                            }
                            if let Some(cache) = settings.wallpaper_thumb_cache_.as_ref() {
                                let mut png = Vec::new();
                                if cache.get_or_build(&item.preview, 320, &mut png) {
                                    let key =
                                        compute_thumbnail_cache_key(&item.preview, mtime);
                                    thumb_url = format!("https://tidy.thumbs/{key}.png");
                                }
                            }
                        }
                        if thumb_url.is_empty() {
                            let data_text = data_dir.to_string_lossy().into_owned();
                            let mut relative = item.preview.clone();
                            if relative.starts_with(&data_text) {
                                relative = relative[data_text.len()..].to_owned();
                            }
                            let mut relative = relative.replace('\\', "/");
                            while relative.starts_with('/')
                                || relative.starts_with('\\')
                                || relative.starts_with('.')
                            {
                                relative.remove(0);
                            }
                            thumb_url = format!("https://tidy.local/{relative}");
                        }
                    }
                    output.push_str(&format!(
                        "{{\"path\":{},\"dir\":{},\"storeId\":{},\"title\":{},\"isVideo\":{},\"size\":{},\"thumb\":{}}}",
                        json_str(&item.media),
                        json_str(&item.dir),
                        json_str(&item.store_id),
                        json_str(&item.title),
                        bool_str(item.is_video),
                        item.size,
                        json_str(&thumb_url)
                    ));
                }
                format!("{{\"items\":[{output}]}}")
            }),
        );

        // ── store.delete ──────────────────────────────────────────────
        ui.register_command(
            "store.delete",
            Box::new(move |args| {
                let Some(dir) = args.find("dir") else {
                    return json_str("missing dir");
                };
                if !dir.is_string() {
                    return json_str("missing dir");
                }
                let settings = unsafe { &mut *this };
                let _ = settings.ensure_store_source();
                let data_dir = get_data_directory_path();
                let root = data_dir.join("Store").join("wallpapers");
                let target = Path::new(&dir.string);
                if target.parent() != Some(root.as_path()) {
                    return json_str("invalid dir");
                }
                let error = std::fs::remove_dir_all(target).is_err();
                write_diagnostic_log_entry(
                    &format!(
                        "[webui] store delete: {} {}",
                        dir.string,
                        if error { "FAIL" } else { "OK" }
                    ),
                    if error {
                        DiagnosticLogLevel::Error
                    } else {
                        DiagnosticLogLevel::Info
                    },
                );
                if error {
                    json_str("delete failed")
                } else {
                    "{}".to_owned()
                }
            }),
        );

        // ── store.openFolder ──────────────────────────────────────────
        ui.register_command(
            "store.openFolder",
            Box::new(move |args| {
                let Some(dir) = args.find("dir") else {
                    return json_str("missing dir");
                };
                if !dir.is_string() {
                    return json_str("missing dir");
                }
                reveal_in_explorer(&dir.string);
                "{}".to_owned()
            }),
        );

        // ── wallpaper.openLocation ────────────────────────────────────
        ui.register_command(
            "wallpaper.openLocation",
            Box::new(move |args| {
                let Some(path) = args.find("path") else {
                    return json_str("missing path");
                };
                if !path.is_string() {
                    return json_str("missing path");
                }
                if !Path::new(&path.string).exists() {
                    return json_str("not found");
                }
                reveal_in_explorer(&path.string);
                "{}".to_owned()
            }),
        );

        // ── wallpaper.setSteamPath ────────────────────────────────────
        ui.register_command(
            "wallpaper.setSteamPath",
            Box::new(move |_args| {
                let settings = unsafe { &mut *this };
                settings.steam_picker_requested_ = true;
                // SAFETY: plain timer on the settings window.
                unsafe {
                    SetTimer(
                        Some(settings.hwnd_),
                        SETTINGS_STEAM_PICKER_TIMER_ID,
                        1,
                        None,
                    );
                }
                "{\"ok\":true}".to_owned()
            }),
        );

        // ── wallpaper.launchWe ────────────────────────────────────────
        ui.register_command(
            "wallpaper.launchWe",
            Box::new(move |_args| {
                let settings = unsafe { &mut *this };
                let custom = read_custom_steam_path();
                let mut root = String::new();
                if !custom.is_empty() {
                    root = try_find_we_root_from_steam_dir(&custom);
                }
                if root.is_empty() {
                    root = WallpaperEngineSource::locate_install_root();
                }
                if root.is_empty() {
                    return "{\"ok\":false,\"error\":\"not_installed\"}".to_owned();
                }
                write_diagnostic_log_entry(
                    &format!("[webui] launchWe root={root}"),
                    DiagnosticLogLevel::Info,
                );
                let exe_path = Path::new(&root).join("wallpaper64.exe");
                if !exe_path.exists() {
                    return "{\"ok\":false,\"error\":\"exe_missing\"}".to_owned();
                }
                let steam_running = process_running("steam.exe");
                let we_running = process_running("wallpaper64.exe")
                    || process_running("wallpaper32.exe");
                let closing = settings.settings_closing_.clone();
                let exe = exe_path.to_string_lossy().into_owned();
                thread::spawn(move || {
                    launch_wallpaper_engine_thread(exe, root, steam_running, we_running, closing);
                });
                "{\"ok\":true}".to_owned()
            }),
        );

        write_diagnostic_log_entry(
            "[webui] wallpaper commands registered",
            DiagnosticLogLevel::Info,
        );
    }

    /// Legacy `SettingsWindow::EnsureWallpaperFoldersLoaded`.
    pub(crate) fn ensure_wallpaper_folders_loaded(&mut self) {
        if self.wallpaper_folders_loaded_ {
            return;
        }
        let path = get_data_file_path(wallpaper_folder_settings_default_file_name());
        wallpaper_folder_settings_load(
            &path.to_string_lossy(),
            &mut self.wallpaper_folders_,
        );
        self.wallpaper_folders_loaded_ = true;
        if self.wallpaper_thumb_cache_.is_none() {
            self.wallpaper_thumb_cache_ = Some(ThumbnailCacheService::new(
                get_default_thumbnail_cache_directory(),
            ));
        }
    }

    /// Legacy `SettingsWindow::ShowFolderPickerDeferred`.
    pub(crate) fn show_folder_picker_deferred(&mut self) {
        self.folder_picker_requested_ = false;
        let replace = std::mem::take(&mut self.folder_picker_replace_);
        if !self.hwnd_.0.is_null() {
            // SAFETY: plain timer operation.
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(
                    Some(self.hwnd_),
                    SETTINGS_FOLDER_PICKER_TIMER_ID,
                );
            }
        }

        // SAFETY: standard COM activation; the dialog lives for this call.
        let Ok(dialog): windows::core::Result<IFileOpenDialog> = (unsafe {
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
        }) else {
            return;
        };
        // SAFETY: all COM calls use valid dialog/string pointers.
        unsafe {
            if let Ok(options) = dialog.GetOptions() {
                let _ = dialog.SetOptions(
                    options
                        | FOS_PICKFOLDERS
                        | FOS_FORCEFILESYSTEM
                        | FOS_PATHMUSTEXIST,
                );
            }
            let title = wide("选择壁纸文件夹");
            let _ = dialog.SetTitle(PCWSTR(title.as_ptr()));
            if dialog.Show(Some(self.hwnd_)).is_err() {
                return; // user cancelled
            }
            let Ok(item): windows::core::Result<IShellItem> = dialog.GetResult() else {
                return;
            };
            let Ok(selected) = item.GetDisplayName(SIGDN_FILESYSPATH) else {
                return;
            };
            let length = (0..)
                .take_while(|&index| *selected.0.add(index) != 0)
                .count();
            let folder =
                String::from_utf16_lossy(std::slice::from_raw_parts(selected.0, length));
            CoTaskMemFree(Some(selected.0 as *const c_void));

            if replace {
                self.wallpaper_folders_.folders.clear();
            }
            if self.wallpaper_folders_.find_by_path(&folder).is_none() {
                self.wallpaper_folders_.folders.push(WallpaperFolderConfig {
                    id: format!(
                        "{}_{}",
                        GetTickCount64(),
                        self.wallpaper_folders_.folders.len()
                    ),
                    path: folder.clone(),
                    enabled: true,
                });
            }
            let path = get_data_file_path(wallpaper_folder_settings_default_file_name());
            wallpaper_folder_settings_save(
                &path.to_string_lossy(),
                &self.wallpaper_folders_,
            );
            self.wallpaper_folders_loaded_ = true;
            // Reset the local cache and trigger flag so the next
            // `wallpaper.list` rescans.
            self.wallpaper_items_
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clear();
            self.web_scan_triggered_local_.store(false, Ordering::SeqCst);
            write_diagnostic_log_entry(
                &format!("[webui] local folder added: {folder}"),
                DiagnosticLogLevel::Info,
            );
            if let Some(web_ui) = self.web_ui_.as_ref() {
                web_ui.post_event("scan.done", "{\"source\":\"local\"}");
            }
        }
    }

    /// 多选壁纸文件对话框（延迟到定时器回调中执行）。
    pub(crate) fn show_file_picker_deferred(&mut self) {
        if !self.file_picker_requested_ {
            return;
        }
        self.file_picker_requested_ = false;
        if !self.hwnd_.0.is_null() {
            // SAFETY: plain timer operation.
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(
                    Some(self.hwnd_),
                    SETTINGS_FILE_PICKER_TIMER_ID,
                );
            }
        }
        let Ok(dialog): windows::core::Result<IFileOpenDialog> = (unsafe {
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
        }) else {
            return;
        };
        // SAFETY: all COM calls use valid dialog/string pointers.
        unsafe {
            if let Ok(options) = dialog.GetOptions() {
                let _ = dialog.SetOptions(
                    options
                        | FOS_ALLOWMULTISELECT
                        | FOS_FORCEFILESYSTEM
                        | FOS_FILEMUSTEXIST
                        | FOS_PATHMUSTEXIST,
                );
            }
            let title = wide("选择壁纸文件（可多选）");
            let _ = dialog.SetTitle(PCWSTR(title.as_ptr()));
            let filter_name = wide("壁纸文件");
            let filter_spec =
                wide("*.jpg;*.jpeg;*.png;*.bmp;*.webp;*.mp4;*.webm;*.mkv;*.avi");
            let filters = [COMDLG_FILTERSPEC {
                pszName: PCWSTR(filter_name.as_ptr()),
                pszSpec: PCWSTR(filter_spec.as_ptr()),
            }];
            let _ = dialog.SetFileTypes(&filters);
            let _ = dialog.SetFileTypeIndex(1);
            if dialog.Show(Some(self.hwnd_)).is_err() {
                return; // user cancelled
            }
            let Ok(results) = dialog.GetResults() else {
                return;
            };
            let Ok(count) = results.GetCount() else {
                return;
            };
            let mut added = 0usize;
            for index in 0..count {
                let Ok(item) = results.GetItemAt(index) else {
                    continue;
                };
                let Ok(selected) = item.GetDisplayName(SIGDN_FILESYSPATH) else {
                    continue;
                };
                let length = (0..)
                    .take_while(|&offset| *selected.0.add(offset) != 0)
                    .count();
                let file = String::from_utf16_lossy(std::slice::from_raw_parts(
                    selected.0, length,
                ));
                CoTaskMemFree(Some(selected.0 as *const c_void));
                if file.is_empty() {
                    continue;
                }
                if !self.wallpaper_folders_.files.contains(&file) {
                    self.wallpaper_folders_.files.push(file);
                    added += 1;
                }
            }
            if added == 0 {
                return;
            }
            let path = get_data_file_path(wallpaper_folder_settings_default_file_name());
            wallpaper_folder_settings_save(
                &path.to_string_lossy(),
                &self.wallpaper_folders_,
            );
            self.wallpaper_folders_loaded_ = true;
            self.wallpaper_items_
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clear();
            self.web_scan_triggered_local_.store(false, Ordering::SeqCst);
            write_diagnostic_log_entry(
                &format!("[webui] local files added: {added}"),
                DiagnosticLogLevel::Info,
            );
            if let Some(web_ui) = self.web_ui_.as_ref() {
                web_ui.post_event("scan.done", "{\"source\":\"local\"}");
            }
        }
    }

    /// Legacy `SettingsWindow::ShowSteamFolderPickerDeferred`.
    pub(crate) fn show_steam_folder_picker_deferred(&mut self) {
        if !self.hwnd_.0.is_null() {
            // SAFETY: plain timer operation.
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(
                    Some(self.hwnd_),
                    SETTINGS_STEAM_PICKER_TIMER_ID,
                );
            }
        }
        if !self.steam_picker_requested_ {
            return; // already handled / cancelled: never reopen
        }
        self.steam_picker_requested_ = false;
        // SAFETY: standard COM activation; the dialog lives for this call.
        let Ok(dialog): windows::core::Result<IFileOpenDialog> = (unsafe {
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
        }) else {
            return;
        };
        // SAFETY: all COM calls use valid dialog/string pointers.
        unsafe {
            if let Ok(options) = dialog.GetOptions() {
                let _ = dialog.SetOptions(
                    options
                        | FOS_PICKFOLDERS
                        | FOS_FORCEFILESYSTEM
                        | FOS_PATHMUSTEXIST,
                );
            }
            let title = wide("选择 Steam 安装文件夹(包含 steam.exe 和 steamapps 的目录)");
            let _ = dialog.SetTitle(PCWSTR(title.as_ptr()));
            if dialog.Show(Some(self.hwnd_)).is_err() {
                return; // user cancelled
            }
            let Ok(item): windows::core::Result<IShellItem> = dialog.GetResult() else {
                return;
            };
            let Ok(selected) = item.GetDisplayName(SIGDN_FILESYSPATH) else {
                return;
            };
            let length = (0..)
                .take_while(|&index| *selected.0.add(index) != 0)
                .count();
            let folder =
                String::from_utf16_lossy(std::slice::from_raw_parts(selected.0, length));
            CoTaskMemFree(Some(selected.0 as *const c_void));

            let path = get_data_file_path("steam_path.txt");
            let _ = std::fs::write(&path, folder.as_bytes());
            write_diagnostic_log_entry(
                &format!("[webui] steam path saved: {folder}"),
                DiagnosticLogLevel::Info,
            );
            if let Some(web_ui) = self.web_ui_.as_ref() {
                web_ui.post_event("steamPath.saved", "{}");
            }
        }
    }

    /// Legacy `SettingsWindow::EnsureStoreSource`.
    pub(crate) fn ensure_store_source(&mut self) -> Arc<SucroseStoreWallpaperSource> {
        if let Some(source) = self.store_source_.as_ref() {
            return source.clone();
        }
        let data_dir = get_data_directory_path();
        let index_path = data_dir.join("Cache").join("store_index.json");
        let download_dir = data_dir.join("Store").join("wallpapers");
        let source = Arc::new(SucroseStoreWallpaperSource::new(
            index_path.to_string_lossy().into_owned(),
            download_dir.to_string_lossy().into_owned(),
        ));
        self.store_source_ = Some(source.clone());
        source
    }

    /// Legacy `SettingsWindow::CollectRotationCandidates`.
    pub(crate) fn collect_rotation_candidates(
        &mut self,
        include_local: bool,
        include_downloads: bool,
        include_workshop: bool,
    ) -> Vec<RotationCandidate> {
        let mut candidates = Vec::new();
        if include_local {
            let snapshot = self
                .wallpaper_items_
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone();
            for item in &snapshot {
                if !item.settable_as_wallpaper {
                    continue;
                }
                collect_add_candidate(&mut candidates, &item.path, &item.title);
            }
            if snapshot.is_empty() {
                let mut local = LocalFolderWallpaperSource::new(&self.wallpaper_folders_);
                for item in local.scan() {
                    if item.settable_as_wallpaper {
                        collect_add_candidate(&mut candidates, &item.path, &item.title);
                    }
                }
            }
        }
        if include_downloads {
            let source = self.ensure_store_source();
            for item in source.list_downloaded() {
                collect_add_candidate(&mut candidates, &item.media, &item.title);
            }
        }
        if include_workshop {
            let snapshot = self
                .wallpaper_items_we_
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone();
            if snapshot.is_empty() {
                let mut source = WallpaperEngineSource;
                for item in source.scan() {
                    if item.settable_as_wallpaper {
                        collect_add_candidate(&mut candidates, &item.path, &item.title);
                    }
                }
            } else {
                for item in &snapshot {
                    if !item.settable_as_wallpaper {
                        continue;
                    }
                    collect_add_candidate(&mut candidates, &item.path, &item.title);
                }
            }
        }
        candidates
    }

    /// Legacy `SettingsWindow::ApplyRotatedWallpaper`.
    pub(crate) fn apply_rotated_wallpaper(&mut self, path: &str) {
        if path.is_empty() || !Path::new(path).is_file() {
            return;
        }
        let extension = lower_extension(path);
        if is_image_extension(&extension) {
            DynamicWallpaperManager::stop();
            stop_web_wallpaper();
            set_system_desktop_wallpaper(path, "");
        } else if extension == "html" {
            DynamicWallpaperManager::stop();
            start_web_wallpaper(path);
        } else {
            stop_web_wallpaper();
            DynamicWallpaperManager::apply(
                Some(self.instance_),
                None,
                path,
                "rotator",
                self.wallpaper_volume_,
                self.wallpaper_muted_,
                None,
            );
        }
    }

    /// Legacy `SettingsWindow::ResumeRotationIfEnabled`.
    pub(crate) fn resume_rotation_if_enabled(&mut self) {
        let mut rotation = WallpaperRotationSettings::default();
        if !WallpaperRotator::load_settings(&mut rotation) || !rotation.enabled {
            return;
        }
        let candidates = self.collect_rotation_candidates(
            rotation.include_local,
            rotation.include_downloads,
            rotation.include_workshop,
        );
        if candidates.is_empty() {
            write_diagnostic_log_entry(
                "[rotator] resume skipped: no candidates",
                DiagnosticLogLevel::Warning,
            );
            return;
        }
        let count = candidates.len();
        let target = if self.rotation_dispatch_hwnd_.0.is_null() {
            self.hwnd_
        } else {
            self.rotation_dispatch_hwnd_
        };
        let target_raw = target.0 as isize;
        let closing = self.settings_closing_.clone();
        let deliver: RotationDeliverFn = Arc::new(move |path: &str| {
            if closing.load(Ordering::SeqCst) || target_raw == 0 {
                return;
            }
            let packet = Box::into_raw(Box::new(path.to_owned()));
            // SAFETY: the message handler owns the boxed path.
            let posted = unsafe {
                PostMessageW(
                    Some(HWND(target_raw as *mut c_void)),
                    ROTATION_APPLY_MESSAGE,
                    WPARAM(packet as usize),
                    LPARAM(0),
                )
            };
            if posted.is_err() {
                // SAFETY: posting failed, so the box was never handed over.
                unsafe { drop(Box::from_raw(packet)) };
            }
        });
        self.wallpaper_rotator_
            .configure(candidates, Some(deliver));
        self.wallpaper_rotator_.start(&rotation);
        write_diagnostic_log_entry(
            &format!(
                "[rotator] resumed: {} candidates, interval={}min",
                count, rotation.interval_minutes
            ),
            DiagnosticLogLevel::Info,
        );
    }

    /// Legacy `SetRotationDispatchWindow`.
    pub(crate) fn set_rotation_dispatch_window(&mut self, hwnd: HWND) {
        self.rotation_dispatch_hwnd_ = hwnd;
    }

    /// Legacy `IsRotationRunning`.
    pub(crate) fn is_rotation_running(&self) -> bool {
        self.wallpaper_rotator_.is_running()
    }

    /// Legacy `AdvanceRotationNow`.
    pub(crate) fn advance_rotation_now(&self) {
        self.wallpaper_rotator_.advance_now();
    }

    /// Legacy `SettingsWindow::HandleStoreList`.
    pub(crate) fn handle_store_list(&mut self, args: &JsonValue) -> String {
        let source = self.ensure_store_source();
        let mut search = String::new();
        if let Some(value) = args.find("search") {
            if value.is_string() {
                search = value.string.to_ascii_lowercase();
            }
        }
        let mut category = String::new();
        if let Some(value) = args.find("category") {
            if value.is_string() {
                category = value.string.clone();
            }
        }
        let mut offset = 0i32;
        let mut limit = 60i32;
        if let Some(value) = args.find("offset") {
            if value.is_number() {
                offset = (value.number as i32).max(0);
            }
        }
        if let Some(value) = args.find("limit") {
            if value.is_number() {
                limit = (value.number as i32).clamp(1, 200);
            }
        }

        let mut entries = source.entries();
        // Stable ordering: category, then title (matches the GitHub backend
        // directory order and keeps refreshes from reshuffling the grid).
        entries.sort_by(|left, right| {
            left.category
                .cmp(&right.category)
                .then_with(|| left.title.cmp(&right.title))
        });
        let loaded = !entries.is_empty();
        let mut categories: Vec<String> = Vec::new();
        for entry in &entries {
            if !categories.iter().any(|known| known == &entry.category) {
                categories.push(entry.category.clone());
            }
        }
        categories.sort();

        let mut items = String::new();
        let mut matched = 0i32;
        let mut emitted = 0i32;
        for entry in &entries {
            if !category.is_empty() && entry.category != category {
                continue;
            }
            let kind = match entry.kind {
                WallpaperKind::Video => "video",
                WallpaperKind::Image => "image",
                WallpaperKind::Web => "web",
                _ => "other",
            };
            if !search.is_empty()
                && !entry
                    .title
                    .to_ascii_lowercase()
                    .contains(&search)
            {
                continue;
            }
            matched += 1;
            if matched - 1 < offset || matched > offset + limit {
                continue;
            }
            if emitted > 0 {
                items.push(',');
            }
            emitted += 1;
            items.push_str(&format!(
                "{{\"index\":{},\"title\":{},\"storeId\":{},\"category\":{},\"author\":{},\"dir\":{},\"media\":{},\"thumb\":{},\"type\":\"{}\",\"isVideo\":{},\"needsBrowser\":{}}}",
                matched - 1,
                json_str(&entry.title),
                json_str(&entry.store_dir),
                json_str(&entry.category),
                json_str(&entry.author),
                json_str(&entry.store_dir),
                json_str(&entry.media_path),
                json_str(&source.thumb_url(entry)),
                kind,
                bool_str(entry.kind == WallpaperKind::Video),
                bool_str(entry.needs_browser)
            ));
        }
        let mut category_json = String::new();
        for category in &categories {
            if !category_json.is_empty() {
                category_json.push(',');
            }
            category_json.push_str(&json_str(category));
        }
        format!(
            "{{\"items\":[{items}],\"count\":{matched},\"offset\":{offset},\"loaded\":{},\"categories\":[{category_json}]}}",
            bool_str(loaded)
        )
    }
}
