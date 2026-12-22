//! Port of the legacy `src/settings_window.h/.cpp`.
//!
//! Settings data model, callbacks, backup/migration services, autostart and
//! Web/Slint command registry live here; the native UI is rendered by
//! `settings_slint` (Slint) or the headless WebSettingsBridge command layer.

use std::cell::Cell;
use std::ffi::{c_void, OsStr};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_CANCELLED, FILETIME, HWND, S_OK};
use windows::Win32::System::Com::{
    CoCreateInstance, CoSetProxyBlanket, CoTaskMemFree, CLSCTX_INPROC_SERVER, EOAC_NONE,
    RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Diagnostics::Debug::OutputDebugStringA;
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, HKEY_CURRENT_USER, KEY_SET_VALUE,
};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetTickCount64};
use windows::Win32::System::Threading::{GetCurrentProcessId, WaitForSingleObject};
use windows::Win32::System::Variant::{VariantClear, VARIANT, VT_BSTR};
use windows::Win32::System::Wmi::{
    IEnumWbemClassObject, IWbemClassObject, IWbemLocator, WbemLocator, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_GENERIC_FLAG_TYPE,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FileOpenDialog, FileSaveDialog, IFileOpenDialog, IFileSaveDialog, IShellItem, ShellExecuteExW,
    ShellExecuteW, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST,
    FOS_PICKFOLDERS, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, IDYES, MB_DEFBUTTON2, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONWARNING, MB_OK,
    MB_YESNO, MESSAGEBOX_STYLE, SW_HIDE, SW_SHOW,
};

use crate::autostart_task::{
    is_auto_start_task_registered, register_auto_start_task, unregister_auto_start_task,
};
use crate::category_settings::CategorySettings;
use crate::data_paths::{
    get_data_directory_path, get_data_file_path, get_data_subdirectory_path,
    get_executable_directory_path,
};
use crate::deployment_context::{
    get_installed_packaged_auto_start_state, get_package_local_state_path, is_packaged,
    is_packaged_auto_start_state_enabled, set_packaged_auto_start_enabled, PackagedAutoStartState,
    VERSION,
};
use crate::dock_settings::DockSettings;
use crate::full_data_backup::{BackupInfo, FullDataBackupManager};
use crate::general_settings::GeneralSettings;
use crate::l10n;
use crate::personalization::{PersonalizationSettings, WidgetStyle};
use crate::portable_data_migration::{copy_data_tree, queue};
use crate::settings::web_settings_bridge::WebSettingsBridge;
use crate::wallpaper::sucrose_store_wallpaper_source::SucroseStoreWallpaperSource;
use crate::wallpaper::thumbnail_cache_service::ThumbnailCacheService;
use crate::wallpaper::wallpaper_folder_settings::WallpaperFolderSettings;
use crate::wallpaper::wallpaper_rotator::WallpaperRotator;
use crate::wallpaper::wallpaper_source::WallpaperItem;
use crate::widget_engine::WidgetEngine;
use crate::widget_package::import_legacy_loose_widget_pairs;

const K_AUTO_START_RUN_SUB_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const K_AUTO_START_RUN_VALUE: &str = "NeatPane";
const K_PORTABLE_AUTO_START_QUERY_INTERVAL_MS: u32 = 2000;

/// A saved desktop layout backup entry.
#[derive(Clone, Debug, Default)]
pub struct LayoutBackup {
    pub filename: String,
    pub display_name: String,
    pub timestamp: FILETIME,
}

fn wide_z(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

fn wide_os(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

fn wide_nul_terminated(units: &[u16]) -> String {
    let length = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    String::from_utf16_lossy(&units[..length])
}

fn output_debug_line(message: &str) {
    let mut bytes = message.as_bytes().to_vec();
    bytes.push(0);
    // SAFETY: `bytes` is NUL-terminated for the duration of the call.
    unsafe { OutputDebugStringA(windows::core::PCSTR(bytes.as_ptr())) };
}

fn message_box(hwnd: HWND, text: &str, title: &str, style: MESSAGEBOX_STYLE) -> i32 {
    let text_wide = wide_z(text);
    let title_wide = wide_z(title);
    // SAFETY: both strings are NUL-terminated.
    unsafe {
        MessageBoxW(
            Some(hwnd),
            PCWSTR(text_wide.as_ptr()),
            PCWSTR(title_wide.as_ptr()),
            style,
        )
        .0 as i32
    }
}

fn localized(key: &str) -> String {
    l10n::tr(key)
}

fn localized_format(key: &str, arguments: &[&str]) -> String {
    l10n::tr_format(key, arguments)
}

fn shell_open(target: &Path) {
    let operation = wide_z("open");
    let file = wide_os(target);
    // SAFETY: all strings are NUL-terminated.
    unsafe {
        ShellExecuteW(
            None,
            PCWSTR(operation.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOW,
        );
    }
}

fn shell_open_text(target: &str) {
    let operation = wide_z("open");
    let file = wide_z(target);
    // SAFETY: all strings are NUL-terminated.
    unsafe {
        ShellExecuteW(
            None,
            PCWSTR(operation.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOW,
        );
    }
}

fn com_filters(filters: &[(&str, &str)]) -> (Vec<Vec<u16>>, Vec<Vec<u16>>) {
    (
        filters
            .iter()
            .map(|(name, _)| wide_z(name))
            .collect::<Vec<_>>(),
        filters
            .iter()
            .map(|(_, spec)| wide_z(spec))
            .collect::<Vec<_>>(),
    )
}

fn build_filter_specs(names: &[Vec<u16>], specs: &[Vec<u16>]) -> Vec<COMDLG_FILTERSPEC> {
    names
        .iter()
        .zip(specs.iter())
        .map(|(name, spec)| COMDLG_FILTERSPEC {
            pszName: PCWSTR(name.as_ptr()),
            pszSpec: PCWSTR(spec.as_ptr()),
        })
        .collect()
}

fn shell_item_path(item: &IShellItem) -> Option<PathBuf> {
    // SAFETY: `item` is a valid COM interface and the returned string is freed.
    let raw = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.ok()?;
    let text = unsafe { raw.to_string() };
    unsafe {
        CoTaskMemFree(Some(raw.0 as *const c_void));
    }
    text.ok().map(PathBuf::from)
}

fn is_cancelled(error: &windows::core::Error) -> bool {
    error.code() == windows::core::HRESULT::from_win32(ERROR_CANCELLED.0)
}

fn pick_settings_file(owner: HWND, title: &str, filters: &[(&str, &str)]) -> Option<PathBuf> {
    // SAFETY: standard COM activation of the file open dialog.
    let dialog: IFileOpenDialog =
        unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) }.ok()?;
    // SAFETY: all COM calls use valid dialog/string pointers.
    unsafe {
        if let Ok(options) = dialog.GetOptions() {
            let _ = dialog
                .SetOptions(options | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST | FOS_PATHMUSTEXIST);
        }
        let title_wide = wide_z(title);
        let _ = dialog.SetTitle(PCWSTR(title_wide.as_ptr()));
        if !filters.is_empty() {
            let (names, specs) = com_filters(filters);
            let filter_specs = build_filter_specs(&names, &specs);
            let _ = dialog.SetFileTypes(&filter_specs);
        }
        let owner = (!owner.0.is_null()).then_some(owner);
        if dialog.Show(owner).is_err() {
            return None;
        }
        let item = dialog.GetResult().ok()?;
        shell_item_path(&item)
    }
}

fn save_settings_file(
    owner: HWND,
    title: &str,
    default_name: &str,
    default_extension: &str,
    filters: &[(&str, &str)],
) -> Option<PathBuf> {
    // SAFETY: standard COM activation of the file save dialog.
    let dialog: IFileSaveDialog =
        unsafe { CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER) }.ok()?;
    // SAFETY: all COM calls use valid dialog/string pointers.
    unsafe {
        if let Ok(options) = dialog.GetOptions() {
            let _ = dialog.SetOptions(
                options | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_OVERWRITEPROMPT,
            );
        }
        let title_wide = wide_z(title);
        let _ = dialog.SetTitle(PCWSTR(title_wide.as_ptr()));
        if !default_name.is_empty() {
            let name_wide = wide_z(default_name);
            let _ = dialog.SetFileName(PCWSTR(name_wide.as_ptr()));
        }
        if !default_extension.is_empty() {
            let ext_wide = wide_z(default_extension);
            let _ = dialog.SetDefaultExtension(PCWSTR(ext_wide.as_ptr()));
        }
        if !filters.is_empty() {
            let (names, specs) = com_filters(filters);
            let filter_specs = build_filter_specs(&names, &specs);
            let _ = dialog.SetFileTypes(&filter_specs);
        }
        let owner = (!owner.0.is_null()).then_some(owner);
        if dialog.Show(owner).is_err() {
            return None;
        }
        let item = dialog.GetResult().ok()?;
        shell_item_path(&item)
    }
}

fn pick_folder(owner: HWND, title: &str) -> Result<PathBuf, windows::core::Error> {
    // SAFETY: standard COM activation of the file open dialog in folder mode.
    let dialog: IFileOpenDialog =
        unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) }?;
    // SAFETY: all COM calls use valid dialog/string pointers.
    unsafe {
        if let Ok(options) = dialog.GetOptions() {
            let _ = dialog
                .SetOptions(options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST);
        }
        let title_wide = wide_z(title);
        let _ = dialog.SetTitle(PCWSTR(title_wide.as_ptr()));
        let owner = (!owner.0.is_null()).then_some(owner);
        dialog.Show(owner)?;
        let item = dialog.GetResult()?;
        shell_item_path(&item).ok_or_else(|| windows::core::Error::from(S_OK))
    }
}

fn make_backup_timestamp_name() -> String {
    // SAFETY: GetLocalTime takes no pointers.
    let now = unsafe { GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}-{:02}-{:02}",
        now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond
    )
}

fn parent_path_or_empty(path: &Path) -> PathBuf {
    path.parent().map(Path::to_path_buf).unwrap_or_default()
}

fn full_backup_state_root() -> PathBuf {
    let state_root = get_package_local_state_path();
    if state_root.as_os_str().is_empty() {
        get_executable_directory_path()
    } else {
        state_root
    }
}

fn make_full_backup_manager() -> FullDataBackupManager {
    FullDataBackupManager::new(
        full_backup_state_root(),
        get_data_directory_path(),
        VERSION.to_owned(),
        if is_packaged() {
            "installed".to_owned()
        } else {
            "portable".to_owned()
        },
    )
}

fn looks_like_neatpane_data_directory(path: &Path) -> bool {
    if !path.is_dir() {
        return false;
    }
    path.join("NeatPane.layout.json").is_file()
        || path.join("NeatPane.general.json").is_file()
        || path.join("widgets").is_dir()
        || path.join("backups").is_dir()
}

fn normalize_path_for_comparison(path: &Path) -> String {
    let normalized = std::fs::canonicalize(path)
        .or_else(|_| path.canonicalize())
        .unwrap_or_else(|_| {
            // Lexically normalise without requiring the path to exist.
            let mut result = PathBuf::new();
            for component in path.components() {
                match component {
                    std::path::Component::CurDir => {}
                    std::path::Component::ParentDir => {
                        result.pop();
                    }
                    other => result.push(other.as_os_str()),
                }
            }
            result
        });
    let mut text = normalized.to_string_lossy().replace('/', "\\");
    while text.len() > 3 && text.ends_with('\\') {
        text.pop();
    }
    text.to_lowercase()
}

fn paths_overlap(first: &Path, second: &Path) -> bool {
    let left = normalize_path_for_comparison(first);
    let right = normalize_path_for_comparison(second);
    if left == right {
        return true;
    }
    let left_prefix = format!("{left}\\");
    let right_prefix = format!("{right}\\");
    left.starts_with(&right_prefix) || right.starts_with(&left_prefix)
}

fn query_portable_auto_start_command_via_wmi() -> String {
    // SAFETY: COM activation and WMI calls are balanced; strings are owned BSTRs.
    unsafe {
        let Ok(locator) =
            CoCreateInstance::<_, IWbemLocator>(&WbemLocator, None, CLSCTX_INPROC_SERVER)
        else {
            return String::new();
        };
        let namespace = windows::core::BSTR::from("ROOT\\CIMV2");
        let empty = windows::core::BSTR::from("");
        let Ok(services) =
            locator.ConnectServer(&namespace, &empty, &empty, &empty, 0, &empty, None)
        else {
            return String::new();
        };
        if CoSetProxyBlanket(
            &services,
            windows::Win32::System::Rpc::RPC_C_AUTHN_WINNT,
            windows::Win32::System::Rpc::RPC_C_AUTHZ_NONE,
            PCWSTR::null(),
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )
        .is_err()
        {
            return String::new();
        }
        let language = windows::core::BSTR::from("WQL");
        let query = windows::core::BSTR::from(
            "SELECT Command FROM Win32_StartupCommand WHERE Name='NeatPane'",
        );
        let flags =
            WBEM_GENERIC_FLAG_TYPE(WBEM_FLAG_FORWARD_ONLY.0 | WBEM_FLAG_RETURN_IMMEDIATELY.0);
        let Ok(results): Result<IEnumWbemClassObject, _> =
            services.ExecQuery(&language, &query, flags, None)
        else {
            return String::new();
        };
        let mut objects: [Option<IWbemClassObject>; 1] = [None];
        let mut returned = 0u32;
        let _ = results.Next(1000, &mut objects, &mut returned);
        if returned == 0 {
            return String::new();
        }
        let Some(item) = objects[0].take() else {
            return String::new();
        };
        let mut command = VARIANT::default();
        let name = wide_z("Command");
        let get_result = item.Get(PCWSTR(name.as_ptr()), 0, &mut command, None, None);
        let mut value = String::new();
        if get_result.is_ok() {
            let inner = &*command.Anonymous.Anonymous;
            if inner.vt == VT_BSTR {
                value = inner.Anonymous.bstrVal.to_string();
            }
        }
        let _ = VariantClear(&mut command);
        value
    }
}

fn read_portable_auto_start_command() -> String {
    if is_packaged() {
        static LAST_QUERY_TICK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        static CACHED_COMMAND: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
        let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
        let last = LAST_QUERY_TICK.load(std::sync::atomic::Ordering::SeqCst);
        if last == 0 || now.wrapping_sub(last) >= K_PORTABLE_AUTO_START_QUERY_INTERVAL_MS {
            let command = query_portable_auto_start_command_via_wmi();
            if let Ok(mut cached) = CACHED_COMMAND.lock() {
                *cached = command;
            }
            LAST_QUERY_TICK.store(now, std::sync::atomic::Ordering::SeqCst);
        }
        return CACHED_COMMAND
            .lock()
            .map(|cached| cached.clone())
            .unwrap_or_default();
    }

    if !is_auto_start_task_registered() {
        return String::new();
    }
    let mut path = vec![0u16; 260];
    let length = unsafe { GetModuleFileNameW(None, &mut path) };
    if length == 0 {
        return String::new();
    }
    path.truncate(length as usize);
    String::from_utf16_lossy(&path)
}

pub type VoidCallback = Box<dyn FnMut()>;
pub type BoolCallback = Box<dyn FnMut(bool)>;
pub type StringProvider = Box<dyn FnMut() -> String>;
pub type FloatProvider = Box<dyn FnMut() -> f32>;
pub type DockPreviewCallback = Box<dyn FnMut(&DockSettings)>;
pub type PersonalizationPreviewCallback = Box<dyn FnMut(&PersonalizationSettings)>;

/// One styleable widget exposed to the settings window's per-widget scope.
#[derive(Clone, Debug)]
pub struct WidgetStyleTarget {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub style: WidgetStyle,
    pub resolved: PersonalizationSettings,
}
pub type WidgetStyleTargetsProvider = Box<dyn FnMut() -> Vec<WidgetStyleTarget>>;
pub type WidgetStyleEditCallback = Box<dyn FnMut(&str, &WidgetStyle)>;

/// The settings window state and services.
pub struct SettingsWindow {
    pub(crate) hwnd_: HWND,
    pub(crate) instance_: windows::Win32::Foundation::HINSTANCE,
    pub(crate) dpi_scale_: f32,
    pub(crate) web_ui_: Option<WebSettingsBridge>,
    pub(crate) widget_engine_: Option<*mut WidgetEngine>,

    pub(crate) personalization_: PersonalizationSettings,
    pub(crate) personalization_dirty_: bool,
    pub(crate) personalization_preview_dirty_: bool,
    pub(crate) personalization_save_requested_: bool,

    pub(crate) general_settings_: GeneralSettings,
    pub(crate) general_settings_dirty_: bool,

    pub(crate) topbar_settings_dirty_: bool,

    pub(crate) dock_enabled_: bool,
    pub(crate) dock_settings_: DockSettings,
    pub(crate) dock_settings_dirty_: bool,
    pub(crate) dock_settings_preview_dirty_: bool,
    pub(crate) dock_settings_save_requested_: bool,

    pub(crate) category_settings_: CategorySettings,
    pub(crate) category_settings_dirty_: bool,
    pub(crate) category_settings_save_requested_: bool,

    pub(crate) icon_spacing_scale_: f32,
    pub(crate) component_spacing_scale_: f32,
    pub(crate) item_font_size_: f32,
    pub(crate) item_font_weight_: f32,
    pub(crate) shortcut_arrow_mode_: i32,
    pub(crate) icon_beautify_enabled_: bool,
    pub(crate) icon_beautify_mode_: i32,
    pub(crate) icon_beautify_bg_opacity_: f32,
    pub(crate) icon_beautify_gradient_enabled_: bool,
    pub(crate) icon_beautify_gradient_direction_: i32,
    pub(crate) icon_beautify_bg_preset_: i32,
    pub(crate) icon_beautify_bg_start_r_: f32,
    pub(crate) icon_beautify_bg_start_g_: f32,
    pub(crate) icon_beautify_bg_start_b_: f32,
    pub(crate) icon_beautify_bg_end_r_: f32,
    pub(crate) icon_beautify_bg_end_g_: f32,
    pub(crate) icon_beautify_bg_end_b_: f32,
    pub(crate) display_spacing_pct_: i32,
    pub(crate) component_spacing_pct_: i32,

    pub(crate) debug_unlocked_: bool,
    pub(crate) animation_diagnostics_enabled_: bool,
    pub(crate) version_click_count_: i32,
    pub(crate) render_requested_: bool,

    pub(crate) packaged_auto_start_state_known_: Cell<bool>,
    pub(crate) packaged_auto_start_enabled_: Cell<bool>,

    pub(crate) reload_callback_: Option<VoidCallback>,
    pub(crate) layout_restore_callback_: Option<VoidCallback>,
    pub(crate) exit_callback_: Option<VoidCallback>,
    pub(crate) restart_callback_: Option<VoidCallback>,
    pub(crate) invalidate_callback_: Option<VoidCallback>,
    pub(crate) animation_diagnostics_provider_: Option<StringProvider>,
    pub(crate) animation_diagnostics_toggle_callback_: Option<BoolCallback>,
    pub(crate) general_settings_changed_callback_: Option<VoidCallback>,
    pub(crate) topbar_settings_changed_callback_: Option<VoidCallback>,
    pub(crate) language_changed_callback_: Option<VoidCallback>,
    pub(crate) dock_enabled_changed_callback_: Option<BoolCallback>,
    pub(crate) dock_settings_changed_callback_: Option<VoidCallback>,
    pub(crate) dock_settings_preview_changed_callback_: Option<DockPreviewCallback>,
    pub(crate) personalization_changed_callback_: Option<VoidCallback>,
    pub(crate) personalization_preview_changed_callback_: Option<PersonalizationPreviewCallback>,
    pub(crate) widget_style_targets_provider_: Option<WidgetStyleTargetsProvider>,
    pub(crate) widget_style_edit_callback_: Option<WidgetStyleEditCallback>,
    pub(crate) display_settings_changed_callback_: Option<VoidCallback>,
    pub(crate) component_spacing_maximum_provider_: Option<FloatProvider>,
    pub(crate) category_settings_changed_callback_: Option<VoidCallback>,
    pub(crate) glass_status_provider_: Option<StringProvider>,

    // Wallpaper page state (legacy `settings_window.h` wallpaper members).
    pub(crate) wallpaper_folders_: WallpaperFolderSettings,
    pub(crate) wallpaper_folders_loaded_: bool,
    pub(crate) wallpaper_items_: Arc<Mutex<Vec<WallpaperItem>>>,
    pub(crate) wallpaper_items_we_: Arc<Mutex<Vec<WallpaperItem>>>,
    pub(crate) wallpaper_thumb_cache_: Option<ThumbnailCacheService>,
    pub(crate) web_scan_running_local_: Arc<AtomicBool>,
    pub(crate) web_scan_triggered_local_: Arc<AtomicBool>,
    pub(crate) web_scan_running_we_: Arc<AtomicBool>,
    pub(crate) web_scan_triggered_we_: Arc<AtomicBool>,
    pub(crate) wallpaper_scan_thread_: Option<JoinHandle<()>>,
    pub(crate) store_source_: Option<Arc<SucroseStoreWallpaperSource>>,
    pub(crate) settings_closing_: Arc<AtomicBool>,
    pub(crate) wallpaper_volume_: f32,
    pub(crate) wallpaper_muted_: bool,
    pub(crate) folder_picker_requested_: bool,
    pub(crate) folder_picker_replace_: bool,
    pub(crate) file_picker_requested_: bool,
    pub(crate) steam_picker_requested_: bool,
    pub(crate) rotation_dispatch_hwnd_: HWND,
    pub(crate) wallpaper_rotator_: WallpaperRotator,
}

impl Default for SettingsWindow {
    fn default() -> Self {
        Self::new()
    }
}

impl SettingsWindow {
    #[must_use]
    pub fn new() -> Self {
        Self {
            hwnd_: HWND::default(),
            instance_: windows::Win32::Foundation::HINSTANCE::default(),
            dpi_scale_: 1.0,
            web_ui_: None,
            widget_engine_: None,
            personalization_: PersonalizationSettings::default(),
            personalization_dirty_: false,
            personalization_preview_dirty_: false,
            personalization_save_requested_: false,
            general_settings_: GeneralSettings::default(),
            general_settings_dirty_: false,
            topbar_settings_dirty_: false,
            dock_enabled_: false,
            dock_settings_: DockSettings::default(),
            dock_settings_dirty_: false,
            dock_settings_preview_dirty_: false,
            dock_settings_save_requested_: false,
            category_settings_: CategorySettings::defaults(),
            category_settings_dirty_: false,
            category_settings_save_requested_: false,
            icon_spacing_scale_: 1.0,
            component_spacing_scale_: 1.0,
            item_font_size_: 15.0,
            item_font_weight_: 600.0,
            shortcut_arrow_mode_: 0,
            icon_beautify_enabled_: false,
            icon_beautify_mode_: 0,
            icon_beautify_bg_opacity_: 0.65,
            icon_beautify_gradient_enabled_: false,
            icon_beautify_gradient_direction_: 0,
            icon_beautify_bg_preset_: 1,
            icon_beautify_bg_start_r_: 232.0 / 255.0,
            icon_beautify_bg_start_g_: 236.0 / 255.0,
            icon_beautify_bg_start_b_: 244.0 / 255.0,
            icon_beautify_bg_end_r_: 222.0 / 255.0,
            icon_beautify_bg_end_g_: 228.0 / 255.0,
            icon_beautify_bg_end_b_: 240.0 / 255.0,
            display_spacing_pct_: 100,
            component_spacing_pct_: 100,
            debug_unlocked_: false,
            animation_diagnostics_enabled_: false,
            version_click_count_: 0,
            render_requested_: false,
            packaged_auto_start_state_known_: Cell::new(false),
            packaged_auto_start_enabled_: Cell::new(false),
            reload_callback_: None,
            layout_restore_callback_: None,
            exit_callback_: None,
            restart_callback_: None,
            invalidate_callback_: None,
            animation_diagnostics_provider_: None,
            animation_diagnostics_toggle_callback_: None,
            general_settings_changed_callback_: None,
            topbar_settings_changed_callback_: None,
            language_changed_callback_: None,
            dock_enabled_changed_callback_: None,
            dock_settings_changed_callback_: None,
            dock_settings_preview_changed_callback_: None,
            personalization_changed_callback_: None,
            personalization_preview_changed_callback_: None,
            display_settings_changed_callback_: None,
            component_spacing_maximum_provider_: None,
            category_settings_changed_callback_: None,
            glass_status_provider_: None,
            widget_style_targets_provider_: None,
            widget_style_edit_callback_: None,
            wallpaper_folders_: WallpaperFolderSettings::default(),
            wallpaper_folders_loaded_: false,
            wallpaper_items_: Arc::new(Mutex::new(Vec::new())),
            wallpaper_items_we_: Arc::new(Mutex::new(Vec::new())),
            wallpaper_thumb_cache_: None,
            web_scan_running_local_: Arc::new(AtomicBool::new(false)),
            web_scan_triggered_local_: Arc::new(AtomicBool::new(false)),
            web_scan_running_we_: Arc::new(AtomicBool::new(false)),
            web_scan_triggered_we_: Arc::new(AtomicBool::new(false)),
            wallpaper_scan_thread_: None,
            store_source_: None,
            settings_closing_: Arc::new(AtomicBool::new(false)),
            wallpaper_volume_: 0.5,
            wallpaper_muted_: false,
            folder_picker_requested_: false,
            folder_picker_replace_: false,
            file_picker_requested_: false,
            steam_picker_requested_: false,
            rotation_dispatch_hwnd_: HWND::default(),
            wallpaper_rotator_: WallpaperRotator::new(),
        }
    }

    pub fn set_reload_callback(&mut self, callback: VoidCallback) {
        self.reload_callback_ = Some(callback);
    }

    pub fn set_layout_restore_callback(&mut self, callback: VoidCallback) {
        self.layout_restore_callback_ = Some(callback);
    }

    pub fn set_exit_callback(&mut self, callback: VoidCallback) {
        self.exit_callback_ = Some(callback);
    }

    pub fn set_restart_callback(&mut self, callback: VoidCallback) {
        self.restart_callback_ = Some(callback);
    }

    pub fn set_invalidate_callback(&mut self, callback: VoidCallback) {
        self.invalidate_callback_ = Some(callback);
    }

    pub fn set_general_settings_changed_callback(&mut self, callback: VoidCallback) {
        self.general_settings_changed_callback_ = Some(callback);
    }

    pub fn set_topbar_settings_changed_callback(&mut self, callback: VoidCallback) {
        self.topbar_settings_changed_callback_ = Some(callback);
    }

    pub fn set_language_changed_callback(&mut self, callback: VoidCallback) {
        self.language_changed_callback_ = Some(callback);
    }

    pub fn set_dock_enabled_changed_callback(&mut self, callback: BoolCallback) {
        self.dock_enabled_changed_callback_ = Some(callback);
    }

    pub fn set_dock_settings_changed_callback(&mut self, callback: VoidCallback) {
        self.dock_settings_changed_callback_ = Some(callback);
    }

    pub fn set_dock_settings_preview_changed_callback(&mut self, callback: DockPreviewCallback) {
        self.dock_settings_preview_changed_callback_ = Some(callback);
    }

    pub fn set_personalization_changed_callback(&mut self, callback: VoidCallback) {
        self.personalization_changed_callback_ = Some(callback);
    }

    pub fn set_personalization_preview_changed_callback(
        &mut self,
        callback: PersonalizationPreviewCallback,
    ) {
        self.personalization_preview_changed_callback_ = Some(callback);
    }

    pub fn set_display_settings_changed_callback(&mut self, callback: VoidCallback) {
        self.display_settings_changed_callback_ = Some(callback);
    }

    pub fn set_component_spacing_maximum_provider(&mut self, provider: FloatProvider) {
        self.component_spacing_maximum_provider_ = Some(provider);
    }

    pub fn set_category_settings_changed_callback(&mut self, callback: VoidCallback) {
        self.category_settings_changed_callback_ = Some(callback);
    }

    pub fn set_glass_status_provider(&mut self, provider: StringProvider) {
        self.glass_status_provider_ = Some(provider);
    }

    pub fn set_widget_style_targets_provider(&mut self, provider: WidgetStyleTargetsProvider) {
        self.widget_style_targets_provider_ = Some(provider);
    }

    pub fn set_widget_style_edit_callback(&mut self, callback: WidgetStyleEditCallback) {
        self.widget_style_edit_callback_ = Some(callback);
    }

    pub fn set_animation_diagnostics_provider(&mut self, provider: StringProvider) {
        self.animation_diagnostics_provider_ = Some(provider);
    }

    pub fn set_animation_diagnostics_toggle_callback(&mut self, callback: BoolCallback) {
        self.animation_diagnostics_toggle_callback_ = Some(callback);
    }

    pub fn set_widget_engine(&mut self, engine: *mut WidgetEngine) {
        self.widget_engine_ = Some(engine);
    }

    // ── Layout backups ──────────────────────────────────────────────────

    #[must_use]
    pub fn get_backup_dir(&self) -> PathBuf {
        get_data_subdirectory_path("backups")
    }

    #[must_use]
    pub fn list_backups(&self) -> Vec<LayoutBackup> {
        let mut result = Vec::new();
        let dir = self.get_backup_dir();
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return result;
        };
        for entry in entries.flatten() {
            let metadata = match entry.metadata() {
                Ok(metadata) => metadata,
                Err(_) => continue,
            };
            if metadata.is_dir() {
                continue;
            }
            let filename = entry.file_name().to_string_lossy().into_owned();
            if filename.len() > 13 && filename.ends_with(".storage.json") {
                continue;
            }
            let timestamp = FILETIME {
                dwLowDateTime: (metadata.last_write_time() & 0xFFFF_FFFF) as u32,
                dwHighDateTime: (metadata.last_write_time() >> 32) as u32,
            };
            let mut name = filename.clone();
            if name.len() > 5 && name.ends_with(".json") {
                name.truncate(name.len() - 5);
            }
            let mut st = windows::Win32::Foundation::SYSTEMTIME::default();
            let _ =
                unsafe { windows::Win32::System::Time::FileTimeToSystemTime(&timestamp, &mut st) };
            let time_str = format!(
                "{:04}-{:02}-{:02} {:02}:{:02}",
                st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute
            );
            result.push(LayoutBackup {
                filename,
                display_name: format!("{name}  [{time_str}]"),
                timestamp,
            });
        }
        result.sort_by(|a, b| {
            unsafe {
                windows::Win32::Storage::FileSystem::CompareFileTime(&b.timestamp, &a.timestamp)
            }
            .cmp(&0)
        });
        result
    }

    pub fn save_backup(&self, name: &str) -> bool {
        let backup_dir = self.get_backup_dir();
        let _ = std::fs::create_dir_all(&backup_dir);
        let layout_path = get_data_file_path("NeatPane.layout.json");
        let storage_path = get_data_file_path("NeatPane.storage.json");

        let safe_name: String = name
            .chars()
            .map(|ch| {
                if ch == ':' || ch == '\\' || ch == '/' {
                    '_'
                } else {
                    ch
                }
            })
            .collect();
        let mut backup_layout = backup_dir.join(format!("{safe_name}.json"));
        let mut backup_storage = backup_dir.join(format!("{safe_name}.storage.json"));

        let mut counter = 1;
        while backup_layout.exists() {
            backup_layout = backup_dir.join(format!("{safe_name}({counter}).json"));
            backup_storage = backup_dir.join(format!("{safe_name}({counter}).storage.json"));
            counter += 1;
        }

        let ok = std::fs::copy(&layout_path, &backup_layout).is_ok();
        if storage_path.exists() {
            let _ = std::fs::copy(&storage_path, &backup_storage);
        }
        ok
    }

    #[must_use]
    pub fn make_backup_timestamp_name(&self) -> String {
        make_backup_timestamp_name()
    }

    pub fn restore_backup(&self, filename: &str) -> bool {
        let layout_path = get_data_file_path("NeatPane.layout.json");
        let storage_path = get_data_file_path("NeatPane.storage.json");
        let backup_dir = self.get_backup_dir();
        let backup_path = backup_dir.join(filename);
        let storage_filename = if filename.len() > 5 && filename.ends_with(".json") {
            format!("{}.storage.json", &filename[..filename.len() - 5])
        } else {
            filename.to_owned()
        };
        let storage_backup_path = backup_dir.join(&storage_filename);

        self.save_backup(&format!(
            "{}{}",
            self.make_backup_timestamp_name(),
            localized("app.settings.backup_before_restore_suffix")
        ));

        let ok = std::fs::copy(&backup_path, &layout_path).is_ok();
        if storage_backup_path.exists() {
            let _ = std::fs::copy(&storage_backup_path, &storage_path);
        }
        ok
    }

    pub fn delete_backup(&self, filename: &str) -> bool {
        let backup_dir = self.get_backup_dir();
        let backup_path = backup_dir.join(filename);
        let storage_filename = if filename.len() > 5 && filename.ends_with(".json") {
            format!("{}.storage.json", &filename[..filename.len() - 5])
        } else {
            filename.to_owned()
        };
        let storage_backup_path = backup_dir.join(&storage_filename);
        if storage_backup_path.exists() {
            let _ = std::fs::remove_file(&storage_backup_path);
        }
        std::fs::remove_file(&backup_path).is_ok()
    }

    // ── Full data backups and migration ─────────────────────────────────

    pub fn restart_after_data_replacement(&mut self, success_message_key: &str) {
        self.personalization_dirty_ = false;
        self.personalization_preview_dirty_ = false;
        self.personalization_save_requested_ = false;
        self.dock_settings_dirty_ = false;
        self.dock_settings_preview_dirty_ = false;
        self.dock_settings_save_requested_ = false;
        self.general_settings_dirty_ = false;
        self.topbar_settings_dirty_ = false;
        self.category_settings_dirty_ = false;
        self.category_settings_save_requested_ = false;

        message_box(
            self.hwnd_,
            &localized(success_message_key),
            &localized("app.settings.full_data_backups"),
            MB_OK | MB_ICONINFORMATION,
        );
        if let Some(callback) = self.restart_callback_.as_mut() {
            callback();
        }
    }

    pub fn create_full_data_backup(&mut self) {
        let manager = make_full_backup_manager();
        let result = manager.create();
        if !result.ok {
            let mut message = localized("app.settings.create_full_backup_failed");
            if !result.error.is_empty() {
                message.push_str("\n\n");
                message.push_str(&result.error);
            }
            message_box(
                self.hwnd_,
                &message,
                &localized("app.settings.full_data_backups"),
                MB_OK | MB_ICONERROR,
            );
            return;
        }
        message_box(
            self.hwnd_,
            &localized("app.settings.create_full_backup_success"),
            &localized("app.settings.full_data_backups"),
            MB_OK | MB_ICONINFORMATION,
        );
    }

    pub fn export_full_data_backup(&mut self, backup: &BackupInfo) {
        let npbackup_type = localized("app.settings.npbackup_file_type");
        let zip_type = localized("app.settings.zip_file_type");
        let filters = [
            (npbackup_type.as_str(), "*.npbackup"),
            (zip_type.as_str(), "*.zip"),
        ];
        let default_name = format!(
            "NeatPane-{}.npbackup",
            if backup.id.is_empty() {
                "Backup"
            } else {
                backup.id.as_str()
            }
        );
        let Some(selected) = save_settings_file(
            self.hwnd_,
            &localized("app.settings.export_backup"),
            &default_name,
            "npbackup",
            &filters,
        ) else {
            return;
        };
        let result = make_full_backup_manager().export(backup, &selected);
        if !result.ok {
            let mut message = localized("app.settings.export_backup_failed");
            if !result.error.is_empty() {
                message.push_str("\n\n");
                message.push_str(&result.error);
            }
            message_box(
                self.hwnd_,
                &message,
                &localized("app.settings.full_data_backups"),
                MB_OK | MB_ICONERROR,
            );
            return;
        }
        message_box(
            self.hwnd_,
            &localized("app.settings.export_backup_success"),
            &localized("app.settings.full_data_backups"),
            MB_OK | MB_ICONINFORMATION,
        );
    }

    pub fn import_full_data_backup(&mut self) {
        let filter_type = localized("app.settings.backup_archive_file_type");
        let filters = [(filter_type.as_str(), "*.npbackup;*.zip")];
        let Some(selected) = pick_settings_file(
            self.hwnd_,
            &localized("app.settings.restore_from_backup_file"),
            &filters,
        ) else {
            return;
        };
        if message_box(
            self.hwnd_,
            &localized("app.settings.restore_backup_file_confirm"),
            &localized("app.settings.full_data_backups"),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        ) != IDYES.0
        {
            return;
        }
        let result = make_full_backup_manager().import_and_queue(&selected);
        if !result.ok {
            let mut message = localized("app.settings.restore_backup_file_failed");
            if !result.error.is_empty() {
                message.push_str("\n\n");
                message.push_str(&result.error);
            }
            message_box(
                self.hwnd_,
                &message,
                &localized("app.settings.full_data_backups"),
                MB_OK | MB_ICONERROR,
            );
            return;
        }
        self.restart_after_data_replacement("app.settings.restore_backup_file_success");
    }

    pub fn restore_full_data_backup(&mut self, backup: &BackupInfo) {
        if message_box(
            self.hwnd_,
            &localized("app.settings.restore_full_backup_confirm"),
            &localized("app.settings.full_data_backups"),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        ) != IDYES.0
        {
            return;
        }
        let result = make_full_backup_manager().queue_restore(backup);
        if !result.ok {
            let mut message = localized("app.settings.restore_full_backup_failed");
            if !result.error.is_empty() {
                message.push_str("\n\n");
                message.push_str(&result.error);
            }
            message_box(
                self.hwnd_,
                &message,
                &localized("app.settings.full_data_backups"),
                MB_OK | MB_ICONERROR,
            );
            return;
        }
        self.restart_after_data_replacement("app.settings.restore_full_backup_success");
    }

    pub fn delete_full_data_backup(&mut self, backup: &BackupInfo) {
        if message_box(
            self.hwnd_,
            &localized("app.settings.delete_full_backup_confirm"),
            &localized("app.settings.full_data_backups"),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        ) != IDYES.0
        {
            return;
        }
        let result = make_full_backup_manager().delete(backup);
        if result.ok {
            return;
        }
        let mut message = localized("app.settings.delete_full_backup_failed");
        if !result.error.is_empty() {
            message.push_str("\n\n");
            message.push_str(&result.error);
        }
        message_box(
            self.hwnd_,
            &message,
            &localized("app.settings.full_data_backups"),
            MB_OK | MB_ICONERROR,
        );
    }

    pub(crate) fn pick_backup_import_file(&self) -> Option<PathBuf> {
        let filter_type = localized("app.settings.backup_archive_file_type");
        let filters = [(filter_type.as_str(), "*.npbackup;*.zip")];
        pick_settings_file(
            HWND::default(),
            &localized("app.settings.restore_from_backup_file"),
            &filters,
        )
    }

    pub(crate) fn pick_backup_export_file(&self, backup: &BackupInfo) -> Option<PathBuf> {
        let npbackup_type = localized("app.settings.npbackup_file_type");
        let zip_type = localized("app.settings.zip_file_type");
        let filters = [
            (npbackup_type.as_str(), "*.npbackup"),
            (zip_type.as_str(), "*.zip"),
        ];
        let default_name = format!(
            "NeatPane-{}.npbackup",
            if backup.id.is_empty() {
                "Backup"
            } else {
                backup.id.as_str()
            }
        );
        save_settings_file(
            HWND::default(),
            &localized("app.settings.export_backup"),
            &default_name,
            "npbackup",
            &filters,
        )
    }

    pub(crate) fn pick_migration_folder(&self) -> Option<PathBuf> {
        pick_folder(
            HWND::default(),
            &localized("app.settings.select_migration_data"),
        )
        .ok()
    }

    pub(crate) fn finish_data_replacement(&mut self) {
        self.personalization_dirty_ = false;
        self.personalization_preview_dirty_ = false;
        self.personalization_save_requested_ = false;
        self.dock_settings_dirty_ = false;
        self.dock_settings_preview_dirty_ = false;
        self.dock_settings_save_requested_ = false;
        self.general_settings_dirty_ = false;
        self.topbar_settings_dirty_ = false;
        self.category_settings_dirty_ = false;
        self.category_settings_save_requested_ = false;
        if let Some(callback) = self.restart_callback_.as_mut() {
            callback();
        }
    }

    pub(crate) fn migrate_data_from_selected(&mut self, selected: &Path) -> Result<(), String> {
        let fail_title = localized("app.settings.migrate_data_failed");
        let mut source_data = selected.to_path_buf();
        let mut source_legacy_widgets = PathBuf::new();
        let nested_data = selected.join("data");
        if looks_like_neatpane_data_directory(&nested_data) {
            source_data = nested_data;
            source_legacy_widgets = selected.join("widgets");
        } else if selected
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| name.eq_ignore_ascii_case("data"))
        {
            source_legacy_widgets = parent_path_or_empty(selected).join("widgets");
        }
        if !source_legacy_widgets.is_dir() {
            source_legacy_widgets = PathBuf::new();
        }

        let target_data = get_data_directory_path();
        if !looks_like_neatpane_data_directory(&source_data)
            || paths_overlap(&source_data, &target_data)
            || (!source_legacy_widgets.as_os_str().is_empty()
                && paths_overlap(&source_legacy_widgets, &target_data))
        {
            return Err(localized("app.settings.migrate_data_invalid"));
        }

        let mut state_root = get_package_local_state_path();
        if state_root.as_os_str().is_empty() {
            state_root = parent_path_or_empty(&target_data);
        }

        let now = unsafe { GetLocalTime() };
        let (process_id, tick) = unsafe { (GetCurrentProcessId(), GetTickCount64()) };
        let token = format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}-{}-{}",
            now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond, process_id, tick
        );

        let migration_root = state_root.join("TempState").join("PortableMigration");
        let staging_data = migration_root.join(format!("staging-{token}"));

        let copy_result = copy_data_tree(&source_data, &staging_data);
        let mut staged = copy_result.ok;
        let mut stage_error = copy_result.error;
        if staged && !source_legacy_widgets.as_os_str().is_empty() {
            let legacy_import = import_legacy_loose_widget_pairs(
                &source_legacy_widgets,
                &staging_data.join("widgets"),
            );
            staged = legacy_import.ok;
            if !staged {
                stage_error = if legacy_import.error.is_empty() {
                    "legacy component import failed".to_owned()
                } else {
                    legacy_import.error
                };
                output_debug_line(&format!(
                    "NeatPane: legacy component import failed: {stage_error}\n"
                ));
            }
        }
        if !staged || !looks_like_neatpane_data_directory(&staging_data) {
            if staged && stage_error.is_empty() {
                stage_error = "staged data validation failed".to_owned();
            }
            output_debug_line(&format!(
                "NeatPane: data migration staging failed: {stage_error}\n"
            ));
            let _ = std::fs::remove_dir_all(&staging_data);
            let mut message = fail_title;
            if !stage_error.is_empty() {
                message.push_str("\n\n");
                message.push_str(&stage_error);
            }
            return Err(message);
        }

        if let Err(queue_error) = queue(&state_root, &token) {
            output_debug_line(&format!(
                "NeatPane: cannot queue data migration: {queue_error}\n"
            ));
            let _ = std::fs::remove_dir_all(&staging_data);
            let mut message = fail_title;
            message.push_str("\n\n");
            message.push_str(&queue_error);
            return Err(message);
        }

        self.finish_data_replacement();
        Ok(())
    }

    pub fn migrate_all_data(&mut self) {
        let title = localized("app.settings.data_migration");
        let fail_title = localized("app.settings.migrate_data_failed");
        let selected =
            match pick_folder(self.hwnd_, &localized("app.settings.select_migration_data")) {
                Ok(path) => path,
                Err(error) if is_cancelled(&error) => return,
                Err(_) => {
                    message_box(self.hwnd_, &fail_title, &title, MB_OK | MB_ICONERROR);
                    return;
                }
            };

        let mut source_data = selected.clone();
        let mut source_legacy_widgets = PathBuf::new();
        let nested_data = selected.join("data");
        if looks_like_neatpane_data_directory(&nested_data) {
            source_data = nested_data;
            source_legacy_widgets = selected.join("widgets");
        } else if selected
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| name.eq_ignore_ascii_case("data"))
        {
            source_legacy_widgets = parent_path_or_empty(&selected).join("widgets");
        }
        if !source_legacy_widgets.is_dir() {
            source_legacy_widgets = PathBuf::new();
        }

        let target_data = get_data_directory_path();
        if !looks_like_neatpane_data_directory(&source_data)
            || paths_overlap(&source_data, &target_data)
            || (!source_legacy_widgets.as_os_str().is_empty()
                && paths_overlap(&source_legacy_widgets, &target_data))
        {
            message_box(
                self.hwnd_,
                &localized("app.settings.migrate_data_invalid"),
                &title,
                MB_OK | MB_ICONWARNING,
            );
            return;
        }

        if message_box(
            self.hwnd_,
            &localized("app.settings.migrate_data_confirm"),
            &title,
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        ) != IDYES.0
        {
            return;
        }

        let mut state_root = get_package_local_state_path();
        if state_root.as_os_str().is_empty() {
            state_root = parent_path_or_empty(&target_data);
        }

        // SAFETY: no pointer arguments.
        let now = unsafe { GetLocalTime() };
        // SAFETY: returns plain process/tick values.
        let (process_id, tick) = unsafe { (GetCurrentProcessId(), GetTickCount64()) };
        let token = format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}-{}-{}",
            now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond, process_id, tick
        );

        let migration_root = state_root.join("TempState").join("PortableMigration");
        let staging_data = migration_root.join(format!("staging-{token}"));

        let copy_result = copy_data_tree(&source_data, &staging_data);
        let mut staged = copy_result.ok;
        let mut stage_error = copy_result.error;
        if staged && !source_legacy_widgets.as_os_str().is_empty() {
            let legacy_import = import_legacy_loose_widget_pairs(
                &source_legacy_widgets,
                &staging_data.join("widgets"),
            );
            staged = legacy_import.ok;
            if !staged {
                stage_error = if legacy_import.error.is_empty() {
                    "legacy component import failed".to_owned()
                } else {
                    legacy_import.error
                };
                output_debug_line(&format!(
                    "NeatPane: legacy component import failed: {stage_error}\n"
                ));
            }
        }
        if !staged || !looks_like_neatpane_data_directory(&staging_data) {
            if staged && stage_error.is_empty() {
                stage_error = "staged data validation failed".to_owned();
            }
            output_debug_line(&format!(
                "NeatPane: data migration staging failed: {stage_error}\n"
            ));
            let _ = std::fs::remove_dir_all(&staging_data);
            let mut message = fail_title.clone();
            if !stage_error.is_empty() {
                message.push_str("\n\n");
                message.push_str(&stage_error);
            }
            message_box(self.hwnd_, &message, &title, MB_OK | MB_ICONERROR);
            return;
        }

        if let Err(queue_error) = queue(&state_root, &token) {
            output_debug_line(&format!(
                "NeatPane: cannot queue data migration: {queue_error}\n"
            ));
            let _ = std::fs::remove_dir_all(&staging_data);
            let mut message = fail_title;
            message.push_str("\n\n");
            message.push_str(&queue_error);
            message_box(self.hwnd_, &message, &title, MB_OK | MB_ICONERROR);
            return;
        }

        self.restart_after_data_replacement("app.settings.migrate_data_success");
    }

    // ── Autostart ───────────────────────────────────────────────────────

    #[must_use]
    pub fn is_auto_start_enabled(&self) -> bool {
        if is_packaged() {
            if !self.packaged_auto_start_state_known_.get() {
                let state = crate::deployment_context::get_packaged_auto_start_state();
                self.packaged_auto_start_enabled_
                    .set(is_packaged_auto_start_state_enabled(state));
                self.packaged_auto_start_state_known_.set(true);
            }
            return self.packaged_auto_start_enabled_.get();
        }
        is_auto_start_task_registered()
    }

    pub fn set_auto_start(&self, enable: bool) {
        if is_packaged() {
            let other_auto_start = read_portable_auto_start_command();
            if enable && !other_auto_start.is_empty() {
                let confirmation = localized_format(
                    "app.settings.auto_start_portable_conflict",
                    &[&other_auto_start],
                );
                if message_box(
                    self.hwnd_,
                    &confirmation,
                    &localized("app.settings.auto_start"),
                    MB_YESNO | MB_ICONWARNING,
                ) == IDYES.0
                {
                    shell_open_text("ms-settings:startupapps");
                }
                return;
            }

            let state = set_packaged_auto_start_enabled(enable);
            if state != PackagedAutoStartState::Unavailable {
                self.packaged_auto_start_state_known_.set(true);
                self.packaged_auto_start_enabled_
                    .set(is_packaged_auto_start_state_enabled(state));
            }

            if enable && !self.packaged_auto_start_enabled_.get() {
                if state == PackagedAutoStartState::DisabledByUser {
                    if message_box(
                        self.hwnd_,
                        &localized("app.settings.auto_start_manual_required"),
                        &localized("app.settings.auto_start"),
                        MB_YESNO | MB_ICONINFORMATION,
                    ) == IDYES.0
                    {
                        shell_open_text("ms-settings:startupapps");
                    }
                } else if state == PackagedAutoStartState::DisabledByPolicy {
                    message_box(
                        self.hwnd_,
                        &localized("app.settings.auto_start_policy_disabled"),
                        &localized("app.settings.auto_start"),
                        MB_OK | MB_ICONWARNING,
                    );
                } else {
                    message_box(
                        self.hwnd_,
                        &localized("app.settings.auto_start_enable_failed"),
                        &localized("app.settings.auto_start"),
                        MB_OK | MB_ICONERROR,
                    );
                }
            } else if !enable && self.packaged_auto_start_enabled_.get() {
                if state == PackagedAutoStartState::EnabledByPolicy {
                    message_box(
                        self.hwnd_,
                        &localized("app.settings.auto_start_policy_enabled"),
                        &localized("app.settings.auto_start"),
                        MB_OK | MB_ICONWARNING,
                    );
                } else {
                    message_box(
                        self.hwnd_,
                        &localized("app.settings.auto_start_disable_failed"),
                        &localized("app.settings.auto_start"),
                        MB_OK | MB_ICONERROR,
                    );
                }
            }
            return;
        }

        if enable {
            let installed_state = get_installed_packaged_auto_start_state();
            if is_packaged_auto_start_state_enabled(installed_state) {
                if message_box(
                    self.hwnd_,
                    &localized("app.settings.auto_start_installed_conflict"),
                    &localized("app.settings.auto_start"),
                    MB_YESNO | MB_ICONWARNING,
                ) == IDYES.0
                {
                    shell_open_text("ms-settings:startupapps");
                }
                return;
            }
        }

        let mut path = vec![0u16; 260];
        // SAFETY: `path` is a writable MAX_PATH buffer.
        let length = unsafe { GetModuleFileNameW(None, &mut path) };
        let exe_path = if length == 0 {
            String::new()
        } else {
            String::from_utf16_lossy(&path[..length as usize])
        };

        if enable {
            if !register_auto_start_task(&exe_path) {
                run_elevated_autostart(&mut path, "--register-autostart");
            }
        } else if !unregister_auto_start_task() {
            run_elevated_autostart(&mut path, "--unregister-autostart");
        }

        let sub_key = unique_wide(K_AUTO_START_RUN_SUB_KEY);
        let value_name = unique_wide(K_AUTO_START_RUN_VALUE);
        // SAFETY: registry key/value strings are NUL-terminated; key closed.
        unsafe {
            let mut key = windows::Win32::System::Registry::HKEY::default();
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(sub_key.as_ptr()),
                None,
                KEY_SET_VALUE,
                &mut key,
            )
            .is_ok()
            {
                let _ = RegDeleteValueW(key, PCWSTR(value_name.as_ptr()));
                let _ = RegCloseKey(key);
            }
        }
    }
}

fn unique_wide(value: &str) -> Vec<u16> {
    wide_z(value)
}

fn run_elevated_autostart(path: &mut [u16], parameters: &str) {
    let verb = wide_z("runas");
    let parameters_wide = wide_z(parameters);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(path.as_ptr()),
        lpParameters: PCWSTR(parameters_wide.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: SHELLEXECUTEINFOW fields point to live NUL-terminated strings.
    if unsafe { ShellExecuteExW(&mut info) }.is_ok() && !info.hProcess.is_invalid() {
        // SAFETY: the process handle comes from ShellExecuteExW and is closed once.
        unsafe {
            let _ = WaitForSingleObject(info.hProcess, 15000);
            let _ = windows::Win32::Foundation::CloseHandle(info.hProcess);
        }
    }
}
