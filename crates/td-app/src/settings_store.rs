//! Persists wallpaper settings under `%APPDATA%\NeatPane\settings.json`.

use std::path::{Path, PathBuf};

use td_core::{
    load_settings, save_json_atomic, PersistenceError, SettingsDocument, WallpaperPlaybackSettings,
};

/// Returns the settings file path, or `None` when `%APPDATA%` is unavailable.
#[must_use]
pub fn store_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .map(|directory| Path::new(&directory).join("NeatPane").join("settings.json"))
}

/// Loads the persisted settings, falling back to defaults.
#[must_use]
pub fn load() -> WallpaperPlaybackSettings {
    store_path().map_or_else(WallpaperPlaybackSettings::default, |path| load_from(&path))
}

/// Writes the settings through the versioned document.
pub fn save(settings: &WallpaperPlaybackSettings) -> Result<(), PersistenceError> {
    let path = store_path().ok_or_else(|| {
        PersistenceError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "APPDATA is not set",
        ))
    })?;
    save_to(&path, settings)
}

/// Loads settings from an explicit path; any failure yields defaults.
#[must_use]
pub fn load_from(path: &Path) -> WallpaperPlaybackSettings {
    load_settings(path)
        .map(|document| document.wallpaper)
        .unwrap_or_default()
}

/// Saves settings to an explicit path.
pub fn save_to(path: &Path, settings: &WallpaperPlaybackSettings) -> Result<(), PersistenceError> {
    save_json_atomic(path, &SettingsDocument::new(settings.clone()))
}

#[cfg(test)]
mod tests {
    use td_core::{WallpaperAction, WallpaperRule};

    use super::{load_from, save_to, store_path};

    #[test]
    fn store_path_lives_under_the_appdata_directory() {
        let path = store_path().expect("APPDATA");
        assert!(
            path.ends_with("NeatPane/settings.json") || path.ends_with("NeatPane\\settings.json")
        );
    }

    #[test]
    fn settings_round_trip_and_malformed_files_fall_back() {
        let directory =
            std::env::temp_dir().join(format!("neatpane-settings-{}", std::process::id()));
        let path = directory.join("settings.json");
        let _ = std::fs::remove_dir_all(&directory);

        let mut settings = td_core::WallpaperPlaybackSettings::default();
        settings.set_volume(0.8);
        settings.rules.set_policy(
            WallpaperRule::Fullscreen,
            td_core::RulePolicy::new(true, WallpaperAction::Pause),
        );
        save_to(&path, &settings).expect("save");
        assert_eq!(load_from(&path), settings);

        std::fs::write(&path, "{ not json").expect("corrupt");
        assert_eq!(
            load_from(&path),
            td_core::WallpaperPlaybackSettings::default()
        );

        std::fs::remove_dir_all(&directory).expect("cleanup");
    }
}
