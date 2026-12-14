//! Port of the legacy `src/folder_sort_rules.h`.

use windows::Win32::Foundation::FILETIME;
use windows::Win32::Globalization::{
    CompareStringOrdinal, CSTR_GREATER_THAN, CSTR_LESS_THAN,
};

/// Manual order, preserved as authored.
pub const MANUAL: i32 = -1;
/// Sort by display name.
pub const NAME: i32 = 0;
/// Sort by extension.
pub const TYPE: i32 = 1;
/// Sort by last write time.
pub const MODIFIED: i32 = 2;

/// Clamps an out-of-range mode to `MANUAL`.
#[must_use]
pub fn normalize_mode(mode: i32) -> i32 {
    if (NAME..=MODIFIED).contains(&mode) {
        mode
    } else {
        MANUAL
    }
}

/// Combines the two `FILETIME` halves.
#[must_use]
pub fn file_time_value(value: FILETIME) -> u64 {
    (u64::from(value.dwHighDateTime) << 32) | u64::from(value.dwLowDateTime)
}

/// Returns the extension including its dot, like the legacy helper.
#[must_use]
pub fn extension_of(name: &str) -> &str {
    let slash = name.rfind(['\\', '/']);
    let Some(dot) = name.rfind('.') else {
        return "";
    };
    if dot == 0 || slash.is_some_and(|slash| dot < slash || dot == slash + 1) {
        return "";
    }
    &name[dot..]
}

/// Case-insensitive ordinal comparison, matching `CompareStringOrdinal`.
#[must_use]
pub fn compare_insensitive(a: &str, b: &str) -> i32 {
    if a.is_empty() || b.is_empty() {
        return match (a.is_empty(), b.is_empty()) {
            (true, true) => 0,
            (true, false) => -1,
            (false, true) => 1,
            (false, false) => 0,
        };
    }
    let left: Vec<u16> = a.encode_utf16().collect();
    let right: Vec<u16> = b.encode_utf16().collect();
    // SAFETY: both slices live through the call.
    let result = unsafe { CompareStringOrdinal(&left, &right, true) };
    if result == CSTR_LESS_THAN {
        -1
    } else if result == CSTR_GREATER_THAN {
        1
    } else {
        0
    }
}

/// Fields the legacy sort templates read from a folder entry.
pub trait SortEntry {
    /// Display name.
    fn name(&self) -> &str;
    /// Full file-system path.
    fn full_path(&self) -> &str;
    /// Whether the entry is a directory.
    fn is_directory(&self) -> bool;
    /// Last write time.
    fn last_write_time(&self) -> FILETIME;
}

/// Sorts entries with the legacy rules: directories first, then the chosen key.
pub fn stable_sort<T: SortEntry>(entries: &mut [T], mode: i32, ascending: bool) {
    let mode = normalize_mode(mode);
    if mode == MANUAL {
        return;
    }
    entries.sort_by(|a, b| {
        if a.is_directory() != b.is_directory() {
            return b.is_directory().cmp(&a.is_directory());
        }
        let mut comparison = if mode == TYPE {
            compare_insensitive(extension_of(a.name()), extension_of(b.name()))
        } else if mode == MODIFIED {
            match file_time_value(a.last_write_time())
                .cmp(&file_time_value(b.last_write_time()))
            {
                std::cmp::Ordering::Less => -1,
                std::cmp::Ordering::Greater => 1,
                std::cmp::Ordering::Equal => 0,
            }
        } else {
            0
        };
        if comparison == 0 {
            comparison = compare_insensitive(a.name(), b.name());
        }
        if comparison == 0 {
            comparison = compare_insensitive(a.full_path(), b.full_path());
        }
        if ascending {
            comparison.cmp(&0)
        } else {
            0.cmp(&comparison)
        }
    });
}

/// Rewrites the saved order keys from the sorted entries.
pub fn rewrite_order_keys<T: SortEntry>(entries: &[T], keys: &mut Vec<String>) {
    keys.clear();
    keys.reserve(entries.len());
    for entry in entries {
        keys.push(entry.full_path().to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::{extension_of, normalize_mode, MANUAL, TYPE};

    #[test]
    fn extensions_match_the_legacy_rules() {
        assert_eq!(extension_of("a.txt"), ".txt");
        assert_eq!(extension_of(r"C:\dir.with.dot\file"), "");
        assert_eq!(extension_of("archive.tar.gz"), ".gz");
        assert_eq!(extension_of(".gitignore"), "");
        assert_eq!(extension_of("trailing."), ".");
    }

    #[test]
    fn unknown_modes_mean_manual() {
        assert_eq!(normalize_mode(-1), MANUAL);
        assert_eq!(normalize_mode(3), MANUAL);
        assert_eq!(normalize_mode(TYPE), TYPE);
    }
}
