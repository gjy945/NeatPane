//! Port of the legacy `src/dock_settings.h/.cpp`.
//!
//! Settings model for the Dock bar and the system taskbar policy. The Win32
//! taskbar controller is ported separately below once its hook protocol is in
//! place.

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::Storage::FileSystem::SYNCHRONIZE;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegGetValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, KEY_WRITE, REG_BINARY, REG_DWORD,
    REG_SAM_FLAGS, RRF_RT_REG_DWORD,
};
use windows::Win32::System::SystemInformation::GetWindowsDirectoryW;
use windows::Win32::System::Threading::{
    CreateProcessW, OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_ACCESS_RIGHTS,
    PROCESS_INFORMATION, PROCESS_TERMINATE, STARTUPINFOW,
};
use windows::Win32::UI::Shell::{
    SHAppBarMessage, ABE_BOTTOM, ABE_TOP, ABM_GETSTATE, ABM_GETTASKBARPOS, ABM_SETPOS,
    ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, PostMessageW, SendMessageTimeoutW, SendNotifyMessageW, SetWindowPos,
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SMTO_NORMAL, SWP_NOACTIVATE, SWP_NOZORDER, WM_SETTINGCHANGE,
    WM_THEMECHANGED, WM_USER,
};

use crate::data_paths::get_data_file_path;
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
    if unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(taskbar, Some(&mut explorer_process_id)) } == 0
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
