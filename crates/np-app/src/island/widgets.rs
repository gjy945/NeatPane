//! Selectable compact widgets for the resting Idle capsule.
//!
//! The two slots (`leftCompactWidget` / `rightCompactWidget`) flank the eye
//! pair on a horizontal capsule. Stable string ids are persisted in
//! `NeatPane.topbar.json`; legacy aliases migrate to the canonical ids.
//! Widget values are computed in pure Rust from a clock snapshot, the Windows
//! taskbar weather feed and the telemetry snapshot, so layout widths and
//! formatting stay unit-testable. The host only starts telemetry providers
//! whose widget is actually selected and polls the weather feed only while a
//! weather widget is visible.

use windows::Win32::System::SystemInformation::GetLocalTime;

use super::weather::{self, IslandWeather};

/// Telemetry providers required by one compact widget. The island telemetry
/// hub is rebuilt from the union of the two selected widgets' needs plus the
/// media provider switch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompactWidgetNeeds {
    pub cpu: bool,
    pub memory: bool,
    pub battery: bool,
    pub network: bool,
}

impl CompactWidgetNeeds {
    pub fn merge(self, other: Self) -> Self {
        Self {
            cpu: self.cpu || other.cpu,
            memory: self.memory || other.memory,
            battery: self.battery || other.battery,
            network: self.network || other.network,
        }
    }

    pub fn any(self) -> bool {
        self.cpu || self.memory || self.battery || self.network
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CompactWidgetKind {
    None,
    Clock,
    Date,
    Weekday,
    DayProgress,
    WeekProgress,
    MonthProgress,
    QuarterProgress,
    YearProgress,
    Weather,
    Temperature,
    Condition,
    City,
    FeelsLike,
    Humidity,
    Wind,
    Uv,
    Pressure,
    SunriseSunset,
    Battery,
    Cpu,
    Memory,
    Disk,
    Network,
}

/// Canonical widget ids and Chinese labels shared by settings UI and parser.
pub const COMPACT_WIDGETS: &[(&str, &str)] = &[
    ("none", "无"),
    ("clock", "时间"),
    ("date", "日期"),
    ("weekday", "星期"),
    ("dayProgress", "今日进度"),
    ("weekProgress", "本周进度"),
    ("monthProgress", "本月进度"),
    ("quarterProgress", "本季进度"),
    ("yearProgress", "本年进度"),
    ("weather", "天气（图标+温度）"),
    ("temperature", "温度"),
    ("condition", "天气状况"),
    ("city", "城市"),
    ("feelsLike", "体感温度"),
    ("humidity", "湿度"),
    ("wind", "风速"),
    ("uv", "紫外线"),
    ("pressure", "气压"),
    ("sunriseSunset", "日出日落"),
    ("battery", "电量"),
    ("cpu", "CPU 占用"),
    ("memory", "内存占用"),
    ("disk", "系统盘占用"),
    ("network", "网络速率"),
];

/// Legacy ids accepted when reading old settings files.
fn canonical_id_from_legacy(id: &str) -> Option<&'static str> {
    Some(match id {
        "time" | "clockText" => "clock",
        "dateText" => "date",
        "week" | "dayOfWeek" => "weekday",
        "day" | "dayPercent" => "dayProgress",
        "weekPercent" => "weekProgress",
        "monthPercent" => "monthProgress",
        "quarterPercent" => "quarterProgress",
        "yearPercent" => "yearProgress",
        "weatherText" => "weather",
        "temp" | "temperatureText" => "temperature",
        "conditionText" => "condition",
        "cityText" => "city",
        "feels_like" | "feels" => "feelsLike",
        "relativeHumidity" => "humidity",
        "windSpeed" => "wind",
        "uvIndex" => "uv",
        "airPressure" => "pressure",
        "sun" | "sunrise" => "sunriseSunset",
        "batteryPercent" => "battery",
        "cpuUsage" => "cpu",
        "ram" | "memoryUsage" => "memory",
        "diskUsage" => "disk",
        "net" | "networkSpeed" => "network",
        _ => return None,
    })
}

/// Returns the canonical id for user input, falling back to `"none"`.
pub fn normalize_widget_id(id: &str) -> &'static str {
    let trimmed = id.trim();
    if let Some((canonical, _)) = COMPACT_WIDGETS
        .iter()
        .find(|(canonical, _)| canonical.eq_ignore_ascii_case(trimmed))
    {
        return canonical;
    }
    if let Some(legacy) = canonical_id_from_legacy(trimmed) {
        return legacy;
    }
    "none"
}

impl CompactWidgetKind {
    pub fn from_id(id: &str) -> Self {
        match normalize_widget_id(id) {
            "clock" => Self::Clock,
            "date" => Self::Date,
            "weekday" => Self::Weekday,
            "dayProgress" => Self::DayProgress,
            "weekProgress" => Self::WeekProgress,
            "monthProgress" => Self::MonthProgress,
            "quarterProgress" => Self::QuarterProgress,
            "yearProgress" => Self::YearProgress,
            "weather" => Self::Weather,
            "temperature" => Self::Temperature,
            "condition" => Self::Condition,
            "city" => Self::City,
            "feelsLike" => Self::FeelsLike,
            "humidity" => Self::Humidity,
            "wind" => Self::Wind,
            "uv" => Self::Uv,
            "pressure" => Self::Pressure,
            "sunriseSunset" => Self::SunriseSunset,
            "battery" => Self::Battery,
            "cpu" => Self::Cpu,
            "memory" => Self::Memory,
            "disk" => Self::Disk,
            "network" => Self::Network,
            _ => Self::None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Clock => "clock",
            Self::Date => "date",
            Self::Weekday => "weekday",
            Self::DayProgress => "dayProgress",
            Self::WeekProgress => "weekProgress",
            Self::MonthProgress => "monthProgress",
            Self::QuarterProgress => "quarterProgress",
            Self::YearProgress => "yearProgress",
            Self::Weather => "weather",
            Self::Temperature => "temperature",
            Self::Condition => "condition",
            Self::City => "city",
            Self::FeelsLike => "feelsLike",
            Self::Humidity => "humidity",
            Self::Wind => "wind",
            Self::Uv => "uv",
            Self::Pressure => "pressure",
            Self::SunriseSunset => "sunriseSunset",
            Self::Battery => "battery",
            Self::Cpu => "cpu",
            Self::Memory => "memory",
            Self::Disk => "disk",
            Self::Network => "network",
        }
    }

    pub fn is_weather(self) -> bool {
        matches!(
            self,
            Self::Weather
                | Self::Temperature
                | Self::Condition
                | Self::City
                | Self::FeelsLike
                | Self::Humidity
                | Self::Wind
                | Self::Uv
                | Self::Pressure
                | Self::SunriseSunset
        )
    }

    pub fn needs(self) -> CompactWidgetNeeds {
        match self {
            Self::Cpu => CompactWidgetNeeds {
                cpu: true,
                ..Default::default()
            },
            Self::Memory => CompactWidgetNeeds {
                memory: true,
                ..Default::default()
            },
            Self::Battery => CompactWidgetNeeds {
                battery: true,
                ..Default::default()
            },
            Self::Network => CompactWidgetNeeds {
                network: true,
                ..Default::default()
            },
            _ => CompactWidgetNeeds::default(),
        }
    }
}

/// Local wall-clock snapshot used by time/date/progress widgets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WidgetClock {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

impl WidgetClock {
    pub fn now() -> Self {
        // SAFETY: GetLocalTime returns a value struct.
        let now = unsafe { GetLocalTime() };
        Self {
            year: i32::from(now.wYear),
            month: u32::from(now.wMonth).clamp(1, 12),
            day: u32::from(now.wDay).clamp(1, 31),
            hour: u32::from(now.wHour).min(23),
            minute: u32::from(now.wMinute).min(59),
            second: u32::from(now.wSecond).min(59),
        }
    }

    fn seconds_of_day(self) -> f32 {
        (self.hour * 3600 + self.minute * 60 + self.second) as f32
    }

    fn day_fraction(self) -> f32 {
        self.seconds_of_day() / 86_400.0
    }

    /// Monday = 0 .. Sunday = 6.
    pub fn weekday_monday0(self) -> u32 {
        weekday_monday0(self.year, self.month, self.day)
    }

    pub fn weekday_label(self) -> &'static str {
        const LABELS: [&str; 7] = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];
        LABELS[(self.weekday_monday0() as usize) % 7]
    }

    pub fn day_of_year(self) -> u32 {
        let mut total = 0u32;
        for month in 1..self.month {
            total += days_in_month(self.year, month);
        }
        total + self.day.clamp(1, 31)
    }

    pub fn days_in_year(self) -> u32 {
        if is_leap_year(self.year) {
            366
        } else {
            365
        }
    }

    pub fn day_progress(self) -> f32 {
        self.day_fraction().clamp(0.0, 1.0)
    }

    pub fn week_progress(self) -> f32 {
        let elapsed = self.weekday_monday0() as f32 * 86_400.0 + self.seconds_of_day();
        (elapsed / (7.0 * 86_400.0)).clamp(0.0, 1.0)
    }

    pub fn month_progress(self) -> f32 {
        let total = days_in_month(self.year, self.month) as f32;
        ((self.day.saturating_sub(1)) as f32 + self.day_fraction()) / total.max(1.0)
    }

    pub fn quarter_progress(self) -> f32 {
        let quarter = (self.month.saturating_sub(1)) / 3;
        let first_month = quarter * 3 + 1;
        let mut total = 0u32;
        let mut elapsed_days = 0u32;
        for month in 1..=12 {
            let days = days_in_month(self.year, month);
            if month >= first_month && month <= first_month + 2 {
                total += days;
            }
            if month < self.month {
                elapsed_days += days;
            }
        }
        (elapsed_days as f32 + (self.day.saturating_sub(1)) as f32 + self.day_fraction())
            / total.max(1) as f32
    }

    pub fn year_progress(self) -> f32 {
        ((self.day_of_year().saturating_sub(1)) as f32 + self.day_fraction())
            / self.days_in_year().max(1) as f32
    }
}

fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

fn weekday_monday0(year: i32, month: u32, day: u32) -> u32 {
    // Sakamoto's algorithm; 0 = Sunday.
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let m = month.clamp(1, 12);
    let d = day.clamp(1, 31) as i32;
    let y = if m < 3 { year - 1 } else { year };
    let sunday0 = (y + y / 4 - y / 100 + y / 400 + T[(m - 1) as usize] + d).rem_euclid(7);
    ((sunday0 + 6) % 7) as u32
}

/// Values needed to format any compact widget.
#[derive(Clone, Debug, Default)]
pub struct CompactWidgetInputs<'a> {
    pub weather: Option<&'a IslandWeather>,
    pub clock: Option<WidgetClock>,
    pub battery_percent: Option<f32>,
    pub battery_charging: bool,
    pub cpu_percent: Option<f32>,
    pub gpu_percent: Option<f32>,
    pub memory_percent: Option<f32>,
    pub fps: Option<f32>,
    pub cpu_temp_c: Option<f32>,
    pub gpu_temp_c: Option<f32>,
    pub disk_percent: Option<f32>,
    pub network_connected: bool,
    pub network_down_bps: Option<u64>,
}

/// One resolved compact widget ready for rendering and layout.
#[derive(Clone, Debug, PartialEq)]
pub struct CompactWidgetView {
    pub kind: CompactWidgetKind,
    pub primary: String,
    pub secondary: String,
    /// Content width in DIP (without the outer side paddings for generic
    /// widgets; weather views already carry the full capsule width formula).
    pub width_dip: f32,
}

/// Resolved left/right widgets for the current Idle tick.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompactWidgets {
    pub left: Option<CompactWidgetView>,
    pub right: Option<CompactWidgetView>,
}

impl CompactWidgets {
    pub fn signature(&self) -> String {
        fn part(view: &Option<CompactWidgetView>) -> String {
            match view {
                Some(view) => format!(
                    "{}:{}:{}:{:.2}",
                    view.kind.id(),
                    view.primary,
                    view.secondary,
                    view.width_dip
                ),
                None => "none".to_owned(),
            }
        }
        format!("{}|{}", part(&self.left), part(&self.right))
    }
}

/// `primary` (bold) and `secondary` (muted) text metrics shared by layout and
/// the renderer. Slightly conservative so the capsule always hugs content.
pub const COMPACT_PRIMARY_SIZE_DIP: f32 = 13.0;
pub const COMPACT_SECONDARY_SIZE_DIP: f32 = 10.5;
pub const COMPACT_PRIMARY_SECONDARY_GAP_DIP: f32 = 5.5;
pub const COMPACT_CONTENT_LEFT_DIP: f32 = 45.0;
pub const COMPACT_SEPARATOR_X_DIP: f32 = 36.0;
pub const COMPACT_RIGHT_PAD_DIP: f32 = 11.0;
pub const LEFT_WIDGET_PAD_LEFT_DIP: f32 = 11.0;
pub const LEFT_WIDGET_PAD_RIGHT_DIP: f32 = 7.0;
pub const EYE_CENTER_FROM_LEFT_DIP: f32 = weather::WEATHER_EYE_CENTER_DIP;

pub fn compact_primary_width_dip(text: &str) -> f32 {
    weather::estimate_weather_text_width_dip(text, COMPACT_PRIMARY_SIZE_DIP, true)
}

pub fn compact_secondary_width_dip(text: &str) -> f32 {
    weather::estimate_weather_text_width_dip(text, COMPACT_SECONDARY_SIZE_DIP, false)
}

/// Generic (non-weather) widget content width in DIP.
pub fn generic_widget_width_dip(primary: &str, secondary: &str) -> f32 {
    let primary_w = compact_primary_width_dip(primary);
    let secondary_w = if secondary.is_empty() {
        0.0
    } else {
        COMPACT_PRIMARY_SECONDARY_GAP_DIP + compact_secondary_width_dip(secondary)
    };
    (primary_w + secondary_w + 1.5).max(18.0)
}

fn generic_view(
    kind: CompactWidgetKind,
    primary: impl Into<String>,
    secondary: impl Into<String>,
) -> CompactWidgetView {
    let primary = primary.into();
    let secondary = secondary.into();
    let width_dip = generic_widget_width_dip(&primary, &secondary);
    CompactWidgetView {
        kind,
        primary,
        secondary,
        width_dip,
    }
}

fn percent_text(percent: f32) -> String {
    format!("{:.0}%", percent.clamp(0.0, 100.0))
}

fn progress_text(progress: f32) -> String {
    format!("{:.0}%", (progress.clamp(0.0, 1.0) * 100.0).round())
}

/// Resolves one widget kind from the supplied data. Weather widgets resolve
/// to `None` until the taskbar feed has produced a snapshot; telemetry widgets
/// show a restrained placeholder while their provider warms up.
pub fn resolve_compact_widget(
    kind: CompactWidgetKind,
    inputs: &CompactWidgetInputs<'_>,
) -> Option<CompactWidgetView> {
    match kind {
        CompactWidgetKind::None => None,
        CompactWidgetKind::Clock => {
            let clock = inputs.clock?;
            Some(generic_view(
                kind,
                format!("{:02}:{:02}", clock.hour, clock.minute),
                "",
            ))
        }
        CompactWidgetKind::Date => {
            let clock = inputs.clock?;
            Some(generic_view(
                kind,
                format!("{}月{}日", clock.month, clock.day),
                "",
            ))
        }
        CompactWidgetKind::Weekday => {
            let clock = inputs.clock?;
            Some(generic_view(kind, clock.weekday_label(), ""))
        }
        CompactWidgetKind::DayProgress => {
            let clock = inputs.clock?;
            Some(generic_view(
                kind,
                progress_text(clock.day_progress()),
                "今日",
            ))
        }
        CompactWidgetKind::WeekProgress => {
            let clock = inputs.clock?;
            Some(generic_view(
                kind,
                progress_text(clock.week_progress()),
                "本周",
            ))
        }
        CompactWidgetKind::MonthProgress => {
            let clock = inputs.clock?;
            Some(generic_view(
                kind,
                progress_text(clock.month_progress()),
                "本月",
            ))
        }
        CompactWidgetKind::QuarterProgress => {
            let clock = inputs.clock?;
            Some(generic_view(
                kind,
                progress_text(clock.quarter_progress()),
                "本季",
            ))
        }
        CompactWidgetKind::YearProgress => {
            let clock = inputs.clock?;
            Some(generic_view(
                kind,
                progress_text(clock.year_progress()),
                "本年",
            ))
        }
        CompactWidgetKind::Weather => {
            let weather = inputs.weather?;
            let width_dip =
                weather::idle_weather_width_dip(&weather.temperature, &weather.condition);
            Some(CompactWidgetView {
                kind,
                primary: weather.temperature.clone(),
                secondary: weather.condition.clone(),
                width_dip,
            })
        }
        CompactWidgetKind::Temperature => {
            let weather = inputs.weather?;
            Some(generic_view(kind, weather.temperature.clone(), "气温"))
        }
        CompactWidgetKind::Condition => {
            let weather = inputs.weather?;
            Some(generic_view(kind, weather.condition.clone(), ""))
        }
        CompactWidgetKind::City => {
            let weather = inputs.weather?;
            if weather.city.is_empty() {
                return None;
            }
            Some(generic_view(kind, weather.city.clone(), ""))
        }
        CompactWidgetKind::FeelsLike => {
            let weather = inputs.weather?;
            Some(generic_view(
                kind,
                weather.feels_like.clone().unwrap_or_else(|| "—".to_owned()),
                "体感",
            ))
        }
        CompactWidgetKind::Humidity => {
            let weather = inputs.weather?;
            let value = weather
                .humidity
                .map(|v| format!("{:.0}%", v.clamp(0.0, 100.0)))
                .unwrap_or_else(|| "—".to_owned());
            Some(generic_view(kind, value, "湿度"))
        }
        CompactWidgetKind::Wind => {
            let weather = inputs.weather?;
            Some(generic_view(
                kind,
                weather.wind.clone().unwrap_or_else(|| "—".to_owned()),
                "风",
            ))
        }
        CompactWidgetKind::Uv => {
            let weather = inputs.weather?;
            let value = weather
                .uv
                .map(|v| format!("{:.0}", v.max(0.0)))
                .unwrap_or_else(|| "—".to_owned());
            Some(generic_view(kind, value, "紫外线"))
        }
        CompactWidgetKind::Pressure => {
            let weather = inputs.weather?;
            Some(generic_view(
                kind,
                weather.pressure.clone().unwrap_or_else(|| "—".to_owned()),
                "气压",
            ))
        }
        CompactWidgetKind::SunriseSunset => {
            let weather = inputs.weather?;
            let (Some(sunrise), Some(sunset)) =
                (weather.sunrise.as_deref(), weather.sunset.as_deref())
            else {
                return None;
            };
            Some(generic_view(kind, sunrise, format!("日落 {sunset}")))
        }
        CompactWidgetKind::Battery => {
            let text = inputs
                .battery_percent
                .map(percent_text)
                .unwrap_or_else(|| "—".to_owned());
            let secondary = if inputs.battery_charging {
                "充电"
            } else {
                "电量"
            };
            Some(generic_view(kind, text, secondary))
        }
        CompactWidgetKind::Cpu => {
            let text = inputs
                .cpu_percent
                .map(percent_text)
                .unwrap_or_else(|| "—".to_owned());
            Some(generic_view(kind, text, "CPU"))
        }
        CompactWidgetKind::Memory => {
            let text = inputs
                .memory_percent
                .map(percent_text)
                .unwrap_or_else(|| "—".to_owned());
            Some(generic_view(kind, text, "内存"))
        }
        CompactWidgetKind::Disk => {
            let text = inputs
                .disk_percent
                .map(percent_text)
                .unwrap_or_else(|| "—".to_owned());
            Some(generic_view(kind, text, "磁盘"))
        }
        CompactWidgetKind::Network => {
            if !inputs.network_connected {
                return Some(generic_view(kind, "离线", "网络"));
            }
            let rate = inputs.network_down_bps.unwrap_or(0);
            let text = if rate >= 1_048_576 {
                format!("{:.1}M/s", rate as f64 / 1_048_576.0)
            } else if rate >= 1024 {
                format!("{:.0}K/s", rate as f64 / 1024.0)
            } else {
                format!("{rate}B/s")
            };
            Some(generic_view(kind, text, "下载"))
        }
    }
}

/// Resolves the configured left/right widgets for the current tick.
pub fn resolve_compact_widgets(
    left: CompactWidgetKind,
    right: CompactWidgetKind,
    inputs: &CompactWidgetInputs<'_>,
) -> CompactWidgets {
    CompactWidgets {
        left: resolve_compact_widget(left, inputs),
        right: resolve_compact_widget(right, inputs),
    }
}

/// Game mode Idle HUD: memory / GPU / CPU temp / GPU temp / FPS values shown
/// instead of the normal weather/compact widgets while a foreground game is
/// active.
#[derive(Clone, Debug, PartialEq)]
pub struct GameHudView {
    pub memory: String,
    pub gpu: String,
    pub cpu_temp: String,
    pub gpu_temp: String,
    pub fps: String,
}

impl GameHudView {
    pub fn signature(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}",
            self.memory, self.gpu, self.cpu_temp, self.gpu_temp, self.fps
        )
    }
}

pub const GAME_HUD_EYE_CENTER_X_DIP: f32 = weather::WEATHER_EYE_CENTER_DIP;
pub const GAME_HUD_SEPARATOR_X_DIP: f32 = COMPACT_SEPARATOR_X_DIP;
pub const GAME_HUD_CONTENT_LEFT_DIP: f32 = 42.0;
pub const GAME_HUD_CELL_GAP_DIP: f32 = 6.0;
/// Right padding measured to the last label's advance box. Kept slightly
/// smaller than the eye-center inset so the visible ink margin matches the
/// left eye dot's margin (glyph right side bearings add the rest).
pub const GAME_HUD_RIGHT_PAD_DIP: f32 = 6.5;
pub const GAME_HUD_VALUE_GAP_DIP: f32 = 4.5;
/// Fixed value columns reserve room for the widest expected value (`100%`,
/// `100°C` / three-digit FPS) using right alignment so numbers never shift
/// labels or make the capsule breathe.
pub const GAME_HUD_PERCENT_VALUE_WIDTH_DIP: f32 = 34.0;
pub const GAME_HUD_TEMP_VALUE_WIDTH_DIP: f32 = 38.0;
pub const GAME_HUD_FPS_VALUE_WIDTH_DIP: f32 = 26.0;
pub const GAME_HUD_LABEL_WIDTH_DIP: f32 = 22.0;
pub const GAME_HUD_CELL_COUNT: usize = 5;

/// Fixed layout of the five game-mode metric cells (memory, GPU usage, CPU
/// temperature, GPU temperature, FPS). Cell widths reserve the widest expected
/// value (`100%`, `100°C`, three-digit FPS) and label, and each cell is
/// right-aligned to its fixed right edge so the trailing gap matches the left
/// eye margin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GameHudLayout {
    pub total_width_dip: f32,
    pub eye_center_x_dip: f32,
    pub separator_x_dip: f32,
    pub cell_lefts_dip: [f32; GAME_HUD_CELL_COUNT],
    pub cell_widths_dip: [f32; GAME_HUD_CELL_COUNT],
    pub value_widths_dip: [f32; GAME_HUD_CELL_COUNT],
}

pub fn game_hud_layout() -> GameHudLayout {
    let value_widths = [
        GAME_HUD_PERCENT_VALUE_WIDTH_DIP,
        GAME_HUD_PERCENT_VALUE_WIDTH_DIP,
        GAME_HUD_TEMP_VALUE_WIDTH_DIP,
        GAME_HUD_TEMP_VALUE_WIDTH_DIP,
        GAME_HUD_FPS_VALUE_WIDTH_DIP,
    ];
    let widths = value_widths
        .map(|value_width| value_width + GAME_HUD_VALUE_GAP_DIP + GAME_HUD_LABEL_WIDTH_DIP);
    let mut lefts = [0.0f32; GAME_HUD_CELL_COUNT];
    let mut cursor = GAME_HUD_CONTENT_LEFT_DIP;
    for (index, width) in widths.iter().enumerate() {
        lefts[index] = cursor;
        cursor += *width + GAME_HUD_CELL_GAP_DIP;
    }
    let total_width_dip = cursor - GAME_HUD_CELL_GAP_DIP + GAME_HUD_RIGHT_PAD_DIP;
    GameHudLayout {
        total_width_dip,
        eye_center_x_dip: GAME_HUD_EYE_CENTER_X_DIP,
        separator_x_dip: GAME_HUD_SEPARATOR_X_DIP,
        cell_lefts_dip: lefts,
        cell_widths_dip: widths,
        value_widths_dip: value_widths,
    }
}

fn game_hud_value(value: Option<f32>, percent: bool) -> String {
    match value {
        Some(value) if value.is_finite() => {
            if percent {
                percent_text(value)
            } else {
                format!("{:.0}", value.clamp(0.0, 999.0))
            }
        }
        _ => "—".to_owned(),
    }
}

fn game_hud_temp(value: Option<f32>) -> String {
    match value {
        Some(value) if value.is_finite() => format!("{:.0}°C", value.clamp(-20.0, 150.0)),
        _ => "—".to_owned(),
    }
}

pub fn resolve_game_hud(inputs: &CompactWidgetInputs<'_>) -> GameHudView {
    GameHudView {
        memory: game_hud_value(inputs.memory_percent, true),
        gpu: game_hud_value(inputs.gpu_percent, true),
        cpu_temp: game_hud_temp(inputs.cpu_temp_c),
        gpu_temp: game_hud_temp(inputs.gpu_temp_c),
        fps: game_hud_value(inputs.fps, false),
    }
}

/// Geometry of the Idle capsule with optional left/right compact widgets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IdleCompactLayout {
    /// Total capsule width in DIP.
    pub total_width_dip: f32,
    /// Horizontal shift applied to the existing eye/separator/weather block.
    pub left_shift_dip: f32,
    /// Eye pair center X relative to the capsule left edge (DIP).
    pub eye_center_x_dip: f32,
    /// Right edge of the left widget text block relative to capsule left.
    pub left_widget_right_dip: f32,
    /// Left separator X relative to capsule left (None when no left widget).
    pub left_separator_x_dip: Option<f32>,
    /// Right separator X relative to capsule left (None when no right widget).
    pub right_separator_x_dip: Option<f32>,
    /// Primary text start X for a generic right widget relative to capsule left.
    pub right_content_left_dip: f32,
    /// Whether the right widget is the weather block drawn with its own icon.
    pub right_is_weather: bool,
    /// Whether the right widget is a generic text block.
    pub right_is_generic: bool,
}

/// Computes the compact capsule layout. Exact legacy layout is preserved when
/// only the weather widget is selected (no left shift, eye center 21 DIP).
pub fn idle_compact_layout(
    left: Option<&CompactWidgetView>,
    right: Option<&CompactWidgetView>,
) -> IdleCompactLayout {
    let left_block = left
        .map(|view| LEFT_WIDGET_PAD_LEFT_DIP + view.width_dip + LEFT_WIDGET_PAD_RIGHT_DIP)
        .unwrap_or(0.0);
    let left_shift = left_block;
    let left_widget_right = if left.is_some() {
        left_block - LEFT_WIDGET_PAD_RIGHT_DIP
    } else {
        0.0
    };
    let left_separator = left.map(|_| left_block + 1.0);

    match right {
        Some(view) if view.kind == CompactWidgetKind::Weather => {
            let total = left_shift + view.width_dip;
            IdleCompactLayout {
                total_width_dip: total,
                left_shift_dip: left_shift,
                eye_center_x_dip: left_shift + EYE_CENTER_FROM_LEFT_DIP,
                left_widget_right_dip: left_widget_right,
                left_separator_x_dip: left_separator,
                right_separator_x_dip: Some(left_shift + COMPACT_SEPARATOR_X_DIP),
                right_content_left_dip: left_shift + COMPACT_CONTENT_LEFT_DIP,
                right_is_weather: true,
                right_is_generic: false,
            }
        }
        Some(view) => {
            let total =
                left_shift + COMPACT_CONTENT_LEFT_DIP + view.width_dip + COMPACT_RIGHT_PAD_DIP;
            IdleCompactLayout {
                total_width_dip: total,
                left_shift_dip: left_shift,
                eye_center_x_dip: left_shift + EYE_CENTER_FROM_LEFT_DIP,
                left_widget_right_dip: left_widget_right,
                left_separator_x_dip: left_separator,
                right_separator_x_dip: Some(left_shift + COMPACT_SEPARATOR_X_DIP),
                right_content_left_dip: left_shift + COMPACT_CONTENT_LEFT_DIP,
                right_is_weather: false,
                right_is_generic: true,
            }
        }
        None => {
            if left.is_some() {
                IdleCompactLayout {
                    total_width_dip: left_shift + 67.0,
                    left_shift_dip: left_shift,
                    eye_center_x_dip: left_shift + EYE_CENTER_FROM_LEFT_DIP,
                    left_widget_right_dip: left_widget_right,
                    left_separator_x_dip: left_separator,
                    right_separator_x_dip: None,
                    right_content_left_dip: left_shift + COMPACT_CONTENT_LEFT_DIP,
                    right_is_weather: false,
                    right_is_generic: false,
                }
            } else {
                IdleCompactLayout {
                    total_width_dip: crate::island::model::IDLE_WIDTH_DIP,
                    left_shift_dip: 0.0,
                    eye_center_x_dip: crate::island::model::IDLE_WIDTH_DIP * 0.5,
                    left_widget_right_dip: 0.0,
                    left_separator_x_dip: None,
                    right_separator_x_dip: None,
                    right_content_left_dip: COMPACT_CONTENT_LEFT_DIP,
                    right_is_weather: false,
                    right_is_generic: false,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::island::weather::WeatherIcon;

    fn sample_weather() -> IslandWeather {
        IslandWeather {
            temperature: "-3°C".to_owned(),
            condition: "晴朗".to_owned(),
            city: "天津市".to_owned(),
            icon: WeatherIcon::ClearNight,
            symbol: "n000".to_owned(),
            updated: "2026-12-20T21:36:01+08:00".to_owned(),
            feels_like: Some("-6°C".to_owned()),
            humidity: Some(42.0),
            wind: Some("3.2m/s".to_owned()),
            uv: Some(2.0),
            pressure: Some("1013hPa".to_owned()),
            sunrise: Some("07:12".to_owned()),
            sunset: Some("16:48".to_owned()),
        }
    }

    #[test]
    fn widget_ids_are_stable_unique_and_migrate_legacy_aliases() {
        let mut seen = std::collections::HashSet::new();
        for (id, label) in COMPACT_WIDGETS {
            assert!(seen.insert(*id), "duplicate widget id {id}");
            assert!(!label.is_empty());
            assert_eq!(CompactWidgetKind::from_id(id).id(), *id);
            assert_eq!(normalize_widget_id(id), *id);
        }
        assert_eq!(normalize_widget_id("time"), "clock");
        assert_eq!(normalize_widget_id("batteryPercent"), "battery");
        assert_eq!(normalize_widget_id("ram"), "memory");
        assert_eq!(normalize_widget_id("nonsense"), "none");
        assert_eq!(
            CompactWidgetKind::from_id("nonsense"),
            CompactWidgetKind::None
        );
    }

    #[test]
    fn calendar_progress_math_is_correct_across_leap_and_common_years() {
        let leap = WidgetClock {
            year: 2024,
            month: 2,
            day: 29,
            hour: 12,
            minute: 0,
            second: 0,
        };
        assert_eq!(leap.weekday_monday0(), 3); // Thursday
        assert_eq!(leap.weekday_label(), "周四");
        assert_eq!(leap.day_of_year(), 60);
        assert_eq!(leap.days_in_year(), 366);
        assert!((leap.day_progress() - 0.5).abs() < 1e-6);
        assert!((leap.month_progress() - 28.5 / 29.0).abs() < 1e-5);
        assert!((leap.year_progress() - 59.5 / 366.0).abs() < 1e-5);
        assert!((leap.quarter_progress() - 59.5 / 91.0).abs() < 1e-5);

        let monday_start = WidgetClock {
            year: 2024,
            month: 1,
            day: 1,
            hour: 0,
            minute: 0,
            second: 0,
        };
        assert_eq!(monday_start.weekday_label(), "周一");
        assert!(monday_start.week_progress().abs() < 1e-6);
        let common = WidgetClock {
            year: 2025,
            month: 12,
            day: 31,
            hour: 23,
            minute: 59,
            second: 59,
        };
        assert_eq!(common.days_in_year(), 365);
        assert!(common.year_progress() > 0.999);
        assert!(common.month_progress() > 0.999);
    }

    #[test]
    fn weather_and_telemetry_widgets_format_from_live_inputs() {
        let weather = sample_weather();
        let clock = WidgetClock {
            year: 2026,
            month: 12,
            day: 21,
            hour: 14,
            minute: 32,
            second: 0,
        };
        let inputs = CompactWidgetInputs {
            weather: Some(&weather),
            clock: Some(clock),
            battery_percent: Some(85.0),
            battery_charging: true,
            cpu_percent: Some(18.4),
            cpu_temp_c: Some(59.0),
            gpu_temp_c: Some(52.0),
            gpu_percent: Some(42.0),
            memory_percent: Some(62.0),
            fps: Some(120.0),
            disk_percent: Some(73.0),
            network_connected: true,
            network_down_bps: Some(2 * 1_048_576),
        };
        assert_eq!(
            resolve_compact_widget(CompactWidgetKind::Clock, &inputs)
                .unwrap()
                .primary,
            "14:32"
        );
        assert_eq!(
            resolve_compact_widget(CompactWidgetKind::Date, &inputs)
                .unwrap()
                .primary,
            "12月21日"
        );
        assert_eq!(
            resolve_compact_widget(CompactWidgetKind::Weekday, &inputs)
                .unwrap()
                .primary,
            "周一"
        );
        let battery = resolve_compact_widget(CompactWidgetKind::Battery, &inputs).unwrap();
        assert_eq!(battery.primary, "85%");
        assert_eq!(battery.secondary, "充电");
        assert_eq!(
            resolve_compact_widget(CompactWidgetKind::Cpu, &inputs)
                .unwrap()
                .primary,
            "18%"
        );
        assert_eq!(
            resolve_compact_widget(CompactWidgetKind::FeelsLike, &inputs)
                .unwrap()
                .primary,
            "-6°C"
        );
        assert_eq!(
            resolve_compact_widget(CompactWidgetKind::Humidity, &inputs)
                .unwrap()
                .primary,
            "42%"
        );
        assert_eq!(
            resolve_compact_widget(CompactWidgetKind::Uv, &inputs)
                .unwrap()
                .primary,
            "2"
        );
        assert_eq!(
            resolve_compact_widget(CompactWidgetKind::Network, &inputs)
                .unwrap()
                .primary,
            "2.0M/s"
        );
        let weather_view = resolve_compact_widget(CompactWidgetKind::Weather, &inputs).unwrap();
        assert_eq!(
            weather_view.width_dip,
            weather::idle_weather_width_dip("-3°C", "晴朗")
        );
    }

    #[test]
    fn missing_weather_hides_weather_widgets_but_telemetry_keeps_placeholder() {
        let inputs = CompactWidgetInputs::default();
        assert!(resolve_compact_widget(CompactWidgetKind::Weather, &inputs).is_none());
        assert!(resolve_compact_widget(CompactWidgetKind::Humidity, &inputs).is_none());
        let cpu = resolve_compact_widget(CompactWidgetKind::Cpu, &inputs)
            .expect("telemetry widget keeps a placeholder view");
        assert_eq!(cpu.primary, "—");
        let idle = CompactWidgets::default();
        assert_eq!(idle.signature(), "none|none");
    }

    #[test]
    fn default_weather_only_layout_matches_legacy_geometry() {
        let inputs = CompactWidgetInputs {
            weather: Some(&sample_weather()),
            clock: Some(WidgetClock::now()),
            ..Default::default()
        };
        let widgets =
            resolve_compact_widgets(CompactWidgetKind::None, CompactWidgetKind::Weather, &inputs);
        let layout = idle_compact_layout(widgets.left.as_ref(), widgets.right.as_ref());
        assert_eq!(layout.left_shift_dip, 0.0);
        assert!((layout.eye_center_x_dip - weather::WEATHER_EYE_CENTER_DIP).abs() < 1e-6);
        assert!(
            (layout.total_width_dip - weather::idle_weather_width_dip("-3°C", "晴朗")).abs() < 1e-4
        );
        assert!(layout.right_is_weather);
        assert!(layout.left_separator_x_dip.is_none());
    }

    #[test]
    fn left_and_right_widgets_hug_content_without_overlap() {
        let weather = sample_weather();
        let clock = WidgetClock {
            year: 2026,
            month: 12,
            day: 21,
            hour: 9,
            minute: 5,
            second: 0,
        };
        let inputs = CompactWidgetInputs {
            weather: Some(&weather),
            clock: Some(clock),
            ..Default::default()
        };
        let widgets =
            resolve_compact_widgets(CompactWidgetKind::Cpu, CompactWidgetKind::Clock, &inputs);
        let left = widgets.left.as_ref().expect("cpu placeholder view");
        // CPU has no telemetry yet in this input, so use clock on the left.
        let _ = left;
        let widgets = resolve_compact_widgets(
            CompactWidgetKind::Clock,
            CompactWidgetKind::Weather,
            &inputs,
        );
        let layout = idle_compact_layout(widgets.left.as_ref(), widgets.right.as_ref());
        let left_end = layout.left_widget_right_dip;
        let left_sep = layout.left_separator_x_dip.expect("left separator");
        let eye_left = layout.eye_center_x_dip - 21.0;
        assert!(left_end < left_sep);
        assert!(left_sep < eye_left + 12.0);
        assert!(layout.total_width_dip > weather::idle_weather_width_dip("-3°C", "晴朗"));
        assert!(layout.right_is_weather);

        let widgets =
            resolve_compact_widgets(CompactWidgetKind::None, CompactWidgetKind::Clock, &inputs);
        let layout = idle_compact_layout(widgets.left.as_ref(), widgets.right.as_ref());
        assert!(layout.right_is_generic);
        assert_eq!(
            layout.total_width_dip,
            COMPACT_CONTENT_LEFT_DIP
                + widgets.right.as_ref().unwrap().width_dip
                + COMPACT_RIGHT_PAD_DIP
        );
        assert!(layout.total_width_dip >= crate::island::model::IDLE_WIDTH_DIP - 0.01);
    }

    #[test]
    fn telemetry_needs_union_only_selected_providers() {
        let needs = CompactWidgetKind::Cpu
            .needs()
            .merge(CompactWidgetKind::Battery.needs())
            .merge(CompactWidgetKind::Weather.needs());
        assert!(needs.cpu);
        assert!(needs.battery);
        assert!(!needs.memory);
        assert!(!needs.network);
        assert!(needs.any());
        assert!(!CompactWidgetKind::Clock.needs().any());
    }
    #[test]
    fn game_hud_formats_values_placeholders_and_fits_capsule() {
        let empty = CompactWidgetInputs::default();
        let hud = resolve_game_hud(&empty);
        assert_eq!(hud.memory, "—");
        assert_eq!(hud.gpu, "—");
        assert_eq!(hud.cpu_temp, "—");
        assert_eq!(hud.gpu_temp, "—");
        assert_eq!(hud.fps, "—");
        let inputs = CompactWidgetInputs {
            memory_percent: Some(62.0),
            gpu_percent: Some(88.0),
            cpu_temp_c: Some(59.4),
            gpu_temp_c: Some(51.6),
            fps: Some(143.6),
            ..Default::default()
        };
        let hud = resolve_game_hud(&inputs);
        assert_eq!(hud.memory, "62%");
        assert_eq!(hud.gpu, "88%");
        assert_eq!(hud.cpu_temp, "59°C");
        assert_eq!(hud.gpu_temp, "52°C");
        assert_eq!(hud.fps, "144");
        assert_eq!(hud.signature(), "62%|88%|59°C|52°C|144");
        let layout = game_hud_layout();
        assert!(
            layout.total_width_dip < 380.0,
            "total {}",
            layout.total_width_dip
        );
        assert!(layout.cell_lefts_dip[0] > layout.separator_x_dip);
        assert!(layout.cell_lefts_dip[0] > layout.eye_center_x_dip + 18.0);
        for index in 1..GAME_HUD_CELL_COUNT {
            let prev_right = layout.cell_lefts_dip[index - 1] + layout.cell_widths_dip[index - 1];
            assert!(layout.cell_lefts_dip[index] > prev_right);
        }
        let last_right = layout.cell_lefts_dip[GAME_HUD_CELL_COUNT - 1]
            + layout.cell_widths_dip[GAME_HUD_CELL_COUNT - 1];
        assert!(last_right < layout.total_width_dip);
        assert!((layout.total_width_dip - (last_right + GAME_HUD_RIGHT_PAD_DIP)).abs() < 0.01);
        for index in 0..GAME_HUD_CELL_COUNT {
            assert!(
                (layout.cell_widths_dip[index]
                    - (layout.value_widths_dip[index]
                        + GAME_HUD_VALUE_GAP_DIP
                        + GAME_HUD_LABEL_WIDTH_DIP))
                    .abs()
                    < 0.01
            );
        }
        // Fixed-width layout: resolving different numbers never changes the
        // geometry (so the capsule never breathes horizontally).
        assert_eq!(layout, game_hud_layout());
    }
}
