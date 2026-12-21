//! Port of the legacy `src/wallpaper/wallpaper_playback_settings.h/.cpp`.
//!
//! Dynamic wallpaper playback state and volume JSON persistence.

use std::path::Path;

use crate::json_value::parse_json;

/// Dynamic wallpaper playback settings.
#[derive(Debug, Clone, PartialEq)]
pub struct WallpaperPlaybackSettings {
    /// Resume playback automatically at startup.
    pub active: bool,
    /// Current video path.
    pub path: String,
    /// Source id: `"local_folder"` / `"wallpaper_engine"`.
    pub source_id: String,
    /// Volume in [0, 1]; defaults to muted.
    pub volume: f32,
    /// Muted flag; defaults to true.
    pub muted: bool,
    /// Frame rate limit in fps; 0 disables the cap. Defaults to 30.
    pub fps_limit: i32,
    /// Render quality: 0 smooth (bilinear), 1 balanced (bicubic),
    /// 2 high (lanczos).
    pub quality: i32,
    /// Decode fewer frames to save GPU (halves hardware decode load at the
    /// cost of motion frame rate).
    pub power_saving: bool,
    /// Pause when another application is fullscreen.
    pub pause_on_fullscreen: bool,
    /// Pause on battery.
    pub pause_on_battery: bool,
    /// Focus rule: 0 keep, 1 pause, 3 stop.
    pub rule_focus: i32,
    /// Maximized rule.
    pub rule_maximize: i32,
    /// Fullscreen rule.
    pub rule_fullscreen: i32,
    /// Other application playing audio rule.
    pub rule_audio: i32,
    /// Sleep/idle rule.
    pub rule_sleep: i32,
    /// Battery rule.
    pub rule_battery: i32,
    /// Screen saver rule.
    pub rule_screen_saver: i32,
    /// Battery saver rule.
    pub rule_battery_saver: i32,
}

impl Default for WallpaperPlaybackSettings {
    fn default() -> Self {
        Self {
            active: false,
            path: String::new(),
            source_id: String::new(),
            volume: 0.0,
            muted: true,
            fps_limit: 30,
            quality: 0,
            power_saving: false,
            pause_on_fullscreen: true,
            pause_on_battery: true,
            rule_focus: 0,
            rule_maximize: 0,
            rule_fullscreen: 2,
            rule_audio: 1,
            rule_sleep: 2,
            rule_battery: 2,
            rule_screen_saver: 2,
            rule_battery_saver: 2,
        }
    }
}

/// True for `.mp4`, `.webm`, `.mkv`, `.avi` (case-insensitive).
pub fn is_supported_video_extension(extension: &str) -> bool {
    if extension.is_empty() || !extension.starts_with('.') {
        return false;
    }
    [".mp4", ".webm", ".mkv", ".avi"]
        .iter()
        .any(|candidate| extension.eq_ignore_ascii_case(candidate))
}

/// Clamps volume to [0, 1].
pub fn clamp_volume(volume: f32) -> f32 {
    volume.clamp(0.0, 1.0)
}

/// Normalizes a frame-rate cap to the values the settings UI offers;
/// anything else means no cap.
pub fn normalize_fps_limit(fps_limit: i32) -> i32 {
    match fps_limit {
        0 | 15 | 24 | 30 | 60 => fps_limit,
        _ => 0,
    }
}

fn append_json_string(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            _ => out.push(ch),
        }
    }
    out.push('"');
}

/// Loads playback settings from JSON. Corrupt/missing files return false and
/// leave settings at their defaults.
pub fn wallpaper_playback_settings_load(
    path: &str,
    settings: &mut WallpaperPlaybackSettings,
) -> bool {
    *settings = WallpaperPlaybackSettings::default();
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    if bytes.is_empty() {
        return false;
    }
    let text = String::from_utf8_lossy(&bytes);
    let Ok(root) = parse_json(&text) else {
        return false;
    };
    if !root.is_object() {
        return false;
    }
    if let Some(value) = root.find("active") {
        if value.is_boolean() {
            settings.active = value.boolean;
        }
    }
    if let Some(value) = root.find("path") {
        if value.is_string() {
            settings.path = value.string.clone();
        }
    }
    if let Some(value) = root.find("sourceId") {
        if value.is_string() {
            settings.source_id = value.string.clone();
        }
    }
    if let Some(value) = root.find("volume") {
        if value.is_number() {
            settings.volume = clamp_volume(value.number as f32);
        }
    }
    if let Some(value) = root.find("muted") {
        if value.is_boolean() {
            settings.muted = value.boolean;
        }
    }
    if let Some(value) = root.find("fpsLimit") {
        if value.is_number() {
            settings.fps_limit = normalize_fps_limit(value.number as i32);
        }
    }
    if let Some(value) = root.find("quality") {
        if value.is_number() {
            settings.quality = (value.number as i32).clamp(0, 2);
        }
    }
    if let Some(value) = root.find("powerSaving") {
        if value.is_boolean() {
            settings.power_saving = value.boolean;
        }
    }
    if let Some(value) = root.find("pauseOnFullscreen") {
        if value.is_boolean() {
            settings.pause_on_fullscreen = value.boolean;
        }
    }
    if let Some(value) = root.find("pauseOnBattery") {
        if value.is_boolean() {
            settings.pause_on_battery = value.boolean;
        }
    }
    let read_rule = |key: &str, default: i32| {
        root.find(key)
            .filter(|value| value.is_number())
            .map(|value| value.number as i32)
            .unwrap_or(default)
    };
    settings.rule_focus = read_rule("ruleFocus", 0);
    settings.rule_maximize = read_rule("ruleMaximize", 0);
    settings.rule_fullscreen = read_rule("ruleFullscreen", 2);
    settings.rule_audio = read_rule("ruleAudio", 1);
    settings.rule_sleep = read_rule("ruleSleep", 2);
    settings.rule_battery = read_rule("ruleBattery", 2);
    settings.rule_screen_saver = read_rule("ruleScreenSaver", 2);
    settings.rule_battery_saver = read_rule("ruleBatterySaver", 2);
    true
}

/// Saves playback settings as JSON.
pub fn wallpaper_playback_settings_save(path: &str, settings: &WallpaperPlaybackSettings) -> bool {
    if let Some(parent) = Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let mut json = String::new();
    json.push_str("{\n");
    json.push_str(if settings.active {
        "  \"active\": true,\n"
    } else {
        "  \"active\": false,\n"
    });
    json.push_str("  \"path\": ");
    append_json_string(&mut json, &settings.path);
    json.push_str(",\n  \"sourceId\": ");
    append_json_string(&mut json, &settings.source_id);
    // Matches C++ std::to_string(float), which uses six decimal places.
    json.push_str(&format!(
        ",\n  \"volume\": {:.6}",
        clamp_volume(settings.volume)
    ));
    json.push_str(if settings.muted {
        ",\n  \"muted\": true"
    } else {
        ",\n  \"muted\": false"
    });
    json.push_str(&format!(",\n  \"fpsLimit\": {}", settings.fps_limit));
    json.push_str(&format!(",\n  \"quality\": {}", settings.quality));
    json.push_str(if settings.power_saving {
        ",\n  \"powerSaving\": true"
    } else {
        ",\n  \"powerSaving\": false"
    });
    json.push_str(if settings.pause_on_fullscreen {
        ",\n  \"pauseOnFullscreen\": true"
    } else {
        ",\n  \"pauseOnFullscreen\": false"
    });
    json.push_str(if settings.pause_on_battery {
        ",\n  \"pauseOnBattery\": true"
    } else {
        ",\n  \"pauseOnBattery\": false"
    });
    json.push_str(&format!(",\n  \"ruleFocus\": {}", settings.rule_focus));
    json.push_str(&format!(
        ",\n  \"ruleMaximize\": {}",
        settings.rule_maximize
    ));
    json.push_str(&format!(
        ",\n  \"ruleFullscreen\": {}",
        settings.rule_fullscreen
    ));
    json.push_str(&format!(",\n  \"ruleAudio\": {}", settings.rule_audio));
    json.push_str(&format!(",\n  \"ruleSleep\": {}", settings.rule_sleep));
    json.push_str(&format!(",\n  \"ruleBattery\": {}", settings.rule_battery));
    json.push_str(&format!(
        ",\n  \"ruleScreenSaver\": {}",
        settings.rule_screen_saver
    ));
    json.push_str(&format!(
        ",\n  \"ruleBatterySaver\": {}",
        settings.rule_battery_saver
    ));
    json.push_str("\n}\n");
    std::fs::write(path, json.as_bytes()).is_ok()
}

/// Default playback settings file name.
pub fn wallpaper_playback_settings_default_file_name() -> &'static str {
    "NeatPane.wallpaperPlayback.json"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(name: &str) -> String {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir()
            .join(format!("np_wallpaper_playback_{name}_{unique}.json"))
            .to_string_lossy()
            .to_string()
    }

    #[test]
    fn extension_and_volume_rules() {
        assert!(is_supported_video_extension(".MP4"));
        assert!(is_supported_video_extension(".webm"));
        assert!(is_supported_video_extension(".MKV"));
        assert!(is_supported_video_extension(".avi"));
        assert!(!is_supported_video_extension("mp4"));
        assert!(!is_supported_video_extension(".mov"));
        assert_eq!(clamp_volume(-1.0), 0.0);
        assert_eq!(clamp_volume(2.5), 1.0);
        assert_eq!(clamp_volume(0.5), 0.5);
    }

    #[test]
    fn save_format_and_round_trip() {
        let path = temp_file("roundtrip");
        let mut settings = WallpaperPlaybackSettings {
            active: true,
            path: "C:\\v\\a.mp4".into(),
            source_id: "local_folder".into(),
            volume: 0.5,
            muted: false,
            fps_limit: 60,
            rule_focus: 3,
            ..Default::default()
        };
        assert!(wallpaper_playback_settings_save(&path, &settings));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"volume\": 0.500000"));
        assert!(text.contains("  \"active\": true,\n"));
        let mut loaded = WallpaperPlaybackSettings::default();
        assert!(wallpaper_playback_settings_load(&path, &mut loaded));
        assert!((loaded.volume - 0.5).abs() < 1e-6);
        settings.volume = 0.5;
        assert_eq!(loaded, settings);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn missing_or_corrupt_resets_to_defaults() {
        let path = temp_file("bad");
        let mut settings = WallpaperPlaybackSettings {
            active: true,
            ..Default::default()
        };
        assert!(!wallpaper_playback_settings_load(&path, &mut settings));
        assert_eq!(settings, WallpaperPlaybackSettings::default());
        std::fs::write(&path, b"{bad").unwrap();
        assert!(!wallpaper_playback_settings_load(&path, &mut settings));
        assert_eq!(settings, WallpaperPlaybackSettings::default());
        let _ = std::fs::remove_file(&path);
    }
}
