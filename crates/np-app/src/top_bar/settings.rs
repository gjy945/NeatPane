//! Persistent configuration for the top status bar (`data/NeatPane.topbar.json`).

use std::path::{Path, PathBuf};

use crate::data_paths::get_data_file_path;
use crate::utils::{write_diagnostic_log_entry, DiagnosticLogLevel};

pub const SETTINGS_FILE_NAME: &str = "NeatPane.topbar.json";
pub const MODE_FLOATING_CAPSULE: &str = "floatingCapsule";
pub const MONITOR_PRIMARY: &str = "primary";
pub const MONITOR_ACTIVE_WINDOW: &str = "activeWindow";
pub const MONITOR_CURSOR: &str = "cursor";
pub const THEME_FOLLOW_PERSONALIZATION: &str = "followPersonalization";
pub const THEME_SYSTEM: &str = "system";
pub const THEME_LIGHT: &str = "light";
pub const THEME_DARK: &str = "dark";

pub const VALID_ITEMS: [&str; 3] = ["cpu", "memory", "clock"];

pub const CPU_INTERVAL_MIN_MS: u64 = 500;
pub const MEMORY_INTERVAL_MIN_MS: u64 = 500;
pub const CLOCK_INTERVAL_MIN_MS: u64 = 500;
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
    pub clock: ProviderSettings,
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
            clock: ProviderSettings {
                enabled: true,
                interval_ms: 1000,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopBarSettings {
    pub enabled: bool,
    pub mode: String,
    pub monitor: String,
    pub height_dip: i32,
    pub capsule_width_dip: i32,
    pub top_gap_dip: i32,
    pub item_order: Vec<String>,
    pub theme: String,
    pub providers: TopBarProviders,
}

impl Default for TopBarSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: MODE_FLOATING_CAPSULE.to_owned(),
            monitor: MONITOR_PRIMARY.to_owned(),
            height_dip: 34,
            capsule_width_dip: 430,
            top_gap_dip: 8,
            item_order: VALID_ITEMS.iter().map(|item| (*item).to_owned()).collect(),
            theme: THEME_FOLLOW_PERSONALIZATION.to_owned(),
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
        Self {
            enabled: value
                .get("enabled")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(defaults.enabled),
            mode: value
                .get("mode")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(&defaults.mode)
                .to_owned(),
            monitor: value
                .get("monitor")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(&defaults.monitor)
                .to_owned(),
            height_dip: value
                .get("heightDip")
                .and_then(serde_json::Value::as_i64)
                .map(|v| v.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
                .unwrap_or(defaults.height_dip),
            capsule_width_dip: value
                .get("capsuleWidthDip")
                .and_then(serde_json::Value::as_i64)
                .map(|v| v.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
                .unwrap_or(defaults.capsule_width_dip),
            top_gap_dip: value
                .get("topGapDip")
                .and_then(serde_json::Value::as_i64)
                .map(|v| v.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
                .unwrap_or(defaults.top_gap_dip),
            item_order,
            theme: value
                .get("theme")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(&defaults.theme)
                .to_owned(),
            providers: TopBarProviders {
                cpu: read_provider("cpu", &defaults.providers.cpu),
                memory: read_provider("memory", &defaults.providers.memory),
                clock: read_provider("clock", &defaults.providers.clock),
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
            "mode": self.mode,
            "monitor": self.monitor,
            "heightDip": self.height_dip,
            "capsuleWidthDip": self.capsule_width_dip,
            "topGapDip": self.top_gap_dip,
            "itemOrder": self.item_order,
            "theme": self.theme,
            "providers": {
                "cpu": provider_json(&self.providers.cpu),
                "memory": provider_json(&self.providers.memory),
                "clock": provider_json(&self.providers.clock),
            },
        })
    }

    /// Clamps numeric ranges, removes unknown/duplicate items and normalizes
    /// enum-like strings so external edits can never break the renderer.
    pub fn normalize(&mut self) {
        if self.mode != MODE_FLOATING_CAPSULE {
            self.mode = MODE_FLOATING_CAPSULE.to_owned();
        }
        if !matches!(
            self.monitor.as_str(),
            MONITOR_PRIMARY | MONITOR_ACTIVE_WINDOW | MONITOR_CURSOR
        ) {
            self.monitor = MONITOR_PRIMARY.to_owned();
        }
        if !matches!(
            self.theme.as_str(),
            THEME_FOLLOW_PERSONALIZATION | THEME_SYSTEM | THEME_LIGHT | THEME_DARK
        ) {
            self.theme = THEME_FOLLOW_PERSONALIZATION.to_owned();
        }
        self.height_dip = self.height_dip.clamp(28, 48);
        self.capsule_width_dip = self.capsule_width_dip.clamp(260, 640);
        self.top_gap_dip = self.top_gap_dip.clamp(0, 48);

        let mut seen = Vec::new();
        for item in self.item_order.drain(..) {
            let lowered = item.to_ascii_lowercase();
            if VALID_ITEMS.contains(&lowered.as_str()) && !seen.contains(&lowered) {
                seen.push(lowered);
            }
        }
        if seen.is_empty() {
            seen = VALID_ITEMS.iter().map(|item| (*item).to_owned()).collect();
        }
        self.item_order = seen;

        normalize_provider(&mut self.providers.cpu, CPU_INTERVAL_MIN_MS);
        normalize_provider(&mut self.providers.memory, MEMORY_INTERVAL_MIN_MS);
        normalize_provider(&mut self.providers.clock, CLOCK_INTERVAL_MIN_MS);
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

fn normalize_provider(provider: &mut ProviderSettings, min_interval_ms: u64) {
    provider.interval_ms = provider
        .interval_ms
        .clamp(min_interval_ms, PROVIDER_INTERVAL_MAX_MS);
}

/// Default settings path helper for diagnostics/tests.
pub fn settings_path() -> PathBuf {
    get_data_file_path(SETTINGS_FILE_NAME)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_disabled_and_valid() {
        let mut settings = TopBarSettings::default();
        settings.normalize();
        assert!(!settings.enabled);
        assert_eq!(settings.mode, MODE_FLOATING_CAPSULE);
        assert_eq!(settings.item_order, vec!["cpu", "memory", "clock"]);
        assert_eq!(settings.providers.cpu.interval_ms, 1500);
        assert_eq!(settings.providers.memory.interval_ms, 2000);
    }

    #[test]
    fn normalize_clamps_and_deduplicates() {
        let mut settings = TopBarSettings {
            mode: "nonsense".into(),
            monitor: "nope".into(),
            height_dip: 5,
            capsule_width_dip: 9999,
            top_gap_dip: -4,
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
                clock: ProviderSettings {
                    enabled: false,
                    interval_ms: 100,
                },
            },
            ..Default::default()
        };
        settings.normalize();
        assert_eq!(settings.mode, MODE_FLOATING_CAPSULE);
        assert_eq!(settings.monitor, MONITOR_PRIMARY);
        assert_eq!(settings.height_dip, 28);
        assert_eq!(settings.capsule_width_dip, 640);
        assert_eq!(settings.top_gap_dip, 0);
        assert_eq!(settings.item_order, vec!["clock", "cpu"]);
        assert_eq!(settings.theme, THEME_FOLLOW_PERSONALIZATION);
        assert_eq!(settings.providers.cpu.interval_ms, 500);
        assert_eq!(
            settings.providers.memory.interval_ms,
            PROVIDER_INTERVAL_MAX_MS
        );
        assert_eq!(settings.providers.clock.interval_ms, 500);
        assert!(!settings.providers.clock.enabled);
    }

    #[test]
    fn roundtrip_json_in_memory() {
        let mut settings = TopBarSettings::default();
        settings.enabled = true;
        settings.item_order = vec!["memory".into(), "clock".into()];
        settings.theme = THEME_LIGHT.to_owned();
        let json = serde_json::to_string(&settings.to_json()).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        let mut parsed = TopBarSettings::from_json(&value);
        parsed.normalize();
        assert_eq!(parsed, settings);
        // Missing fields fall back to defaults.
        let partial = TopBarSettings::from_json(
            &serde_json::from_str("{\"enabled\":true}").unwrap(),
        );
        assert!(partial.enabled);
        assert_eq!(partial.height_dip, 34);
    }
}
