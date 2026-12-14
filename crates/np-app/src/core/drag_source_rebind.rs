//! Port of legacy `src/core/drag_source_rebind.h`.
//!
//! Resolves runtime drag items after a container-tree rebuild. Most sources can
//! enumerate their selected runtime wrappers directly; a collection or folder
//! mapping on a page replaced by a same-monitor turn has no visible slots, so
//! only the members recorded when the drag began are recreated.

use crate::types::DesktopWidgetType;

use super::drop_model::{DragSourceEntry, DragSourceList};
use super::item::ItemPtr;

/// Whether the source recorded widget members that can be restored.
#[must_use]
pub fn can_restore_recorded_widget_members(source: &DragSourceList) -> bool {
    source.has_origin_widget
        && matches!(
            source.origin_widget_type,
            DesktopWidgetType::Collection | DesktopWidgetType::FolderMapping
        )
}

/// Resolves the runtime items for an active drag after a tree rebuild.
///
/// `resolve_member` maps a recorded member index back to the rebuilt item.
/// Returns an empty list when a recorded entry cannot be resolved, mirroring
/// the legacy failure path.
pub fn resolve_items_after_rebuild(
    runtime_items: Vec<ItemPtr>,
    source: &DragSourceList,
    resolve_member: &mut dyn FnMut(usize) -> Option<ItemPtr>,
) -> Vec<ItemPtr> {
    if !runtime_items.is_empty() || !can_restore_recorded_widget_members(source) {
        return runtime_items;
    }

    let mut resolved = Vec::with_capacity(source.entries.len());
    for DragSourceEntry { member_index, .. } in &source.entries {
        if *member_index == usize::MAX {
            resolved.clear();
            return resolved;
        }
        match resolve_member(*member_index) {
            Some(item) => resolved.push(item),
            None => {
                resolved.clear();
                return resolved;
            }
        }
    }
    resolved
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::item::{ExternalFileItem, Item};

    fn item_ptr(path: &str) -> (*mut ExternalFileItem, ItemPtr) {
        let boxed = Box::into_raw(Box::new(ExternalFileItem::new(path)));
        // SAFETY: `ExternalFileItem` implements `Item` and outlives the test.
        (boxed, unsafe { &mut *boxed } as &mut dyn Item as ItemPtr)
    }

    fn source(widget_type: DesktopWidgetType, member_indices: &[usize]) -> DragSourceList {
        DragSourceList {
            has_origin_widget: true,
            origin_widget_type: widget_type,
            entries: member_indices
                .iter()
                .map(|&member_index| DragSourceEntry {
                    member_index,
                    ..DragSourceEntry::new()
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn only_collection_and_folder_mapping_restore_members() {
        assert!(can_restore_recorded_widget_members(&source(
            DesktopWidgetType::Collection,
            &[]
        )));
        assert!(can_restore_recorded_widget_members(&source(
            DesktopWidgetType::FolderMapping,
            &[]
        )));
        assert!(!can_restore_recorded_widget_members(&source(
            DesktopWidgetType::FileGroup,
            &[]
        )));
        assert!(!can_restore_recorded_widget_members(&DragSourceList {
            has_origin_widget: false,
            ..source(DesktopWidgetType::Collection, &[])
        }));
    }

    #[test]
    fn existing_runtime_items_win() {
        let (owned, pointer) = item_ptr("a.txt");
        let resolved = resolve_items_after_rebuild(
            vec![pointer],
            &source(DesktopWidgetType::Collection, &[0]),
            &mut |_| None,
        );
        assert_eq!(resolved, vec![pointer]);
        drop(unsafe { Box::from_raw(owned) });
    }

    #[test]
    fn recorded_members_are_rebuilt_in_order() {
        let (first_owned, first_ptr) = item_ptr("a.txt");
        let (second_owned, second_ptr) = item_ptr("b.txt");
        let resolved = resolve_items_after_rebuild(
            Vec::new(),
            &source(DesktopWidgetType::Collection, &[0, 1]),
            &mut |index| [first_ptr, second_ptr].get(index).copied(),
        );
        assert_eq!(resolved, vec![first_ptr, second_ptr]);
        drop(unsafe { Box::from_raw(first_owned) });
        drop(unsafe { Box::from_raw(second_owned) });
    }

    #[test]
    fn unresolvable_member_clears_the_list() {
        let resolved = resolve_items_after_rebuild(
            Vec::new(),
            &source(DesktopWidgetType::Collection, &[0]),
            &mut |_| None,
        );
        assert!(resolved.is_empty());

        let sentinel = resolve_items_after_rebuild(
            Vec::new(),
            &source(DesktopWidgetType::FolderMapping, &[usize::MAX]),
            &mut |_| None,
        );
        assert!(sentinel.is_empty());
    }
}
