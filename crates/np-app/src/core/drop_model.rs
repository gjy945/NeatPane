//! Port of legacy `src/core/drop_model.h`.
//!
//! Complete drag-and-drop type system: payload classification, source
//! tracking, landing plans and the pending-landing cache used to defer a drop
//! until the source side has removed its entries.

use std::collections::HashSet;

use crate::types::{DesktopWidget, DesktopWidgetType, DockEntryType, GridCell, GridSpan};
use crate::utils::to_upper_invariant;

use super::container::ContainerPtr;
use super::item::{ItemKind, ItemPtr};
use super::slot_contract::{classify_payload, DragPayloadFlags, DragPayloadKind, SlotSurfaceKind};

/// `MK_SHIFT` from `winuser.h`.
pub const MK_SHIFT: i32 = 0x0004;
/// `MK_CONTROL` from `winuser.h`.
pub const MK_CONTROL: i32 = 0x0008;
/// `MK_ALT` from `winuser.h`.
pub const MK_ALT: i32 = 0x0020;

/// Drag-and-drop operation semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DropAction {
    /// Remove from the source, add to the target.
    #[default]
    Move,
    /// Keep the source, create a copy in the target.
    Copy,
    /// Create a reference to the source.
    Link,
}

/// Derives the drop action from keyboard modifier flags (Alt > Ctrl > Shift).
#[must_use]
pub fn drop_action_from_mods(mods: i32, default_action: DropAction) -> DropAction {
    if mods & MK_ALT != 0 {
        return DropAction::Link;
    }
    if mods & MK_CONTROL != 0 {
        return DropAction::Copy;
    }
    if mods & MK_SHIFT != 0 {
        return DropAction::Move;
    }
    default_action
}

/// Converts a drop action to the keyboard modifier flag that selects it.
#[must_use]
pub fn drop_action_to_mods(action: DropAction) -> i32 {
    match action {
        DropAction::Copy => MK_CONTROL,
        DropAction::Link => MK_ALT,
        DropAction::Move => 0,
    }
}

/// Classification and metadata extracted from the items about to be dragged.
#[derive(Debug, Default)]
pub struct DropPayload {
    /// Source items.
    pub items: Vec<ItemPtr>,
    /// File-system paths of the items.
    pub file_paths: Vec<String>,
    /// Upper-cased layout keys of desktop icons.
    pub desktop_keys: Vec<String>,
    /// Whether any widget is included.
    pub has_widgets: bool,
    /// Whether any desktop icon is included.
    pub has_desktop_icons: bool,
    /// Whether any folder entry is included.
    pub has_folder_entries: bool,
    /// Whether any external file is included.
    pub has_external_files: bool,
}

impl DropPayload {
    /// Builds the payload from a drag source item list.
    #[must_use]
    pub fn from(source_items: &[ItemPtr]) -> Self {
        let mut payload = DropPayload {
            items: source_items.to_vec(),
            ..Default::default()
        };
        for &source in source_items {
            if source.is_null() {
                continue;
            }
            // SAFETY: item pointers are owned by the desktop/widget model.
            let item = unsafe { &*source };
            match item.kind() {
                ItemKind::Widget => {
                    payload.has_widgets = true;
                    continue;
                }
                ItemKind::DesktopIcon => {
                    payload.has_desktop_icons = true;
                    // SAFETY: the cast is guarded by `kind()`.
                    let data = unsafe { cast_desktop_icon_data(source) };
                    let path = item.path();
                    if let Some(data) = data {
                        if !data.layout_key.is_empty() {
                            payload
                                .desktop_keys
                                .push(to_upper_invariant(&data.layout_key));
                        }
                        if data.desktop_icon_clsid.is_empty() && !path.is_empty() {
                            payload.file_paths.push(path);
                        }
                    }
                    continue;
                }
                ItemKind::FolderEntryIcon => payload.has_folder_entries = true,
                ItemKind::ExternalFileItem => payload.has_external_files = true,
                _ => {}
            }
            let path = item.path();
            if !path.is_empty() {
                payload.file_paths.push(path);
            }
        }
        payload
    }
}

/// Returns the wrapped `DesktopItem` of a `DesktopIcon`.
///
/// # Safety
/// `item` must have been created as a `DesktopIcon`.
unsafe fn cast_desktop_icon_data(item: ItemPtr) -> Option<&'static mut crate::types::DesktopItem> {
    let icon = unsafe { &mut *(item as *mut super::item::DesktopIcon) };
    let data = icon.desktop_item();
    if data.is_null() {
        None
    } else {
        Some(unsafe { &mut *data })
    }
}

/// Where a dragged entry came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DropSourceKind {
    /// A desktop icon.
    DesktopIcon,
    /// A folder-view entry.
    FolderEntry,
    /// A file dragged in from outside NeatPane.
    ExternalFile,
    /// A widget.
    Widget,
    /// A collection label inside a collection group.
    CollectionGroupEntry,
    /// A source label inside a file group.
    FileGroupEntry,
    /// Unknown origin.
    #[default]
    Unknown,
}

/// Which kind of container the pointer is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DropTargetKind {
    /// Desktop grid.
    Desktop,
    /// A widget addressed by layout keys.
    KeyedWidget,
    /// A mapped folder.
    FolderMapping,
    /// Outside NeatPane.
    External,
    /// Handed off to another component.
    Handoff,
    /// Unknown target.
    #[default]
    Unknown,
}

/// How one dragged entry should be placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DropLandingKind {
    /// No landing specified.
    #[default]
    None,
    /// Place at a desktop grid cell.
    DesktopCell,
    /// Insert at a widget index.
    WidgetIndex,
    /// Place into a folder.
    Folder,
    /// Place outside NeatPane.
    External,
}

/// Origin information for one dragged entry.
#[derive(Debug, Clone, Default)]
pub struct DragSourceEntry {
    /// Origin kind.
    pub kind: DropSourceKind,
    /// Source item.
    pub item: Option<ItemPtr>,
    /// Index in the source container.
    pub source_index: usize,
    /// Index in the desktop item list.
    pub desktop_index: usize,
    /// Index in a widget's member list.
    pub member_index: usize,
    /// Desktop layout key.
    pub desktop_key: String,
    /// File-system path.
    pub file_path: String,
    /// Display name.
    pub display_name: String,
    /// Dock reference.
    pub dock_reference: String,
    /// Widget identity.
    pub widget_id: String,
    /// Dock entry kind.
    pub dock_entry_type: DockEntryType,
    /// Whether the entry was dragged out of the dock.
    pub from_dock: bool,
    /// Original grid cell.
    pub original_cell: GridCell,
    /// Original grid span.
    pub original_span: GridSpan,
    /// Whether this desktop icon must not be moved.
    pub protected_desktop_icon: bool,
}

impl DragSourceEntry {
    /// Mirrors the legacy `size_t(-1)` sentinel for the two optional indices.
    #[must_use]
    pub fn new() -> Self {
        Self {
            desktop_index: usize::MAX,
            member_index: usize::MAX,
            original_span: GridSpan {
                columns: 1,
                rows: 1,
            },
            ..Default::default()
        }
    }
}

/// All source information for one drag operation.
#[derive(Debug, Clone, Default)]
pub struct DragSourceList {
    /// Dragged entries.
    pub entries: Vec<DragSourceEntry>,
    /// Source container.
    pub origin: Option<ContainerPtr>,
    /// Source surface kind.
    pub origin_surface: SlotSurfaceKind,
    /// Whether `origin_surface` was captured.
    pub has_origin_surface: bool,
    /// Whether the source container is a widget.
    pub has_origin_widget: bool,
    /// Source widget identity.
    pub origin_widget_id: String,
    /// Source widget kind.
    pub origin_widget_type: DesktopWidgetType,
    /// Whether desktop icons are dragged.
    pub has_desktop_icons: bool,
    /// Whether folder entries are dragged.
    pub has_folder_entries: bool,
    /// Whether external files are dragged.
    pub has_external_files: bool,
    /// Whether widgets are dragged.
    pub has_widgets: bool,
    /// Whether collection-group labels are dragged.
    pub has_collection_group_entries: bool,
    /// Whether file-group labels are dragged.
    pub has_file_group_entries: bool,
    /// Whether the drag carries file-group source labels.
    ///
    /// Folder-mapping labels moved between desktop, dock and file group remain
    /// part of the widget payload family, so this flag must not also set
    /// `has_file_group_entries`; it only describes their visual/insertion
    /// semantics.
    pub has_file_group_source_labels: bool,
}

impl DragSourceList {
    /// Whether no entry is dragged.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether file-group source insertion semantics apply.
    #[must_use]
    pub fn uses_file_group_source_insertion(&self) -> bool {
        if self.has_file_group_source_labels {
            return true;
        }
        if self.entries.is_empty() {
            return false;
        }
        self.entries.iter().all(|entry| {
            entry.from_dock
                && entry.kind == DropSourceKind::Widget
                && entry.dock_entry_type == DockEntryType::FolderMapping
        })
    }

    /// Rebinds the runtime origin and refreshes the origin surface metadata.
    pub fn bind_runtime_origin(&mut self, value: Option<ContainerPtr>) {
        self.origin = value;
        let Some(value) = value else {
            return;
        };
        // SAFETY: the container outlives the drag source list.
        self.origin_surface = unsafe { (*value).slot_surface_kind() };
        self.has_origin_surface = true;
    }

    /// Source surface kind that does not depend on the runtime container.
    #[must_use]
    pub fn source_surface_kind(&self) -> SlotSurfaceKind {
        if self.has_origin_surface {
            return self.origin_surface;
        }
        if self.has_external_files {
            SlotSurfaceKind::External
        } else {
            SlotSurfaceKind::Desktop
        }
    }

    /// Classifies this runtime source for the centralized slot contract.
    #[must_use]
    pub fn slot_payload_kind(&self) -> DragPayloadKind {
        let mut collection_widgets_only = false;
        let mut folder_mapping_widgets_only = false;
        if self.has_widgets {
            collection_widgets_only = true;
            folder_mapping_widgets_only = true;
            let mut saw_widget = false;
            for entry in &self.entries {
                if entry.kind != DropSourceKind::Widget {
                    continue;
                }
                saw_widget = true;
                if entry.from_dock {
                    collection_widgets_only &= entry.dock_entry_type == DockEntryType::Collection;
                    folder_mapping_widgets_only &=
                        entry.dock_entry_type == DockEntryType::FolderMapping;
                    continue;
                }
                if entry.dock_entry_type == DockEntryType::FolderMapping {
                    collection_widgets_only = false;
                    continue;
                }
                let data = entry
                    .item
                    // SAFETY: widget item pointers are owned by the widget model.
                    .and_then(|item| unsafe { (*item).widget_data() })
                    // SAFETY: widget data pointers are owned by the widget.
                    .map(|data| unsafe { &*data });
                collection_widgets_only &=
                    data.is_some_and(|data| data.widget_type == DesktopWidgetType::Collection);
                folder_mapping_widgets_only &=
                    data.is_some_and(|data| data.widget_type == DesktopWidgetType::FolderMapping);
            }
            collection_widgets_only &= saw_widget;
            folder_mapping_widgets_only &= saw_widget;
        }
        classify_payload(DragPayloadFlags {
            desktop_items: self.has_desktop_icons,
            folder_entries: self.has_folder_entries,
            external_files: self.has_external_files,
            widgets: self.has_widgets,
            collection_widgets_only,
            collection_group_labels: self.has_collection_group_entries,
            file_group_labels: self.has_file_group_entries,
            folder_mapping_widgets_only,
        })
    }

    /// Non-empty file paths of every entry.
    #[must_use]
    pub fn file_paths(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter(|entry| !entry.file_path.is_empty())
            .map(|entry| entry.file_path.clone())
            .collect()
    }

    /// Non-empty desktop layout keys.
    #[must_use]
    pub fn desktop_keys(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter(|entry| !entry.desktop_key.is_empty())
            .map(|entry| entry.desktop_key.clone())
            .collect()
    }
}

/// Landing plan for one dragged entry.
#[derive(Debug, Clone, Default)]
pub struct DropLanding {
    /// Landing kind.
    pub kind: DropLandingKind,
    /// Index of the source entry.
    pub source_index: usize,
    /// Target grid cell.
    pub cell: GridCell,
    /// Target grid span.
    pub span: GridSpan,
    /// Insertion index inside a widget.
    pub insert_index: usize,
    /// Target widget.
    pub widget: Option<*mut DesktopWidget>,
    /// Target widget identity.
    pub widget_id: String,
}

/// Complete landing plan for one drag operation.
#[derive(Debug, Clone, Default)]
pub struct DropPreviewList {
    /// Target kind.
    pub target_kind: DropTargetKind,
    /// Effective drop action.
    pub action: DropAction,
    /// Target container.
    pub target_container: Option<ContainerPtr>,
    /// Target widget.
    pub target_widget: Option<*mut DesktopWidget>,
    /// Anchor cell.
    pub anchor_cell: GridCell,
    /// Insertion index.
    pub insert_index: usize,
    /// Whether the payload is backed by files.
    pub file_backed: bool,
    /// Whether the dock source is consumed by the drop.
    pub consume_dock_source: bool,
    /// Per-entry landings.
    pub landings: Vec<DropLanding>,
}

impl DropPreviewList {
    /// Whether no landing is planned.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.landings.is_empty()
    }
}

/// One landing waiting to be executed.
#[derive(Debug, Clone, Default)]
pub struct PendingLandingEntry {
    /// Index of the source entry.
    pub source_index: usize,
    /// Action used for the landing.
    pub action: DropAction,
    /// Landing kind.
    pub kind: DropLandingKind,
    /// Source file path.
    pub source_path: String,
    /// Source display name.
    pub source_name: String,
    /// Path created by the landing.
    pub created_path: String,
    /// Target grid cell.
    pub cell: GridCell,
    /// Insertion index.
    pub insert_index: usize,
    /// Target widget.
    pub widget: Option<*mut DesktopWidget>,
    /// Target widget identity.
    pub widget_id: String,
}

/// Landings deferred until the source side removed its entries.
#[derive(Debug, Default)]
pub struct PendingLandingCache {
    /// Deferred entries.
    pub entries: Vec<PendingLandingEntry>,
    /// Desktop keys already present on the target.
    pub existing_desktop_keys: HashSet<String>,
    /// Whether the cache holds an active landing batch.
    pub active: bool,
    /// Tick at which the batch was created.
    pub tick: u32,
}

impl PendingLandingCache {
    /// Clears the cache and resets it to inactive.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.existing_desktop_keys.clear();
        self.active = false;
        self.tick = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::item::{ExternalFileItem, Item, ItemKind};

    #[test]
    fn mods_map_with_priority_alt_ctrl_shift() {
        assert_eq!(
            drop_action_from_mods(MK_ALT | MK_CONTROL, DropAction::Move),
            DropAction::Link
        );
        assert_eq!(
            drop_action_from_mods(MK_CONTROL, DropAction::Move),
            DropAction::Copy
        );
        assert_eq!(
            drop_action_from_mods(MK_SHIFT, DropAction::Copy),
            DropAction::Move
        );
        assert_eq!(drop_action_from_mods(0, DropAction::Copy), DropAction::Copy);
        assert_eq!(drop_action_to_mods(DropAction::Copy), MK_CONTROL);
        assert_eq!(drop_action_to_mods(DropAction::Link), MK_ALT);
        assert_eq!(drop_action_to_mods(DropAction::Move), 0);
    }

    #[test]
    fn source_entry_sentinels_match_legacy() {
        let entry = DragSourceEntry::new();
        assert_eq!(entry.desktop_index, usize::MAX);
        assert_eq!(entry.member_index, usize::MAX);
        assert_eq!(entry.original_span.columns, 1);
        assert_eq!(entry.original_span.rows, 1);
    }

    #[test]
    fn external_payload_is_classified_as_external_file() {
        let mut item = ExternalFileItem::new(r"C:\a\b.txt");
        assert_eq!(item.kind(), ItemKind::ExternalFileItem);
        let pointer: *mut dyn Item = &mut item;
        let payload = DropPayload::from(&[pointer]);
        assert!(payload.has_external_files);
        assert!(!payload.has_desktop_icons);
        assert_eq!(payload.file_paths, vec![r"C:\a\b.txt".to_owned()]);
    }

    #[test]
    fn empty_source_has_no_payload_kind() {
        let source = DragSourceList::default();
        assert_eq!(source.slot_payload_kind(), DragPayloadKind::Count);
        assert_eq!(source.source_surface_kind(), SlotSurfaceKind::Desktop);
    }

    #[test]
    fn external_source_defaults_to_external_surface() {
        let source = DragSourceList {
            has_external_files: true,
            ..Default::default()
        };
        assert_eq!(source.source_surface_kind(), SlotSurfaceKind::External);
        assert_eq!(source.slot_payload_kind(), DragPayloadKind::ExternalFile);
    }

    #[test]
    fn dock_folder_mapping_sources_use_file_group_insertion() {
        let source = DragSourceList {
            entries: vec![DragSourceEntry {
                from_dock: true,
                kind: DropSourceKind::Widget,
                dock_entry_type: DockEntryType::FolderMapping,
                ..DragSourceEntry::new()
            }],
            ..Default::default()
        };
        assert!(source.uses_file_group_source_insertion());
        let plain = DragSourceList {
            entries: vec![DragSourceEntry::new()],
            ..Default::default()
        };
        assert!(!plain.uses_file_group_source_insertion());
    }

    #[test]
    fn pending_cache_clear_resets_state() {
        let mut cache = PendingLandingCache {
            active: true,
            tick: 7,
            ..Default::default()
        };
        cache.entries.push(PendingLandingEntry::default());
        cache.existing_desktop_keys.insert("KEY".to_owned());
        cache.clear();
        assert!(cache.entries.is_empty());
        assert!(cache.existing_desktop_keys.is_empty());
        assert!(!cache.active);
        assert_eq!(cache.tick, 0);
    }
}
