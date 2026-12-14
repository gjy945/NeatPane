//! Port of the legacy `src/dock_settings.h/.cpp`.
//!
//! Settings model for the Dock bar and the system taskbar policy. The Win32
//! taskbar controller is ported separately below once its hook protocol is in
//! place.

use windows::Win32::Foundation::HWND;

use crate::dock_settings_rules;
use crate::personalization::PersonalizationSettings;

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

#[cfg(test)]
mod tests {
    use super::{
        clamp_dock_scale, normalize_dock_settings, resolve_system_taskbar_policy, DockMonitorScope,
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
}
