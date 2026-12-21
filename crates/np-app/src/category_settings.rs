//! Port of the legacy `src/category_settings.h/.cpp`.
//!
//! Desktop file category rules (`NeatPane.categories.json`) with the legacy
//! flat-field migration and built-in category labels.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::data_paths::get_data_file_path;
use crate::l10n;

const DEFAULT_VIDEO_KEY: &str = "widget.categories.default_video";
const DEFAULT_IMAGE_KEY: &str = "widget.categories.default_image";
const DEFAULT_DOCUMENT_KEY: &str = "widget.categories.default_document";
const DEFAULT_ARCHIVE_KEY: &str = "widget.categories.default_archive";
const DEFAULT_AUDIO_KEY: &str = "widget.categories.default_audio";
const UNNAMED_KEY: &str = "widget.categories.unnamed";

struct LegacyRuleDescriptor {
    id: &'static str,
    label_key: &'static str,
    json_field: &'static str,
    extensions: &'static str,
}

const LEGACY_RULES: [LegacyRuleDescriptor; 5] = [
    LegacyRuleDescriptor {
        id: "videos",
        label_key: DEFAULT_VIDEO_KEY,
        json_field: "videos",
        extensions: ".MP4 .MOV .AVI .MKV .WMV .WEBM .M4V",
    },
    LegacyRuleDescriptor {
        id: "images",
        label_key: DEFAULT_IMAGE_KEY,
        json_field: "images",
        extensions: ".PNG .JPG .JPEG .GIF .BMP .WEBP .HEIC .SVG",
    },
    LegacyRuleDescriptor {
        id: "documents",
        label_key: DEFAULT_DOCUMENT_KEY,
        json_field: "documents",
        extensions: ".TXT .MD .DOC .DOCX .PDF .XLS .XLSX .PPT .PPTX .CSV",
    },
    LegacyRuleDescriptor {
        id: "archives",
        label_key: DEFAULT_ARCHIVE_KEY,
        json_field: "archives",
        extensions: ".ZIP .RAR .7Z .TAR .GZ .BZ2 .XZ",
    },
    LegacyRuleDescriptor {
        id: "audio",
        label_key: DEFAULT_AUDIO_KEY,
        json_field: "audio",
        extensions: ".MP3 .WAV .FLAC .AAC .M4A .OGG",
    },
];

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CategoryRule {
    pub id: String,
    pub custom_label: String,
    pub extensions: String,
}

#[derive(Clone, Debug)]
pub struct CategorySettings {
    pub tab_font_size: f32,
    pub rules: Vec<CategoryRule>,
}

impl Default for CategorySettings {
    fn default() -> Self {
        Self {
            tab_font_size: 15.0,
            rules: Vec::new(),
        }
    }
}

impl CategorySettings {
    #[must_use]
    pub fn defaults() -> Self {
        Self {
            rules: LEGACY_RULES
                .iter()
                .map(|descriptor| CategoryRule {
                    id: descriptor.id.to_owned(),
                    custom_label: String::new(),
                    extensions: descriptor.extensions.to_owned(),
                })
                .collect(),
            ..Self::default()
        }
    }
}

fn find_builtin_rule(id: &str) -> Option<&'static LegacyRuleDescriptor> {
    LEGACY_RULES.iter().find(|rule| rule.id == id)
}

fn upper(value: &str) -> String {
    value.to_ascii_uppercase()
}

fn is_extension_delimiter(ch: char) -> bool {
    matches!(
        ch,
        ' ' | '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ',' | ';' | '，' | '；' | '|' | '/'
    )
}

fn marker(field: &str) -> String {
    format!("\"{field}\"")
}

fn find_value_start(text: &str, field: &str) -> Option<usize> {
    let marker = marker(field);
    let marker_position = text.find(&marker)?;
    let colon = text[marker_position..].find(':')? + marker_position;
    text[colon + 1..]
        .find(|ch: char| !matches!(ch, ' ' | '\t' | '\r' | '\n'))
        .map(|offset| colon + 1 + offset)
}

fn stod_prefix(text: &str) -> Option<f64> {
    let bytes = text.as_bytes();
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
    let value = text[..index].parse::<f64>().ok()?;
    value.is_finite().then_some(value)
}

fn read_double_field(text: &str, field: &str) -> Option<f64> {
    let start = find_value_start(text, field)?;
    stod_prefix(&text[start..])
}

fn read_string_field(text: &str, field: &str) -> Option<String> {
    let marker = marker(field);
    let marker_position = text.find(&marker)?;
    let colon = text[marker_position..].find(':')? + marker_position;
    let mut position = text[colon + 1..]
        .find(|ch: char| !matches!(ch, ' ' | '\t' | '\r' | '\n'))
        .map(|offset| colon + 1 + offset)?;
    if text.as_bytes()[position] != b'"' {
        return None;
    }
    position += 1;

    let mut value = String::new();
    let bytes = text.as_bytes();
    while position < bytes.len() {
        let ch = bytes[position];
        position += 1;
        if ch == b'"' {
            return Some(value);
        }
        if ch == b'\\' && position < bytes.len() {
            let escaped = bytes[position];
            position += 1;
            match escaped {
                b'"' => value.push('"'),
                b'\\' => value.push('\\'),
                b'/' => value.push('/'),
                b'b' => value.push('\u{8}'),
                b'f' => value.push('\u{c}'),
                b'n' => value.push('\n'),
                b'r' => value.push('\r'),
                b't' => value.push('\t'),
                _ => value.push(escaped as char),
            }
        } else {
            let start = position - 1;
            let mut end = position;
            while end < bytes.len() && bytes[end] != b'"' && bytes[end] != b'\\' {
                end += 1;
            }
            value.push_str(&String::from_utf8_lossy(&bytes[start..end]));
            position = end;
        }
    }
    None
}

fn find_json_array(text: &str, field: &str) -> Option<(usize, usize)> {
    let marker = marker(field);
    let marker_position = text.find(&marker)?;
    let colon = text[marker_position..].find(':')? + marker_position;
    let start = text[colon..].find('[')? + colon;

    let bytes = text.as_bytes();
    let mut in_string = false;
    let mut escape = false;
    let mut depth = 0i32;
    let mut begin = 0usize;
    for (index, &ch) in bytes.iter().enumerate().skip(start) {
        if escape {
            escape = false;
            continue;
        }
        if ch == b'\\' && in_string {
            escape = true;
            continue;
        }
        if ch == b'"' {
            in_string = !in_string;
            continue;
        }
        if in_string {
            continue;
        }
        if ch == b'[' {
            if depth == 0 {
                begin = index + 1;
            }
            depth += 1;
        } else if ch == b']' {
            depth -= 1;
            if depth == 0 {
                return Some((begin, index));
            }
        }
    }
    None
}

fn json_objects_in_array(text: &str, begin: usize, end: usize) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut result = Vec::new();
    let mut in_string = false;
    let mut escape = false;
    let mut depth = 0i32;
    let mut object_begin = None;

    for (offset, &ch) in bytes[begin..end].iter().enumerate() {
        let index = begin + offset;
        if escape {
            escape = false;
            continue;
        }
        if ch == b'\\' && in_string {
            escape = true;
            continue;
        }
        if ch == b'"' {
            in_string = !in_string;
            continue;
        }
        if in_string {
            continue;
        }
        if ch == b'{' {
            if depth == 0 {
                object_begin = Some(index);
            }
            depth += 1;
        } else if ch == b'}' {
            depth -= 1;
            if depth == 0 {
                if let Some(object_start) = object_begin.take() {
                    result.push(text[object_start..=index].to_owned());
                }
            }
        }
    }
    result
}

fn make_rule_id(index: usize) -> String {
    format!("category-{}", index + 1)
}

fn is_retired_builtin_rule(rule: &CategoryRule) -> bool {
    rule.id == "programs" && rule.extensions == ".EXE .MSI .BAT .CMD .LNK"
}

fn normalize_rules(settings: &mut CategorySettings) {
    let mut normalized = Vec::with_capacity(settings.rules.len());
    let mut seen_ids = HashSet::new();

    for (index, source) in settings.rules.iter().enumerate() {
        let mut rule = source.clone();
        if rule.id.is_empty() || rule.id == "all" || rule.id == "folders" || rule.id == "others" {
            rule.id = make_rule_id(index);
        }
        if rule.custom_label.is_empty() && find_builtin_rule(&rule.id).is_none() {
            rule.custom_label = l10n::tr(UNNAMED_KEY);
        }

        rule.extensions = normalize_category_extension_text(&rule.extensions);
        if is_retired_builtin_rule(&rule) {
            continue;
        }

        let base_id = rule.id.clone();
        let mut suffix = 2;
        while !seen_ids.insert(rule.id.clone()) {
            rule.id = format!("{base_id}-{suffix}");
            suffix += 1;
        }

        normalized.push(rule);
    }

    settings.rules = normalized;
    settings.tab_font_size = settings.tab_font_size.clamp(10.0, 22.0);
}

fn load_rules_array(text: &str) -> Option<Vec<CategoryRule>> {
    let (begin, end) = find_json_array(text, "rules")?;
    let objects = json_objects_in_array(text, begin, end);
    let mut rules = Vec::new();
    for object in objects {
        let id = read_string_field(&object, "id").unwrap_or_default();
        let custom_label = read_string_field(&object, "customLabel");
        let legacy_label = read_string_field(&object, "label");
        let extensions = read_string_field(&object, "extensions").unwrap_or_default();

        let mut rule = CategoryRule {
            id,
            custom_label: String::new(),
            extensions: String::new(),
        };
        if let Some(custom_label) = custom_label {
            rule.custom_label = custom_label;
        } else if let Some(legacy_label) = legacy_label {
            let is_builtin_translation = find_builtin_rule(&rule.id).is_some_and(|builtin| {
                l10n::is_translation_value(builtin.label_key, &legacy_label)
            });
            if !is_builtin_translation {
                rule.custom_label = legacy_label;
            }
        }
        rule.extensions = normalize_category_extension_text(&extensions);
        if !rule.id.is_empty() || !rule.custom_label.is_empty() {
            rules.push(rule);
        }
    }
    Some(rules)
}

/// Returns whether `category_id` is one of the built-in category rules.
#[must_use]
pub fn is_builtin_category_rule_id(category_id: &str) -> bool {
    find_builtin_rule(category_id).is_some()
}

/// Returns the category settings file path.
#[must_use]
pub fn get_category_settings_path() -> PathBuf {
    get_data_file_path("NeatPane.categories.json")
}

/// Splits, normalises and deduplicates an extension list.
#[must_use]
pub fn parse_category_extension_list(text: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    let mut token = String::new();

    let flush_token = |token: &mut String, result: &mut Vec<String>, seen: &mut HashSet<String>| {
        if token.is_empty() {
            return;
        }
        while token.starts_with('*') {
            token.remove(0);
        }
        if !token.is_empty() && !token.starts_with('.') {
            token.insert(0, '.');
        }
        *token = upper(token);
        if token.len() > 1 && seen.insert(token.clone()) {
            result.push(token.clone());
        }
        token.clear();
    };

    for ch in text.chars() {
        if is_extension_delimiter(ch) {
            flush_token(&mut token, &mut result, &mut seen);
        } else {
            token.push(ch);
        }
    }
    flush_token(&mut token, &mut result, &mut seen);
    result
}

/// Normalises an extension list into the persisted space-separated form.
#[must_use]
pub fn normalize_category_extension_text(text: &str) -> String {
    parse_category_extension_list(text).join(" ")
}

/// Loads category settings, migrating the flat legacy fields when needed.
pub fn load_category_settings(path: &Path, settings: &mut CategorySettings) -> bool {
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    if bytes.is_empty() {
        return false;
    }
    let text = String::from_utf8_lossy(&bytes);

    if let Some(number) = read_double_field(&text, "tabFontSize") {
        settings.tab_font_size = (number as f32).clamp(10.0, 22.0);
    }

    if let Some(rules) = load_rules_array(&text) {
        settings.rules = rules;
    } else {
        let mut migrated = CategorySettings::defaults();
        for descriptor in &LEGACY_RULES {
            let Some(value) = read_string_field(&text, descriptor.json_field) else {
                continue;
            };
            if let Some(rule) = migrated
                .rules
                .iter_mut()
                .find(|rule| rule.id == descriptor.id)
            {
                rule.extensions = normalize_category_extension_text(&value);
            }
        }
        migrated.tab_font_size = settings.tab_font_size;
        *settings = migrated;
    }

    normalize_rules(settings);
    true
}

/// Saves category settings after normalising the rules.
pub fn save_category_settings(path: &Path, settings: &CategorySettings) -> bool {
    let mut normalized = settings.clone();
    normalize_rules(&mut normalized);

    let mut text = String::new();
    text.push_str("{\n");
    text.push_str(&format!(
        "  \"tabFontSize\": {},\n",
        normalized.tab_font_size
    ));
    text.push_str("  \"rules\": [\n");
    for (index, rule) in normalized.rules.iter().enumerate() {
        text.push_str(&format!(
            "    {{ \"id\": \"{}\", \"customLabel\": \"{}\", \"extensions\": \"{}\" }}",
            json_escape_utf8(&rule.id),
            json_escape_utf8(&rule.custom_label),
            json_escape_utf8(&rule.extensions)
        ));
        if index + 1 < normalized.rules.len() {
            text.push(',');
        }
        text.push('\n');
    }
    text.push_str("  ]\n");
    text.push_str("}\n");
    std::fs::write(path, text).is_ok()
}

/// Returns the tab order: all, folders, each rule, others.
#[must_use]
pub fn get_category_order(settings: &CategorySettings) -> Vec<String> {
    let mut order = Vec::with_capacity(settings.rules.len() + 3);
    order.push("all".to_owned());
    order.push("folders".to_owned());
    for rule in &settings.rules {
        if !rule.id.is_empty() {
            order.push(rule.id.clone());
        }
    }
    order.push("others".to_owned());
    order
}

/// Returns the translated or custom label for `category_id`.
#[must_use]
pub fn get_category_label(settings: &CategorySettings, category_id: &str) -> String {
    if category_id == "all" {
        return l10n::tr("widget.categories.all");
    }
    if category_id == "folders" {
        return l10n::tr("widget.categories.folder");
    }
    if category_id == "others" {
        return l10n::tr("widget.categories.other");
    }
    let Some(found) = settings.rules.iter().find(|rule| rule.id == category_id) else {
        return l10n::tr("widget.categories.other");
    };
    if !found.custom_label.is_empty() {
        return found.custom_label.clone();
    }
    if let Some(builtin) = find_builtin_rule(&found.id) {
        return l10n::tr(builtin.label_key);
    }
    l10n::tr(UNNAMED_KEY)
}

/// Returns the first rule ID whose extension list contains `extension_upper`.
#[must_use]
pub fn category_id_for_extension(settings: &CategorySettings, extension_upper: &str) -> String {
    let extension = upper(extension_upper);
    if extension.is_empty() {
        return String::new();
    }

    for rule in &settings.rules {
        let extensions = parse_category_extension_list(&rule.extensions);
        if extensions.contains(&extension) {
            return rule.id.clone();
        }
    }
    String::new()
}

/// Mirrors `JsonEscapeUtf8` from the legacy `utils.cpp`.
fn json_escape_utf8(value: &str) -> String {
    let mut output = String::with_capacity(value.len() + 16);
    for ch in value.chars() {
        match ch {
            '\\' => output.push_str("\\\\"),
            '"' => output.push_str("\\\""),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            _ => output.push(ch),
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::{
        category_id_for_extension, get_category_label, get_category_order, load_category_settings,
        normalize_category_extension_text, parse_category_extension_list, save_category_settings,
        CategoryRule, CategorySettings,
    };

    fn temporary_root(name: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "neatpane-category-settings-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create test root");
        path
    }

    #[test]
    fn defaults_cover_the_five_builtin_rules() {
        let settings = CategorySettings::defaults();
        let ids: Vec<&str> = settings.rules.iter().map(|rule| rule.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["videos", "images", "documents", "archives", "audio"]
        );
        assert_eq!(settings.tab_font_size, 15.0);
        assert_eq!(
            settings.rules[0].extensions,
            ".MP4 .MOV .AVI .MKV .WMV .WEBM .M4V"
        );
    }

    #[test]
    fn extension_lists_lowercase_and_deduplicate() {
        let parsed = parse_category_extension_list("mp4, *.MOV;PNG|jpg/jpg");
        assert_eq!(parsed, vec![".MP4", ".MOV", ".PNG", ".JPG"]);
        assert_eq!(
            normalize_category_extension_text(" *.mp4  .mp4 , mov "),
            ".MP4 .MOV"
        );
    }

    #[test]
    fn order_and_labels_follow_the_legacy_rules() {
        let settings = CategorySettings::defaults();
        assert_eq!(
            get_category_order(&settings),
            vec![
                "all",
                "folders",
                "videos",
                "images",
                "documents",
                "archives",
                "audio",
                "others"
            ]
        );
        assert_eq!(
            get_category_label(&settings, "videos"),
            "widget.categories.default_video"
        );
        assert_eq!(category_id_for_extension(&settings, ".mkv"), "videos");
        assert_eq!(category_id_for_extension(&settings, ".zzz"), "");
    }

    #[test]
    fn normalization_repairs_ids_and_drops_retired_programs() {
        let mut settings = CategorySettings {
            tab_font_size: 99.0,
            rules: vec![
                CategoryRule {
                    id: "all".to_owned(),
                    custom_label: String::new(),
                    extensions: ".A".to_owned(),
                },
                CategoryRule {
                    id: "programs".to_owned(),
                    custom_label: String::new(),
                    extensions: ".EXE .MSI .BAT .CMD .LNK".to_owned(),
                },
                CategoryRule {
                    id: "dup".to_owned(),
                    custom_label: String::new(),
                    extensions: ".B".to_owned(),
                },
                CategoryRule {
                    id: "dup".to_owned(),
                    custom_label: String::new(),
                    extensions: ".C".to_owned(),
                },
            ],
        };
        let root = temporary_root("normalize");
        let path = root.join("NeatPane.categories.json");
        assert!(save_category_settings(&path, &settings));
        let mut loaded = CategorySettings::default();
        assert!(load_category_settings(&path, &mut loaded));
        assert_eq!(loaded.tab_font_size, 22.0);
        let ids: Vec<&str> = loaded.rules.iter().map(|rule| rule.id.as_str()).collect();
        assert_eq!(ids, vec!["category-1", "dup", "dup-2"]);
        assert_eq!(loaded.rules[0].custom_label, "widget.categories.unnamed");
        settings.rules.clear();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_flat_fields_are_migrated() {
        let root = temporary_root("legacy");
        let path = root.join("NeatPane.categories.json");
        std::fs::write(
            &path,
            r#"{"tabFontSize": 18, "videos": "mkv mp4", "audio": ".flac"}"#,
        )
        .unwrap();
        let mut settings = CategorySettings::default();
        assert!(load_category_settings(&path, &mut settings));
        assert_eq!(settings.tab_font_size, 18.0);
        assert_eq!(settings.rules.len(), 5);
        assert_eq!(settings.rules[0].extensions, ".MKV .MP4");
        assert_eq!(settings.rules[4].extensions, ".FLAC");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn custom_labels_survive_a_round_trip() {
        let root = temporary_root("labels");
        let path = root.join("NeatPane.categories.json");
        let mut settings = CategorySettings::defaults();
        settings.rules[0].custom_label = "Movies \"quoted\"".to_owned();
        assert!(save_category_settings(&path, &settings));
        let mut loaded = CategorySettings::default();
        assert!(load_category_settings(&path, &mut loaded));
        assert_eq!(loaded.rules[0].custom_label, "Movies \"quoted\"");
        let _ = std::fs::remove_dir_all(&root);
    }
}
