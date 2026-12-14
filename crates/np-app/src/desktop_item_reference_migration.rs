//! Port of the legacy `src/desktop_item_reference_migration.h`.

use windows::Win32::Globalization::{CompareStringOrdinal, CSTR_EQUAL};

use crate::types::{DesktopWidget, DockEntry, DockEntryType};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MigrationResult {
    pub widget_references: usize,
    pub dock_references: usize,
}

impl MigrationResult {
    #[must_use]
    pub const fn changed(&self) -> bool {
        self.widget_references != 0 || self.dock_references != 0
    }
}

pub fn keys_equal(left: &str, right: &str) -> bool {
    let left: Vec<u16> = left.encode_utf16().collect();
    let right: Vec<u16> = right.encode_utf16().collect();
    // SAFETY: both slices are valid UTF-16 buffers.
    let result = unsafe { CompareStringOrdinal(&left, &right, true) };
    result == CSTR_EQUAL
}

pub fn replace_matching_key(value: &mut String, old_key: &str, new_key: &str) -> bool {
    if !keys_equal(value, old_key) {
        return false;
    }
    *value = new_key.to_string();
    true
}

pub fn migrate_references(
    widgets: &mut [DesktopWidget],
    dock_entries: &mut [DockEntry],
    old_key: &str,
    new_key: &str,
) -> MigrationResult {
    let mut result = MigrationResult::default();
    if old_key.is_empty() || new_key.is_empty() {
        return result;
    }

    for widget in widgets {
        for key in &mut widget.item_keys {
            if replace_matching_key(key, old_key, new_key) {
                result.widget_references += 1;
            }
        }
    }

    for entry in dock_entries {
        if entry.entry_type == DockEntryType::DesktopItem
            && replace_matching_key(&mut entry.reference, old_key, new_key)
        {
            result.dock_references += 1;
        }
    }
    result
}

pub fn is_dock_mapping(entry: &DockEntry) -> bool {
    entry.entry_type == DockEntryType::DesktopItem && entry.keep_on_desktop
}

pub fn remove_dock_mapping_at(dock_entries: &mut Vec<DockEntry>, index: usize) -> bool {
    if index >= dock_entries.len() || !is_dock_mapping(&dock_entries[index]) {
        return false;
    }
    dock_entries.remove(index);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::DesktopWidget;

    #[test]
    fn keys_compare_ordinal_ignore_case() {
        assert!(keys_equal("ABC", "abc"));
        assert!(!keys_equal("abc", "abd"));
        assert!(!keys_equal("", "a"));
        assert!(keys_equal("", ""));
    }

    #[test]
    fn migrates_widget_and_dock_references() {
        let mut widget = DesktopWidget::new();
        widget.item_keys = vec!["old:key".to_string(), "other".to_string()];
        let mut widgets = vec![widget];
        let mut entries = vec![
            DockEntry {
                entry_type: DockEntryType::DesktopItem,
                reference: "OLD:KEY".to_string(),
                keep_on_desktop: true,
                ..DockEntry::default()
            },
            DockEntry {
                entry_type: DockEntryType::Collection,
                reference: "old:key".to_string(),
                keep_on_desktop: true,
                ..DockEntry::default()
            },
        ];
        let result = migrate_references(&mut widgets, &mut entries, "old:key", "new:key");
        assert_eq!(result.widget_references, 1);
        assert_eq!(result.dock_references, 1);
        assert!(result.changed());
        assert_eq!(widgets[0].item_keys, vec!["new:key", "other"]);
        assert_eq!(entries[0].reference, "new:key");
        assert_eq!(entries[1].reference, "old:key");

        let empty = migrate_references(&mut widgets, &mut entries, "", "x");
        assert!(!empty.changed());
    }

    #[test]
    fn removes_only_dock_mappings() {
        let mut entries = vec![
            DockEntry {
                entry_type: DockEntryType::DesktopItem,
                keep_on_desktop: false,
                ..DockEntry::default()
            },
            DockEntry {
                entry_type: DockEntryType::DesktopItem,
                keep_on_desktop: true,
                ..DockEntry::default()
            },
        ];
        assert!(!remove_dock_mapping_at(&mut entries, 0));
        assert!(remove_dock_mapping_at(&mut entries, 1));
        assert_eq!(entries.len(), 1);
        assert!(!remove_dock_mapping_at(&mut entries, 5));
    }
}
