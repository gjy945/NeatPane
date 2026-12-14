//! Port of the legacy `src/dock_settings.h/.cpp`.
//!
//! Settings model for the Dock bar and the system taskbar policy. The Win32
//! taskbar controller is ported separately below once its hook protocol is in
//! place.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{fence, AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::thread::JoinHandle;

use windows::core::{PCSTR, PCWSTR};
use windows::core::BOOL;
use windows::Win32::Foundation::{
    CloseHandle, FreeLibrary, GetLastError, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND,
    ERROR_INVALID_FUNCTION, ERROR_NOT_ENOUGH_MEMORY, ERROR_PROCESS_ABORTED, ERROR_TIMEOUT, HANDLE,
    HINSTANCE, HWND, INVALID_HANDLE_VALUE, LPARAM, WPARAM, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::Storage::FileSystem::SYNCHRONIZE;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::Memory::{CreateFileMappingW, MapViewOfFile, FILE_MAP_ALL_ACCESS, PAGE_READWRITE};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegGetValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, KEY_WRITE, REG_BINARY, REG_DWORD,
    REG_SAM_FLAGS, RRF_RT_REG_DWORD,
};
use windows::Win32::System::SystemInformation::{GetTickCount64, GetWindowsDirectoryW, OSVERSIONINFOW};
use windows::Win32::System::Threading::{
    CreateEventW, CreateProcessW, GetCurrentProcessId, OpenProcess, ResetEvent, SetEvent,
    TerminateProcess, WaitForMultipleObjects, WaitForSingleObject, PROCESS_ACCESS_RIGHTS,
    PROCESS_INFORMATION, PROCESS_TERMINATE, STARTUPINFOW,
};
use windows::Win32::UI::Shell::{
    SHAppBarMessage, ABE_BOTTOM, ABE_TOP, ABM_GETSTATE, ABM_GETTASKBARPOS, ABM_SETPOS,
    ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowW, GetClassNameW, IsWindow, PostMessageW, RegisterWindowMessageW,
    GetWindowThreadProcessId, SendMessageTimeoutW, SendNotifyMessageW, SetWindowPos,
    SetWindowsHookExW, UnhookWindowsHookEx, HOOKPROC, HWND_BROADCAST, SMTO_ABORTIFHUNG,
    SMTO_BLOCK, SMTO_NORMAL, SWP_NOACTIVATE, SWP_NOZORDER, WH_CALLWNDPROC, WM_NULL,
    WM_SETTINGCHANGE, WM_THEMECHANGED, WM_USER,
};

use crate::data_paths::get_data_file_path;
use crate::taskbar_hook_protocol::{
    self as protocol, SharedState, MAXIMUM_TASKBAR_TARGETS, STATUS_APPLIED, STATUS_CONNECTED,
    STATUS_FAILED, STATUS_IDLE, STATUS_INJECTING, STYLE_ACRYLIC_BACKDROP, STYLE_GLASS_BACKDROP,
};
use crate::dock_settings_rules;
use crate::personalization::{
    make_appearance_preset, normalize_appearance_preset_id, PersonalizationSettings,
    APPEARANCE_PRESET_ACRYLIC_DARK, APPEARANCE_PRESET_ACRYLIC_LIGHT,
    APPEARANCE_PRESET_CUSTOM, APPEARANCE_PRESET_TASKBAR_TRANSPARENT,
};

pub const DOCK_MINIMUM_SCALE: f32 = 0.50;
pub const DOCK_MAXIMUM_SCALE: f32 = 1.00;

#[must_use]
pub fn clamp_dock_scale(scale: f32) -> f32 {
    scale.clamp(DOCK_MINIMUM_SCALE, DOCK_MAXIMUM_SCALE)
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DockPosition {
    #[default]
    Bottom,
    Top,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DockMonitorScope {
    #[default]
    First,
    Last,
    All,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SystemTaskbarBackdropRuntimeState {
    #[default]
    Disabled,
    Loading,
    Active,
    Unsupported,
    Failed,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SystemTaskbarThemeMode {
    #[default]
    Native,
    FollowGlobal,
    Dark,
    Light,
    GlassDark,
    GlassLight,
    AcrylicDark,
    AcrylicLight,
    Custom,
    Transparent,
}

/// How the Windows taskbar is treated when the Dock bar is enabled.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SystemTaskbarPolicy {
    #[default]
    Keep,
    AutoHide,
    Top,
}

impl SystemTaskbarPolicy {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::AutoHide => "autoHide",
            Self::Top => "top",
            Self::Keep => "keep",
        }
    }

    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "autoHide" => Some(Self::AutoHide),
            "top" => Some(Self::Top),
            "keep" => Some(Self::Keep),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SystemTaskbarDynamicRule {
    pub enabled: bool,
    pub theme_mode: SystemTaskbarThemeMode,
    /// -1 follows the selected theme.
    pub content_theme: i32,
    pub appearance: PersonalizationSettings,
}

impl Default for SystemTaskbarDynamicRule {
    fn default() -> Self {
        Self {
            enabled: false,
            theme_mode: SystemTaskbarThemeMode::Native,
            content_theme: -1,
            appearance: PersonalizationSettings::acrylic_dark_preset(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct SystemTaskbarTargetAppearance {
    pub taskbar: HWND,
    pub enabled: bool,
    pub appearance: PersonalizationSettings,
}

impl Default for SystemTaskbarTargetAppearance {
    fn default() -> Self {
        Self {
            taskbar: HWND::default(),
            enabled: false,
            appearance: PersonalizationSettings::dark_preset(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct DockSettings {
    pub position: DockPosition,
    pub edge_attached: bool,
    // Legacy field name retained in the persisted format. This now controls
    // only the hotkey trigger; edge-swipe invocation is independently enabled.
    pub floating_shortcut_mode: bool,
    pub floating_hotkey_modifiers: u32,
    pub floating_hotkey_virtual_key: u32,
    pub floating_edge_swipe_enabled: bool,
    pub monitor_scope: DockMonitorScope,
    pub show_windows_button: bool,
    // Legacy persisted fields kept for layout compatibility. Running
    // applications and hover previews are now unconditional Dock features.
    pub show_running_apps: bool,
    pub show_window_previews: bool,
    pub show_frequent_items: bool,
    pub keep_when_desktop_hidden: bool,
    pub frequent_item_count: i32,
    pub thickness_scale: f32,
    pub system_taskbar_auto_hide: bool,
    pub system_taskbar_policy: SystemTaskbarPolicy,
    /// 0 = left aligned, 1 = centered.
    pub system_taskbar_alignment: i32,
    pub system_taskbar_backdrop_enabled: bool,
    pub system_taskbar_follow_personalization: bool,
    /// -1 follows the global theme, 0 = light, 1 = dark.
    pub system_taskbar_content_theme: i32,
    pub system_taskbar_appearance: PersonalizationSettings,
    pub system_taskbar_visible_window: SystemTaskbarDynamicRule,
    pub system_taskbar_maximized_window: SystemTaskbarDynamicRule,
    pub system_taskbar_shell_ui: SystemTaskbarDynamicRule,
}

impl Default for DockSettings {
    fn default() -> Self {
        Self {
            position: DockPosition::Bottom,
            edge_attached: false,
            floating_shortcut_mode: true,
            floating_hotkey_modifiers: 0x0001 | 0x0002,
            floating_hotkey_virtual_key: u32::from(b'D'),
            floating_edge_swipe_enabled: true,
            monitor_scope: DockMonitorScope::First,
            show_windows_button: true,
            show_running_apps: true,
            show_window_previews: true,
            show_frequent_items: false,
            keep_when_desktop_hidden: false,
            frequent_item_count: 3,
            thickness_scale: 1.0,
            system_taskbar_auto_hide: false,
            system_taskbar_policy: SystemTaskbarPolicy::Keep,
            system_taskbar_alignment: 1,
            system_taskbar_backdrop_enabled: false,
            system_taskbar_follow_personalization: true,
            system_taskbar_content_theme: -1,
            system_taskbar_appearance: PersonalizationSettings::acrylic_dark_preset(),
            system_taskbar_visible_window: SystemTaskbarDynamicRule::default(),
            system_taskbar_maximized_window: SystemTaskbarDynamicRule::default(),
            system_taskbar_shell_ui: SystemTaskbarDynamicRule::default(),
        }
    }
}

/// Normalises the settings before they are applied.
pub fn normalize_dock_settings(settings: &mut DockSettings) {
    dock_settings_rules::normalize_always_enabled_features(
        &mut settings.show_running_apps,
        &mut settings.show_window_previews,
    );
}

/// Migrates the legacy `systemTaskbarAutoHide` boolean into the policy field.
#[must_use]
pub fn resolve_system_taskbar_policy(
    legacy_auto_hide: bool,
    policy: SystemTaskbarPolicy,
) -> SystemTaskbarPolicy {
    if policy == SystemTaskbarPolicy::Keep && legacy_auto_hide {
        SystemTaskbarPolicy::AutoHide
    } else {
        policy
    }
}

impl SystemTaskbarThemeMode {
    #[must_use]
    pub fn from_index(value: i32) -> Self {
        match value {
            1 => Self::FollowGlobal,
            2 => Self::Dark,
            3 => Self::Light,
            4 => Self::GlassDark,
            5 => Self::GlassLight,
            6 => Self::AcrylicDark,
            7 => Self::AcrylicLight,
            8 => Self::Custom,
            9 => Self::Transparent,
            _ => Self::Native,
        }
    }

    #[must_use]
    pub fn as_index(self) -> i32 {
        match self {
            Self::Native => 0,
            Self::FollowGlobal => 1,
            Self::Dark => 2,
            Self::Light => 3,
            Self::GlassDark => 4,
            Self::GlassLight => 5,
            Self::AcrylicDark => 6,
            Self::AcrylicLight => 7,
            Self::Custom => 8,
            Self::Transparent => 9,
        }
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

fn find_value_start(text: &str, field: &str) -> Option<usize> {
    let marker = format!("\"{field}\"");
    let marker_position = text.find(&marker)?;
    let colon = text[marker_position..].find(':')? + marker_position;
    text[colon + 1..]
        .find(|ch: char| !matches!(ch, ' ' | '\t' | '\r' | '\n'))
        .map(|offset| colon + 1 + offset)
}

fn read_bool_field(text: &str, field: &str) -> Option<bool> {
    let start = find_value_start(text, field)?;
    let rest = &text[start..];
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

fn read_double_field(text: &str, field: &str) -> Option<f64> {
    let start = find_value_start(text, field)?;
    let bytes = &text.as_bytes()[start..];
    let mut index = 0;
    if index < bytes.len() && (bytes[index] == b'+' || bytes[index] == b'-') {
        index += 1;
    }
    let integer_start = index;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
    }
    let mut has_digits = index > integer_start;
    if index < bytes.len() && bytes[index] == b'.' {
        index += 1;
        let fraction_start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        has_digits |= index > fraction_start;
    }
    if !has_digits {
        return None;
    }
    if index < bytes.len() && (bytes[index] == b'e' || bytes[index] == b'E') {
        let mut exponent_end = index + 1;
        if exponent_end < bytes.len()
            && (bytes[exponent_end] == b'+' || bytes[exponent_end] == b'-')
        {
            exponent_end += 1;
        }
        let exponent_start = exponent_end;
        while exponent_end < bytes.len() && bytes[exponent_end].is_ascii_digit() {
            exponent_end += 1;
        }
        if exponent_end > exponent_start {
            index = exponent_end;
        }
    }
    let value = text[start..start + index].parse::<f64>().ok()?;
    value.is_finite().then_some(value)
}

fn read_string_field(text: &str, field: &str) -> Option<String> {
    let marker = format!("\"{field}\"");
    let marker_position = text.find(&marker)?;
    let colon = text[marker_position..].find(':')? + marker_position;
    let open = text[colon..].find('"')? + colon;
    let close = text[open + 1..].find('"')? + open + 1;
    Some(text[open + 1..close].to_owned())
}

fn read_dynamic_rule(text: &str, prefix: &str, rule: &mut SystemTaskbarDynamicRule) {
    let key = |suffix: &str| format!("{prefix}{suffix}");
    if let Some(value) = read_bool_field(text, &key("Enabled")) {
        rule.enabled = value;
    }
    if let Some(value) = read_double_field(text, &key("Mode")) {
        rule.theme_mode = SystemTaskbarThemeMode::from_index((value as i32).clamp(0, 9));
    }
    if let Some(value) = read_double_field(text, &key("ContentTheme")) {
        rule.content_theme = (value as i32).clamp(-1, 1);
    }

    let style = &mut rule.appearance;
    if let Some(value) = read_double_field(text, &key("BackgroundR")) {
        style.widget_bg_r = value as f32;
    }
    if let Some(value) = read_double_field(text, &key("BackgroundG")) {
        style.widget_bg_g = value as f32;
    }
    if let Some(value) = read_double_field(text, &key("BackgroundB")) {
        style.widget_bg_b = value as f32;
    }
    if let Some(value) = read_double_field(text, &key("BorderR")) {
        style.widget_border_r = value as f32;
    }
    if let Some(value) = read_double_field(text, &key("BorderG")) {
        style.widget_border_g = value as f32;
    }
    if let Some(value) = read_double_field(text, &key("BorderB")) {
        style.widget_border_b = value as f32;
    }
    if let Some(value) = read_double_field(text, &key("BackgroundAlpha")) {
        style.widget_alpha = value as f32;
    }
    if let Some(value) = read_double_field(text, &key("BorderAlpha")) {
        style.widget_border_alpha = value as f32;
    }
    if let Some(value) = read_double_field(text, &key("BlurRadius")) {
        style.glass_blur_radius = value as f32;
    }
    if let Some(value) = read_bool_field(text, &key("GlassEnabled")) {
        style.glass_enabled = value;
    }
    if let Some(value) = read_bool_field(text, &key("AcrylicEnabled")) {
        style.acrylic_enabled = value;
    }
    style.background_preset = APPEARANCE_PRESET_CUSTOM;
}

fn write_dynamic_rule(text: &mut String, prefix: &str, rule: &SystemTaskbarDynamicRule) {
    let style = &rule.appearance;
    let mut line = |name: &str, value: String| {
        text.push_str(&format!("  \"{prefix}{name}\": {value},\n"));
    };
    line("Enabled", rule.enabled.to_string());
    line("Mode", rule.theme_mode.as_index().to_string());
    line("ContentTheme", rule.content_theme.to_string());
    line("BackgroundR", style.widget_bg_r.to_string());
    line("BackgroundG", style.widget_bg_g.to_string());
    line("BackgroundB", style.widget_bg_b.to_string());
    line("BorderR", style.widget_border_r.to_string());
    line("BorderG", style.widget_border_g.to_string());
    line("BorderB", style.widget_border_b.to_string());
    line("BackgroundAlpha", style.widget_alpha.to_string());
    line("BorderAlpha", style.widget_border_alpha.to_string());
    line("GlassEnabled", style.glass_enabled.to_string());
    line("AcrylicEnabled", style.acrylic_enabled.to_string());
    line("BlurRadius", style.glass_blur_radius.to_string());
}

/// Returns the Dock settings file path.
#[must_use]
pub fn get_dock_settings_path() -> PathBuf {
    get_data_file_path("NeatPane.dock.json")
}

/// Builds the fully transparent taskbar appearance used by the preset.
#[must_use]
pub fn make_transparent_taskbar_appearance() -> PersonalizationSettings {
    PersonalizationSettings {
        widget_bg_r: 0.0,
        widget_bg_g: 0.0,
        widget_bg_b: 0.0,
        widget_alpha: 0.0,
        widget_border_r: 0.0,
        widget_border_g: 0.0,
        widget_border_b: 0.0,
        widget_border_alpha: 0.0,
        gradient_end_a: 0.0,
        background_preset: APPEARANCE_PRESET_TASKBAR_TRANSPARENT,
        glass_enabled: false,
        acrylic_enabled: false,
        ..PersonalizationSettings::dark_preset()
    }
}

fn shell_tray_window() -> Option<HWND> {
    let class_name = wide("Shell_TrayWnd");
    // SAFETY: the class name is NUL-terminated and the window name is null.
    unsafe { FindWindowW(PCWSTR(class_name.as_ptr()), PCWSTR::null()).ok() }
}

fn system_taskbar_state() -> u32 {
    let mut data = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        ..APPBARDATA::default()
    };
    // SAFETY: `data` is a valid APPBARDATA with its size filled in.
    (unsafe { SHAppBarMessage(ABM_GETSTATE, &mut data) }) as u32
}

/// Returns whether the Windows taskbar is set to auto-hide.
#[must_use]
pub fn is_system_taskbar_auto_hide_enabled() -> bool {
    (system_taskbar_state() & ABS_AUTOHIDE) != 0
}

/// Sets the Windows taskbar auto-hide state.
pub fn set_system_taskbar_auto_hide_enabled(enabled: bool) -> bool {
    let mut data = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        ..APPBARDATA::default()
    };
    data.hWnd = shell_tray_window().unwrap_or_default();
    // SAFETY: `data` is a valid APPBARDATA with its size filled in.
    let current_state = (unsafe { SHAppBarMessage(ABM_GETSTATE, &mut data) }) as u32;
    let current = (current_state & ABS_AUTOHIDE) != 0;
    if current == enabled {
        return true;
    }

    let new_state = if enabled {
        current_state | ABS_AUTOHIDE
    } else {
        current_state & !ABS_AUTOHIDE
    };
    data.lParam = LPARAM(new_state as isize);
    // SAFETY: `data` is a valid APPBARDATA with its size filled in.
    unsafe { SHAppBarMessage(ABM_SETSTATE, &mut data) };
    is_system_taskbar_auto_hide_enabled() == enabled
}

const STUCK_RECTS_KEY: &str =
    "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StuckRects3";
const EXPLORER_ADVANCED_KEY: &str =
    "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced";
const PERSONALIZE_KEY: &str =
    "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize";

fn read_taskbar_edge_byte() -> Option<u8> {
    let sub_key = wide(STUCK_RECTS_KEY);
    let mut key = HKEY::default();
    // SAFETY: the key name is NUL-terminated; `key` receives the handle.
    if unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub_key.as_ptr()),
            None,
            KEY_READ,
            &mut key,
        )
    } != windows::Win32::Foundation::ERROR_SUCCESS
    {
        return None;
    }

    let value_name = wide("Settings");
    let mut value_type = REG_BINARY;
    let mut size = 0u32;
    // SAFETY: the name is NUL-terminated and all out-pointers are writable.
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
    if query != windows::Win32::Foundation::ERROR_SUCCESS || size < 12 || value_type != REG_BINARY {
        let _ = unsafe { RegCloseKey(key) };
        return None;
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
    if query != windows::Win32::Foundation::ERROR_SUCCESS {
        let _ = unsafe { RegCloseKey(key) };
        return None;
    }
    let _ = unsafe { RegCloseKey(key) };
    Some(buffer[11])
}

fn broadcast_setting_change(value: &str) {
    let value = wide(value);
    let mut ignored = 0usize;
    // SAFETY: the string is NUL-terminated and outlives the call.
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(value.as_ptr() as isize),
            windows::Win32::UI::WindowsAndMessaging::SEND_MESSAGE_TIMEOUT_FLAGS(
                SMTO_ABORTIFHUNG.0 | SMTO_NORMAL.0,
            ),
            1500,
            Some(&mut ignored),
        );
    }
}

/// Moves the Windows taskbar to the top or bottom edge through StuckRects3.
pub fn set_system_taskbar_edge_top(top: bool) -> bool {
    let sub_key = wide(STUCK_RECTS_KEY);
    let mut key = HKEY::default();
    // SAFETY: the key name is NUL-terminated; `key` receives the handle.
    if unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub_key.as_ptr()),
            None,
            REG_SAM_FLAGS(KEY_READ.0 | KEY_WRITE.0),
            &mut key,
        )
    } != windows::Win32::Foundation::ERROR_SUCCESS
    {
        return false;
    }

    let value_name = wide("Settings");
    let mut value_type = REG_BINARY;
    let mut size = 0u32;
    // SAFETY: the name is NUL-terminated and all out-pointers are writable.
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
    if query != windows::Win32::Foundation::ERROR_SUCCESS || size < 12 || value_type != REG_BINARY {
        let _ = unsafe { RegCloseKey(key) };
        return false;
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
    if query != windows::Win32::Foundation::ERROR_SUCCESS {
        let _ = unsafe { RegCloseKey(key) };
        return false;
    }

    // Byte 11 is the edge: 1 = top, 3 = bottom.
    buffer[11] = if top { 1 } else { 3 };
    // SAFETY: the buffer outlives the call.
    let set_result = unsafe {
        RegSetValueExW(
            key,
            PCWSTR(value_name.as_ptr()),
            None,
            REG_BINARY,
            Some(&buffer),
        )
    };
    let _ = unsafe { RegCloseKey(key) };
    if set_result != windows::Win32::Foundation::ERROR_SUCCESS {
        return false;
    }

    broadcast_setting_change("TraySettings");
    restart_windows_explorer()
}

/// Returns whether the Windows taskbar currently sits on the top edge.
#[must_use]
pub fn is_system_taskbar_edge_top() -> bool {
    read_taskbar_edge_byte() == Some(1)
}

/// Restores the taskbar auto-hide and edge state captured at startup.
pub fn restore_system_taskbar_to_original(original_auto_hide: bool, original_edge_top: bool) {
    set_system_taskbar_auto_hide_enabled(original_auto_hide);
    if is_system_taskbar_edge_top() != original_edge_top {
        set_system_taskbar_edge_top(original_edge_top);
    }
}

/// Applies the Keep / AutoHide / Top policy.
pub fn set_system_taskbar_policy(policy: SystemTaskbarPolicy) -> bool {
    let Some(taskbar) = shell_tray_window() else {
        return false;
    };

    let want_auto_hide = policy == SystemTaskbarPolicy::AutoHide;
    if !set_system_taskbar_auto_hide_enabled(want_auto_hide) {
        return false;
    }

    if policy != SystemTaskbarPolicy::Top {
        if is_system_taskbar_edge_top() {
            set_system_taskbar_edge_top(false);
        }

        let edge = if policy == SystemTaskbarPolicy::AutoHide {
            ABS_AUTOHIDE
        } else {
            0
        };
        let mut position = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: taskbar,
            uEdge: ABE_BOTTOM,
            ..APPBARDATA::default()
        };
        // SAFETY: `position` is a valid APPBARDATA owned by this frame.
        if unsafe { SHAppBarMessage(ABM_GETTASKBARPOS, &mut position) } != 0 {
            position.lParam = LPARAM(edge as isize);
            // SAFETY: same structure, still valid.
            unsafe { SHAppBarMessage(ABM_SETPOS, &mut position) };
            // SAFETY: the taskbar handle is valid.
            let _ = unsafe {
                SetWindowPos(
                    taskbar,
                    None,
                    position.rc.left,
                    position.rc.top,
                    position.rc.right - position.rc.left,
                    position.rc.bottom - position.rc.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };
        }
        return true;
    }

    if set_system_taskbar_edge_top(true) {
        return true;
    }

    let mut monitor_info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..MONITORINFO::default()
    };
    // SAFETY: the monitor info structure is writable and correctly sized.
    if !unsafe {
        GetMonitorInfoW(
            MonitorFromWindow(taskbar, MONITOR_DEFAULTTOPRIMARY),
            &mut monitor_info,
        )
    }
    .as_bool()
    {
        return false;
    }

    let mut position = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: taskbar,
        uEdge: ABE_TOP,
        rc: monitor_info.rcMonitor,
        ..APPBARDATA::default()
    };
    position.rc.bottom =
        position.rc.top + (monitor_info.rcMonitor.bottom - monitor_info.rcMonitor.top) / 40;
    // SAFETY: `position` is a valid APPBARDATA owned by this frame.
    unsafe { SHAppBarMessage(ABM_SETPOS, &mut position) };
    // SAFETY: the taskbar handle is valid.
    let _ = unsafe {
        SetWindowPos(
            taskbar,
            None,
            position.rc.left,
            position.rc.top,
            position.rc.right - position.rc.left,
            position.rc.bottom - position.rc.top,
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
    };
    true
}

fn read_dword_value(sub_key: &str, value_name: &str, default: u32) -> u32 {
    let sub_key = wide(sub_key);
    let value_name = wide(value_name);
    let mut value = default;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: the names are NUL-terminated and the buffer is `size` bytes.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(sub_key.as_ptr()),
            PCWSTR(value_name.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast::<c_void>()),
            Some(&mut size),
        )
    };
    if result != windows::Win32::Foundation::ERROR_SUCCESS {
        return default;
    }
    value
}

fn write_dword_value(sub_key: &str, value_name: &str, value: u32) -> bool {
    let sub_key = wide(sub_key);
    let value_name = wide(value_name);
    let mut key = HKEY::default();
    // SAFETY: the names are NUL-terminated; `key` receives the handle.
    if unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub_key.as_ptr()),
            None,
            PCWSTR::null(),
            windows::Win32::System::Registry::REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        )
    } != windows::Win32::Foundation::ERROR_SUCCESS
    {
        return false;
    }
    let bytes = value.to_ne_bytes();
    // SAFETY: the value name is NUL-terminated and `bytes` outlives the call.
    let result = unsafe {
        RegSetValueExW(
            key,
            PCWSTR(value_name.as_ptr()),
            None,
            REG_DWORD,
            Some(&bytes),
        )
    };
    let _ = unsafe { RegCloseKey(key) };
    result == windows::Win32::Foundation::ERROR_SUCCESS
}

/// Returns whether the Windows taskbar is centered.
#[must_use]
pub fn is_system_taskbar_alignment_centered() -> bool {
    read_dword_value(EXPLORER_ADVANCED_KEY, "TaskbarAl", 1) != 0
}

/// Sets the Windows taskbar alignment.
pub fn set_system_taskbar_alignment_centered(centered: bool) -> bool {
    if !write_dword_value(EXPLORER_ADVANCED_KEY, "TaskbarAl", u32::from(centered)) {
        return false;
    }
    broadcast_setting_change("TraySettings");
    is_system_taskbar_alignment_centered() == centered
}

/// Returns whether the Windows shell uses the light theme.
#[must_use]
pub fn is_windows_system_light_theme_enabled() -> bool {
    read_dword_value(PERSONALIZE_KEY, "SystemUsesLightTheme", 1) != 0
}

/// Sets the Windows shell light theme.
pub fn set_windows_system_light_theme_enabled(enabled: bool) -> bool {
    if !write_dword_value(PERSONALIZE_KEY, "SystemUsesLightTheme", u32::from(enabled)) {
        return false;
    }
    broadcast_setting_change("ImmersiveColorSet");
    // SAFETY: broadcasting a parameterless message needs no pointers.
    let _ = unsafe { SendNotifyMessageW(HWND_BROADCAST, WM_THEMECHANGED, WPARAM(0), LPARAM(0)) };
    is_windows_system_light_theme_enabled() == enabled
}

/// Restarts Explorer through its clean-exit message, falling back to
/// termination, then launches a fresh `explorer.exe`.
pub fn restart_windows_explorer() -> bool {
    let Some(taskbar) = shell_tray_window() else {
        return false;
    };
    let mut explorer_process_id = 0u32;
    // SAFETY: the taskbar handle is valid and the out-pointer is writable.
    if (unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(taskbar, Some(&mut explorer_process_id)) }) == 0
        || explorer_process_id == 0
    {
        return false;
    }

    // SAFETY: the process id came from Explorer's taskbar.
    let Ok(process) = (unsafe {
        OpenProcess(
            PROCESS_ACCESS_RIGHTS(PROCESS_TERMINATE.0 | SYNCHRONIZE.0),
            false,
            explorer_process_id,
        )
    }) else {
        return false;
    };

    // Shell-private "Exit Explorer" command.
    const EXIT_EXPLORER_MESSAGE: u32 = WM_USER + 436;
    // SAFETY: `process` is a live handle.
    let exit_requested = unsafe {
        PostMessageW(Some(taskbar), EXIT_EXPLORER_MESSAGE, WPARAM(0), LPARAM(0))
    }
    .is_ok();
    let mut wait_result = if exit_requested {
        // SAFETY: `process` is a live handle.
        unsafe { WaitForSingleObject(process, 5000) }
    } else {
        windows::Win32::Foundation::WAIT_TIMEOUT
    };
    if wait_result != windows::Win32::Foundation::WAIT_OBJECT_0 {
        // SAFETY: `process` is a live handle.
        if unsafe { TerminateProcess(process, 0) }.is_err() {
            let _ = unsafe { CloseHandle(process) };
            return false;
        }
        // SAFETY: `process` is a live handle.
        wait_result = unsafe { WaitForSingleObject(process, 5000) };
    }
    let _ = unsafe { CloseHandle(process) };
    if wait_result != windows::Win32::Foundation::WAIT_OBJECT_0 {
        return false;
    }

    let mut explorer_path = [0u16; 260];
    // SAFETY: the buffer is 260 UTF-16 units.
    let windows_path_length = unsafe { GetWindowsDirectoryW(Some(&mut explorer_path)) };
    if windows_path_length == 0 || windows_path_length as usize >= explorer_path.len() {
        return false;
    }
    let mut path = String::from_utf16_lossy(
        &explorer_path[..windows_path_length as usize],
    );
    if !path.ends_with('\\') {
        path.push('\\');
    }
    path.push_str("explorer.exe");
    let explorer_path = wide(&path);

    let startup_info = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        ..STARTUPINFOW::default()
    };
    let mut process_info = PROCESS_INFORMATION::default();
    // SAFETY: all strings are NUL-terminated and the structures are writable.
    if unsafe {
        CreateProcessW(
            PCWSTR(explorer_path.as_ptr()),
            None,
            None,
            None,
            false,
            windows::Win32::System::Threading::PROCESS_CREATION_FLAGS(0),
            None,
            PCWSTR::null(),
            &startup_info,
            &mut process_info,
        )
    }
    .is_err()
    {
        return false;
    }
    let _ = unsafe { CloseHandle(process_info.hThread) };
    let _ = unsafe { CloseHandle(process_info.hProcess) };
    true
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct ControllerState {
    mapping: HANDLE,
    state: *mut SharedState,
    cancel_event: HANDLE,
}

// The raw shared-memory pointer is only used while `inner` is locked.
unsafe impl Send for ControllerState {}

struct TaskbarBackdropController {
    inner: Mutex<ControllerState>,
    injection: Mutex<Option<JoinHandle<()>>>,
    injection_in_flight: AtomicBool,
    last_injection_attempt_tick: AtomicU64,
}

impl TaskbarBackdropController {
    fn new() -> Self {
        let event_name = wide(protocol::READY_EVENT_NAME);
        // SAFETY: the name is NUL-terminated; a null result leaves the event
        // unset, matching the legacy `CreateEventW` failure path.
        let cancel_event = unsafe {
            CreateEventW(None, true, false, PCWSTR(event_name.as_ptr()))
        }
        .unwrap_or_default();
        Self {
            inner: Mutex::new(ControllerState {
                mapping: HANDLE::default(),
                state: std::ptr::null_mut(),
                cancel_event,
            }),
            injection: Mutex::new(None),
            injection_in_flight: AtomicBool::new(false),
            last_injection_attempt_tick: AtomicU64::new(0),
        }
    }

    fn open_state(inner: &mut ControllerState) -> bool {
        if !inner.state.is_null() {
            return true;
        }
        let name = wide(protocol::SHARED_STATE_NAME);
        let size = std::mem::size_of::<SharedState>();
        // SAFETY: the map name is NUL-terminated and the size is the exact
        // shared-state size.
        let Ok(mapping) = (unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                size as u32,
                PCWSTR(name.as_ptr()),
            )
        }) else {
            return false;
        };
        // SAFETY: no pointer arguments.
        let created = unsafe { GetLastError() } != ERROR_ALREADY_EXISTS;
        // SAFETY: the mapping handle is valid and the size matches.
        let view = unsafe { MapViewOfFile(mapping, FILE_MAP_ALL_ACCESS, 0, 0, size) };
        if view.Value.is_null() {
            // SAFETY: the mapping handle came from `CreateFileMappingW`.
            let _ = unsafe { CloseHandle(mapping) };
            return false;
        }
        inner.mapping = mapping;
        inner.state = view.Value.cast::<SharedState>();
        // SAFETY: the view is large enough for one `SharedState`.
        let state = unsafe { &*inner.state };
        if created
            || state.magic != protocol::SHARED_STATE_MAGIC
            || state.version != protocol::SHARED_STATE_VERSION
            || state.size != size as u32
        {
            // SAFETY: the view is writable and correctly sized.
            unsafe { std::ptr::write(inner.state, SharedState::new()) };
        }
        true
    }

    fn notify_taskbar_created(&self) {
        let mut inner = lock(&self.inner);
        if !Self::open_state(&mut inner) {
            return;
        }
        let mut current_explorer_process_id = 0u32;
        if let Some(taskbar) = shell_tray_window() {
            // SAFETY: the taskbar handle is valid and the out-pointer is writable.
            unsafe { GetWindowThreadProcessId(taskbar, Some(&mut current_explorer_process_id)) };
        }

        // A TaskbarCreated broadcast can arrive before Shell_TrayWnd is fully
        // available. Clear only stale-process state; same-process taskbar
        // recreation is still owned by the existing visual-tree watcher.
        let explorer_process_changed = current_explorer_process_id == 0
            || unsafe { (*inner.state).explorer_process_id } != current_explorer_process_id;
        if explorer_process_changed {
            if !inner.cancel_event.0.is_null() {
                // SAFETY: the cancel event was created in `new`.
                let _ = unsafe { SetEvent(inner.cancel_event) };
            }
            // SAFETY: the state view is writable and the lock is held.
            let state = unsafe { &mut *inner.state };
            state.explorer_process_id = 0;
            state.status.store(STATUS_IDLE, Ordering::SeqCst);
            state.last_error.store(0, Ordering::SeqCst);
            state.diagnostic_stage.store(0, Ordering::SeqCst);
        }
        self.last_injection_attempt_tick.store(
            if explorer_process_changed {
                0
            } else {
                // SAFETY: no pointer arguments.
                unsafe { GetTickCount64() }
            },
            Ordering::SeqCst,
        );
    }

    fn apply(
        &'static self,
        hook_enabled: bool,
        default_enabled: bool,
        appearance: &PersonalizationSettings,
        targets: &[SystemTaskbarTargetAppearance],
    ) -> bool {
        // Reap a completed worker before reusing its thread object. The actual
        // injection never runs on the UI thread.
        if !self.injection_in_flight.load(Ordering::Acquire) {
            if let Some(thread) = lock(&self.injection).take() {
                let _ = thread.join();
            }
        }

        let mut inner = lock(&self.inner);
        if !Self::open_state(&mut inner) {
            return false;
        }

        let primary_taskbar = shell_tray_window();
        let mut explorer_process_id = 0u32;
        if let Some(taskbar) = primary_taskbar {
            // SAFETY: the taskbar handle is valid and the out-pointer is writable.
            unsafe { GetWindowThreadProcessId(taskbar, Some(&mut explorer_process_id)) };
        }

        // SAFETY: the state view is writable and the lock is held.
        let state = unsafe { &mut *inner.state };
        state.generation.fetch_add(1, Ordering::SeqCst); // odd: write in progress
        state
            .enabled
            .store(i32::from(hook_enabled), Ordering::SeqCst);
        state
            .default_enabled
            .store(i32::from(default_enabled), Ordering::SeqCst);
        let mut style = if appearance.glass_enabled {
            STYLE_GLASS_BACKDROP
        } else {
            0
        };
        if appearance.glass_enabled && appearance.acrylic_enabled {
            style |= STYLE_ACRYLIC_BACKDROP;
        }
        state.style.store(style, Ordering::SeqCst);
        state
            .content_theme
            .store(appearance.content_theme, Ordering::SeqCst);
        state.system_uses_light_theme.store(
            i32::from(is_windows_system_light_theme_enabled()),
            Ordering::SeqCst,
        );
        state.owner_process_id = unsafe { GetCurrentProcessId() };
        state.red = appearance.widget_bg_r.clamp(0.0, 1.0);
        state.green = appearance.widget_bg_g.clamp(0.0, 1.0);
        state.blue = appearance.widget_bg_b.clamp(0.0, 1.0);
        state.alpha = appearance.widget_alpha.clamp(0.0, 1.0);
        state.blur_amount = appearance.glass_blur_radius.clamp(0.0, 48.0);
        state.border_red = appearance.widget_border_r.clamp(0.0, 1.0);
        state.border_green = appearance.widget_border_g.clamp(0.0, 1.0);
        state.border_blue = appearance.widget_border_b.clamp(0.0, 1.0);
        state.border_alpha = appearance.widget_border_alpha.clamp(0.0, 1.0);
        let target_count = targets.len().min(MAXIMUM_TASKBAR_TARGETS);
        state
            .target_count
            .store(target_count as i32, Ordering::SeqCst);
        for (index, source) in targets.iter().take(target_count).enumerate() {
            let destination = &mut state.targets[index];
            destination.taskbar = source.taskbar.0 as usize;
            destination.enabled = i32::from(source.enabled);
            let mut target_style = if source.appearance.glass_enabled {
                STYLE_GLASS_BACKDROP
            } else {
                0
            };
            if source.appearance.glass_enabled && source.appearance.acrylic_enabled {
                target_style |= STYLE_ACRYLIC_BACKDROP;
            }
            destination.style = target_style;
            destination.content_theme = source.appearance.content_theme;
            destination.red = source.appearance.widget_bg_r.clamp(0.0, 1.0);
            destination.green = source.appearance.widget_bg_g.clamp(0.0, 1.0);
            destination.blue = source.appearance.widget_bg_b.clamp(0.0, 1.0);
            destination.alpha = source.appearance.widget_alpha.clamp(0.0, 1.0);
            destination.blur_amount = source.appearance.glass_blur_radius.clamp(0.0, 48.0);
            destination.border_red = source.appearance.widget_border_r.clamp(0.0, 1.0);
            destination.border_green = source.appearance.widget_border_g.clamp(0.0, 1.0);
            destination.border_blue = source.appearance.widget_border_b.clamp(0.0, 1.0);
            destination.border_alpha = source.appearance.widget_border_alpha.clamp(0.0, 1.0);
        }
        for destination in state.targets.iter_mut().skip(target_count) {
            *destination = protocol::TargetAppearance::default();
        }
        fence(Ordering::SeqCst);
        state.generation.fetch_add(1, Ordering::SeqCst); // even: snapshot complete

        let message_name = wide(protocol::APPLY_MESSAGE_NAME);
        // SAFETY: the message name is NUL-terminated.
        let apply_message = unsafe { RegisterWindowMessageW(PCWSTR(message_name.as_ptr())) };
        let mut taskbars = find_system_taskbar_windows();
        for target in targets {
            if !target.taskbar.0.is_null()
                && unsafe { IsWindow(Some(target.taskbar)) }.as_bool()
                && !taskbars.contains(&target.taskbar)
            {
                taskbars.push(target.taskbar);
            }
        }
        for taskbar in taskbars {
            // SAFETY: taskbar handles came from the shell enumeration.
            let _ = unsafe { PostMessageW(Some(taskbar), apply_message, WPARAM(0), LPARAM(0)) };
        }

        if !hook_enabled {
            if !inner.cancel_event.0.is_null() {
                // SAFETY: the cancel event was created in `new`.
                let _ = unsafe { SetEvent(inner.cancel_event) };
            }
            return true;
        }
        let Some(primary_taskbar) = primary_taskbar else {
            return false;
        };
        if !is_windows11_or_greater() || explorer_process_id == 0 {
            return false;
        }

        if state.explorer_process_id == explorer_process_id
            && state.status.load(Ordering::SeqCst) >= STATUS_INJECTING
        {
            return true;
        }
        if self.injection_in_flight.load(Ordering::Acquire) {
            return false;
        }
        // SAFETY: no pointer arguments.
        let now = unsafe { GetTickCount64() };
        const FAILED_INJECTION_RETRY_DELAY_MS: u64 = 10_000;
        if state.explorer_process_id == explorer_process_id
            && now.saturating_sub(self.last_injection_attempt_tick.load(Ordering::SeqCst))
                < FAILED_INJECTION_RETRY_DELAY_MS
        {
            return false;
        }

        state.explorer_process_id = explorer_process_id;
        self.last_injection_attempt_tick.store(now, Ordering::SeqCst);
        state.status.store(STATUS_INJECTING, Ordering::SeqCst);
        state.last_error.store(0, Ordering::SeqCst);
        if !inner.cancel_event.0.is_null() {
            // SAFETY: the cancel event was created in `new`.
            let _ = unsafe { ResetEvent(inner.cancel_event) };
        }
        self.injection_in_flight.store(true, Ordering::Release);

        let taskbar_value = primary_taskbar.0 as isize;
        let spawned = std::thread::Builder::new().spawn(move || {
            // SAFETY: the raw window handle is only used as an opaque lookup key.
            let taskbar = HWND(taskbar_value as *mut c_void);
            let injected = self.inject(taskbar, explorer_process_id);
            {
                let inner = lock(&self.inner);
                if !injected && !inner.state.is_null() {
                    let state = unsafe { &*inner.state };
                    if state.explorer_process_id == explorer_process_id {
                        // SAFETY: no pointer arguments.
                        self.last_injection_attempt_tick
                            .store(unsafe { GetTickCount64() }, Ordering::SeqCst);
                    }
                }
            }
            self.injection_in_flight.store(false, Ordering::Release);
        });
        match spawned {
            Ok(handle) => {
                *lock(&self.injection) = Some(handle);
                true
            }
            Err(_error) => {
                self.injection_in_flight.store(false, Ordering::Release);
                self.last_injection_attempt_tick
                    .store(unsafe { GetTickCount64() }, Ordering::SeqCst);
                state
                    .last_error
                    .store(ERROR_NOT_ENOUGH_MEMORY.0 as i32, Ordering::SeqCst);
                state.status.store(STATUS_FAILED, Ordering::SeqCst);
                false
            }
        }
    }

    fn runtime_state(&self) -> SystemTaskbarBackdropRuntimeState {
        let inner = lock(&self.inner);
        if inner.state.is_null() {
            return SystemTaskbarBackdropRuntimeState::Disabled;
        }
        let state = unsafe { &*inner.state };
        if state.enabled.load(Ordering::SeqCst) == 0 {
            return SystemTaskbarBackdropRuntimeState::Disabled;
        }
        if !is_windows11_or_greater() {
            return SystemTaskbarBackdropRuntimeState::Unsupported;
        }
        let status = state.status.load(Ordering::SeqCst);
        if status >= STATUS_APPLIED {
            return SystemTaskbarBackdropRuntimeState::Active;
        }
        if status < STATUS_IDLE {
            return SystemTaskbarBackdropRuntimeState::Failed;
        }
        SystemTaskbarBackdropRuntimeState::Loading
    }

    fn inject(&'static self, taskbar: HWND, expected_explorer_process_id: u32) -> bool {
        let hook_path = crate::deployment_context::get_taskbar_hook_path();
        if !hook_path.is_file() {
            return self.fail(expected_explorer_process_id, ERROR_FILE_NOT_FOUND.0);
        }

        let ready_event_name = wide(protocol::READY_EVENT_NAME);
        // SAFETY: the event name is NUL-terminated.
        let Ok(ready_event) = (unsafe {
            CreateEventW(None, true, false, PCWSTR(ready_event_name.as_ptr()))
        }) else {
            return self.fail(expected_explorer_process_id, unsafe { GetLastError() }.0);
        };
        // SAFETY: the ready event was just created.
        let _ = unsafe { ResetEvent(ready_event) };

        // SAFETY: the process id came from Explorer's taskbar.
        let explorer_process = unsafe {
            OpenProcess(
                PROCESS_ACCESS_RIGHTS(SYNCHRONIZE.0),
                false,
                expected_explorer_process_id,
            )
        }
        .ok();

        let hook_path = wide(&hook_path.to_string_lossy());
        // SAFETY: the path is NUL-terminated.
        let Ok(module) = (unsafe { LoadLibraryW(PCWSTR(hook_path.as_ptr())) }) else {
            let error = unsafe { GetLastError() }.0;
            if let Some(process) = explorer_process {
                let _ = unsafe { CloseHandle(process) };
            }
            let _ = unsafe { CloseHandle(ready_event) };
            return self.fail(expected_explorer_process_id, error);
        };
        // SAFETY: the module handle came from `LoadLibraryW`.
        let hook_pointer = unsafe {
            GetProcAddress(module, PCSTR(c"NeatPaneTaskbarHookProc".as_ptr().cast()))
        };
        // SAFETY: both are optional `extern "system"` function pointers with
        // the same representation; the DLL exports this exact signature.
        let hook_proc: HOOKPROC = unsafe { std::mem::transmute(hook_pointer) };
        let mut process_id = 0u32;
        // SAFETY: the taskbar handle is valid and the out-pointer is writable.
        let thread_id = unsafe { GetWindowThreadProcessId(taskbar, Some(&mut process_id)) };
        let mut hook_error = 0u32;
        let hook = if hook_proc.is_some() && thread_id != 0 {
            // SAFETY: the hook procedure belongs to the loaded module and the
            // thread id came from the taskbar window.
            match unsafe {
                SetWindowsHookExW(
                    WH_CALLWNDPROC,
                    hook_proc,
                    Some(HINSTANCE(module.0)),
                    thread_id,
                )
            } {
                Ok(hook) => Some(hook),
                Err(error) => {
                    hook_error = error.code().0 as u32;
                    None
                }
            }
        } else {
            None
        };
        let Some(hook) = hook else {
            let error = if hook_error != 0 {
                hook_error
            } else {
                unsafe { GetLastError() }.0
            };
            let _ = unsafe { FreeLibrary(module) };
            if let Some(process) = explorer_process {
                let _ = unsafe { CloseHandle(process) };
            }
            let _ = unsafe { CloseHandle(ready_event) };
            return self.fail(
                expected_explorer_process_id,
                if error != 0 {
                    error
                } else {
                    ERROR_INVALID_FUNCTION.0
                },
            );
        };

        let mut ignored = 0usize;
        // SAFETY: the taskbar handle is valid and the result pointer is writable.
        unsafe {
            SendMessageTimeoutW(
                taskbar,
                WM_NULL,
                WPARAM(0),
                LPARAM(0),
                windows::Win32::UI::WindowsAndMessaging::SEND_MESSAGE_TIMEOUT_FLAGS(
                    SMTO_ABORTIFHUNG.0 | SMTO_BLOCK.0,
                ),
                2000,
                Some(&mut ignored),
            );
        }

        let mut wait_handles = vec![ready_event];
        let explorer_wait_index = explorer_process.map(|process| {
            wait_handles.push(process);
            wait_handles.len() - 1
        });
        let cancel_wait_index = {
            let cancel = lock(&self.inner).cancel_event;
            if cancel.0.is_null() {
                None
            } else {
                wait_handles.push(cancel);
                Some(wait_handles.len() - 1)
            }
        };
        // SAFETY: every handle is valid and kept alive by `wait_handles`.
        let wait_result = unsafe { WaitForMultipleObjects(&wait_handles, false, 35_000) };
        // SAFETY: the hook and module handles are valid.
        let _ = unsafe { UnhookWindowsHookEx(hook) };
        let _ = unsafe { FreeLibrary(module) };
        if let Some(process) = explorer_process {
            let _ = unsafe { CloseHandle(process) };
        }
        let _ = unsafe { CloseHandle(ready_event) };

        if cancel_wait_index.is_some_and(|index| {
            wait_result.0 == WAIT_OBJECT_0.0 + index as u32
        }) {
            return false;
        }
        if explorer_wait_index.is_some_and(|index| {
            wait_result.0 == WAIT_OBJECT_0.0 + index as u32
        }) {
            return self.fail(expected_explorer_process_id, ERROR_PROCESS_ABORTED.0);
        }
        if wait_result.0 != WAIT_OBJECT_0.0 {
            let error = if wait_result == WAIT_TIMEOUT {
                ERROR_TIMEOUT.0
            } else {
                unsafe { GetLastError() }.0
            };
            return self.fail(expected_explorer_process_id, error);
        }

        let inner = lock(&self.inner);
        !inner.state.is_null()
            && (unsafe { (*inner.state).explorer_process_id }) == expected_explorer_process_id
            && (unsafe { (*inner.state).status.load(Ordering::SeqCst) }) >= STATUS_CONNECTED
    }

    fn fail(&self, expected_explorer_process_id: u32, error: u32) -> bool {
        let inner = lock(&self.inner);
        if !inner.state.is_null() {
            let state = unsafe { &*inner.state };
            if state.explorer_process_id == expected_explorer_process_id {
                state.last_error.store(error as i32, Ordering::SeqCst);
                state.status.store(STATUS_FAILED, Ordering::SeqCst);
            }
        }
        false
    }
}

fn is_windows11_or_greater() -> bool {
    type RtlGetVersionProc = unsafe extern "system" fn(*mut OSVERSIONINFOW) -> i32;
    let module_name = wide("ntdll.dll");
    // SAFETY: the module name is NUL-terminated.
    let Ok(module) = (unsafe { GetModuleHandleW(PCWSTR(module_name.as_ptr())) }) else {
        return false;
    };
    // SAFETY: the module handle is valid and the name is NUL-terminated.
    let Some(procedure) = (unsafe { GetProcAddress(module, PCSTR(c"RtlGetVersion".as_ptr().cast())) })
    else {
        return false;
    };
    // SAFETY: `RtlGetVersion` has this documented signature.
    let rtl_get_version: RtlGetVersionProc = unsafe { std::mem::transmute(procedure) };
    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
        ..OSVERSIONINFOW::default()
    };
    // SAFETY: the version structure is writable and correctly sized.
    (unsafe { rtl_get_version(&mut version) }) == 0
        && version.dwMajorVersion >= 10
        && version.dwBuildNumber >= 22000
}

fn find_system_taskbar_windows() -> Vec<HWND> {
    unsafe extern "system" fn enum_taskbar(window: HWND, parameter: LPARAM) -> BOOL {
        // SAFETY: `parameter` is the `&mut Vec<HWND>` passed by the caller.
        let taskbars = unsafe { &mut *(parameter.0 as *mut Vec<HWND>) };
        let mut class_name = [0u16; 64];
        // SAFETY: the buffer is 64 UTF-16 units.
        let length = unsafe { GetClassNameW(window, &mut class_name) };
        if length > 0 {
            let name = String::from_utf16_lossy(&class_name[..length as usize]);
            if (name.eq_ignore_ascii_case("Shell_TrayWnd")
                || name.eq_ignore_ascii_case("Shell_SecondaryTrayWnd"))
                && !taskbars.contains(&window)
            {
                taskbars.push(window);
            }
        }
        BOOL::from(true)
    }

    let mut taskbars = Vec::new();
    if let Some(primary) = shell_tray_window() {
        taskbars.push(primary);
    }
    // SAFETY: the callback only touches the `Vec` referenced by `parameter`.
    let _ = unsafe {
        EnumWindows(
            Some(enum_taskbar),
            LPARAM((&mut taskbars as *mut Vec<HWND>) as isize),
        )
    };
    taskbars
}

static TASKBAR_BACKDROP_CONTROLLER: OnceLock<TaskbarBackdropController> = OnceLock::new();

fn taskbar_backdrop_controller() -> &'static TaskbarBackdropController {
    TASKBAR_BACKDROP_CONTROLLER.get_or_init(TaskbarBackdropController::new)
}

/// Returns the current system taskbar backdrop state.
#[must_use]
pub fn get_system_taskbar_backdrop_runtime_state() -> SystemTaskbarBackdropRuntimeState {
    taskbar_backdrop_controller().runtime_state()
}

/// Notifies the controller that Explorer recreated the taskbar.
pub fn notify_system_taskbar_created() {
    taskbar_backdrop_controller().notify_taskbar_created();
}

/// Applies the taskbar backdrop to the shell taskbars.
pub fn apply_system_taskbar_backdrop(
    hook_enabled: bool,
    default_enabled: bool,
    appearance: &PersonalizationSettings,
    targets: &[SystemTaskbarTargetAppearance],
) -> bool {
    taskbar_backdrop_controller().apply(hook_enabled, default_enabled, appearance, targets)
}

/// Loads Dock settings, starting system-taskbar fields from Windows state.
pub fn load_dock_settings(path: &Path, settings: &mut DockSettings) -> bool {
    normalize_dock_settings(settings);
    // Older configuration files do not contain this system setting. Start
    // from the current Windows state so upgrading never changes it silently.
    settings.system_taskbar_auto_hide = is_system_taskbar_auto_hide_enabled();
    settings.system_taskbar_alignment = i32::from(is_system_taskbar_alignment_centered());

    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    if bytes.is_empty() {
        return false;
    }
    let text = String::from_utf8_lossy(&bytes);

    if let Some(value) = read_double_field(&text, "position") {
        settings.position = match (value as i32).clamp(0, 3) {
            1 => DockPosition::Top,
            2 => DockPosition::Left,
            3 => DockPosition::Right,
            _ => DockPosition::Bottom,
        };
    }
    if let Some(value) = read_bool_field(&text, "edgeAttached") {
        settings.edge_attached = value;
    }
    if let Some(value) = read_bool_field(&text, "floatingShortcutMode") {
        settings.floating_shortcut_mode = value;
    }
    if let Some(value) = read_double_field(&text, "floatingHotkeyModifiers") {
        settings.floating_hotkey_modifiers = (value as i32).max(0) as u32 & 0x000F;
    }
    if let Some(value) = read_double_field(&text, "floatingHotkeyVirtualKey") {
        if value > 0.0 && value <= 255.0 {
            settings.floating_hotkey_virtual_key = value as u32;
        }
    }
    if let Some(value) = read_bool_field(&text, "floatingEdgeSwipeEnabled") {
        settings.floating_edge_swipe_enabled = value;
    }
    if let Some(value) = read_double_field(&text, "monitorScope") {
        settings.monitor_scope = match (value as i32).clamp(0, 2) {
            1 => DockMonitorScope::Last,
            2 => DockMonitorScope::All,
            _ => DockMonitorScope::First,
        };
    } else if let Some(show_on_all) = read_bool_field(&text, "showOnAllMonitors") {
        // v0.1.21 development builds briefly used a boolean option.
        settings.monitor_scope = if show_on_all {
            DockMonitorScope::All
        } else {
            DockMonitorScope::First
        };
    }
    if let Some(value) = read_bool_field(&text, "showWindowsButton") {
        settings.show_windows_button = value;
    }
    if let Some(value) = read_bool_field(&text, "showRunningApps") {
        settings.show_running_apps = value;
    }
    if let Some(value) = read_bool_field(&text, "showWindowPreviews") {
        settings.show_window_previews = value;
    }
    if let Some(value) = read_bool_field(&text, "showFrequentItems") {
        settings.show_frequent_items = value;
    }
    if let Some(value) = read_bool_field(&text, "keepWhenDesktopHidden") {
        settings.keep_when_desktop_hidden = value;
    }
    if let Some(value) = read_double_field(&text, "frequentItemCount") {
        settings.frequent_item_count = (value as i32).clamp(1, 8);
    }
    if let Some(value) = read_double_field(&text, "thicknessScale") {
        settings.thickness_scale = clamp_dock_scale(value as f32);
    }
    if let Some(value) = read_bool_field(&text, "systemTaskbarAutoHide") {
        settings.system_taskbar_auto_hide = value;
    }
    if let Some(policy_text) = read_string_field(&text, "systemTaskbarPolicy") {
        if let Some(policy) = SystemTaskbarPolicy::parse(&policy_text) {
            settings.system_taskbar_policy = policy;
        }
        // The explicitly saved policy wins over the legacy boolean.
        settings.system_taskbar_auto_hide =
            settings.system_taskbar_policy == SystemTaskbarPolicy::AutoHide;
    } else if settings.system_taskbar_auto_hide {
        // Legacy config without a policy field: migrate the boolean once.
        settings.system_taskbar_policy = SystemTaskbarPolicy::AutoHide;
    }
    if let Some(value) = read_double_field(&text, "systemTaskbarAlignment") {
        settings.system_taskbar_alignment = (value as i32).clamp(0, 1);
    }
    if let Some(value) = read_bool_field(&text, "systemTaskbarBackdropEnabled") {
        settings.system_taskbar_backdrop_enabled = value;
    }
    if let Some(value) = read_bool_field(&text, "systemTaskbarFollowPersonalization") {
        settings.system_taskbar_follow_personalization = value;
    }

    let taskbar_style = &mut settings.system_taskbar_appearance;
    if let Some(value) = read_double_field(&text, "taskbarBackgroundR") {
        taskbar_style.widget_bg_r = value as f32;
    }
    if let Some(value) = read_double_field(&text, "taskbarBackgroundG") {
        taskbar_style.widget_bg_g = value as f32;
    }
    if let Some(value) = read_double_field(&text, "taskbarBackgroundB") {
        taskbar_style.widget_bg_b = value as f32;
    }
    if let Some(value) = read_double_field(&text, "taskbarBorderR") {
        taskbar_style.widget_border_r = value as f32;
    }
    if let Some(value) = read_double_field(&text, "taskbarBorderG") {
        taskbar_style.widget_border_g = value as f32;
    }
    if let Some(value) = read_double_field(&text, "taskbarBorderB") {
        taskbar_style.widget_border_b = value as f32;
    }
    if let Some(value) = read_double_field(&text, "taskbarBackgroundAlpha") {
        taskbar_style.widget_alpha = value as f32;
    }
    if let Some(value) = read_double_field(&text, "taskbarBorderAlpha") {
        taskbar_style.widget_border_alpha = value as f32;
    }
    if let Some(value) = read_double_field(&text, "taskbarGlassBlurRadius") {
        taskbar_style.glass_blur_radius = value as f32;
    }
    if let Some(value) = read_double_field(&text, "taskbarAppearancePreset") {
        taskbar_style.background_preset = normalize_appearance_preset_id(value as i32);
    }
    if let Some(value) = read_bool_field(&text, "taskbarGlassEnabled") {
        taskbar_style.glass_enabled = value;
    }
    if let Some(value) = read_bool_field(&text, "taskbarAcrylicEnabled") {
        taskbar_style.acrylic_enabled = value;
    }
    if taskbar_style.background_preset == APPEARANCE_PRESET_ACRYLIC_DARK
        || taskbar_style.background_preset == APPEARANCE_PRESET_ACRYLIC_LIGHT
    {
        let preset = taskbar_style.background_preset;
        settings.system_taskbar_appearance = make_appearance_preset(preset);
    }

    if let Some(value) = read_double_field(&text, "taskbarContentTheme") {
        settings.system_taskbar_content_theme = (value as i32).clamp(-1, 1);
    }
    if let Some(value) = read_double_field(&text, "systemTaskbarContentTheme") {
        settings.system_taskbar_content_theme = (value as i32).clamp(-1, 1);
    }
    read_dynamic_rule(
        &text,
        "systemTaskbarVisibleWindow",
        &mut settings.system_taskbar_visible_window,
    );
    read_dynamic_rule(
        &text,
        "systemTaskbarMaximizedWindow",
        &mut settings.system_taskbar_maximized_window,
    );
    read_dynamic_rule(
        &text,
        "systemTaskbarShellUi",
        &mut settings.system_taskbar_shell_ui,
    );
    normalize_dock_settings(settings);
    true
}

/// Saves Dock settings in the legacy JSON layout.
pub fn save_dock_settings(path: &Path, settings: &DockSettings) -> bool {
    let taskbar_style = &settings.system_taskbar_appearance;
    let mut text = String::new();
    text.push_str("{\n");
    let position = match settings.position {
        DockPosition::Bottom => 0,
        DockPosition::Top => 1,
        DockPosition::Left => 2,
        DockPosition::Right => 3,
    };
    let monitor_scope = match settings.monitor_scope {
        DockMonitorScope::First => 0,
        DockMonitorScope::Last => 1,
        DockMonitorScope::All => 2,
    };
    text.push_str(&format!("  \"position\": {position},\n"));
    text.push_str(&format!(
        "  \"edgeAttached\": {},\n",
        settings.edge_attached
    ));
    text.push_str(&format!(
        "  \"floatingShortcutMode\": {},\n",
        settings.floating_shortcut_mode
    ));
    text.push_str(&format!(
        "  \"floatingHotkeyModifiers\": {},\n",
        settings.floating_hotkey_modifiers
    ));
    text.push_str(&format!(
        "  \"floatingHotkeyVirtualKey\": {},\n",
        settings.floating_hotkey_virtual_key
    ));
    text.push_str(&format!(
        "  \"floatingEdgeSwipeEnabled\": {},\n",
        settings.floating_edge_swipe_enabled
    ));
    text.push_str(&format!("  \"monitorScope\": {monitor_scope},\n"));
    text.push_str(&format!(
        "  \"showWindowsButton\": {},\n",
        settings.show_windows_button
    ));
    // Preserve the legacy keys for downgrade compatibility while migrating
    // every saved configuration to the unconditional feature behavior.
    text.push_str("  \"showRunningApps\": true,\n");
    text.push_str("  \"showWindowPreviews\": true,\n");
    text.push_str(&format!(
        "  \"showFrequentItems\": {},\n",
        settings.show_frequent_items
    ));
    text.push_str(&format!(
        "  \"keepWhenDesktopHidden\": {},\n",
        settings.keep_when_desktop_hidden
    ));
    text.push_str(&format!(
        "  \"frequentItemCount\": {},\n",
        settings.frequent_item_count
    ));
    text.push_str(&format!(
        "  \"thicknessScale\": {},\n",
        settings.thickness_scale
    ));
    // The policy field is always written and autoHide stays in sync with it:
    // Keep -> false, AutoHide -> true, Top -> leaves autoHide alone.
    let auto_hide_for_save = settings.system_taskbar_policy == SystemTaskbarPolicy::AutoHide;
    text.push_str(&format!(
        "  \"systemTaskbarAutoHide\": {auto_hide_for_save},\n"
    ));
    text.push_str(&format!(
        "  \"systemTaskbarPolicy\": \"{}\",\n",
        settings.system_taskbar_policy.name()
    ));
    text.push_str(&format!(
        "  \"systemTaskbarAlignment\": {},\n",
        settings.system_taskbar_alignment
    ));
    text.push_str(&format!(
        "  \"systemTaskbarBackdropEnabled\": {},\n",
        settings.system_taskbar_backdrop_enabled
    ));
    text.push_str(&format!(
        "  \"systemTaskbarFollowPersonalization\": {},\n",
        settings.system_taskbar_follow_personalization
    ));
    text.push_str(&format!(
        "  \"taskbarBackgroundR\": {},\n",
        taskbar_style.widget_bg_r
    ));
    text.push_str(&format!(
        "  \"taskbarBackgroundG\": {},\n",
        taskbar_style.widget_bg_g
    ));
    text.push_str(&format!(
        "  \"taskbarBackgroundB\": {},\n",
        taskbar_style.widget_bg_b
    ));
    text.push_str(&format!(
        "  \"taskbarBorderR\": {},\n",
        taskbar_style.widget_border_r
    ));
    text.push_str(&format!(
        "  \"taskbarBorderG\": {},\n",
        taskbar_style.widget_border_g
    ));
    text.push_str(&format!(
        "  \"taskbarBorderB\": {},\n",
        taskbar_style.widget_border_b
    ));
    text.push_str(&format!(
        "  \"taskbarBackgroundAlpha\": {},\n",
        taskbar_style.widget_alpha
    ));
    text.push_str(&format!(
        "  \"taskbarBorderAlpha\": {},\n",
        taskbar_style.widget_border_alpha
    ));
    text.push_str(&format!(
        "  \"taskbarAppearancePreset\": {},\n",
        taskbar_style.background_preset
    ));
    text.push_str(&format!(
        "  \"taskbarGlassEnabled\": {},\n",
        taskbar_style.glass_enabled
    ));
    text.push_str(&format!(
        "  \"taskbarAcrylicEnabled\": {},\n",
        taskbar_style.acrylic_enabled
    ));
    text.push_str(&format!(
        "  \"taskbarGlassBlurRadius\": {},\n",
        taskbar_style.glass_blur_radius
    ));
    text.push_str(&format!(
        "  \"systemTaskbarContentTheme\": {},\n",
        settings.system_taskbar_content_theme
    ));
    write_dynamic_rule(
        &mut text,
        "systemTaskbarVisibleWindow",
        &settings.system_taskbar_visible_window,
    );
    write_dynamic_rule(
        &mut text,
        "systemTaskbarMaximizedWindow",
        &settings.system_taskbar_maximized_window,
    );
    write_dynamic_rule(
        &mut text,
        "systemTaskbarShellUi",
        &settings.system_taskbar_shell_ui,
    );
    text.push_str("  \"dynamicTaskbarSchemaVersion\": 1\n");
    text.push_str("}\n");
    std::fs::write(path, text).is_ok()
}

#[cfg(test)]
mod tests {
    use super::{
        clamp_dock_scale, get_dock_settings_path, load_dock_settings, make_transparent_taskbar_appearance,
        normalize_dock_settings, resolve_system_taskbar_policy, save_dock_settings, DockMonitorScope,
        DockPosition, DockSettings, SystemTaskbarPolicy, SystemTaskbarThemeMode,
    };

    #[test]
    fn defaults_match_the_legacy_struct() {
        let settings = DockSettings::default();
        assert_eq!(settings.position, DockPosition::Bottom);
        assert_eq!(settings.monitor_scope, DockMonitorScope::First);
        assert!(settings.floating_shortcut_mode);
        assert_eq!(settings.floating_hotkey_modifiers, 0x0003);
        assert_eq!(settings.floating_hotkey_virtual_key, 0x44);
        assert_eq!(settings.system_taskbar_alignment, 1);
        assert_eq!(settings.system_taskbar_content_theme, -1);
        assert_eq!(settings.frequent_item_count, 3);
        assert_eq!(
            settings.system_taskbar_visible_window.theme_mode,
            SystemTaskbarThemeMode::Native
        );
        assert!(settings.system_taskbar_visible_window.appearance.acrylic_enabled);
    }

    #[test]
    fn scale_is_clamped_to_the_dock_range() {
        assert_eq!(clamp_dock_scale(0.2), 0.5);
        assert_eq!(clamp_dock_scale(1.4), 1.0);
        assert_eq!(clamp_dock_scale(0.75), 0.75);
    }

    #[test]
    fn policy_names_parse_symmetrically() {
        for policy in [
            SystemTaskbarPolicy::Keep,
            SystemTaskbarPolicy::AutoHide,
            SystemTaskbarPolicy::Top,
        ] {
            assert_eq!(SystemTaskbarPolicy::parse(policy.name()), Some(policy));
        }
        assert_eq!(SystemTaskbarPolicy::parse("bogus"), None);
    }

    #[test]
    fn legacy_auto_hide_maps_to_the_policy() {
        assert_eq!(
            resolve_system_taskbar_policy(true, SystemTaskbarPolicy::Keep),
            SystemTaskbarPolicy::AutoHide
        );
        assert_eq!(
            resolve_system_taskbar_policy(false, SystemTaskbarPolicy::Keep),
            SystemTaskbarPolicy::Keep
        );
        assert_eq!(
            resolve_system_taskbar_policy(true, SystemTaskbarPolicy::Top),
            SystemTaskbarPolicy::Top
        );
    }

    #[test]
    fn normalization_forces_always_enabled_features() {
        let mut settings = DockSettings {
            show_running_apps: false,
            show_window_previews: false,
            ..DockSettings::default()
        };
        normalize_dock_settings(&mut settings);
        assert!(settings.show_running_apps);
        assert!(settings.show_window_previews);
    }

    fn temporary_root(name: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "neatpane-dock-settings-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create test root");
        path
    }

    #[test]
    fn save_and_load_round_trip() {
        let root = temporary_root("round-trip");
        let path = root.join("NeatPane.dock.json");
        let settings = DockSettings {
            position: DockPosition::Top,
            edge_attached: true,
            floating_shortcut_mode: false,
            floating_hotkey_modifiers: 0x0005,
            floating_hotkey_virtual_key: 0x41,
            floating_edge_swipe_enabled: false,
            monitor_scope: DockMonitorScope::All,
            show_windows_button: false,
            show_frequent_items: true,
            keep_when_desktop_hidden: true,
            frequent_item_count: 6,
            thickness_scale: 0.75,
            system_taskbar_policy: SystemTaskbarPolicy::AutoHide,
            system_taskbar_alignment: 0,
            system_taskbar_backdrop_enabled: true,
            system_taskbar_follow_personalization: false,
            system_taskbar_content_theme: 1,
            ..DockSettings::default()
        };
        assert!(save_dock_settings(&path, &settings));

        let mut loaded = DockSettings::default();
        assert!(load_dock_settings(&path, &mut loaded));
        assert_eq!(loaded.position, DockPosition::Top);
        assert!(loaded.edge_attached);
        assert!(!loaded.floating_shortcut_mode);
        assert_eq!(loaded.floating_hotkey_modifiers, 0x0005);
        assert_eq!(loaded.floating_hotkey_virtual_key, 0x41);
        assert!(!loaded.floating_edge_swipe_enabled);
        assert_eq!(loaded.monitor_scope, DockMonitorScope::All);
        assert!(!loaded.show_windows_button);
        assert!(loaded.show_frequent_items);
        assert!(loaded.keep_when_desktop_hidden);
        assert_eq!(loaded.frequent_item_count, 6);
        assert_eq!(loaded.thickness_scale, 0.75);
        assert_eq!(loaded.system_taskbar_policy, SystemTaskbarPolicy::AutoHide);
        assert!(loaded.system_taskbar_auto_hide);
        assert_eq!(loaded.system_taskbar_alignment, 0);
        assert!(loaded.system_taskbar_backdrop_enabled);
        assert!(!loaded.system_taskbar_follow_personalization);
        assert_eq!(loaded.system_taskbar_content_theme, 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_show_on_all_monitors_migrates_to_scope() {
        let root = temporary_root("legacy-monitors");
        let path = root.join("NeatPane.dock.json");
        std::fs::write(&path, r#"{"showOnAllMonitors": true}"#).unwrap();
        let mut settings = DockSettings::default();
        assert!(load_dock_settings(&path, &mut settings));
        assert_eq!(settings.monitor_scope, DockMonitorScope::All);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn explicit_policy_wins_over_the_legacy_boolean() {
        let root = temporary_root("policy");
        let path = root.join("NeatPane.dock.json");
        std::fs::write(
            &path,
            r#"{"systemTaskbarAutoHide": true, "systemTaskbarPolicy": "keep"}"#,
        )
        .unwrap();
        let mut settings = DockSettings::default();
        assert!(load_dock_settings(&path, &mut settings));
        assert_eq!(settings.system_taskbar_policy, SystemTaskbarPolicy::Keep);
        assert!(!settings.system_taskbar_auto_hide);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn dynamic_rules_round_trip() {
        let root = temporary_root("dynamic");
        let path = root.join("NeatPane.dock.json");
        let mut settings = DockSettings::default();
        settings.system_taskbar_visible_window.enabled = true;
        settings.system_taskbar_visible_window.theme_mode = SystemTaskbarThemeMode::AcrylicLight;
        settings.system_taskbar_visible_window.content_theme = 0;
        settings.system_taskbar_visible_window.appearance.widget_alpha = 0.42;
        settings.system_taskbar_visible_window.appearance.glass_blur_radius = 36.0;
        settings.system_taskbar_shell_ui.enabled = true;
        settings.system_taskbar_shell_ui.theme_mode = SystemTaskbarThemeMode::Transparent;
        assert!(save_dock_settings(&path, &settings));

        let mut loaded = DockSettings::default();
        assert!(load_dock_settings(&path, &mut loaded));
        assert!(loaded.system_taskbar_visible_window.enabled);
        assert_eq!(
            loaded.system_taskbar_visible_window.theme_mode,
            SystemTaskbarThemeMode::AcrylicLight
        );
        assert_eq!(loaded.system_taskbar_visible_window.content_theme, 0);
        assert_eq!(
            loaded.system_taskbar_visible_window.appearance.widget_alpha,
            0.42
        );
        assert_eq!(
            loaded.system_taskbar_visible_window.appearance.glass_blur_radius,
            36.0
        );
        assert!(loaded.system_taskbar_shell_ui.enabled);
        assert_eq!(
            loaded.system_taskbar_shell_ui.theme_mode,
            SystemTaskbarThemeMode::Transparent
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn transparent_taskbar_appearance_clears_everything() {
        let appearance = make_transparent_taskbar_appearance();
        assert_eq!(appearance.widget_alpha, 0.0);
        assert_eq!(appearance.widget_border_alpha, 0.0);
        assert_eq!(appearance.gradient_end_a, 0.0);
        assert!(!appearance.glass_enabled);
        assert!(!appearance.acrylic_enabled);
        assert_eq!(
            appearance.background_preset,
            crate::personalization::APPEARANCE_PRESET_TASKBAR_TRANSPARENT
        );
    }

    #[test]
    fn path_uses_the_dock_file_name() {
        assert_eq!(
            get_dock_settings_path()
                .file_name()
                .and_then(|name| name.to_str()),
            Some("NeatPane.dock.json")
        );
    }
}
