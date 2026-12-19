//! Persistent configuration for the standalone Dynamic Island
//! (`data/NeatPane.topbar.json`, kept compatible with the previous file name).
//!
//! Legacy replacement-bar fields (`taskbarMode`, `showPinnedApps`, telemetry
//! item toggles…) are intentionally ignored; the Windows native taskbar is
//! never touched.

use std::path::Path;

use crate::data_paths::get_data_file_path;
use crate::utils::{write_diagnostic_log_entry, DiagnosticLogLevel};

pub const SETTINGS_FILE_NAME: &str = "NeatPane.topbar.json";
pub const MONITOR_PRIMARY: &str = "primary";
pub const MONITOR_ACTIVE_WINDOW: &str = "activeWindow";
pub const MONITOR_CURSOR: &str = "cursor";
pub const THEME_FOLLOW_PERSONALIZATION: &str = "followPersonalization";
pub const THEME_AUTO: &str = "auto";
pub const THEME_SYSTEM: &str = "system";
pub const THEME_LIGHT: &str = "light";
pub const THEME_DARK: &str = "dark";

pub const MAX_WIDTH_MIN_DIP: i32 = 240;
pub const MAX_WIDTH_MAX_DIP: i32 = 380;
pub const MAX_WIDTH_DEFAULT_DIP: i32 = 380;

#[derive(Clone, Debug, PartialEq)]
pub struct IslandSettings {
    /// Island enabled (on by default for the new standalone island).
    pub enabled: bool,
    /// Target monitor policy: primary / activeWindow / cursor.
    pub monitor: String,
    pub theme: String,
    /// Show media track-change capsule / waveform.
    pub show_media: bool,
    /// Show clipboard change toast.
    pub show_clipboard: bool,
    /// Show new screenshot notice.
    pub show_screenshot: bool,
    /// Hover expands the capsule into the action card.
    pub hover_expand: bool,
    /// Low-power fallback: 30 fps, no spring echo, lighter backdrop panel
    /// refresh (or no blur when disabled by host).
    pub low_power: bool,
    /// Trigger edge echo highlight on each event.
    pub edge_echo: bool,
    /// Do-not-disturb: park in Sleep (low-brightness closed eyes) and suppress
    /// transient notifications without hiding the island window.
    pub mute: bool,
    /// Global switch for personality easter eggs (Peek / Dizzy / Smug / Pocket).
    pub easter_eggs: bool,
    /// Idle-only playful micro-dodge when the cursor approaches the capsule.
    pub dodge_pointer: bool,
    /// Docked edge: "top" | "bottom" | "left" | "right".
    pub dock_edge: String,
    /// Normalized offset (0..1) along the docked edge.
    pub dock_offset: f32,
    /// Monitor work-area key the dock placement belongs to ("" = any).
    pub dock_monitor: String,
    /// Effective DPI the placement was recorded at.
    pub dock_dpi: u32,
    /// Strict maximum island width in DIP (also clamped by monitor safe area).
    pub max_width_dip: i32,
}

impl Default for IslandSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            monitor: MONITOR_ACTIVE_WINDOW.to_string(),
            theme: THEME_AUTO.to_string(),
            show_media: true,
            show_clipboard: true,
            show_screenshot: true,
            hover_expand: true,
            low_power: false,
            edge_echo: true,
            mute: false,
            easter_eggs: true,
            dodge_pointer: false,
            dock_edge: "top".to_string(),
            dock_offset: 0.5,
            dock_monitor: String::new(),
            dock_dpi: 0,
            max_width_dip: MAX_WIDTH_DEFAULT_DIP,
        }
    }
}

impl IslandSettings {
    fn from_json(value: &serde_json::Value) -> Self {
        let defaults = Self::default();
        let read_bool = |key: &str, fallback: bool| -> bool {
            value
                .get(key)
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(fallback)
        };
        let read_str = |key: &str, fallback: &str| -> String {
            value
                .get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| fallback.to_string())
        };
        Self {
            enabled: read_bool("enabled", defaults.enabled),
            monitor: read_str("monitor", &defaults.monitor),
            theme: read_str("theme", &defaults.theme),
            show_media: read_bool(
                "showMediaCenter",
                read_bool("showMedia", defaults.show_media),
            ),
            show_clipboard: read_bool("showClipboard", defaults.show_clipboard),
            show_screenshot: read_bool("showScreenshot", defaults.show_screenshot),
            hover_expand: read_bool("hoverExpand", defaults.hover_expand),
            low_power: read_bool("lowPowerMode", read_bool("lowPower", defaults.low_power)),
            edge_echo: read_bool("edgeEcho", defaults.edge_echo),
            mute: read_bool("mute", defaults.mute),
            easter_eggs: read_bool("easterEggs", defaults.easter_eggs),
            dodge_pointer: read_bool("dodgePointer", defaults.dodge_pointer),
            dock_edge: read_str("dockEdge", &defaults.dock_edge),
            dock_offset: value
                .get("dockOffset")
                .and_then(serde_json::Value::as_f64)
                .map(|v| v as f32)
                .unwrap_or(defaults.dock_offset),
            dock_monitor: read_str("dockMonitor", &defaults.dock_monitor),
            dock_dpi: value
                .get("dockDpi")
                .and_then(serde_json::Value::as_u64)
                .map(|v| v.min(u32::MAX as u64) as u32)
                .unwrap_or(defaults.dock_dpi),
            max_width_dip: value
                .get("maxWidthDip")
                .and_then(serde_json::Value::as_i64)
                .map(|v| v.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
                .unwrap_or(defaults.max_width_dip),
        }
    }

    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "enabled": self.enabled,
            "monitor": self.monitor,
            "theme": self.theme,
            "showMediaCenter": self.show_media,
            "showClipboard": self.show_clipboard,
            "showScreenshot": self.show_screenshot,
            "hoverExpand": self.hover_expand,
            "lowPowerMode": self.low_power,
            "edgeEcho": self.edge_echo,
            "mute": self.mute,
            "easterEggs": self.easter_eggs,
            "dodgePointer": self.dodge_pointer,
            "dockEdge": self.dock_edge,
            "dockOffset": self.dock_offset,
            "dockMonitor": self.dock_monitor,
            "dockDpi": self.dock_dpi,
            "maxWidthDip": self.max_width_dip,
        })
    }

    pub fn normalize(&mut self) {
        if !matches!(
            self.monitor.as_str(),
            MONITOR_PRIMARY | MONITOR_ACTIVE_WINDOW | MONITOR_CURSOR
        ) {
            self.monitor = MONITOR_ACTIVE_WINDOW.to_string();
        }
        if self.theme == THEME_FOLLOW_PERSONALIZATION || self.theme.is_empty() {
            self.theme = THEME_AUTO.to_string();
        }
        if !matches!(
            self.theme.as_str(),
            THEME_AUTO | THEME_SYSTEM | THEME_LIGHT | THEME_DARK
        ) {
            self.theme = THEME_AUTO.to_string();
        }
        self.max_width_dip = self
            .max_width_dip
            .clamp(MAX_WIDTH_MIN_DIP, MAX_WIDTH_MAX_DIP);
        if crate::island::dock::DockEdge::from_str(&self.dock_edge).is_none() {
            self.dock_edge = "top".to_string();
        }
        self.dock_offset = crate::island::dock::clamp_offset(self.dock_offset);
    }

    pub fn load() -> Self {
        Self::load_from(&get_data_file_path(SETTINGS_FILE_NAME))
    }

    pub fn load_from(path: &Path) -> Self {
        let mut contents = String::new();
        let mut error = None;
        if !crate::atomic_file::read_all(path, &mut contents, &mut error) {
            return Self::default();
        }
        match serde_json::from_str::<serde_json::Value>(&contents) {
            Ok(value) => {
                let mut settings = Self::from_json(&value);
                settings.normalize();
                settings
            }
            Err(parse_error) => {
                write_diagnostic_log_entry(
                    &format!("Island settings parse failed: {parse_error}"),
                    DiagnosticLogLevel::Warning,
                );
                Self::default()
            }
        }
    }

    pub fn save(&self) {
        if let Err(error) = self.save_to(&get_data_file_path(SETTINGS_FILE_NAME)) {
            write_diagnostic_log_entry(
                &format!("Island settings save failed: {error}"),
                DiagnosticLogLevel::Warning,
            );
        }
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::to_vec_pretty(&self.to_json()).map_err(|error| error.to_string())?;
        let mut error = None;
        if !crate::atomic_file::write_all(path, &json, None, &mut error) {
            return Err(error.unwrap_or_else(|| "atomic write failed".to_string()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_enable_island_without_taskbar_takeover() {
        let mut settings = IslandSettings::default();
        settings.normalize();
        assert!(settings.enabled);
        assert_eq!(settings.monitor, MONITOR_ACTIVE_WINDOW);
        assert_eq!(settings.theme, THEME_AUTO);
        assert_eq!(settings.max_width_dip, MAX_WIDTH_DEFAULT_DIP);
        assert!(settings.show_media);
        assert!(!settings.low_power);
        assert!(!settings.mute);
        let json = serde_json::to_string(&settings.to_json()).unwrap();
        assert!(json.contains("\"mute\":false"));
        assert!(settings.easter_eggs);
        // Four-edge magnet mode never auto-dodges by default; the idle
        // micro-dodge stays an explicit opt-in switch.
        assert!(!settings.dodge_pointer);
        assert_eq!(settings.dock_edge, "top");
        assert_eq!(settings.dock_offset, 0.5);
        assert!(json.contains("\"easterEggs\":true"));
        assert!(json.contains("\"dodgePointer\":false"));
    }

    #[test]
    fn dock_placement_roundtrips_through_settings_file() {
        let mut settings = IslandSettings::default();
        settings.dock_edge = "right".into();
        settings.dock_offset = 0.25;
        settings.dock_monitor = "0,0,2560,1400".into();
        settings.dock_dpi = 144;
        settings.normalize();
        let path = std::env::temp_dir().join(format!(
            "neatpane-island-dock-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        settings.save_to(&path).expect("save dock placement");
        let loaded = IslandSettings::load_from(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded.dock_edge, "right");
        assert!((loaded.dock_offset - 0.25).abs() < 1e-6);
        assert_eq!(loaded.dock_monitor, "0,0,2560,1400");
        assert_eq!(loaded.dock_dpi, 144);
    }

    #[test]
    fn normalize_clamps_and_migrates() {
        let mut settings = IslandSettings {
            monitor: "nope".into(),
            theme: "neon".into(),
            max_width_dip: 9999,
            ..Default::default()
        };
        settings.normalize();
        assert_eq!(settings.monitor, MONITOR_ACTIVE_WINDOW);
        assert_eq!(settings.theme, THEME_AUTO);
        assert_eq!(settings.max_width_dip, MAX_WIDTH_MAX_DIP);
        settings.max_width_dip = 1;
        settings.theme = THEME_FOLLOW_PERSONALIZATION.into();
        settings.dock_edge = "center".into();
        settings.dock_offset = f32::NAN;
        settings.normalize();
        assert_eq!(settings.dock_edge, "top");
        assert_eq!(settings.dock_offset, 0.5);
        assert_eq!(settings.max_width_dip, MAX_WIDTH_MIN_DIP);
        assert_eq!(settings.theme, THEME_AUTO);
    }

    #[test]
    fn legacy_topbar_json_loads_and_ignores_takeover_fields() {
        let legacy: serde_json::Value = serde_json::from_str(
            "{\"enabled\":true,\"taskbarMode\":\"takeover\",\"showPinnedApps\":true,\"heightDip\":36,\"monitor\":\"primary\",\"theme\":\"light\",\"showMediaCenter\":false,\"emergencyHotkey\":true,\"items\":{\"cpu\":true}}",
        )
        .unwrap();
        let mut settings = IslandSettings::from_json(&legacy);
        settings.normalize();
        assert!(settings.enabled);
        assert_eq!(settings.monitor, MONITOR_PRIMARY);
        assert_eq!(settings.theme, THEME_LIGHT);
        assert!(!settings.show_media);
        assert_eq!(settings.max_width_dip, MAX_WIDTH_DEFAULT_DIP);
        let json = serde_json::to_string(&settings.to_json()).unwrap();
        assert!(!json.contains("taskbarMode"));
        assert!(!json.contains("showPinnedApps"));
        let mut parsed = IslandSettings::from_json(&serde_json::from_str(&json).unwrap());
        parsed.normalize();
        assert_eq!(parsed, settings);
    }

    #[test]
    fn legacy_aliases_load_without_reintroducing_removed_fields() {
        // Previous keys: showMedia / lowPower / followPersonalization.
        let legacy: serde_json::Value = serde_json::from_str(
            "{\"showMedia\":false,\"lowPower\":true,\"theme\":\"followPersonalization\",\"showMediaCenter\":true,\"lowPowerMode\":false}",
        )
        .unwrap();
        let mut settings = IslandSettings::from_json(&legacy);
        settings.normalize();
        // Current key wins over the older alias when both are present.
        assert!(settings.show_media);
        assert!(!settings.low_power);
        assert_eq!(settings.theme, THEME_AUTO);
        // Only the old alias present still migrates.
        let old_only: serde_json::Value =
            serde_json::from_str("{\"showMedia\":false,\"lowPower\":true}").unwrap();
        let settings = IslandSettings::from_json(&old_only);
        assert!(!settings.show_media);
        assert!(settings.low_power);
    }
}
