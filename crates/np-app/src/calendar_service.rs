//! Port of the legacy `src/calendar_service.h/.cpp`.
//!
//! Calendar event store with JSON persistence, optimistic revisions and
//! reminder notification scheduling.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{
    MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
};
use windows::Win32::System::Com::{CoCreateGuid, StringFromGUID2};
use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::json_value::{parse_json, JsonType, JsonValue};

const SCHEMA_VERSION: i32 = 1;
const MAXIMUM_EVENTS: usize = 2000;
const MAXIMUM_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAXIMUM_TITLE_BYTES: usize = 512;
const MAXIMUM_NOTES_BYTES: usize = 8192;

/// Current local date and minutes since midnight.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CalendarNow {
    pub date: String,
    pub minutes: i32,
}

/// Parsed calendar date details.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DateInfo {
    pub year: i32,
    pub month: i32,
    pub day: i32,
    /// 1 = Sunday.
    pub weekday: i32,
    pub days_in_month: i32,
}

/// One calendar event.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CalendarEvent {
    pub id: String,
    pub revision: i32,
    pub title: String,
    pub date: String,
    pub all_day: bool,
    pub start_minutes: i32,
    pub end_minutes: i32,
    pub notes: String,
    pub reminder_minutes: i32,
    pub notified_trigger: String,
}

/// Result of a create/update/remove mutation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MutationResult {
    pub ok: bool,
    pub id: String,
    pub revision: i32,
    pub error: String,
}

/// Clock callback producing the current local date and minute.
pub type Clock = Box<dyn Fn() -> CalendarNow>;
/// Selection/events changed callback.
pub type ChangedCallback = Box<dyn FnMut(&str)>;
/// Reminder notification callback.
pub type NotificationCallback = Box<dyn FnMut(&CalendarEvent)>;

fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let mut year = year;
    if month <= 2 {
        year -= 1;
    }
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = (year - era * 400) as u32;
    let doy = (153 * (month as i32 + if month > 2 { -3 } else { 9 }) as u32 + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    i64::from(era) * 146097 + i64::from(doe) - 719468
}

fn civil_from_days(mut days: i64) -> DateInfo {
    days += 719468;
    let era = if days >= 0 { days } else { days - 146096 } / 146097;
    let doe = (days - era * 146097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let mut year = yoe as i32 + era as i32 * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp as i32 + if mp < 10 { 3 } else { -9 };
    if month <= 2 {
        year += 1;
    }
    DateInfo {
        year,
        month,
        day: day as i32,
        weekday: 0,
        days_in_month: 0,
    }
}

fn days_in_month(year: i32, month: i32) -> i32 {
    const DAYS: [i32; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if !(1..=12).contains(&month) {
        return 0;
    }
    if month != 2 {
        return DAYS[(month - 1) as usize];
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    if leap {
        29
    } else {
        28
    }
}

fn parse_date(value: &str, output: &mut DateInfo) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    for (index, &byte) in bytes.iter().enumerate() {
        if index == 4 || index == 7 {
            continue;
        }
        if !byte.is_ascii_digit() {
            return false;
        }
    }
    let Ok(year) = value[0..4].parse::<i32>() else {
        return false;
    };
    let Ok(month) = value[5..7].parse::<i32>() else {
        return false;
    };
    let Ok(day) = value[8..10].parse::<i32>() else {
        return false;
    };
    let month_days = days_in_month(year, month);
    if !(1..=9999).contains(&year) || month_days == 0 || day < 1 || day > month_days {
        return false;
    }
    output.year = year;
    output.month = month;
    output.day = day;
    output.days_in_month = month_days;
    let serial = days_from_civil(year, month as u32, day as u32);
    let mut weekday = ((serial + 4) % 7) as i32;
    if weekday < 0 {
        weekday += 7;
    }
    output.weekday = weekday + 1;
    true
}

fn format_date(year: i32, month: i32, day: i32) -> String {
    format!("{year:04}-{month:02}-{day:02}")
}

fn format_date_info(date: &DateInfo) -> String {
    format_date(date.year, date.month, date.day)
}

fn escape_json(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut result: Vec<u8> = Vec::with_capacity(value.len() + 8);
    for &ch in value.as_bytes() {
        match ch {
            b'"' => result.extend_from_slice(b"\\\""),
            b'\\' => result.extend_from_slice(b"\\\\"),
            0x08 => result.extend_from_slice(b"\\b"),
            0x0c => result.extend_from_slice(b"\\f"),
            b'\n' => result.extend_from_slice(b"\\n"),
            b'\r' => result.extend_from_slice(b"\\r"),
            b'\t' => result.extend_from_slice(b"\\t"),
            _ if ch < 0x20 => {
                result.extend_from_slice(b"\\u00");
                result.push(HEX[((ch >> 4) & 0x0f) as usize]);
                result.push(HEX[(ch & 0x0f) as usize]);
            }
            _ => result.push(ch),
        }
    }
    String::from_utf8(result).unwrap_or_default()
}

fn is_c_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

fn trim(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut start = 0usize;
    while start < bytes.len() && is_c_space(bytes[start]) {
        start += 1;
    }
    let mut end = bytes.len();
    while end > start && is_c_space(bytes[end - 1]) {
        end -= 1;
    }
    value[start..end].to_string()
}

fn field<'a>(object: &'a JsonValue, key: &str, kind: JsonType) -> Option<&'a JsonValue> {
    object.find(key).filter(|value| value.kind == kind)
}

fn is_allowed_reminder(minutes: i32) -> bool {
    [-1, 0, 5, 15, 30, 60, 1440].contains(&minutes)
}

fn event_less(left: &CalendarEvent, right: &CalendarEvent) -> std::cmp::Ordering {
    left.date
        .cmp(&right.date)
        .then_with(|| right.all_day.cmp(&left.all_day))
        .then_with(|| left.start_minutes.cmp(&right.start_minutes))
        .then_with(|| left.title.cmp(&right.title))
        .then_with(|| left.id.cmp(&right.id))
}

fn absolute_minute(date: &str, minutes: i32) -> i64 {
    let mut info = DateInfo::default();
    if !parse_date(date, &mut info) {
        return i64::MIN;
    }
    days_from_civil(info.year, info.month as u32, info.day as u32) * 1440 + i64::from(minutes)
}

fn trigger_key(absolute: i64) -> String {
    let mut day = absolute / 1440;
    let mut minutes = (absolute % 1440) as i32;
    if minutes < 0 {
        minutes += 1440;
        day -= 1;
    }
    let date = civil_from_days(day);
    format!("{}@{}", format_date_info(&date), minutes)
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

/// Calendar event service.
pub struct CalendarService {
    path: PathBuf,
    clock: Clock,
    selected_date: String,
    events: Vec<CalendarEvent>,
    changed_callback: Option<ChangedCallback>,
    notification_callback: Option<NotificationCallback>,
    startup_check_pending: bool,
    selected_tracks_today: bool,
    last_check_absolute_minute: i64,
    next_reminder_check: Option<Instant>,
}

impl CalendarService {
    /// Creates the service. `clock` defaults to the local system clock.
    pub fn new(path: PathBuf, clock: Option<Clock>) -> Self {
        Self {
            path,
            clock: clock.unwrap_or_else(|| Box::new(Self::current_local_now)),
            selected_date: String::new(),
            events: Vec::new(),
            changed_callback: None,
            notification_callback: None,
            startup_check_pending: true,
            selected_tracks_today: true,
            last_check_absolute_minute: 0,
            next_reminder_check: None,
        }
    }

    /// Current local date and minute.
    pub fn current_local_now() -> CalendarNow {
        // SAFETY: GetLocalTime returns a value struct.
        let now = unsafe { GetLocalTime() };
        CalendarNow {
            date: format_date(
                i32::from(now.wYear),
                i32::from(now.wMonth),
                i32::from(now.wDay),
            ),
            minutes: i32::from(now.wHour) * 60 + i32::from(now.wMinute),
        }
    }

    /// Parses a `YYYY-MM-DD` date.
    pub fn get_date_info(date: &str) -> Option<DateInfo> {
        let mut result = DateInfo::default();
        if !parse_date(date, &mut result) {
            return None;
        }
        Some(result)
    }

    /// Adds a day offset to a `YYYY-MM-DD` date.
    pub fn add_days(date: &str, offset: i32) -> Option<String> {
        let mut parsed = DateInfo::default();
        if !parse_date(date, &mut parsed) {
            return None;
        }
        let serial = days_from_civil(parsed.year, parsed.month as u32, parsed.day as u32);
        let shifted = civil_from_days(serial + i64::from(offset));
        if !(1..=9999).contains(&shifted.year) {
            return None;
        }
        Some(format_date_info(&shifted))
    }

    /// Loads the event file, quarantining corrupt storage.
    pub fn load(&mut self) -> bool {
        self.events.clear();
        self.selected_date = (self.clock)().date;
        if Self::get_date_info(&self.selected_date).is_none() {
            self.selected_date = Self::current_local_now().date;
        }
        self.startup_check_pending = true;
        self.selected_tracks_today = true;
        self.last_check_absolute_minute = 0;
        self.next_reminder_check = None;

        let Ok(metadata) = std::fs::metadata(&self.path) else {
            return true;
        };
        if !metadata.is_file() {
            return true;
        }
        if metadata.len() > MAXIMUM_FILE_BYTES {
            self.quarantine_corrupt_file();
            return false;
        }
        let Ok(bytes) = std::fs::read(&self.path) else {
            return false;
        };
        let text = String::from_utf8_lossy(&bytes).to_string();
        if self.load_text(&text) {
            return true;
        }
        self.quarantine_corrupt_file();
        self.events.clear();
        false
    }

    fn load_text(&mut self, text: &str) -> bool {
        let Ok(root) = parse_json(text) else {
            return false;
        };
        if !root.is_object() {
            return false;
        }
        let Some(schema) = field(&root, "schemaVersion", JsonType::Number) else {
            return false;
        };
        let Some(events_value) = field(&root, "events", JsonType::Array) else {
            return false;
        };
        if !schema.number.is_finite()
            || schema.number != f64::from(SCHEMA_VERSION)
            || events_value.array.len() > MAXIMUM_EVENTS
        {
            return false;
        }

        let mut ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut loaded = Vec::with_capacity(events_value.array.len());
        for value in &events_value.array {
            if !value.is_object() {
                return false;
            }
            let Some(id) = field(value, "id", JsonType::String) else {
                return false;
            };
            let Some(revision) = field(value, "revision", JsonType::Number) else {
                return false;
            };
            let Some(title) = field(value, "title", JsonType::String) else {
                return false;
            };
            let Some(date) = field(value, "date", JsonType::String) else {
                return false;
            };
            let Some(all_day) = field(value, "allDay", JsonType::Boolean) else {
                return false;
            };
            let Some(start_minutes) = field(value, "startMinutes", JsonType::Number) else {
                return false;
            };
            let Some(end_minutes) = field(value, "endMinutes", JsonType::Number) else {
                return false;
            };
            let Some(notes) = field(value, "notes", JsonType::String) else {
                return false;
            };
            let Some(reminder_minutes) = field(value, "reminderMinutes", JsonType::Number) else {
                return false;
            };
            let Some(notified_trigger) = field(value, "notifiedTrigger", JsonType::String) else {
                return false;
            };
            if id.string.is_empty() || ids.contains(&id.string) {
                return false;
            }

            let exact_int = |value: &JsonValue, minimum: i32, maximum: i32| -> Option<i32> {
                if !value.is_number()
                    || !value.number.is_finite()
                    || value.number.trunc() != value.number
                    || value.number < f64::from(minimum)
                    || value.number > f64::from(maximum)
                {
                    return None;
                }
                Some(value.number as i32)
            };

            let mut event = CalendarEvent {
                id: id.string.clone(),
                title: title.string.clone(),
                date: date.string.clone(),
                all_day: all_day.boolean,
                notes: notes.string.clone(),
                notified_trigger: notified_trigger.string.clone(),
                ..Default::default()
            };
            let Some(revision_value) = exact_int(revision, 1, i32::MAX) else {
                return false;
            };
            let Some(start_value) = exact_int(start_minutes, 0, 1439) else {
                return false;
            };
            let Some(end_value) = exact_int(end_minutes, 0, 1439) else {
                return false;
            };
            let Some(reminder_value) = exact_int(reminder_minutes, -1, 1440) else {
                return false;
            };
            event.revision = revision_value;
            event.start_minutes = start_value;
            event.end_minutes = end_value;
            event.reminder_minutes = reminder_value;
            let mut validation_error = String::new();
            if !Self::validate_and_normalize(&mut event, &mut validation_error) {
                return false;
            }
            ids.insert(event.id.clone());
            loaded.push(event);
        }
        self.events = loaded;
        true
    }

    fn save(&self) -> bool {
        let mut sorted = self.events.clone();
        sorted.sort_by(event_less);
        let mut output = String::new();
        output.push_str("{\n  \"schemaVersion\": ");
        output.push_str(&SCHEMA_VERSION.to_string());
        output.push_str(",\n  \"events\": [");
        for (index, event) in sorted.iter().enumerate() {
            output.push_str(if index == 0 { "\n" } else { ",\n" });
            output.push_str("    {");
            output.push_str("\"id\":\"");
            output.push_str(&escape_json(&event.id));
            output.push_str("\",\"revision\":");
            output.push_str(&event.revision.to_string());
            output.push_str(",\"title\":\"");
            output.push_str(&escape_json(&event.title));
            output.push_str("\",\"date\":\"");
            output.push_str(&escape_json(&event.date));
            output.push_str("\",\"allDay\":");
            output.push_str(if event.all_day { "true" } else { "false" });
            output.push_str(",\"startMinutes\":");
            output.push_str(&event.start_minutes.to_string());
            output.push_str(",\"endMinutes\":");
            output.push_str(&event.end_minutes.to_string());
            output.push_str(",\"notes\":\"");
            output.push_str(&escape_json(&event.notes));
            output.push_str("\",\"reminderMinutes\":");
            output.push_str(&event.reminder_minutes.to_string());
            output.push_str(",\"notifiedTrigger\":\"");
            output.push_str(&escape_json(&event.notified_trigger));
            output.push_str("\"}");
        }
        if !sorted.is_empty() {
            output.push('\n');
        }
        output.push_str("  ]\n}\n");

        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        let path_text = self.path.to_string_lossy().to_string();
        let temporary = format!("{path_text}.tmp");
        if std::fs::write(&temporary, output.as_bytes()).is_err() {
            return false;
        }
        let temp_wide = wide(&temporary);
        let path_wide = wide(&path_text);
        // SAFETY: both paths are NUL-terminated.
        unsafe {
            MoveFileExW(
                PCWSTR(temp_wide.as_ptr()),
                PCWSTR(path_wide.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        }
        .is_ok()
    }

    fn quarantine_corrupt_file(&self) {
        // SAFETY: GetLocalTime returns a value struct.
        let now = unsafe { GetLocalTime() };
        let suffix = format!(
            ".corrupt-{:04}{:02}{:02}-{:02}{:02}{:02}.json",
            now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond
        );
        let path_text = self.path.to_string_lossy().to_string();
        let quarantine = format!("{path_text}{suffix}");
        let path_wide = wide(&path_text);
        let quarantine_wide = wide(&quarantine);
        // SAFETY: both paths are NUL-terminated; errors ignored like legacy.
        let _ = unsafe {
            MoveFileExW(
                PCWSTR(path_wide.as_ptr()),
                PCWSTR(quarantine_wide.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
    }

    fn validate_and_normalize(event: &mut CalendarEvent, error: &mut String) -> bool {
        event.title = trim(&event.title);
        if event.title.is_empty() {
            *error = "title_required".to_string();
            return false;
        }
        if event.title.len() > MAXIMUM_TITLE_BYTES || event.notes.len() > MAXIMUM_NOTES_BYTES {
            *error = "text_too_long".to_string();
            return false;
        }
        if Self::get_date_info(&event.date).is_none() {
            *error = "invalid_date".to_string();
            return false;
        }
        if !is_allowed_reminder(event.reminder_minutes) {
            *error = "invalid_reminder".to_string();
            return false;
        }
        if event.all_day {
            event.start_minutes = 0;
            event.end_minutes = 1439;
            return true;
        }
        if event.start_minutes < 0
            || event.start_minutes > 1439
            || event.end_minutes < event.start_minutes
            || event.end_minutes > 1439
        {
            *error = "invalid_time".to_string();
            return false;
        }
        true
    }

    /// Returns the selected date.
    pub fn selected_date(&self) -> &str {
        &self.selected_date
    }

    /// Selects a date; triggers the changed callback when it changes.
    pub fn set_selected_date(&mut self, date: &str) -> bool {
        if Self::get_date_info(date).is_none() {
            return false;
        }
        if self.selected_date == date {
            self.selected_tracks_today = date == (self.clock)().date;
            return true;
        }
        self.selected_date = date.to_string();
        self.selected_tracks_today = date == (self.clock)().date;
        if let Some(callback) = &mut self.changed_callback {
            callback("selection");
        }
        true
    }

    /// Events within an inclusive date range, sorted chronologically.
    pub fn events(&self, from_date: &str, to_date: &str) -> Vec<CalendarEvent> {
        if Self::get_date_info(from_date).is_none()
            || Self::get_date_info(to_date).is_none()
            || from_date > to_date
        {
            return Vec::new();
        }
        let mut result: Vec<CalendarEvent> = self
            .events
            .iter()
            .filter(|event| event.date.as_str() >= from_date && event.date.as_str() <= to_date)
            .cloned()
            .collect();
        result.sort_by(event_less);
        result
    }

    /// Creates a new event.
    pub fn create(&mut self, mut event: CalendarEvent) -> MutationResult {
        if self.events.len() >= MAXIMUM_EVENTS {
            return MutationResult {
                ok: false,
                error: "event_limit".to_string(),
                ..Default::default()
            };
        }
        let mut error = String::new();
        if !Self::validate_and_normalize(&mut event, &mut error) {
            return MutationResult {
                ok: false,
                error,
                ..Default::default()
            };
        }
        event.id = Self::generate_id();
        if event.id.is_empty() {
            return MutationResult {
                ok: false,
                error: "id_failed".to_string(),
                ..Default::default()
            };
        }
        event.revision = 1;
        event.notified_trigger.clear();
        let id = event.id.clone();
        self.events.push(event);
        if !self.save() {
            self.events.pop();
            return MutationResult {
                ok: false,
                error: "save_failed".to_string(),
                ..Default::default()
            };
        }
        if let Some(callback) = &mut self.changed_callback {
            callback("events");
        }
        MutationResult {
            ok: true,
            id,
            revision: 1,
            error: String::new(),
        }
    }

    /// Updates an event with optimistic revision checking.
    pub fn update(
        &mut self,
        id: &str,
        expected_revision: i32,
        mut event: CalendarEvent,
    ) -> MutationResult {
        let Some(index) = self.events.iter().position(|current| current.id == id) else {
            return MutationResult {
                ok: false,
                id: id.to_string(),
                revision: 0,
                error: "not_found".to_string(),
            };
        };
        let found_revision = self.events[index].revision;
        if found_revision != expected_revision {
            return MutationResult {
                ok: false,
                id: id.to_string(),
                revision: found_revision,
                error: "conflict".to_string(),
            };
        }
        let mut error = String::new();
        if !Self::validate_and_normalize(&mut event, &mut error) {
            return MutationResult {
                ok: false,
                id: id.to_string(),
                revision: found_revision,
                error,
            };
        }
        let found = &self.events[index];
        event.id = found.id.clone();
        event.revision = found.revision + 1;
        let schedule_changed = event.date != found.date
            || event.all_day != found.all_day
            || event.start_minutes != found.start_minutes
            || event.end_minutes != found.end_minutes
            || event.reminder_minutes != found.reminder_minutes;
        event.notified_trigger = if schedule_changed {
            String::new()
        } else {
            found.notified_trigger.clone()
        };
        let new_revision = event.revision;
        let previous = std::mem::replace(&mut self.events[index], event);
        if !self.save() {
            let restored_revision = previous.revision;
            self.events[index] = previous;
            return MutationResult {
                ok: false,
                id: id.to_string(),
                revision: restored_revision,
                error: "save_failed".to_string(),
            };
        }
        if let Some(callback) = &mut self.changed_callback {
            callback("events");
        }
        MutationResult {
            ok: true,
            id: id.to_string(),
            revision: new_revision,
            error: String::new(),
        }
    }

    /// Removes an event by id.
    pub fn remove(&mut self, id: &str) -> MutationResult {
        let Some(index) = self.events.iter().position(|event| event.id == id) else {
            return MutationResult {
                ok: false,
                id: id.to_string(),
                revision: 0,
                error: "not_found".to_string(),
            };
        };
        let previous = self.events.remove(index);
        if !self.save() {
            self.events.insert(index, previous);
            return MutationResult {
                ok: false,
                id: id.to_string(),
                revision: 0,
                error: "save_failed".to_string(),
            };
        }
        if let Some(callback) = &mut self.changed_callback {
            callback("events");
        }
        MutationResult {
            ok: true,
            id: id.to_string(),
            revision: 0,
            error: String::new(),
        }
    }

    fn generate_id() -> String {
        // SAFETY: CoCreateGuid writes one GUID.
        let Ok(guid) = (unsafe { CoCreateGuid() }) else {
            return String::new();
        };
        let mut value = [0u16; 40];
        // SAFETY: buffer is 40 wide chars as required by StringFromGUID2.
        let length = unsafe { StringFromGUID2(&guid, &mut value) };
        if length <= 0 {
            return String::new();
        }
        // `StringFromGUID2` returns the length including the NUL terminator.
        let text = String::from_utf16_lossy(&value[..(length as usize).saturating_sub(1)]);
        let mut result = String::with_capacity(text.len());
        for ch in text.chars() {
            if ch == '{' || ch == '}' {
                continue;
            }
            if ch.is_ascii_uppercase() {
                result.push(ch.to_ascii_lowercase());
            } else {
                result.push(ch);
            }
        }
        result
    }

    /// Sets the changed callback.
    pub fn set_changed_callback(&mut self, callback: Option<ChangedCallback>) {
        self.changed_callback = callback;
    }

    /// Sets the notification callback.
    pub fn set_notification_callback(&mut self, callback: Option<NotificationCallback>) {
        self.notification_callback = callback;
    }

    /// Advances reminder checks at most once every 30 seconds.
    pub fn tick(&mut self) {
        let steady_now = Instant::now();
        if let Some(next) = self.next_reminder_check {
            if steady_now < next {
                return;
            }
        }
        self.next_reminder_check = Some(steady_now + Duration::from_secs(30));
        let now = (self.clock)();
        if self.selected_tracks_today
            && self.selected_date() != now.date
            && Self::get_date_info(&now.date).is_some()
        {
            self.selected_date = now.date.clone();
            if let Some(callback) = &mut self.changed_callback {
                callback("selection");
            }
        }
        let startup = self.startup_check_pending;
        self.check_reminders(&now, startup);
        self.startup_check_pending = false;
    }

    /// Checks due reminders and persists notified triggers.
    pub fn check_reminders(&mut self, now: &CalendarNow, startup_catch_up: bool) {
        if Self::get_date_info(&now.date).is_none() || now.minutes < 0 || now.minutes > 1439 {
            return;
        }
        let absolute_now = absolute_minute(&now.date, now.minutes);
        let today_start = absolute_minute(&now.date, 0);
        if self.last_check_absolute_minute == 0 {
            self.last_check_absolute_minute = absolute_now - 1;
        }

        let mut due: Vec<usize> = Vec::new();
        let previous = self.events.clone();
        for index in 0..self.events.len() {
            let event = &mut self.events[index];
            if event.reminder_minutes < 0 {
                continue;
            }
            let base_minutes = if event.all_day {
                9 * 60
            } else {
                event.start_minutes
            };
            let event_start = absolute_minute(&event.date, base_minutes);
            let event_end = absolute_minute(
                &event.date,
                if event.all_day {
                    1439
                } else {
                    event.end_minutes
                },
            );
            let trigger = event_start - i64::from(event.reminder_minutes);
            let trigger_key = trigger_key(trigger);
            if event.notified_trigger == trigger_key || event_end < absolute_now {
                continue;
            }
            let should_notify = if startup_catch_up {
                trigger >= today_start && trigger <= absolute_now
            } else {
                trigger > self.last_check_absolute_minute && trigger <= absolute_now
            };
            if !should_notify {
                continue;
            }
            event.notified_trigger = trigger_key;
            due.push(index);
        }
        self.last_check_absolute_minute = absolute_now;
        if due.is_empty() {
            return;
        }
        if !self.save() {
            self.events = previous;
            return;
        }
        if let Some(callback) = &mut self.notification_callback {
            for index in due {
                callback(&self.events[index]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("np_calendar_{name}_{unique}.json"))
    }

    fn fixed_clock(date: &'static str, minutes: i32) -> Clock {
        Box::new(move || CalendarNow {
            date: date.to_string(),
            minutes,
        })
    }

    #[test]
    fn date_math_matches_proleptic_gregorian() {
        let info = CalendarService::get_date_info("2024-02-29").unwrap();
        assert_eq!(info.days_in_month, 29);
        assert_eq!(info.weekday, 5); // Thursday, 1 = Sunday
        assert!(CalendarService::get_date_info("2023-02-29").is_none());
        assert!(CalendarService::get_date_info("2024-13-01").is_none());
        assert_eq!(
            CalendarService::add_days("2024-02-28", 1).as_deref(),
            Some("2024-02-29")
        );
        assert_eq!(
            CalendarService::add_days("2024-03-01", -1).as_deref(),
            Some("2024-02-29")
        );
        assert_eq!(CalendarService::add_days("9999-12-31", 1), None);
        assert_eq!(CalendarService::add_days("0001-01-01", -1), None);
    }

    #[test]
    fn create_update_remove_round_trip() {
        let path = temp_path("crud");
        let mut service = CalendarService::new(path.clone(), Some(fixed_clock("2024-05-01", 600)));
        assert!(service.load());
        assert_eq!(service.selected_date(), "2024-05-01");
        let result = service.create(CalendarEvent {
            title: "  Meeting  ".into(),
            date: "2024-05-01".into(),
            start_minutes: 600,
            end_minutes: 660,
            reminder_minutes: 15,
            ..Default::default()
        });
        assert!(result.ok);
        assert_eq!(result.revision, 1);
        assert!(!result.id.is_empty());

        let mut reloaded = CalendarService::new(path.clone(), Some(fixed_clock("2024-05-01", 600)));
        assert!(reloaded.load());
        let events = reloaded.events("2024-05-01", "2024-05-01");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].title, "Meeting");

        let updated = service.update(
            &result.id,
            1,
            CalendarEvent {
                title: "Renamed".into(),
                date: "2024-05-01".into(),
                start_minutes: 600,
                end_minutes: 660,
                reminder_minutes: 15,
                ..Default::default()
            },
        );
        assert!(updated.ok);
        assert_eq!(updated.revision, 2);
        let conflict = service.update(
            &result.id,
            1,
            CalendarEvent {
                title: "X".into(),
                date: "2024-05-01".into(),
                ..Default::default()
            },
        );
        assert_eq!(conflict.error, "conflict");
        assert_eq!(conflict.revision, 2);
        assert!(service.remove(&result.id).ok);
        assert_eq!(service.remove(&result.id).error, "not_found");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn validation_errors() {
        let path = temp_path("validate");
        let mut service = CalendarService::new(path.clone(), Some(fixed_clock("2024-05-01", 600)));
        service.load();
        let empty = service.create(CalendarEvent {
            title: "   ".into(),
            date: "2024-05-01".into(),
            reminder_minutes: -1,
            ..Default::default()
        });
        assert_eq!(empty.error, "title_required");
        let bad_reminder = service.create(CalendarEvent {
            title: "A".into(),
            date: "2024-05-01".into(),
            reminder_minutes: 7,
            ..Default::default()
        });
        assert_eq!(bad_reminder.error, "invalid_reminder");
        let all_day = service.create(CalendarEvent {
            title: "All".into(),
            date: "2024-05-01".into(),
            all_day: true,
            start_minutes: 300,
            end_minutes: 400,
            reminder_minutes: -1,
            ..Default::default()
        });
        assert!(all_day.ok);
        let events = service.events("2024-05-01", "2024-05-01");
        assert_eq!(events[0].start_minutes, 0);
        assert_eq!(events[0].end_minutes, 1439);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn reminders_fire_once_and_catch_up() {
        let path = temp_path("reminder");
        let mut service = CalendarService::new(path.clone(), Some(fixed_clock("2024-05-01", 585)));
        service.load();
        let created = service.create(CalendarEvent {
            title: "Standup".into(),
            date: "2024-05-01".into(),
            start_minutes: 600,
            end_minutes: 630,
            reminder_minutes: 15,
            ..Default::default()
        });
        assert!(created.ok);
        let notified = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let notified_clone = std::rc::Rc::clone(&notified);
        service.set_notification_callback(Some(Box::new(move |event: &CalendarEvent| {
            notified_clone.borrow_mut().push(event.title.clone());
        })));
        service.check_reminders(
            &CalendarNow {
                date: "2024-05-01".into(),
                minutes: 585,
            },
            true,
        );
        assert_eq!(notified.borrow().len(), 1);
        service.check_reminders(
            &CalendarNow {
                date: "2024-05-01".into(),
                minutes: 585,
            },
            false,
        );
        assert_eq!(notified.borrow().len(), 1);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn corrupt_file_is_quarantined() {
        let path = temp_path("corrupt");
        std::fs::write(&path, b"{not json").unwrap();
        let mut service = CalendarService::new(path.clone(), Some(fixed_clock("2024-05-01", 0)));
        assert!(!service.load());
        assert!(!path.exists());
        let parent = path.parent().unwrap();
        let prefix = path.file_name().unwrap().to_string_lossy().to_string();
        let quarantined = std::fs::read_dir(parent)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .any(|entry| {
                let name = entry.file_name().to_string_lossy().to_string();
                name.starts_with(&prefix) && name.contains(".corrupt-")
            });
        assert!(quarantined);
    }

    #[test]
    fn trigger_key_handles_negative_minutes() {
        assert_eq!(
            trigger_key(absolute_minute("2024-01-01", 0) - 1),
            "2023-12-31@1439"
        );
    }
}
