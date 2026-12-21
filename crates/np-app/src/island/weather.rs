//! Windows taskbar weather feed reader for the Dynamic Island idle capsule.
//!
//! Windows 11's taskbar weather widget (StartExperiencesApp / WebExperience)
//! caches its current headline in a UTF-16LE diagnostic JSON file under
//! `%LOCALAPPDATA%\Packages\...\LocalState\DiagOutputDir`. Reading that file
//! gives the island the exact same temperature, condition and weather code
//! shown at the bottom-left of the taskbar without any network request,
//! account or API key. Parsing is pure so feed variants stay unit-testable;
//! the loader picks the newest readable feed from the known package folders.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::expression::{idle_ambient, EyeMorph};

/// Visual weather glyph family used by the island's vector icon renderer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeatherIcon {
    ClearDay,
    ClearNight,
    PartlyCloudyDay,
    PartlyCloudyNight,
    Cloudy,
    Rain,
    Thunder,
    Snow,
    Fog,
    Wind,
}

/// Horizontal layout tokens (DIP) shared by the idle weather capsule and its
/// width calculation, so the shell always hugs its content with a balanced
/// right margin instead of leaving a fixed empty tail.
pub const WEATHER_EYE_CENTER_DIP: f32 = 21.0;
pub const WEATHER_SEPARATOR_X_DIP: f32 = 36.0;
pub const WEATHER_ICON_LEFT_DIP: f32 = 45.0;
pub const WEATHER_ICON_SIZE_DIP: f32 = 20.0;
pub const WEATHER_TEMP_LEFT_DIP: f32 = 67.5;
pub const WEATHER_TEMP_CONDITION_GAP_DIP: f32 = 5.5;
pub const WEATHER_RIGHT_PAD_DIP: f32 = 11.0;
pub const WEATHER_CONDITION_MAX_WIDTH_DIP: f32 = 72.0;
const WEATHER_TEMP_SIZE_DIP: f32 = 13.0;
const WEATHER_CONDITION_SIZE_DIP: f32 = 10.5;

/// Estimates text advance width in DIP for the island's Segoe UI + CJK
/// fallback stack. Slightly conservative so a leading-aligned text rect never
/// clips its last glyph, while staying close enough to keep the pill compact.
pub fn estimate_weather_text_width_dip(text: &str, size_dip: f32, bold: bool) -> f32 {
    let mut width = 0.0;
    for ch in text.chars().take(48) {
        let factor = if ch.is_whitespace() {
            0.30
        } else if (ch as u32) >= 0x2E80 {
            1.0
        } else {
            match ch {
                '0'..='9' => 0.60,
                '-' => 0.42,
                '°' => 0.48,
                'C' | 'F' => 0.66,
                'A'..='Z' => 0.68,
                'a'..='z' => 0.54,
                '.' | ',' | ':' => 0.28,
                _ => 0.56,
            }
        };
        width += factor * size_dip;
    }
    width * if bold { 1.02 } else { 1.0 }
}

/// Width of the temperature text block including a small anti-clipping pad.
pub fn idle_weather_temp_width_dip(temperature: &str) -> f32 {
    estimate_weather_text_width_dip(temperature, WEATHER_TEMP_SIZE_DIP, true) + 2.0
}

/// Width of the condition label, capped so very long conditions ellipsize
/// instead of stretching the capsule across the screen.
pub fn idle_weather_condition_width_dip(condition: &str) -> f32 {
    if condition.is_empty() {
        return 0.0;
    }
    (estimate_weather_text_width_dip(condition, WEATHER_CONDITION_SIZE_DIP, false) + 1.5)
        .min(WEATHER_CONDITION_MAX_WIDTH_DIP)
}

/// Total content-hugging width of the resting weather capsule in DIP.
pub fn idle_weather_width_dip(temperature: &str, condition: &str) -> f32 {
    let temp_w = idle_weather_temp_width_dip(temperature);
    let cond_w = idle_weather_condition_width_dip(condition);
    let tail = if cond_w > 0.0 {
        WEATHER_TEMP_CONDITION_GAP_DIP + cond_w
    } else {
        0.0
    };
    (WEATHER_TEMP_LEFT_DIP + temp_w + tail + WEATHER_RIGHT_PAD_DIP).max(112.0)
}

/// Ambient eye "weather mood": the resting eyes mirror the current sky while
/// the weather capsule is shown. Values are eye-morph parameters (DIP) for the
/// same parametric eye path used by every other expression, tuned to stay
/// inside the compact capsule safe box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WeatherMood {
    pub width: f32,
    pub height: f32,
    pub arch: f32,
    pub slant: f32,
    pub spacing: f32,
    pub y_offset: f32,
    pub glow: f32,
    pub sparkle: f32,
    pub alpha: f32,
    pub border_flow: f32,
    /// Eye glow / shell accent tint for this weather family.
    pub accent_rgb: [f32; 3],
    /// Slow left-right gaze sway amplitude in DIP (wind / partly cloudy).
    pub gaze_amplitude: f32,
    pub gaze_period_s: f32,
    /// Gentle glow breathing amplitude and period.
    pub pulse_amplitude: f32,
    pub pulse_period_s: f32,
}

/// Pure weather -> mood table. The personalities are intentionally gentle:
/// - Sunny: bright, slightly arched, faint golden sparkle.
/// - Clear night: soft narrow dreamy eyes with a moonlit tint.
/// - Partly cloudy: curious, glances around slowly.
/// - Cloudy: soft, slightly droopy "cozy" eyes.
/// - Rain: wistful downcast eyes with cool blue glow.
/// - Thunder: taller alert eyes with an occasional lightning flicker.
/// - Snow: crisp bright eyes with icy sparkle.
/// - Fog: lazy narrow squint.
/// - Wind: eyes follow the breeze side to side.
pub const fn weather_mood(icon: WeatherIcon) -> WeatherMood {
    match icon {
        WeatherIcon::ClearDay => WeatherMood {
            width: 2.18,
            height: 2.52,
            arch: 0.42,
            slant: 0.0,
            spacing: 6.12,
            y_offset: -0.14,
            glow: 0.84,
            sparkle: 0.22,
            alpha: 1.0,
            border_flow: 0.18,
            accent_rgb: [1.0, 0.82, 0.46],
            gaze_amplitude: 0.85,
            gaze_period_s: 5.6,
            pulse_amplitude: 0.07,
            pulse_period_s: 3.0,
        },
        WeatherIcon::ClearNight => WeatherMood {
            width: 2.08,
            height: 1.96,
            arch: 0.26,
            slant: 0.0,
            spacing: 6.04,
            y_offset: 0.06,
            glow: 0.62,
            sparkle: 0.10,
            alpha: 1.0,
            border_flow: 0.12,
            accent_rgb: [0.76, 0.85, 1.0],
            gaze_amplitude: 1.35,
            gaze_period_s: 3.6,
            pulse_amplitude: 0.05,
            pulse_period_s: 4.2,
        },
        WeatherIcon::PartlyCloudyDay => WeatherMood {
            width: 2.12,
            height: 2.24,
            arch: 0.24,
            slant: 0.0,
            spacing: 6.08,
            y_offset: 0.0,
            glow: 0.72,
            sparkle: 0.06,
            alpha: 1.0,
            border_flow: 0.14,
            accent_rgb: [0.88, 0.91, 1.0],
            gaze_amplitude: 1.55,
            gaze_period_s: 4.8,
            pulse_amplitude: 0.05,
            pulse_period_s: 3.6,
        },
        WeatherIcon::PartlyCloudyNight => WeatherMood {
            width: 2.07,
            height: 1.98,
            arch: 0.36,
            slant: 0.0,
            spacing: 6.04,
            y_offset: 0.14,
            glow: 0.56,
            sparkle: 0.08,
            alpha: 1.0,
            border_flow: 0.10,
            accent_rgb: [0.73, 0.81, 1.0],
            gaze_amplitude: 1.0,
            gaze_period_s: 6.4,
            pulse_amplitude: 0.05,
            pulse_period_s: 4.4,
        },
        WeatherIcon::Cloudy => WeatherMood {
            width: 2.15,
            height: 1.66,
            arch: -0.28,
            slant: 0.0,
            spacing: 6.06,
            y_offset: 0.22,
            glow: 0.50,
            sparkle: 0.0,
            alpha: 1.0,
            border_flow: 0.08,
            accent_rgb: [0.72, 0.80, 0.92],
            gaze_amplitude: 0.50,
            gaze_period_s: 6.6,
            pulse_amplitude: 0.05,
            pulse_period_s: 4.8,
        },
        WeatherIcon::Rain => WeatherMood {
            width: 2.02,
            height: 1.40,
            arch: -0.64,
            slant: 0.0,
            spacing: 5.98,
            y_offset: 0.34,
            glow: 0.48,
            sparkle: 0.0,
            alpha: 0.98,
            border_flow: 0.08,
            accent_rgb: [0.52, 0.72, 0.98],
            gaze_amplitude: 0.65,
            gaze_period_s: 5.4,
            pulse_amplitude: 0.06,
            pulse_period_s: 4.0,
        },
        WeatherIcon::Thunder => WeatherMood {
            width: 2.24,
            height: 2.86,
            arch: 0.08,
            slant: 0.0,
            spacing: 6.15,
            y_offset: -0.18,
            glow: 0.90,
            sparkle: 0.0,
            alpha: 1.0,
            border_flow: 0.30,
            accent_rgb: [1.0, 0.86, 0.52],
            gaze_amplitude: 0.95,
            gaze_period_s: 3.4,
            pulse_amplitude: 0.16,
            pulse_period_s: 5.2,
        },
        WeatherIcon::Snow => WeatherMood {
            width: 2.04,
            height: 2.30,
            arch: 0.22,
            slant: 0.0,
            spacing: 6.12,
            y_offset: -0.04,
            glow: 0.80,
            sparkle: 0.30,
            alpha: 1.0,
            border_flow: 0.16,
            accent_rgb: [0.78, 0.92, 1.0],
            gaze_amplitude: 0.80,
            gaze_period_s: 6.0,
            pulse_amplitude: 0.07,
            pulse_period_s: 2.6,
        },
        WeatherIcon::Fog => WeatherMood {
            width: 2.20,
            height: 1.16,
            arch: -0.14,
            slant: 0.0,
            spacing: 6.0,
            y_offset: 0.18,
            glow: 0.42,
            sparkle: 0.0,
            alpha: 0.95,
            border_flow: 0.05,
            accent_rgb: [0.70, 0.75, 0.84],
            gaze_amplitude: 0.60,
            gaze_period_s: 7.2,
            pulse_amplitude: 0.04,
            pulse_period_s: 5.0,
        },
        WeatherIcon::Wind => WeatherMood {
            width: 2.10,
            height: 2.18,
            arch: 0.18,
            slant: 0.0,
            spacing: 6.05,
            y_offset: 0.0,
            glow: 0.68,
            sparkle: 0.0,
            alpha: 1.0,
            border_flow: 0.16,
            accent_rgb: [0.62, 0.86, 0.93],
            gaze_amplitude: 2.25,
            gaze_period_s: 3.4,
            pulse_amplitude: 0.06,
            pulse_period_s: 2.8,
        },
    }
}

/// Rewrites an Idle eye morph into the current weather's ambient expression.
/// The shared spring still interpolates every channel, so weather changes
/// crossfade smoothly instead of snapping.
pub fn apply_weather_mood(morph: &mut EyeMorph, icon: WeatherIcon, now_ms: u64) {
    let mood = weather_mood(icon);
    let seconds = now_ms as f32 / 1000.0;
    let tau = std::f32::consts::TAU;
    let breathe = 1.0 + 0.045 * (seconds * tau / 2.8).sin();
    morph.width = mood.width * breathe;
    morph.height = mood.height * breathe;
    morph.arch = mood.arch;
    morph.slant = mood.slant;
    morph.spacing = mood.spacing;
    // Ambient beat: mostly centered calm eyes; one brief blink, one single
    // glance to an alternating side, and one rotating micro-expression accent
    // per cycle. No continuous left-right sine sweep.
    let cycle_s = (mood.gaze_period_s * 1.6).clamp(8.4, 14.0);
    let ambient = idle_ambient(seconds, cycle_s);
    morph.y_offset = mood.y_offset + 0.08 * (seconds * tau / (cycle_s * 0.5)).sin();
    morph.gaze_x = mood.gaze_amplitude * ambient.glance;
    let pulse = if icon == WeatherIcon::Thunder {
        let flicker = (seconds * tau / mood.pulse_period_s).sin().max(0.0);
        flicker.powf(6.0) * 2.0 - 0.35
    } else {
        (seconds * tau / mood.pulse_period_s).sin()
    };
    morph.glow = mood.glow * (1.0 + mood.pulse_amplitude * pulse * 0.55);
    morph.sparkle = mood.sparkle * (0.72 + 0.28 * (seconds * tau / 2.2).sin());
    morph.alpha = mood.alpha;
    morph.border_flow = 0.0;
    // Map the ambient mood onto the parametric eye channels as well so the
    // continuous renderer shows weather personalities (wide sunny eyes,
    // dreamy night, droopy rain, alert thunder, squinting fog).
    // `height` already carries the weather squash/open personality. Do NOT
    // multiply it by height/2.2 again (that double-compressed ClearNight/Cloudy
    // into a permanent squint); compensate width/height mildly so neutral
    // weather (ClearNight/Sun) renders as round open dots.
    let base_open = ((mood.width / mood.height.max(0.2)) * 0.85 + 0.15).clamp(0.86, 1.16);
    let base_lid = (-mood.arch * 0.55).clamp(-0.8, 0.8);
    let base_squash = (1.0 + (mood.height - 2.2) * 0.06).clamp(0.86, 1.14);
    let mut open = base_open * (1.0 - 0.94 * ambient.blink);
    let mut lid = base_lid;
    let mut squash = base_squash;
    let mut spacing = mood.spacing;
    let mut scale = (1.0 + (mood.height - 2.2) * 0.18).clamp(0.78, 1.25);
    if ambient.smile > 0.001 {
        let w = ambient.smile;
        open = open * (1.0 - w) + 0.20 * w;
        lid = lid * (1.0 - w) + -w;
        squash = squash * (1.0 - w) + 1.05 * w;
    }
    if ambient.widen > 0.001 {
        let w = ambient.widen;
        open *= 1.0 + 0.18 * w;
        squash += 0.04 * w;
        spacing *= 1.0 + 0.03 * w;
        scale *= 1.0 + 0.05 * w;
    }
    if ambient.droop > 0.001 {
        let w = ambient.droop;
        open *= 1.0 - 0.24 * w;
        squash *= 1.0 - 0.03 * w;
        lid += 0.12 * w;
    }
    let open = open.clamp(0.05, 1.40);
    morph.spacing = spacing;
    morph.open_l = open;
    morph.open_r = open;
    morph.lid_curve_l = lid.clamp(-1.0, 1.0);
    morph.lid_curve_r = morph.lid_curve_l;
    morph.pupil_x = (morph.gaze_x / 1.7).clamp(-1.0, 1.0) * 0.72;
    morph.pupil_y = (mood.y_offset * 0.55).clamp(-0.55, 0.55);
    morph.pupil_scale_l = scale;
    morph.pupil_scale_r = scale;
    morph.squash_y = squash.clamp(0.86, 1.14);
    morph.glint_mix = (0.45 + 0.35 * mood.sparkle + 0.08 * mood.glow).clamp(0.25, 1.0);
}

/// One decoded taskbar weather snapshot.
#[derive(Clone, Debug, PartialEq)]
pub struct IslandWeather {
    /// Display temperature exactly as Windows renders it, e.g. `-3°C`.
    pub temperature: String,
    /// Localized condition label, e.g. `晴朗`.
    pub condition: String,
    /// City label from the widget card, e.g. `天津市` (may be empty).
    pub city: String,
    pub icon: WeatherIcon,
    /// Raw MSN-style symbol/daytime hint (`n000`, `d000`, ...), kept for tests
    /// and diagnostics.
    pub symbol: String,
    /// Feed timestamp (`created`) when available; useful for diagnostics.
    pub updated: String,
    /// Optional secondary weather fields used by selectable compact widgets.
    pub feels_like: Option<String>,
    pub humidity: Option<f32>,
    pub wind: Option<String>,
    pub uv: Option<f32>,
    pub pressure: Option<String>,
    pub sunrise: Option<String>,
    pub sunset: Option<String>,
}

impl IslandWeather {
    /// Compact single-line summary used by diagnostics.
    pub fn summary(&self) -> String {
        format!(
            "{} {} {} ({:?}, {} {})",
            self.temperature, self.condition, self.city, self.icon, self.symbol, self.updated
        )
    }
}

/// Known package folders that host the Windows taskbar weather feed.
const KNOWN_PACKAGE_FOLDERS: &[&str] = &[
    "Microsoft.StartExperiencesApp_8wekyb3d8bbwe",
    "MicrosoftWindows.Client.WebExperience_cw5n1h2txyewy",
];

/// Feed file name inside each package's `LocalState\DiagOutputDir`.
const FEED_FILE_NAME: &str = "IDX_CONTENT_TASKBARHEADLINES.json";

/// Loads the freshest parseable taskbar weather feed from the local Windows
/// widget packages. Returns `None` when no feed exists or none parses.
pub fn load_taskbar_weather() -> Option<IslandWeather> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    let packages = PathBuf::from(local).join("Packages");
    let candidates = weather_feed_candidates(&packages);
    for path in candidates {
        if let Some(weather) = load_feed_file(&path) {
            return Some(weather);
        }
    }
    None
}

fn weather_feed_candidates(packages: &Path) -> Vec<PathBuf> {
    let mut candidates: Vec<(SystemTime, PathBuf)> = Vec::new();
    let mut push = |path: PathBuf| {
        if !path.is_file() {
            return;
        }
        if candidates.iter().any(|(_, existing)| existing == &path) {
            return;
        }
        let modified = fs::metadata(&path)
            .and_then(|meta| meta.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        candidates.push((modified, path));
    };
    for folder in KNOWN_PACKAGE_FOLDERS {
        push(
            packages
                .join(folder)
                .join("LocalState")
                .join("DiagOutputDir")
                .join(FEED_FILE_NAME),
        );
    }
    // Package publisher suffixes can change across Windows updates; scan the
    // packages directory for matching widget hosts as a resilient fallback.
    if let Ok(entries) = fs::read_dir(packages) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.contains("StartExperiencesApp") || name.contains("WebExperience") {
                push(
                    entry
                        .path()
                        .join("LocalState")
                        .join("DiagOutputDir")
                        .join(FEED_FILE_NAME),
                );
            }
        }
    }
    candidates.sort_by_key(|a| std::cmp::Reverse(a.0));
    candidates.into_iter().map(|(_, path)| path).collect()
}

fn load_feed_file(path: &Path) -> Option<IslandWeather> {
    let bytes = fs::read(path).ok()?;
    let text = decode_feed_bytes(&bytes)?;
    parse_taskbar_feed(&text)
}

/// Decodes the widget feed, which is normally UTF-16LE JSON without a BOM.
pub fn decode_feed_bytes(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        return decode_utf16le(&bytes[2..]);
    }
    if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        let swapped: Vec<u8> = bytes[2..]
            .chunks_exact(2)
            .flat_map(|pair| [pair[1], pair[0]])
            .collect();
        return decode_utf16le(&swapped);
    }
    // No BOM: `{` followed by NUL is the UTF-16LE JSON signature.
    if bytes.len() >= 2 && bytes[0] == b'{' && bytes[1] == 0 {
        return decode_utf16le(bytes);
    }
    let utf8 = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    std::str::from_utf8(utf8).ok().map(str::to_owned)
}

fn decode_utf16le(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 2 {
        return None;
    }
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    let decoded = String::from_utf16(&units).ok()?;
    Some(decoded.trim_matches('\0').trim().to_owned())
}

fn collect_text_blocks(value: &serde_json::Value, out: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(map) => {
            if map.get("type").and_then(serde_json::Value::as_str) == Some("TextBlock") {
                if let Some(text) = map.get("text").and_then(serde_json::Value::as_str) {
                    let text = text.trim();
                    if !text.is_empty() {
                        out.push(text.to_owned());
                    }
                }
            }
            for child in map.values() {
                collect_text_blocks(child, out);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_text_blocks(item, out);
            }
        }
        _ => {}
    }
}

fn collect_strings_for_key(value: &serde_json::Value, key: &str, out: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(map) => {
            if let Some(text) = map.get(key).and_then(serde_json::Value::as_str) {
                let text = text.trim();
                if !text.is_empty() {
                    out.push(text.to_owned());
                }
            }
            for child in map.values() {
                collect_strings_for_key(child, key, out);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_strings_for_key(item, key, out);
            }
        }
        _ => {}
    }
}

fn card_text_blocks(root: &serde_json::Value, card: &str) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(value) = root.pointer(&format!("/previews/defaultPreview/adaptiveCards/{card}")) {
        collect_text_blocks(value, &mut out);
    }
    out
}

fn current_from_web_widget(root: &serde_json::Value) -> Option<serde_json::Value> {
    let widgets = root.get("webWidgets")?.as_array()?;
    for widget in widgets {
        if widget.get("type").and_then(serde_json::Value::as_str) != Some("WeatherSummary") {
            continue;
        }
        let Some(data) = widget.get("data").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let Ok(parsed) = serde_json::from_str::<serde_json::Value>(data) else {
            continue;
        };
        if let Some(current) = parsed.pointer("/responses/0/weather/0/current") {
            return Some(current.clone());
        }
    }
    None
}

fn city_from_feed(root: &serde_json::Value) -> String {
    for card in ["lockScreen", "large", "medium"] {
        if let Some(city) = card_text_blocks(root, card)
            .into_iter()
            .find(|text| text.chars().count() <= 24)
        {
            return city;
        }
    }
    if let Some(header) = root
        .pointer("/locationContextDictionary/autoDetectedLocationHeaderKey/item1")
        .and_then(serde_json::Value::as_str)
    {
        let parts: Vec<&str> = header.split('|').collect();
        if let Some(city) = parts.get(4).map(|s| s.trim()).filter(|s| !s.is_empty()) {
            return city.to_owned();
        }
    }
    String::new()
}

/// Maps MSN/Windows condition metadata to the small vector icon family.
pub fn weather_icon_for(
    symbol: &str,
    daytime: &str,
    animation: &str,
    condition: &str,
    icon_code: Option<i64>,
) -> WeatherIcon {
    let combined = format!("{animation} {condition}").to_lowercase();
    let haystack = combined.as_str();
    let has = |needles: &[&str]| needles.iter().any(|needle| haystack.contains(needle));
    let night = symbol.starts_with('n')
        || symbol.starts_with('N')
        || daytime.eq_ignore_ascii_case("n")
        || has(&["night", "moon", "clear night"]);
    if has(&["thunder", "storm", "lightning", "雷"]) {
        return WeatherIcon::Thunder;
    }
    if has(&["snow", "sleet", "blizzard", "flurr", "雪", "冰粒"]) {
        return WeatherIcon::Snow;
    }
    if has(&["rain", "shower", "drizzle", "雨"]) {
        return WeatherIcon::Rain;
    }
    if has(&["fog", "haze", "mist", "smoke", "雾", "霾"]) {
        return WeatherIcon::Fog;
    }
    if has(&["wind", "breeze", "gust", "风"]) {
        return WeatherIcon::Wind;
    }
    if has(&[
        "partly",
        "mostly",
        "few cloud",
        "scattered",
        "多云",
        "局部",
        "晴间",
        "少云",
    ]) {
        return if night {
            WeatherIcon::PartlyCloudyNight
        } else {
            WeatherIcon::PartlyCloudyDay
        };
    }
    if has(&["cloud", "overcast", "阴"]) {
        return WeatherIcon::Cloudy;
    }
    if has(&["clear", "sunny", "sun", "fair", "晴"]) {
        return if night {
            WeatherIcon::ClearNight
        } else {
            WeatherIcon::ClearDay
        };
    }
    // MSN numeric weather codes: 28 is clear night, 30/31 clear/day; when the
    // textual hints are missing fall back to the current day/night phase.
    match icon_code {
        Some(28) => WeatherIcon::ClearNight,
        Some(30 | 31) => WeatherIcon::ClearDay,
        Some(26) => WeatherIcon::Cloudy,
        Some(29) if night => WeatherIcon::PartlyCloudyNight,
        _ if night => WeatherIcon::PartlyCloudyNight,
        _ => WeatherIcon::PartlyCloudyDay,
    }
}

/// Parses one taskbar headline feed. Prefers the raw `WeatherSummary` widget
/// data and uses the taskbar's small adaptive card for the exact display
/// strings Windows shows next to the icon.
pub fn parse_taskbar_feed(json: &str) -> Option<IslandWeather> {
    let root: serde_json::Value = serde_json::from_str(json).ok()?;
    let small = root.pointer("/previews/defaultPreview/adaptiveCards/small");
    let small_texts = card_text_blocks(&root, "small");
    let small_speak = small
        .and_then(|card| card.get("speak"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let mut animations = Vec::new();
    if let Some(card) = small {
        collect_strings_for_key(card, "lottieAnimation", &mut animations);
    }
    let animation = animations.first().cloned().unwrap_or_default();

    let current = current_from_web_widget(&root);
    let current_str = |key: &str| -> String {
        current
            .as_ref()
            .and_then(|value| value.get(key))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned()
    };
    let current_f64 = |key: &str| -> Option<f64> {
        current
            .as_ref()
            .and_then(|value| value.get(key))
            .and_then(serde_json::Value::as_f64)
    };
    let current_field_str = |keys: &[&str]| -> Option<String> {
        let current = current.as_ref()?;
        for key in keys {
            let Some(value) = current.get(*key) else {
                continue;
            };
            if let Some(text) = value.as_str() {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_owned());
                }
            } else if let Some(number) = value.as_f64() {
                return Some(format!("{number}"));
            }
        }
        None
    };
    let current_field_f64 = |keys: &[&str]| -> Option<f64> {
        let current = current.as_ref()?;
        for key in keys {
            let Some(value) = current.get(*key) else {
                continue;
            };
            if let Some(number) = value.as_f64() {
                return Some(number);
            }
            if let Some(text) = value.as_str() {
                if let Ok(number) = text.trim().parse::<f64>() {
                    return Some(number);
                }
            }
        }
        None
    };

    let card_temperature = small_texts.iter().find(|text| text.contains('°')).cloned();
    let speak_temperature = small_speak
        .split_whitespace()
        .find(|token| token.contains('°'))
        .map(str::to_owned);
    let temperature = card_temperature
        .or(speak_temperature)
        .or_else(|| current_f64("temp").map(|temp| format!("{}°C", temp.round() as i32)))?;

    let card_condition = small_texts
        .iter()
        .find(|text| !text.contains('°') && text.chars().count() <= 16)
        .cloned();
    let speak_condition = small_speak
        .split_whitespace()
        .filter(|token| !token.contains('°'))
        .collect::<Vec<_>>()
        .join(" ");
    let mut condition = card_condition.unwrap_or_default();
    if condition.is_empty() {
        condition = current_str("cap");
    }
    if condition.is_empty() {
        condition = current_str("capAbbr");
    }
    if condition.is_empty() {
        condition = speak_condition;
    }

    let symbol = current_str("symbol");
    let daytime = current_str("daytime");
    let icon_code = current
        .as_ref()
        .and_then(|value| value.get("icon"))
        .and_then(|value| value.as_i64().or_else(|| value.as_f64().map(|v| v as i64)));
    let icon = weather_icon_for(&symbol, &daytime, &animation, &condition, icon_code);
    let updated = current_str("created");
    let city = city_from_feed(&root);

    let feels_like = current_field_str(&["feelsLike", "feels_like", "feels"]);
    let humidity = current_field_f64(&["rh", "humidity", "relativeHumidity"]);
    let wind = current_field_str(&["windSpeed", "wind", "windText"]);
    let uv = current_field_f64(&["uv", "uvIndex"]);
    let pressure = current_field_str(&["pressure", "baro", "pressureText"]);
    let sunrise = current_field_str(&["sunrise", "sunriseTime"]);
    let sunset = current_field_str(&["sunset", "sunsetTime"]);
    Some(IslandWeather {
        temperature,
        condition,
        city,
        icon,
        symbol,
        updated,
        feels_like,
        humidity: humidity.map(|value| value as f32),
        wind,
        uv: uv.map(|value| value as f32),
        pressure,
        sunrise,
        sunset,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_FEED: &str = r#"{
        "previews": {
            "defaultPreview": {
                "adaptiveCards": {
                    "small": {
                        "type": "AdaptiveCard",
                        "speak": "-3°C 晴朗",
                        "body": [
                            {"type": "Image", "lottieAnimation": "Clear Night"},
                            {"type": "TextBlock", "text": "-3°C"},
                            {"type": "TextBlock", "text": "晴朗", "isSubtle": true}
                        ]
                    },
                    "lockScreen": {
                        "type": "AdaptiveCard",
                        "body": [{"type": "TextBlock", "text": "天津市"}]
                    }
                }
            }
        },
        "webWidgets": [
            {
                "type": "WeatherSummary",
                "data": "{\"responses\":[{\"weather\":[{\"current\":{\"temp\":-3.0,\"cap\":\"晴朗\",\"symbol\":\"n000\",\"daytime\":\"n\",\"icon\":28,\"created\":\"2026-12-20T21:36:01+08:00\"}}]}]}"
            }
        ],
        "locationContextDictionary": {
            "autoDetectedLocationHeaderKey": {
                "item1": "39.06|117.29|中华人民共和国|CN|天津市|天津市"
            }
        }
    }"#;

    #[test]
    fn parses_taskbar_feed_with_exact_display_strings() {
        let weather = parse_taskbar_feed(SAMPLE_FEED).expect("sample feed parses");
        assert_eq!(weather.temperature, "-3°C");
        assert_eq!(weather.condition, "晴朗");
        assert_eq!(weather.city, "天津市");
        assert_eq!(weather.icon, WeatherIcon::ClearNight);
        assert_eq!(weather.symbol, "n000");
        assert_eq!(weather.updated, "2026-12-20T21:36:01+08:00");
    }

    #[test]
    fn parses_card_only_feed_without_web_widgets() {
        let feed = r#"{
            "previews": {
                "defaultPreview": {
                    "adaptiveCards": {
                        "small": {
                            "type": "AdaptiveCard",
                            "speak": "5°C 大部晴朗",
                            "body": [
                                {"type": "Image", "lottieAnimation": "Mostly Sunny"},
                                {"type": "TextBlock", "text": "5°C"},
                                {"type": "TextBlock", "text": "大部晴朗", "isSubtle": true}
                            ]
                        }
                    }
                }
            }
        }"#;
        let weather = parse_taskbar_feed(feed).expect("card-only feed parses");
        assert_eq!(weather.temperature, "5°C");
        assert_eq!(weather.condition, "大部晴朗");
        assert_eq!(weather.icon, WeatherIcon::PartlyCloudyDay);
        assert_eq!(weather.city, "");
    }

    #[test]
    fn decodes_utf16le_with_and_without_bom() {
        let mut raw: Vec<u8> = "{\"a\":1}"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(decode_feed_bytes(&raw).as_deref(), Some("{\"a\":1}"));
        let mut bom = vec![0xFF, 0xFE];
        bom.append(&mut raw);
        assert_eq!(decode_feed_bytes(&bom).as_deref(), Some("{\"a\":1}"));
        assert_eq!(
            decode_feed_bytes(b"{\"a\":1}").as_deref(),
            Some("{\"a\":1}")
        );
        assert!(decode_feed_bytes(&[]).is_none());
    }

    #[test]
    fn maps_condition_families_to_vector_icons() {
        assert_eq!(
            weather_icon_for("d000", "d", "Mostly Sunny", "大部晴朗", Some(31)),
            WeatherIcon::PartlyCloudyDay
        );
        assert_eq!(
            weather_icon_for("n000", "n", "Clear Night", "晴朗", Some(28)),
            WeatherIcon::ClearNight
        );
        assert_eq!(
            weather_icon_for("d000", "d", "Sunny", "晴", None),
            WeatherIcon::ClearDay
        );
        assert_eq!(
            weather_icon_for("", "", "Rain", "小雨", None),
            WeatherIcon::Rain
        );
        assert_eq!(
            weather_icon_for("", "", "", "雷阵雨", None),
            WeatherIcon::Thunder
        );
        assert_eq!(
            weather_icon_for("", "", "", "小雪", None),
            WeatherIcon::Snow
        );
        assert_eq!(
            weather_icon_for("", "", "", "阴", None),
            WeatherIcon::Cloudy
        );
        assert_eq!(weather_icon_for("", "", "", "有雾", None), WeatherIcon::Fog);
    }

    #[test]
    fn invalid_feed_returns_none() {
        assert!(parse_taskbar_feed("not json").is_none());
        assert!(parse_taskbar_feed("{}").is_none());
    }

    #[test]
    fn idle_weather_width_hugs_content_instead_of_fixed_blank_tail() {
        let short = idle_weather_width_dip("-3°C", "晴朗");
        let four_cjk = idle_weather_width_dip("-3°C", "大部晴朗");
        let no_condition = idle_weather_width_dip("-3°C", "");
        assert!((126.0..=138.0).contains(&short), "short width {short}");
        assert!(four_cjk > short + 15.0, "condition grows the pill");
        assert!(
            no_condition < short - 15.0,
            "no condition leaves no dead tail"
        );
        let long = idle_weather_width_dip("-3°C", "这是一个非常非常长的天气状况描述");
        let max_width = WEATHER_TEMP_LEFT_DIP
            + idle_weather_temp_width_dip("-3°C")
            + WEATHER_TEMP_CONDITION_GAP_DIP
            + WEATHER_CONDITION_MAX_WIDTH_DIP
            + WEATHER_RIGHT_PAD_DIP;
        assert!(long <= max_width + 0.01);
    }

    fn idle_eye_morph() -> EyeMorph {
        EyeMorph::for_expression(super::super::expression::EyeExpression::Idle)
    }

    #[test]
    fn weather_moods_are_distinct_and_stay_inside_the_compact_safe_box() {
        use super::super::expression::EyeExpression;
        let icons = [
            WeatherIcon::ClearDay,
            WeatherIcon::ClearNight,
            WeatherIcon::PartlyCloudyDay,
            WeatherIcon::PartlyCloudyNight,
            WeatherIcon::Cloudy,
            WeatherIcon::Rain,
            WeatherIcon::Thunder,
            WeatherIcon::Snow,
            WeatherIcon::Fog,
            WeatherIcon::Wind,
        ];
        let idle = EyeMorph::for_expression(EyeExpression::Idle);
        let mut accents = Vec::new();
        for icon in icons {
            let mood = weather_mood(icon);
            assert!(mood.width <= 2.3 && mood.width >= 1.9, "{icon:?} width");
            assert!(mood.height <= 3.0 && mood.height >= 1.0, "{icon:?} height");
            assert!(mood.spacing <= 6.2, "{icon:?} spacing");
            assert!(mood.y_offset.abs() <= 0.4, "{icon:?} y offset");
            accents.push(mood.accent_rgb);
            let mut morph = EyeMorph::for_expression(EyeExpression::Idle);
            apply_weather_mood(&mut morph, icon, 1_500);
            assert!(morph.width > 0.0 && morph.glow > 0.2);
        }
        accents.dedup();
        assert!(accents.len() >= 8, "weather eye accents should be distinct");
        let mut rain = idle;
        apply_weather_mood(&mut rain, WeatherIcon::Rain, 0);
        assert!(rain.arch < idle.arch - 0.3, "rain eyes droop");
        let mut thunder = idle;
        apply_weather_mood(&mut thunder, WeatherIcon::Thunder, 0);
        assert!(thunder.height > idle.height * 1.2, "thunder eyes widen");
        let mut sun = idle;
        apply_weather_mood(&mut sun, WeatherIcon::ClearDay, 0);
        assert!(sun.arch > idle.arch + 0.2 && sun.sparkle > 0.1);
        let mut wind = idle;
        // Glance peak within one calm ambient cycle (one brief look, then rest).
        let wind_cycle_ms = (((weather_mood(WeatherIcon::Wind).gaze_period_s * 1.6)
            .clamp(8.4, 14.0))
            * 0.36
            * 1000.0) as u64;
        apply_weather_mood(&mut wind, WeatherIcon::Wind, wind_cycle_ms);
        assert!(
            wind.gaze_x.abs() > 1.5,
            "wind eyes look around, got {}",
            wind.gaze_x
        );
        // And it rests centered most of the cycle instead of perpetual sway.
        let mut wind_rest = idle_eye_morph();
        apply_weather_mood(&mut wind_rest, WeatherIcon::Wind, 0);
        assert!(
            wind_rest.gaze_x.abs() < 1e-4,
            "ambient rest keeps gaze centered"
        );
        // The cycle has varied beats: blink closes, later accent changes shape.
        let mut blink_probe = idle_eye_morph();
        apply_weather_mood(&mut blink_probe, WeatherIcon::Wind, 924);
        assert!(
            blink_probe.open_l < 0.5,
            "ambient blink should close eyes briefly"
        );
        let mut accent_variants = std::collections::HashSet::new();
        for cycle in 0..3u64 {
            let base = cycle
                * ((weather_mood(WeatherIcon::Wind).gaze_period_s * 1.6).clamp(8.4, 14.0) * 1000.0)
                    as u64;
            let peak = base
                + (((weather_mood(WeatherIcon::Wind).gaze_period_s * 1.6).clamp(8.4, 14.0))
                    * 0.66
                    * 1000.0) as u64;
            let mut m = idle_eye_morph();
            apply_weather_mood(&mut m, WeatherIcon::Wind, peak);
            accent_variants.insert((
                (m.open_l * 100.0).round() as i32,
                (m.lid_curve_l * 100.0).round() as i32,
                (m.squash_y * 100.0).round() as i32,
            ));
        }
        assert!(
            accent_variants.len() >= 2,
            "ambient accent should vary between cycles"
        );
        assert_ne!(
            weather_mood(WeatherIcon::Fog).height,
            weather_mood(WeatherIcon::Thunder).height
        );
    }
}
