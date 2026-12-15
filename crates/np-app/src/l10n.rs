//! Port of the legacy `src/l10n.h` / `src/l10n.cpp`.
//!
//! Catalogs are `lang/<code>.json` objects of string keys. `en-US` is the
//! fallback, and the selected language overlays it. The original returned
//! interior pointers; the port returns owned strings so the catalog can live
//! behind Rust's borrow rules without changing behaviour.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::Value;
use windows::core::{PCSTR, PCWSTR};
use windows::Win32::Globalization::{
    GetLocaleInfoEx, GetUserDefaultLocaleName, MultiByteToWideChar, WideCharToMultiByte, CP_UTF8,
    LOCALE_SNATIVELANGUAGENAME, MB_ERR_INVALID_CHARS,
};
use windows::Win32::Storage::FileSystem::{
    FindClose, FindFirstFileW, FindNextFileW, FILE_ATTRIBUTE_DIRECTORY, WIN32_FIND_DATAW,
};

use crate::language_fallback::resolve_best_language;

const LOCALE_NAME_MAX_LENGTH: usize = 85;

/// One available language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageInfo {
    /// Language code from the catalog file name.
    pub code: String,
    /// Native display name.
    pub display_name: String,
}

struct LanguageNameSet {
    code: &'static str,
    native_name: &'static str,
    localized_names: [&'static str; 10],
}

const LANGUAGE_NAMES: [LanguageNameSet; 10] = [
    LanguageNameSet {
        code: "en-US",
        native_name: "English",
        localized_names: [
            "English",
            "英语",
            "英文",
            "英語",
            "영어",
            "Englisch",
            "anglais",
            "inglés",
            "inglés",
            "inglês",
        ],
    },
    LanguageNameSet {
        code: "zh-CN",
        native_name: "中文（简体）",
        localized_names: [
            "Simplified Chinese",
            "简体中文",
            "簡體中文",
            "簡体字中国語",
            "중국어(간체)",
            "Chinesisch (vereinfacht)",
            "chinois simplifié",
            "chino simplificado",
            "chino simplificado",
            "chinês simplificado",
        ],
    },
    LanguageNameSet {
        code: "zh-TW",
        native_name: "中文（繁體）",
        localized_names: [
            "Traditional Chinese",
            "繁体中文",
            "繁體中文",
            "繁体字中国語",
            "중국어(번체)",
            "Chinesisch (traditionell)",
            "chinois traditionnel",
            "chino tradicional",
            "chino tradicional",
            "chinês tradicional",
        ],
    },
    LanguageNameSet {
        code: "ja-JP",
        native_name: "日本語",
        localized_names: [
            "Japanese",
            "日语",
            "日文",
            "日本語",
            "일본어",
            "Japanisch",
            "japonais",
            "japonés",
            "japonés",
            "japonês",
        ],
    },
    LanguageNameSet {
        code: "ko-KR",
        native_name: "한국어",
        localized_names: [
            "Korean",
            "韩语",
            "韓文",
            "韓国語",
            "한국어",
            "Koreanisch",
            "coréen",
            "coreano",
            "coreano",
            "coreano",
        ],
    },
    LanguageNameSet {
        code: "de-DE",
        native_name: "Deutsch",
        localized_names: [
            "German",
            "德语",
            "德文",
            "ドイツ語",
            "독일어",
            "Deutsch",
            "allemand",
            "alemán",
            "alemán",
            "alemão",
        ],
    },
    LanguageNameSet {
        code: "fr-FR",
        native_name: "français",
        localized_names: [
            "French",
            "法语",
            "法文",
            "フランス語",
            "프랑스어",
            "Französisch",
            "français",
            "francés",
            "francés",
            "francês",
        ],
    },
    LanguageNameSet {
        code: "es-ES",
        native_name: "español（España）",
        localized_names: [
            "Spanish (Spain)",
            "西班牙语（西班牙）",
            "西班牙文（西班牙）",
            "スペイン語（スペイン）",
            "스페인어(스페인)",
            "Spanisch (Spanien)",
            "espagnol (Espagne)",
            "español (España)",
            "español (España)",
            "espanhol (Espanha)",
        ],
    },
    LanguageNameSet {
        code: "es-419",
        native_name: "español（Latinoamérica）",
        localized_names: [
            "Spanish (Latin America)",
            "西班牙语（拉丁美洲）",
            "西班牙文（拉丁美洲）",
            "スペイン語（ラテンアメリカ）",
            "스페인어(라틴 아메리카)",
            "Spanisch (Lateinamerika)",
            "espagnol (Amérique latine)",
            "español (Latinoamérica)",
            "español (Latinoamérica)",
            "espanhol (América Latina)",
        ],
    },
    LanguageNameSet {
        code: "pt-BR",
        native_name: "português（Brasil）",
        localized_names: [
            "Portuguese (Brazil)",
            "葡萄牙语（巴西）",
            "葡萄牙文（巴西）",
            "ポルトガル語（ブラジル）",
            "포르투갈어(브라질)",
            "Portugiesisch (Brasilien)",
            "portugais (Brésil)",
            "portugués (Brasil)",
            "portugués (Brasil)",
            "português (Brasil)",
        ],
    },
];

fn equals_ascii_insensitive(left: &str, right: &str) -> bool {
    left.len() == right.len()
        && left
            .bytes()
            .zip(right.bytes())
            .all(|(a, b)| a.eq_ignore_ascii_case(&b))
}

fn find_language_name_set(code: &str) -> Option<&'static LanguageNameSet> {
    LANGUAGE_NAMES
        .iter()
        .find(|names| equals_ascii_insensitive(names.code, code))
}

fn language_name_index(code: &str) -> usize {
    LANGUAGE_NAMES
        .iter()
        .position(|names| equals_ascii_insensitive(names.code, code))
        .unwrap_or(LANGUAGE_NAMES.len())
}

fn language_sort_rank(code: &str) -> usize {
    match language_name_index(code) {
        0 => 0,
        1 => 1,
        index if index < LANGUAGE_NAMES.len() => index + 1,
        _ => 1000,
    }
}

fn utf8_to_wide(text: &str) -> Vec<u16> {
    if text.is_empty() {
        return Vec::new();
    }
    // SAFETY: the byte slice lives through the call.
    let length = unsafe {
        MultiByteToWideChar(
            CP_UTF8,
            MB_ERR_INVALID_CHARS,
            text.as_bytes(),
            None,
        )
    };
    if length <= 0 {
        return Vec::new();
    }
    let mut wide = vec![0u16; length as usize];
    // SAFETY: `wide` is sized from the first call.
    let written = unsafe {
        MultiByteToWideChar(
            CP_UTF8,
            MB_ERR_INVALID_CHARS,
            text.as_bytes(),
            Some(&mut wide),
        )
    };
    wide.truncate(written.max(0) as usize);
    wide
}

fn wide_to_utf8(wide: &[u16]) -> String {
    if wide.is_empty() {
        return String::new();
    }
    // SAFETY: the slice lives through the call.
    let length = unsafe {
        WideCharToMultiByte(
            CP_UTF8,
            0,
            wide,
            None,
            PCSTR::null(),
            None,
        )
    };
    if length <= 0 {
        return String::new();
    }
    let mut bytes = vec![0u8; length as usize];
    // SAFETY: `bytes` is sized from the first call.
    let written = unsafe {
        WideCharToMultiByte(
            CP_UTF8,
            0,
            wide,
            Some(&mut bytes),
            PCSTR::null(),
            None,
        )
    };
    bytes.truncate(written.max(0) as usize);
    String::from_utf8_lossy(&bytes).into_owned()
}

fn read_file_utf8(path: &Path) -> String {
    std::fs::read(path)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default()
}

fn parse_catalog(text: &str) -> Option<HashMap<String, String>> {
    let value: Value = serde_json::from_str(text).ok()?;
    let object = value.as_object()?;
    let mut output = HashMap::with_capacity(object.len());
    for (key, value) in object {
        let string = value.as_str()?;
        output.insert(key.clone(), string.to_owned());
    }
    (!output.is_empty()).then_some(output)
}

fn native_language_name(code: &str) -> String {
    if let Some(names) = find_language_name_set(code) {
        return names.native_name.to_owned();
    }
    let wide_code = utf8_to_wide(code);
    if !wide_code.is_empty() {
        let mut buffer = [0u16; LOCALE_NAME_MAX_LENGTH];
        // SAFETY: both slices are sized for the API.
        let written = unsafe {
            GetLocaleInfoEx(
                PCWSTR(wide_code.as_ptr()),
                LOCALE_SNATIVELANGUAGENAME,
                Some(&mut buffer),
            )
        };
        if written > 0 {
            return wide_to_utf8(&buffer[..written as usize - 1]);
        }
    }
    code.to_owned()
}

fn replace_all(text: &mut String, needle: &str, replacement: &str) {
    if needle.is_empty() {
        return;
    }
    *text = text.replace(needle, replacement);
}

/// Localized string catalog.
#[derive(Debug, Default)]
pub struct Locale {
    lang_dir: String,
    current_language: String,
    catalogs: HashMap<String, HashMap<String, String>>,
    available_languages: Vec<LanguageInfo>,
    strings: HashMap<String, String>,
    wide_cache: HashMap<String, Vec<u16>>,
}

impl Locale {
    /// Creates an empty catalog, matching the default-constructed singleton.
    #[must_use]
    pub fn new() -> Self {
        Self {
            current_language: "system".to_owned(),
            ..Default::default()
        }
    }

    /// Loads every catalog under `lang_dir` and selects the system language.
    pub fn init(&mut self, lang_dir: &str) {
        self.lang_dir = lang_dir.to_owned();
        self.load_all_languages();
        self.current_language = "system".to_owned();
        let resolved = self.resolve_language(&self.current_language);
        self.load_language(&resolved);
    }

    /// Selects a language; `system` follows the OS locale.
    pub fn set_language(&mut self, language: &str) {
        if language.is_empty() {
            return;
        }
        if language != "system" && !self.has_language(language) {
            return;
        }
        if self.current_language == language {
            return;
        }
        self.current_language = language.to_owned();
        let resolved = self.resolve_language(&self.current_language);
        self.load_language(&resolved);
    }

    /// Returns the selected language code.
    #[must_use]
    pub fn language(&self) -> &str {
        &self.current_language
    }

    /// Returns the catalog language that is actually loaded.
    #[must_use]
    pub fn effective_language(&self) -> String {
        self.resolve_language(&self.current_language)
    }

    /// Whether the user follows the system locale.
    #[must_use]
    pub fn is_system_default(&self) -> bool {
        self.current_language == "system"
    }

    /// Lists available catalogs in legacy order.
    #[must_use]
    pub fn available_languages(&self) -> &[LanguageInfo] {
        &self.available_languages
    }

    /// Returns a language name localized in the active language.
    #[must_use]
    pub fn localized_language_name(&self, language: &str) -> String {
        let Some(names) = find_language_name_set(language) else {
            return language.to_owned();
        };
        let effective = self.effective_language();
        let Some(current) = find_language_name_set(&effective) else {
            return names.native_name.to_owned();
        };
        let index = language_name_index(current.code);
        if index >= names.localized_names.len() {
            return names.native_name.to_owned();
        }
        names.localized_names[index].to_owned()
    }

    /// Whether a catalog exists for `language`.
    #[must_use]
    pub fn has_language(&self, language: &str) -> bool {
        self.available_languages
            .iter()
            .any(|info| equals_ascii_insensitive(&info.code, language))
    }

    /// Returns the translation for `key`, or the key itself.
    #[must_use]
    pub fn tr(&self, key: &str) -> String {
        if key.is_empty() {
            return String::new();
        }
        self.strings
            .get(key)
            .cloned()
            .unwrap_or_else(|| key.to_owned())
    }

    /// Returns whether `value` is one of the catalog translations of `key`.
    #[must_use]
    pub fn is_translation_value(&self, key: &str, value: &str) -> bool {
        if key.is_empty() || value.is_empty() {
            return false;
        }
        let wide_value = utf8_to_wide(value);
        self.catalogs.values().any(|catalog| {
            catalog
                .get(key)
                .is_some_and(|translation| utf8_to_wide(translation) == wide_value)
        })
    }

    /// Lists every distinct translation of `key`.
    #[must_use]
    pub fn translation_values(&self, key: &str) -> Vec<String> {
        let mut result = Vec::new();
        if key.is_empty() {
            return result;
        }
        let mut seen = HashSet::new();
        for catalog in self.catalogs.values() {
            let Some(value) = catalog.get(key) else {
                continue;
            };
            if !value.is_empty() && seen.insert(value.clone()) {
                result.push(value.clone());
            }
        }
        result
    }

    /// Returns a NUL-terminated wide translation.
    #[must_use]
    pub fn tr_w(&mut self, key: &str) -> Vec<u16> {
        if key.is_empty() {
            return vec![0];
        }
        if let Some(cached) = self.wide_cache.get(key) {
            return cached.clone();
        }
        let mut wide = utf8_to_wide(key);
        wide.push(0);
        self.wide_cache.insert(key.to_owned(), wide.clone());
        wide
    }

    /// Formats a translation, replacing `{0}`, `{1}`, ...
    #[must_use]
    pub fn tr_format(&self, key: &str, arguments: &[&str]) -> String {
        let mut result = self.tr(key);
        for (index, argument) in arguments.iter().enumerate() {
            replace_all(&mut result, &format!("{{{index}}}"), argument);
        }
        result
    }

    /// Formats a translation with wide arguments.
    #[must_use]
    pub fn tr_format_w(&mut self, key: &str, arguments: &[&str]) -> String {
        self.tr_format(key, arguments)
    }

    fn load_all_languages(&mut self) {
        self.catalogs.clear();
        self.available_languages.clear();
        if self.lang_dir.is_empty() {
            return;
        }
        let search: Vec<u16> = format!("{}\\*.json", self.lang_dir)
            .encode_utf16()
            .chain([0])
            .collect();
        let mut data = WIN32_FIND_DATAW::default();
        // SAFETY: the search string is NUL-terminated and `data` is writable.
        let Ok(handle) = (unsafe { FindFirstFileW(PCWSTR(search.as_ptr()), &mut data) }) else {
            return;
        };
        loop {
            if data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 == 0 {
                let filename = String::from_utf16_lossy(
                    &data
                        .cFileName
                        .iter()
                        .copied()
                        .take_while(|unit| *unit != 0)
                        .collect::<Vec<_>>(),
                );
                if filename.len() > 5 {
                    let code = &filename[..filename.len() - 5];
                    let path: PathBuf = PathBuf::from(&self.lang_dir).join(&filename);
                    if let Some(catalog) = parse_catalog(&read_file_utf8(&path)) {
                        self.catalogs.insert(code.to_owned(), catalog);
                        self.available_languages.push(LanguageInfo {
                            code: code.to_owned(),
                            display_name: native_language_name(code),
                        });
                    }
                }
            }
            // SAFETY: `handle` came from `FindFirstFileW` and `data` is writable.
            if unsafe { FindNextFileW(handle, &mut data) }.is_err() {
                break;
            }
        }
        // SAFETY: balances `FindFirstFileW`.
        let _ = unsafe { FindClose(handle) };
        self.available_languages.sort_by(|left, right| {
            let left_rank = language_sort_rank(&left.code);
            let right_rank = language_sort_rank(&right.code);
            if left_rank != right_rank {
                left_rank.cmp(&right_rank)
            } else {
                left.code.cmp(&right.code)
            }
        });
    }

    fn load_language(&mut self, language: &str) {
        self.strings.clear();
        self.wide_cache.clear();
        if let Some(fallback) = self.catalogs.get("en-US") {
            self.strings = fallback.clone();
        }
        if !language.is_empty() {
            if let Some(selected) = self.catalogs.get(language) {
                for (key, value) in selected {
                    self.strings.insert(key.clone(), value.clone());
                }
            }
        }
        self.wide_cache.reserve(self.strings.len() + 16);
        for (key, value) in &self.strings {
            let mut wide = utf8_to_wide(value);
            wide.push(0);
            self.wide_cache.insert(key.clone(), wide);
        }
    }

    fn detect_system_language(&self) -> String {
        let mut locale_name = [0u16; LOCALE_NAME_MAX_LENGTH];
        // SAFETY: the buffer is sized for the API.
        let length = unsafe { GetUserDefaultLocaleName(&mut locale_name) };
        if length > 0 {
            wide_to_utf8(&locale_name[..length as usize - 1])
        } else {
            String::new()
        }
    }

    fn resolve_language(&self, language: &str) -> String {
        let requested = if language == "system" {
            self.detect_system_language()
        } else {
            language.to_owned()
        };
        let available: Vec<String> = self
            .available_languages
            .iter()
            .map(|info| info.code.clone())
            .collect();
        let selected = resolve_best_language(&available, &requested);
        if !selected.is_empty() {
            return selected;
        }
        if self.catalogs.contains_key("en-US") {
            return "en-US".to_owned();
        }
        self.available_languages
            .first()
            .map(|info| info.code.clone())
            .unwrap_or_default()
    }
}

thread_local! {
    static LOCALE: RefCell<Locale> = RefCell::new(Locale::new());
}

/// Initializes the process-wide catalog.
pub fn init(lang_dir: &str) {
    LOCALE.with(|locale| locale.borrow_mut().init(lang_dir));
}

/// Selects the active language.
pub fn set_language(language: &str) {
    LOCALE.with(|locale| locale.borrow_mut().set_language(language));
}

/// Returns the translation for `key`.
#[must_use]
pub fn tr(key: &str) -> String {
    LOCALE.with(|locale| locale.borrow().tr(key))
}

/// Returns the catalog language that is actually loaded.
#[must_use]
pub fn effective_language() -> String {
    LOCALE.with(|locale| locale.borrow().effective_language())
}

/// Whether a catalog exists for `language` (legacy `Locale::HasLanguage`).
#[must_use]
pub fn has_language(language: &str) -> bool {
    LOCALE.with(|locale| locale.borrow().has_language(language))
}

/// Lists available catalogs (legacy `Locale::GetAvailableLanguages`).
#[must_use]
pub fn available_languages() -> Vec<LanguageInfo> {
    LOCALE.with(|locale| locale.borrow().available_languages().to_vec())
}

/// Returns whether `value` is one of the catalogs' translations for `key`.
#[must_use]
pub fn is_translation_value(key: &str, value: &str) -> bool {
    LOCALE.with(|locale| locale.borrow().is_translation_value(key, value))
}

/// Lists every distinct translation of `key`.
#[must_use]
pub fn translation_values(key: &str) -> Vec<String> {
    LOCALE.with(|locale| locale.borrow().translation_values(key))
}

/// Returns the NUL-terminated wide translation for `key`.
#[must_use]
pub fn tr_w(key: &str) -> Vec<u16> {
    LOCALE.with(|locale| locale.borrow_mut().tr_w(key))
}

/// Formats a translation with positional arguments.
#[must_use]
pub fn tr_format(key: &str, arguments: &[&str]) -> String {
    LOCALE.with(|locale| locale.borrow().tr_format(key, arguments))
}

/// Formats a translation with positional arguments (wide output parity).
#[must_use]
pub fn tr_format_w(key: &str, arguments: &[&str]) -> String {
    tr_format(key, arguments)
}

#[cfg(test)]
mod tests {
    use super::{equals_ascii_insensitive, parse_catalog, Locale};

    #[test]
    fn catalog_requires_string_values() {
        assert!(parse_catalog(r#"{"a":"b"}"#).is_some());
        assert!(parse_catalog(r#"{"a":1}"#).is_none());
        assert!(parse_catalog("{}").is_none());
    }

    #[test]
    fn ascii_comparison_ignores_case() {
        assert!(equals_ascii_insensitive("zh-cn", "ZH-CN"));
        assert!(!equals_ascii_insensitive("zh-cn", "zh-tw"));
    }

    #[test]
    fn missing_keys_fall_back_to_the_key() {
        let mut locale = Locale::new();
        locale.init("");
        assert_eq!(locale.tr("app.guide.title"), "app.guide.title");
        assert_eq!(locale.effective_language(), "");
    }
}
