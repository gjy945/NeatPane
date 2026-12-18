//! Persistent configuration for the docked top Shell Bar
//! (`data/NeatPane.topbar.json`).

use std::path::Path;

use crate::data_paths::get_data_file_path;
use crate::utils::{write_diagnostic_log_entry, DiagnosticLogLevel};

pub const SETTINGS_FILE_NAME: &str = "NeatPane.topbar.json";
pub const TASKBAR_MODE_RESERVE: &str = "reserve";
pub const TASKBAR_MODE_TAKEOVER: &str = "takeover";
pub const TASKBAR_MODE_RESTORE: &str = "restore";
pub const MONITOR_PRIMARY: &str = "primary";
pub const MONITOR_ACTIVE_WINDOW: &str = "activeWindow";
pub const MONITOR_CURSOR: &str = "cursor";
pub const THEME_FOLLOW_PERSONALIZATION: &str = "followPersonalization";
pub const THEME_AUTO: &str = "auto";
/// Legacy value from the first MVP; mapped to `auto` during normalize.

pub const THEME_SYSTEM: &str = "system";
pub const THEME_LIGHT: &str = "light";
pub const THEME_DARK: &str = "dark";
pub const CENTER_MODE_NONE: &str = "none";
pub const CENTER_MODE_ACTIVE_WINDOW: &str = "activeWindow";
pub const CENTER_MODE_CLOCK: &str = "clock";

pub const VALID_ITEMS: [&str; 8] = [
    "cpu", "memory", "gpu", "network", "volume", "battery", "ime", "clock",
];
/// Default visible items: CPU/MEM/NET telemetry, volume + IME system status
/// and the clock. GPU and battery are hidden unless the user enables them.
pub const DEFAULT_ITEMS: [&str; 6] = ["cpu", "memory", "network", "volume", "ime", "clock"];
/// Fixed docked bar height in DIP per the pixel spec (scaled by DPI).
pub const BAR_HEIGHT_DIP: i32 = 36;

pub const CPU_INTERVAL_MIN_MS: u64 = 500;
pub const MEMORY_INTERVAL_MIN_MS: u64 = 500;
pub const GPU_INTERVAL_MIN_MS: u64 = 500;
pub const NETWORK_INTERVAL_MIN_MS: u64 = 500;
pub const VOLUME_INTERVAL_MIN_MS: u64 = 500;
pub const BATTERY_INTERVAL_MIN_MS: u64 = 1000;
pub const IME_INTERVAL_MIN_MS: u64 = 250;
pub const MEDIA_INTERVAL_MIN_MS: u64 = 500;
pub const CLOCK_INTERVAL_MIN_MS: u64 = 500;
pub const ACTIVE_WINDOW_INTERVAL_MIN_MS: u64 = 150;
pub const PROVIDER_INTERVAL_MAX_MS: u64 = 60_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderSettings {
    pub enabled: bool,
    pub interval_ms: u64,
}

impl Default for ProviderSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            interval_ms: 1500,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopBarProviders {
    pub cpu: ProviderSettings,
    pub memory: ProviderSettings,
    pub gpu: ProviderSettings,
    pub network: ProviderSettings,
    pub volume: ProviderSettings,
    pub battery: ProviderSettings,
    pub ime: ProviderSettings,
    pub media: ProviderSettings,
    pub clock: ProviderSettings,
    pub active_window: ProviderSettings,
}

impl Default for TopBarProviders {
    fn default() -> Self {
        Self {
            cpu: ProviderSettings {
                enabled: true,
                interval_ms: 1500,
            },
            memory: ProviderSettings {
                enabled: true,
                interval_ms: 2000,
            },
            gpu: ProviderSettings {
                enabled: false,
                interval_ms: 2000,
            },
            network: ProviderSettings {
                enabled: true,
                interval_ms: 1000,
            },
            volume: ProviderSettings {
                enabled: true,
                interval_ms: 1000,
            },
            battery: ProviderSettings {
                enabled: false,
                interval_ms: 2000,
            },
            ime: ProviderSettings {
                enabled: true,
                interval_ms: 500,
            },
            media: ProviderSettings {
                enabled: false,
                interval_ms: 1000,
            },
            clock: ProviderSettings {
                enabled: true,
                interval_ms: 1000,
            },
            active_window: ProviderSettings {
                enabled: true,
                interval_ms: 400,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopBarSettings {
    pub enabled: bool,
    /// Docked full-width bar height in DIP (scaled per monitor DPI).
    pub height_dip: i32,
    /// Target monitor policy: primary / activeWindow / cursor.
    pub monitor: String,
    /// Native taskbar handling: reserve (only reserve work area) /
    /// takeover (auto-hide native taskbar + reserve) / restore.
    pub taskbar_mode: String,
    pub item_order: Vec<String>,
    pub show_active_window: bool,
    pub show_pinned_apps: bool,
    pub show_media_center: bool,
    pub emergency_hotkey: bool,
    pub theme: String,
    /// Center-zone content: none (blank) / activeWindow / clock.
    pub center_mode: String,
    /// Show seconds in the clock group.
    pub clock_show_seconds: bool,
    /// Extra executables pinned to the top bar from the app context menu.
    pub extra_pinned: Vec<String>,
    /// Shortcut paths hidden from the strip via "取消固定".
    pub hidden_pinned: Vec<String>,
    /// Force popups/flyouts to use the dark frosted material regardless of the
    /// bar theme ("弹层单独锁定 Dark 磨砂").
    pub popup_dark_material: bool,
    pub providers: TopBarProviders,
}

impl Default for TopBarSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            height_dip: BAR_HEIGHT_DIP,
            monitor: MONITOR_PRIMARY.to_owned(),
            taskbar_mode: TASKBAR_MODE_RESERVE.to_owned(),
            item_order: DEFAULT_ITEMS.iter().map(|item| (*item).to_owned()).collect(),
            show_active_window: true,
            show_pinned_apps: true,
            show_media_center: true,
            emergency_hotkey: true,
            theme: THEME_AUTO.to_owned(),
            center_mode: CENTER_MODE_NONE.to_owned(),
            clock_show_seconds: false,
            extra_pinned: Vec::new(),
            hidden_pinned: Vec::new(),
            popup_dark_material: false,
            providers: TopBarProviders::default(),
        }
    }
}

impl TopBarSettings {
    fn from_json(value: &serde_json::Value) -> Self {
        let defaults = Self::default();
        let providers = value.get("providers");
        let read_provider = |key: &str, fallback: &ProviderSettings| -> ProviderSettings {
            let Some(entry) = providers.and_then(|p| p.get(key)) else {
                return fallback.clone();
            };
            ProviderSettings {
                enabled: entry
                    .get("enabled")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(fallback.enabled),
                interval_ms: entry
                    .get("intervalMs")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(fallback.interval_ms),
            }
        };
        let item_order = value
            .get("itemOrder")
            .and_then(serde_json::Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .unwrap_or(defaults.item_order.clone());
        let read_i32 = |key: &str, fallback: i32| -> i32 {
            value
                .get(key)
                .and_then(serde_json::Value::as_i64)
                .map(|v| v.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
                .unwrap_or(fallback)
        };
        // Migration: older files predate the network/volume/IME cells; add
        // those once. GPU and battery deliberately stay hidden by default per
        // the pixel spec unless the user explicitly enables them.
        let mut item_order = item_order;
        for (provider_key, item) in [
            ("network", "network"),
            ("volume", "volume"),
            ("ime", "ime"),
        ] {
            let provider_missing = providers
                .and_then(|p| p.get(provider_key))
                .is_none();
            if provider_missing && !item_order.iter().any(|existing| existing == item) {
                let rank = VALID_ITEMS
                    .iter()
                    .position(|v| *v == item)
                    .unwrap_or(usize::MAX);
                let insert_at = item_order
                    .iter()
                    .position(|existing| {
                        VALID_ITEMS
                            .iter()
                            .position(|v| *v == existing.as_str())
                            .unwrap_or(usize::MAX)
                            > rank
                    })
                    .unwrap_or(item_order.len());
                item_order.insert(insert_at, item.to_owned());
            }
        }
        Self {
            enabled: value
                .get("enabled")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(defaults.enabled),
            height_dip: read_i32("heightDip", defaults.height_dip),
            monitor: value
                .get("monitor")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(&defaults.monitor)
                .to_owned(),
            taskbar_mode: value
                .get("taskbarMode")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(&defaults.taskbar_mode)
                .to_owned(),
            item_order,
            show_active_window: value
                .get("showActiveWindow")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(defaults.show_active_window),
            show_pinned_apps: value
                .get("showPinnedApps")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(defaults.show_pinned_apps),
            show_media_center: value
                .get("showMediaCenter")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(defaults.show_media_center),
            emergency_hotkey: value
                .get("emergencyHotkey")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(defaults.emergency_hotkey),
            theme: value
                .get("theme")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(&defaults.theme)
                .to_owned(),
            center_mode: value
                .get("centerMode")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| defaults.center_mode.clone()),
            clock_show_seconds: value
                .get("clockShowSeconds")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(defaults.clock_show_seconds),
            extra_pinned: value
                .get("extraPinned")
                .and_then(serde_json::Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default(),
            hidden_pinned: value
                .get("hiddenPinned")
                .and_then(serde_json::Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default(),
            popup_dark_material: value
                .get("popupDarkMaterial")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(defaults.popup_dark_material),
            providers: TopBarProviders {
                cpu: read_provider("cpu", &defaults.providers.cpu),
                memory: read_provider("memory", &defaults.providers.memory),
                gpu: read_provider("gpu", &defaults.providers.gpu),
                network: read_provider("network", &defaults.providers.network),
                volume: read_provider("volume", &defaults.providers.volume),
                battery: read_provider("battery", &defaults.providers.battery),
                ime: read_provider("ime", &defaults.providers.ime),
                media: read_provider("media", &defaults.providers.media),
                clock: read_provider("clock", &defaults.providers.clock),
                active_window: read_provider("activeWindow", &defaults.providers.active_window),
            },
        }
    }

    fn to_json(&self) -> serde_json::Value {
        let provider_json = |provider: &ProviderSettings| {
            serde_json::json!({
                "enabled": provider.enabled,
                "intervalMs": provider.interval_ms,
            })
        };
        serde_json::json!({
            "enabled": self.enabled,
            "heightDip": self.height_dip,
            "monitor": self.monitor,
            "taskbarMode": self.taskbar_mode,
            "itemOrder": self.item_order,
            "showActiveWindow": self.show_active_window,
            "showPinnedApps": self.show_pinned_apps,
            "showMediaCenter": self.show_media_center,
            "emergencyHotkey": self.emergency_hotkey,
            "theme": self.theme,
            "centerMode": self.center_mode,
            "clockShowSeconds": self.clock_show_seconds,
            "extraPinned": self.extra_pinned,
            "hiddenPinned": self.hidden_pinned,
            "popupDarkMaterial": self.popup_dark_material,
            "providers": {
                "cpu": provider_json(&self.providers.cpu),
                "memory": provider_json(&self.providers.memory),
                "gpu": provider_json(&self.providers.gpu),
                "network": provider_json(&self.providers.network),
                "volume": provider_json(&self.providers.volume),
                "battery": provider_json(&self.providers.battery),
                "ime": provider_json(&self.providers.ime),
                "media": provider_json(&self.providers.media),
                "clock": provider_json(&self.providers.clock),
                "activeWindow": provider_json(&self.providers.active_window),
            },
        })
    }

    /// Clamps numeric ranges, removes unknown/duplicate items and normalizes
    /// enum-like strings so external edits can never break the renderer.
    pub fn normalize(&mut self) {
        if !matches!(
            self.monitor.as_str(),
            MONITOR_PRIMARY | MONITOR_ACTIVE_WINDOW | MONITOR_CURSOR
        ) {
            self.monitor = MONITOR_PRIMARY.to_owned();
        }
        if !matches!(
            self.taskbar_mode.as_str(),
            TASKBAR_MODE_RESERVE | TASKBAR_MODE_TAKEOVER | TASKBAR_MODE_RESTORE
        ) {
            self.taskbar_mode = TASKBAR_MODE_RESERVE.to_owned();
        }
        if self.theme == THEME_FOLLOW_PERSONALIZATION {
            self.theme = THEME_AUTO.to_owned();
        }
        if !matches!(
            self.theme.as_str(),
            THEME_AUTO | THEME_SYSTEM | THEME_LIGHT | THEME_DARK
        ) {
            self.theme = THEME_AUTO.to_owned();
        }
        if !matches!(
            self.center_mode.as_str(),
            CENTER_MODE_NONE | CENTER_MODE_ACTIVE_WINDOW | CENTER_MODE_CLOCK
        ) {
            self.center_mode = CENTER_MODE_NONE.to_owned();
        }
        // Pixel spec: fixed 36 DIP docked bar height (scaled per monitor DPI).
        self.height_dip = BAR_HEIGHT_DIP;

        let mut seen = Vec::new();
        for item in self.item_order.drain(..) {
            let lowered = item.to_ascii_lowercase();
            if VALID_ITEMS.contains(&lowered.as_str()) && !seen.contains(&lowered) {
                seen.push(lowered);
            }
        }
        if seen.is_empty() {
            seen = DEFAULT_ITEMS.iter().map(|item| (*item).to_owned()).collect();
        }
        self.item_order = seen;

        normalize_provider(
            &mut self.providers.cpu,
            CPU_INTERVAL_MIN_MS,
            PROVIDER_INTERVAL_MAX_MS,
        );
        normalize_provider(
            &mut self.providers.memory,
            MEMORY_INTERVAL_MIN_MS,
            PROVIDER_INTERVAL_MAX_MS,
        );
        normalize_provider(
            &mut self.providers.gpu,
            GPU_INTERVAL_MIN_MS,
            PROVIDER_INTERVAL_MAX_MS,
        );
        normalize_provider(
            &mut self.providers.network,
            NETWORK_INTERVAL_MIN_MS,
            PROVIDER_INTERVAL_MAX_MS,
        );
        normalize_provider(
            &mut self.providers.volume,
            VOLUME_INTERVAL_MIN_MS,
            PROVIDER_INTERVAL_MAX_MS,
        );
        normalize_provider(
            &mut self.providers.battery,
            BATTERY_INTERVAL_MIN_MS,
            PROVIDER_INTERVAL_MAX_MS,
        );
        normalize_provider(
            &mut self.providers.ime,
            IME_INTERVAL_MIN_MS,
            PROVIDER_INTERVAL_MAX_MS,
        );
        normalize_provider(
            &mut self.providers.media,
            MEDIA_INTERVAL_MIN_MS,
            5_000,
        );
        normalize_provider(
            &mut self.providers.clock,
            CLOCK_INTERVAL_MIN_MS,
            PROVIDER_INTERVAL_MAX_MS,
        );
        normalize_provider(
            &mut self.providers.active_window,
            ACTIVE_WINDOW_INTERVAL_MIN_MS,
            5_000,
        );
    }

    /// Adds or removes a telemetry item from `item_order` while keeping the
    /// canonical left-to-right ordering for newly enabled items.
    pub fn set_item_visible(&mut self, item: &str, visible: bool) {
        let item = item.to_ascii_lowercase();
        if !VALID_ITEMS.contains(&item.as_str()) {
            return;
        }
        self.item_order.retain(|existing| existing != &item);
        let target_rank = VALID_ITEMS
            .iter()
            .position(|v| *v == item)
            .unwrap_or(usize::MAX);
        if visible {
            let insert_at = self
                .item_order
                .iter()
                .position(|existing| {
                    VALID_ITEMS
                        .iter()
                        .position(|v| *v == existing.as_str())
                        .unwrap_or(usize::MAX)
                        > target_rank
                })
                .unwrap_or(self.item_order.len());
            self.item_order.insert(insert_at, item);
        }
        let provider = match target_rank {
            0 => Some(&mut self.providers.cpu),
            1 => Some(&mut self.providers.memory),
            2 => Some(&mut self.providers.gpu),
            3 => Some(&mut self.providers.network),
            4 => Some(&mut self.providers.volume),
            5 => Some(&mut self.providers.battery),
            6 => Some(&mut self.providers.ime),
            7 => Some(&mut self.providers.clock),
            _ => None,
        };
        if let Some(provider) = provider {
            provider.enabled = visible;
        }
        self.normalize();
    }

    pub fn item_visible(&self, item: &str) -> bool {
        self.item_order.iter().any(|existing| existing == item)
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
                let mut settings = TopBarSettings::from_json(&value);
                settings.normalize();
                settings
            }
            Err(parse_error) => {
                write_diagnostic_log_entry(
                    &format!("TopBar settings parse failed: {parse_error}"),
                    DiagnosticLogLevel::Warning,
                );
                Self::default()
            }
        }
    }

    pub fn save(&self) {
        if let Err(error) = self.save_to(&get_data_file_path(SETTINGS_FILE_NAME)) {
            write_diagnostic_log_entry(
                &format!("TopBar settings save failed: {error}"),
                DiagnosticLogLevel::Warning,
            );
        }
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::to_vec_pretty(&self.to_json()).map_err(|error| error.to_string())?;
        let mut error = None;
        if !crate::atomic_file::write_all(path, &json, None, &mut error) {
            return Err(error.unwrap_or_else(|| "atomic write failed".to_owned()));
        }
        Ok(())
    }
}

fn normalize_provider(provider: &mut ProviderSettings, min_interval_ms: u64, max_interval_ms: u64) {
    provider.interval_ms = provider
        .interval_ms
        .clamp(min_interval_ms, max_interval_ms);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_disabled_and_valid() {
        let mut settings = TopBarSettings::default();
        settings.normalize();
        assert!(!settings.enabled);
        assert_eq!(settings.height_dip, 36);
        assert_eq!(settings.taskbar_mode, TASKBAR_MODE_RESERVE);
        assert_eq!(
            settings.item_order,
            vec!["cpu", "memory", "network", "volume", "ime", "clock"]
        );
        assert!(!settings.item_visible("gpu"));
        assert!(!settings.item_visible("battery"));
        assert!(settings.show_active_window);
        assert!(settings.show_media_center);
        assert_eq!(settings.providers.cpu.interval_ms, 1500);
        assert_eq!(settings.providers.memory.interval_ms, 2000);
        assert_eq!(settings.providers.gpu.interval_ms, 2000);
        assert_eq!(settings.providers.network.interval_ms, 1000);
        assert_eq!(settings.providers.volume.interval_ms, 1000);
        assert_eq!(settings.providers.battery.interval_ms, 2000);
        assert_eq!(settings.providers.ime.interval_ms, 500);
        assert_eq!(settings.providers.media.interval_ms, 1000);
        assert_eq!(settings.providers.active_window.interval_ms, 400);
    }

    #[test]
    fn normalize_clamps_and_deduplicates() {
        let mut settings = TopBarSettings {
            monitor: "nope".into(),
            taskbar_mode: "destroy-explorer".into(),
            height_dip: 5,
            item_order: vec!["CLOCK".into(), "clock".into(), "bogus".into(), "cpu".into()],
            theme: "neon".into(),
            providers: TopBarProviders {
                cpu: ProviderSettings {
                    enabled: true,
                    interval_ms: 1,
                },
                memory: ProviderSettings {
                    enabled: true,
                    interval_ms: 9_000_000,
                },
                gpu: ProviderSettings {
                    enabled: true,
                    interval_ms: 1,
                },
                network: ProviderSettings {
                    enabled: true,
                    interval_ms: 1,
                },
                volume: ProviderSettings {
                    enabled: true,
                    interval_ms: 1,
                },
                battery: ProviderSettings {
                    enabled: true,
                    interval_ms: 100,
                },
                ime: ProviderSettings {
                    enabled: true,
                    interval_ms: 1,
                },
                media: ProviderSettings {
                    enabled: true,
                    interval_ms: 1,
                },
                clock: ProviderSettings {
                    enabled: false,
                    interval_ms: 100,
                },
                active_window: ProviderSettings {
                    enabled: true,
                    interval_ms: 10,
                },
            },
            ..Default::default()
        };
        settings.normalize();
        assert_eq!(settings.monitor, MONITOR_PRIMARY);
        assert_eq!(settings.taskbar_mode, TASKBAR_MODE_RESERVE);
        assert_eq!(settings.height_dip, 36);
        settings.height_dip = 99;
        settings.normalize();
        assert_eq!(settings.height_dip, 36);
        assert_eq!(settings.item_order, vec!["clock", "cpu"]);
        assert_eq!(settings.theme, THEME_AUTO);
        assert_eq!(settings.providers.cpu.interval_ms, 500);
        assert_eq!(
            settings.providers.memory.interval_ms,
            PROVIDER_INTERVAL_MAX_MS
        );
        assert_eq!(settings.providers.clock.interval_ms, 500);
        assert_eq!(settings.providers.active_window.interval_ms, 150);
        assert!(!settings.providers.clock.enabled);
    }

    #[test]
    fn item_visibility_updates_order_and_provider_flag() {
        let mut settings = TopBarSettings::default();
        settings.set_item_visible("network", false);
        assert!(!settings.item_visible("network"));
        assert!(!settings.providers.network.enabled);
        settings.set_item_visible("network", true);
        assert!(settings.item_visible("network"));
        assert!(settings.providers.network.enabled);
        assert_eq!(
            settings.item_order,
            vec!["cpu", "memory", "network", "volume", "ime", "clock"]
        );
        settings.set_item_visible("clock", false);
        assert_eq!(
            settings.item_order,
            vec!["cpu", "memory", "network", "volume", "ime"]
        );
        settings.set_item_visible("voltage", false);
        assert_eq!(
            settings.item_order,
            vec!["cpu", "memory", "network", "volume", "ime"]
        );
    }

    #[test]
    fn roundtrip_json_in_memory_and_ignores_legacy_fields() {
        let mut settings = TopBarSettings::default();
        settings.enabled = true;
        settings.taskbar_mode = TASKBAR_MODE_TAKEOVER.to_owned();
        settings.item_order = vec!["memory".into(), "clock".into()];
        settings.theme = THEME_LIGHT.to_owned();
        let json = serde_json::to_string(&settings.to_json()).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        let mut parsed = TopBarSettings::from_json(&value);
        parsed.normalize();
        assert_eq!(parsed, settings);
        // Legacy MVP-0 files with floating-capsule fields still load.
        let legacy: serde_json::Value = serde_json::from_str(
            "{\"enabled\":true,\"mode\":\"floatingCapsule\",\"capsuleWidthDip\":400,\"heightDip\":34,\"theme\":\"followPersonalization\"}",
        )
        .unwrap();
        let mut parsed = TopBarSettings::from_json(&legacy);
        parsed.normalize();
        assert!(parsed.enabled);
        assert_eq!(parsed.height_dip, 36);
        assert_eq!(parsed.taskbar_mode, TASKBAR_MODE_RESERVE);
        assert_eq!(parsed.theme, THEME_AUTO);
        assert!(!parsed.item_visible("gpu"));
        assert!(!parsed.item_visible("battery"));
        assert!(parsed.item_visible("network"));
        assert!(parsed.item_visible("volume"));
        assert!(parsed.item_visible("ime"));
        assert_eq!(
            parsed.item_order,
            vec!["cpu", "memory", "network", "volume", "ime", "clock"]
        );
    }
}
