//! Port of the legacy `src/core/slot_contract.h`.
//!
//! The registry decides which slot surfaces may emit or accept each drag
//! payload. Runtime hit testing and the matrix tests share these functions so
//! the rules cannot drift from the implementation.

use crate::types::DesktopWidgetType;

/// Surface that can build drop slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SlotSurfaceKind {
    /// Desktop grid.
    #[default]
    Desktop,
    /// Main dock.
    Dock,
    /// Collection widget.
    Collection,
    /// File categories widget.
    FileCategories,
    /// Folder mapping widget.
    FolderMapping,
    /// Collection group widget.
    CollectionGroup,
    /// File group widget.
    FileGroup,
    /// Page guide widget.
    Guide,
    /// Another application.
    External,
    /// Registry boundary.
    Count,
}

impl SlotSurfaceKind {
    /// Compact registry index.
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// Payload a drag operation carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragPayloadKind {
    /// A desktop item.
    DesktopItem,
    /// A folder mapping entry.
    FolderEntry,
    /// A file dragged from another application.
    ExternalFile,
    /// A collection widget.
    CollectionWidget,
    /// A folder mapping widget.
    FolderMappingWidget,
    /// A file-source widget.
    FileSourceWidget,
    /// Any other widget.
    OtherWidget,
    /// A collection group label.
    CollectionGroupLabel,
    /// A file group label.
    FileGroupLabel,
    /// Registry boundary.
    Count,
}

impl DragPayloadKind {
    /// Compact registry index.
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// Relationship between the drag source and the drop target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragRelation {
    /// Both endpoints are the same container instance.
    SameInstance,
    /// Same surface kind, different instance.
    SameSurface,
    /// Different surfaces inside NeatPane.
    CrossSurface,
    /// Another application dragging in.
    ExternalIngress,
    /// NeatPane dragging out.
    ExternalEgress,
}

/// What a drop should do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropRoute {
    /// Refuse the drop.
    Reject,
    /// Reorder inside the container.
    ReorderWithinContainer,
    /// Place on the desktop grid.
    PlaceOnDesktop,
    /// Add to the dock.
    AddToDock,
    /// Insert as a logical item.
    InsertLogicalItem,
    /// Transfer a file.
    TransferFile,
    /// Route through a collection group.
    RouteThroughCollectionGroup,
    /// Route through a file group.
    RouteThroughFileGroup,
    /// Move a collection into a group.
    MoveCollectionIntoGroup,
    /// Move a file source into a group.
    MoveFileSourceIntoGroup,
    /// Release a grouped child.
    ReleaseGroupedChild,
    /// Transfer a grouped label.
    TransferGroupedLabel,
    /// Export to another application.
    ExportToExternal,
}

/// Slot interaction capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InteractionCapability {
    /// Can show a drop preview.
    Preview,
    /// Can commit a drop.
    Commit,
    /// Can draw an insertion indicator.
    InsertionIndicator,
    /// Exposes parent visual metrics.
    ParentVisualMetrics,
    /// Supports cross-display coordinates.
    CrossDisplayCoordinates,
}

/// Capability mask bit.
#[must_use]
pub const fn capability_bit(capability: InteractionCapability) -> u32 {
    1u32 << capability as u8
}

/// Capabilities every interactive slot surface has.
pub const INTERACTIVE_SLOT_CAPABILITIES: u32 = capability_bit(InteractionCapability::Preview)
    | capability_bit(InteractionCapability::Commit)
    | capability_bit(InteractionCapability::InsertionIndicator)
    | capability_bit(InteractionCapability::ParentVisualMetrics)
    | capability_bit(InteractionCapability::CrossDisplayCoordinates);

/// Payload families present in a drag.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DragPayloadFlags {
    /// Desktop items.
    pub desktop_items: bool,
    /// Folder mapping entries.
    pub folder_entries: bool,
    /// Files from another application.
    pub external_files: bool,
    /// Widgets.
    pub widgets: bool,
    /// Collection widgets only.
    pub collection_widgets_only: bool,
    /// Collection group labels.
    pub collection_group_labels: bool,
    /// File group labels.
    pub file_group_labels: bool,
    /// Folder mapping widgets only.
    pub folder_mapping_widgets_only: bool,
}

/// Classifies the payload, returning `Count` for an invalid mix.
#[must_use]
pub const fn classify_payload(flags: DragPayloadFlags) -> DragPayloadKind {
    let families = flags.desktop_items as u32
        + flags.folder_entries as u32
        + flags.external_files as u32
        + flags.widgets as u32
        + flags.collection_group_labels as u32
        + flags.file_group_labels as u32;
    if families != 1 {
        return DragPayloadKind::Count;
    }
    if flags.collection_group_labels {
        return DragPayloadKind::CollectionGroupLabel;
    }
    if flags.file_group_labels {
        return DragPayloadKind::FileGroupLabel;
    }
    if flags.widgets {
        if flags.collection_widgets_only {
            return DragPayloadKind::CollectionWidget;
        }
        if flags.folder_mapping_widgets_only {
            return DragPayloadKind::FolderMappingWidget;
        }
        return DragPayloadKind::OtherWidget;
    }
    if flags.folder_entries {
        return DragPayloadKind::FolderEntry;
    }
    if flags.external_files {
        return DragPayloadKind::ExternalFile;
    }
    DragPayloadKind::DesktopItem
}

/// Payload mask bit.
#[must_use]
pub const fn payload_bit(payload: DragPayloadKind) -> u32 {
    1u32 << payload.index()
}

/// Registry entry for one surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfaceDescriptor {
    /// Surface identity.
    pub kind: SlotSurfaceKind,
    /// Stable name used by tests and diagnostics.
    pub name: &'static str,
    /// Whether the surface builds slots.
    pub builds_slots: bool,
    /// Whether the surface is outside NeatPane.
    pub external_boundary: bool,
    /// Payloads the surface can emit.
    pub emitted_payloads: u32,
    /// Interaction capabilities.
    pub interaction_capabilities: u32,
}

use DragPayloadKind::{
    CollectionGroupLabel, CollectionWidget, DesktopItem, ExternalFile, FileGroupLabel,
    FileSourceWidget, FolderEntry, FolderMappingWidget, OtherWidget,
};
use SlotSurfaceKind::{
    Collection, CollectionGroup, Desktop, Dock, External, FileCategories, FileGroup,
    FolderMapping, Guide,
};

/// Surface registry, one entry per kind in declaration order.
pub const SURFACE_DESCRIPTORS: [SurfaceDescriptor; 9] = [
    SurfaceDescriptor {
        kind: Desktop,
        name: "desktop",
        builds_slots: true,
        external_boundary: false,
        emitted_payloads: payload_bit(DesktopItem)
            | payload_bit(CollectionWidget)
            | payload_bit(FolderMappingWidget)
            | payload_bit(FileSourceWidget)
            | payload_bit(OtherWidget),
        interaction_capabilities: INTERACTIVE_SLOT_CAPABILITIES,
    },
    SurfaceDescriptor {
        kind: Dock,
        name: "dock",
        builds_slots: true,
        external_boundary: false,
        emitted_payloads: payload_bit(DesktopItem)
            | payload_bit(CollectionWidget)
            | payload_bit(FolderMappingWidget)
            | payload_bit(FolderEntry),
        interaction_capabilities: INTERACTIVE_SLOT_CAPABILITIES,
    },
    SurfaceDescriptor {
        kind: Collection,
        name: "collection",
        builds_slots: true,
        external_boundary: false,
        emitted_payloads: payload_bit(DesktopItem),
        interaction_capabilities: INTERACTIVE_SLOT_CAPABILITIES,
    },
    SurfaceDescriptor {
        kind: FileCategories,
        name: "file_categories",
        builds_slots: true,
        external_boundary: false,
        emitted_payloads: payload_bit(DesktopItem),
        interaction_capabilities: INTERACTIVE_SLOT_CAPABILITIES,
    },
    SurfaceDescriptor {
        kind: FolderMapping,
        name: "folder_mapping",
        builds_slots: true,
        external_boundary: false,
        emitted_payloads: payload_bit(FolderEntry),
        interaction_capabilities: INTERACTIVE_SLOT_CAPABILITIES,
    },
    SurfaceDescriptor {
        kind: CollectionGroup,
        name: "collection_group",
        builds_slots: true,
        external_boundary: false,
        emitted_payloads: payload_bit(DesktopItem) | payload_bit(CollectionGroupLabel),
        interaction_capabilities: INTERACTIVE_SLOT_CAPABILITIES,
    },
    SurfaceDescriptor {
        kind: FileGroup,
        name: "file_group",
        builds_slots: true,
        external_boundary: false,
        emitted_payloads: payload_bit(DesktopItem)
            | payload_bit(FolderMappingWidget)
            | payload_bit(FolderEntry)
            | payload_bit(FileGroupLabel),
        interaction_capabilities: INTERACTIVE_SLOT_CAPABILITIES,
    },
    SurfaceDescriptor {
        kind: Guide,
        name: "guide",
        builds_slots: false,
        external_boundary: false,
        emitted_payloads: 0,
        interaction_capabilities: 0,
    },
    SurfaceDescriptor {
        kind: External,
        name: "external",
        builds_slots: false,
        external_boundary: true,
        emitted_payloads: payload_bit(ExternalFile),
        interaction_capabilities: capability_bit(InteractionCapability::Commit)
            | capability_bit(InteractionCapability::CrossDisplayCoordinates),
    },
];

/// Role a widget plays in the drop model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WidgetContainerRole {
    /// Builds slots and is a container.
    SlotContainer,
    /// Container without slots.
    NonSlotContainer,
    /// Not a container.
    NonContainer,
}

/// Contract for one widget kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WidgetContractDescriptor {
    /// Widget kind.
    pub widget_type: DesktopWidgetType,
    /// Stable name.
    pub name: &'static str,
    /// Container role.
    pub role: WidgetContainerRole,
    /// Slot surface.
    pub surface: SlotSurfaceKind,
    /// Payload emitted when dragging the widget.
    pub widget_payload: DragPayloadKind,
}

/// Widget registry in `DesktopWidgetType` order.
pub const WIDGET_CONTRACT_DESCRIPTORS: [WidgetContractDescriptor; 7] = [
    WidgetContractDescriptor {
        widget_type: DesktopWidgetType::Collection,
        name: "collection",
        role: WidgetContainerRole::SlotContainer,
        surface: Collection,
        widget_payload: CollectionWidget,
    },
    WidgetContractDescriptor {
        widget_type: DesktopWidgetType::CollectionGroup,
        name: "collection_group",
        role: WidgetContainerRole::SlotContainer,
        surface: CollectionGroup,
        widget_payload: OtherWidget,
    },
    WidgetContractDescriptor {
        widget_type: DesktopWidgetType::FileGroup,
        name: "file_group",
        role: WidgetContainerRole::SlotContainer,
        surface: FileGroup,
        widget_payload: OtherWidget,
    },
    WidgetContractDescriptor {
        widget_type: DesktopWidgetType::FileCategories,
        name: "file_categories",
        role: WidgetContainerRole::SlotContainer,
        surface: FileCategories,
        widget_payload: FileSourceWidget,
    },
    WidgetContractDescriptor {
        widget_type: DesktopWidgetType::FolderMapping,
        name: "folder_mapping",
        role: WidgetContainerRole::SlotContainer,
        surface: FolderMapping,
        widget_payload: FolderMappingWidget,
    },
    WidgetContractDescriptor {
        widget_type: DesktopWidgetType::LuaScript,
        name: "lua_script",
        role: WidgetContainerRole::NonContainer,
        surface: Guide,
        widget_payload: OtherWidget,
    },
    WidgetContractDescriptor {
        widget_type: DesktopWidgetType::Guide,
        name: "guide",
        role: WidgetContainerRole::NonSlotContainer,
        surface: Guide,
        widget_payload: OtherWidget,
    },
];

/// Describes a widget kind.
#[must_use]
pub fn describe_widget(widget_type: DesktopWidgetType) -> &'static WidgetContractDescriptor {
    &WIDGET_CONTRACT_DESCRIPTORS[widget_type as usize]
}

/// Surface used by a widget kind.
#[must_use]
pub fn surface_for_widget_type(widget_type: DesktopWidgetType) -> SlotSurfaceKind {
    describe_widget(widget_type).surface
}

/// Payload emitted by a widget kind.
#[must_use]
pub fn payload_for_widget_type(widget_type: DesktopWidgetType) -> DragPayloadKind {
    describe_widget(widget_type).widget_payload
}

/// Describes a surface kind.
#[must_use]
pub fn describe(kind: SlotSurfaceKind) -> &'static SurfaceDescriptor {
    &SURFACE_DESCRIPTORS[kind.index()]
}

/// Whether the registry knows a valid surface.
#[must_use]
pub fn is_known_surface(kind: SlotSurfaceKind) -> bool {
    kind.index() < SURFACE_DESCRIPTORS.len() && describe(kind).kind == kind
}

/// Whether the surface builds slots.
#[must_use]
pub fn surface_builds_slots(kind: SlotSurfaceKind) -> bool {
    is_known_surface(kind) && describe(kind).builds_slots
}

/// Whether the surface emits a payload.
#[must_use]
pub fn surface_emits(surface: SlotSurfaceKind, payload: DragPayloadKind) -> bool {
    is_known_surface(surface) && (describe(surface).emitted_payloads & payload_bit(payload)) != 0
}

/// Whether the surface supports a capability.
#[must_use]
pub fn surface_supports(surface: SlotSurfaceKind, capability: InteractionCapability) -> bool {
    is_known_surface(surface)
        && (describe(surface).interaction_capabilities & capability_bit(capability)) != 0
}

/// Screen-to-parent coordinate frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SurfaceFrame {
    /// Parent origin in screen pixels.
    pub screen_origin_x: f64,
    /// Parent origin in screen pixels.
    pub screen_origin_y: f64,
    /// Parent scale.
    pub parent_scale: f64,
}

/// A point in either screen or parent coordinates.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SurfacePoint {
    /// Horizontal coordinate.
    pub x: f64,
    /// Vertical coordinate.
    pub y: f64,
}

/// Converts a screen point into parent coordinates.
#[must_use]
pub fn screen_to_parent(point: SurfacePoint, frame: SurfaceFrame) -> SurfacePoint {
    let scale = if frame.parent_scale > 0.0 {
        frame.parent_scale
    } else {
        1.0
    };
    SurfacePoint {
        x: (point.x - frame.screen_origin_x) / scale,
        y: (point.y - frame.screen_origin_y) / scale,
    }
}

/// Converts a parent point into screen coordinates.
#[must_use]
pub fn parent_to_screen(point: SurfacePoint, frame: SurfaceFrame) -> SurfacePoint {
    let scale = if frame.parent_scale > 0.0 {
        frame.parent_scale
    } else {
        1.0
    };
    SurfacePoint {
        x: frame.screen_origin_x + point.x * scale,
        y: frame.screen_origin_y + point.y * scale,
    }
}

/// Picks the preview scale for a drop target.
#[must_use]
pub fn resolve_preview_scale(
    target: SlotSurfaceKind,
    source_parent_scale: f64,
    target_parent_scale: f64,
) -> f64 {
    if surface_supports(target, InteractionCapability::ParentVisualMetrics)
        && target_parent_scale > 0.0
    {
        target_parent_scale
    } else {
        source_parent_scale
    }
}

/// Classifies the relationship between two surfaces.
#[must_use]
pub fn classify_relation(
    source: SlotSurfaceKind,
    target: SlotSurfaceKind,
    same_instance: bool,
) -> DragRelation {
    if source == External {
        DragRelation::ExternalIngress
    } else if target == External {
        DragRelation::ExternalEgress
    } else if same_instance {
        DragRelation::SameInstance
    } else if source == target {
        DragRelation::SameSurface
    } else {
        DragRelation::CrossSurface
    }
}

/// Whether a relation matches its endpoints.
#[must_use]
pub fn relation_matches(
    source: SlotSurfaceKind,
    target: SlotSurfaceKind,
    relation: DragRelation,
) -> bool {
    match relation {
        DragRelation::SameInstance | DragRelation::SameSurface => {
            source == target && source != External
        }
        DragRelation::CrossSurface => {
            source != target && source != External && target != External
        }
        DragRelation::ExternalIngress => source == External && target != External,
        DragRelation::ExternalEgress => source != External && target == External,
    }
}

/// Evaluates a drop without the surface capability gate.
#[must_use]
pub fn evaluate_slot_drop_unchecked(
    source: SlotSurfaceKind,
    payload: DragPayloadKind,
    target: SlotSurfaceKind,
    relation: DragRelation,
) -> DropRoute {
    if !is_known_surface(source)
        || !is_known_surface(target)
        || !surface_emits(source, payload)
        || !relation_matches(source, target, relation)
        || target == Guide
    {
        return DropRoute::Reject;
    }

    if relation == DragRelation::ExternalEgress {
        return if payload == DesktopItem || payload == FolderEntry {
            DropRoute::ExportToExternal
        } else {
            DropRoute::Reject
        };
    }

    if relation == DragRelation::ExternalIngress {
        if payload != ExternalFile {
            return DropRoute::Reject;
        }
        return match target {
            Dock => DropRoute::AddToDock,
            Desktop => DropRoute::PlaceOnDesktop,
            FolderMapping => DropRoute::TransferFile,
            CollectionGroup => DropRoute::RouteThroughCollectionGroup,
            FileGroup => DropRoute::RouteThroughFileGroup,
            _ if surface_builds_slots(target) => DropRoute::InsertLogicalItem,
            _ => DropRoute::Reject,
        };
    }

    if payload == CollectionGroupLabel {
        return match target {
            Desktop => DropRoute::ReleaseGroupedChild,
            CollectionGroup => {
                if relation == DragRelation::SameInstance {
                    DropRoute::ReorderWithinContainer
                } else {
                    DropRoute::TransferGroupedLabel
                }
            }
            _ => DropRoute::Reject,
        };
    }

    if payload == FileGroupLabel {
        return match target {
            Desktop => DropRoute::ReleaseGroupedChild,
            FileGroup => {
                if relation == DragRelation::SameInstance {
                    DropRoute::ReorderWithinContainer
                } else {
                    DropRoute::TransferGroupedLabel
                }
            }
            _ => DropRoute::Reject,
        };
    }

    if payload == CollectionWidget {
        if relation == DragRelation::SameInstance && target == Dock {
            return DropRoute::ReorderWithinContainer;
        }
        return match target {
            Desktop => DropRoute::PlaceOnDesktop,
            Dock => DropRoute::AddToDock,
            CollectionGroup => DropRoute::MoveCollectionIntoGroup,
            _ => DropRoute::Reject,
        };
    }

    if payload == FolderMappingWidget {
        if relation == DragRelation::SameInstance && target == Dock {
            return DropRoute::ReorderWithinContainer;
        }
        return match target {
            Desktop => DropRoute::PlaceOnDesktop,
            Dock => DropRoute::AddToDock,
            FileGroup => DropRoute::MoveFileSourceIntoGroup,
            _ => DropRoute::Reject,
        };
    }

    if payload == FileSourceWidget {
        return match target {
            Desktop => DropRoute::PlaceOnDesktop,
            FileGroup => DropRoute::MoveFileSourceIntoGroup,
            _ => DropRoute::Reject,
        };
    }

    if payload == OtherWidget {
        return if target == Desktop {
            DropRoute::PlaceOnDesktop
        } else {
            DropRoute::Reject
        };
    }

    if payload == DesktopItem {
        if target == Desktop {
            return if relation == DragRelation::SameInstance {
                DropRoute::ReorderWithinContainer
            } else {
                DropRoute::PlaceOnDesktop
            };
        }
        if target == Dock {
            return if relation == DragRelation::SameInstance {
                DropRoute::ReorderWithinContainer
            } else {
                DropRoute::AddToDock
            };
        }
        return match target {
            FolderMapping => DropRoute::TransferFile,
            CollectionGroup => DropRoute::RouteThroughCollectionGroup,
            FileGroup => DropRoute::RouteThroughFileGroup,
            Collection | FileCategories => {
                if relation == DragRelation::SameInstance {
                    DropRoute::ReorderWithinContainer
                } else {
                    DropRoute::InsertLogicalItem
                }
            }
            _ => DropRoute::Reject,
        };
    }

    if payload == FolderEntry {
        return match target {
            Desktop => DropRoute::TransferFile,
            Dock => DropRoute::AddToDock,
            FolderMapping => {
                if relation == DragRelation::SameInstance {
                    DropRoute::ReorderWithinContainer
                } else {
                    DropRoute::TransferFile
                }
            }
            CollectionGroup => DropRoute::RouteThroughCollectionGroup,
            FileGroup => DropRoute::RouteThroughFileGroup,
            Collection | FileCategories => DropRoute::InsertLogicalItem,
            _ => DropRoute::Reject,
        };
    }

    DropRoute::Reject
}

/// Whether the route needs an insertion indicator.
#[must_use]
pub const fn route_requires_insertion_indicator(route: DropRoute) -> bool {
    matches!(
        route,
        DropRoute::ReorderWithinContainer
            | DropRoute::AddToDock
            | DropRoute::InsertLogicalItem
            | DropRoute::MoveCollectionIntoGroup
            | DropRoute::MoveFileSourceIntoGroup
            | DropRoute::TransferGroupedLabel
    )
}

/// Whether the target surface can carry out a route.
#[must_use]
pub fn surface_supports_route(target: SlotSurfaceKind, route: DropRoute) -> bool {
    if route == DropRoute::Reject {
        return true;
    }
    if !surface_supports(target, InteractionCapability::Commit) {
        return false;
    }
    if route != DropRoute::ExportToExternal
        && !surface_supports(target, InteractionCapability::Preview)
    {
        return false;
    }
    if route != DropRoute::ExportToExternal
        && !describe(target).external_boundary
        && !surface_supports(target, InteractionCapability::ParentVisualMetrics)
    {
        return false;
    }
    !route_requires_insertion_indicator(route)
        || surface_supports(target, InteractionCapability::InsertionIndicator)
}

/// Evaluates a drop with the surface capability gate.
#[must_use]
pub fn evaluate_slot_drop(
    source: SlotSurfaceKind,
    payload: DragPayloadKind,
    target: SlotSurfaceKind,
    relation: DragRelation,
) -> DropRoute {
    let route = evaluate_slot_drop_unchecked(source, payload, target, relation);
    let crosses_surface_frame = matches!(
        relation,
        DragRelation::CrossSurface
            | DragRelation::ExternalIngress
            | DragRelation::ExternalEgress
    );
    if crosses_surface_frame
        && (!surface_supports(source, InteractionCapability::CrossDisplayCoordinates)
            || !surface_supports(target, InteractionCapability::CrossDisplayCoordinates))
    {
        return DropRoute::Reject;
    }
    if surface_supports_route(target, route) {
        route
    } else {
        DropRoute::Reject
    }
}

/// Whether the drop is accepted.
#[must_use]
pub fn accepts_slot_drop(
    source: SlotSurfaceKind,
    payload: DragPayloadKind,
    target: SlotSurfaceKind,
    relation: DragRelation,
) -> bool {
    evaluate_slot_drop(source, payload, target, relation) != DropRoute::Reject
}

#[cfg(test)]
mod tests {
    use super::{
        accepts_slot_drop, classify_payload, classify_relation, describe, is_known_surface,
        payload_for_widget_type, surface_builds_slots, surface_for_widget_type,
        surface_supports, DragPayloadFlags, DragPayloadKind, DragRelation, InteractionCapability,
        SlotSurfaceKind, WIDGET_CONTRACT_DESCRIPTORS,
    };
    use crate::types::DesktopWidgetType;

    #[test]
    fn registry_is_complete_and_unique() {
        for (index, descriptor) in super::SURFACE_DESCRIPTORS.iter().enumerate() {
            assert_eq!(descriptor.kind.index(), index);
            assert!(!descriptor.name.is_empty());
            assert!(is_known_surface(descriptor.kind));
            for other in &super::SURFACE_DESCRIPTORS[index + 1..] {
                assert_ne!(descriptor.name, other.name);
            }
        }
        for (index, descriptor) in WIDGET_CONTRACT_DESCRIPTORS.iter().enumerate() {
            assert_eq!(descriptor.widget_type as usize, index);
            assert_eq!(
                descriptor.role == super::WidgetContainerRole::SlotContainer,
                surface_builds_slots(descriptor.surface)
            );
        }
    }

    #[test]
    fn widget_descriptors_look_up_by_type() {
        assert_eq!(
            surface_for_widget_type(DesktopWidgetType::Collection),
            SlotSurfaceKind::Collection
        );
        assert_eq!(
            payload_for_widget_type(DesktopWidgetType::FolderMapping),
            DragPayloadKind::FolderMappingWidget
        );
    }

    #[test]
    fn payload_families_must_be_unambiguous() {
        let desktop = DragPayloadFlags {
            desktop_items: true,
            ..Default::default()
        };
        assert_eq!(classify_payload(desktop), DragPayloadKind::DesktopItem);
        let mixed = DragPayloadFlags {
            desktop_items: true,
            external_files: true,
            ..Default::default()
        };
        assert_eq!(classify_payload(mixed), DragPayloadKind::Count);
    }

    #[test]
    fn external_files_reach_slots_inside_neatpane() {
        let relation = classify_relation(
            SlotSurfaceKind::External,
            SlotSurfaceKind::Collection,
            false,
        );
        assert_eq!(relation, DragRelation::ExternalIngress);
        assert!(accepts_slot_drop(
            SlotSurfaceKind::External,
            DragPayloadKind::ExternalFile,
            SlotSurfaceKind::Collection,
            relation
        ));
        assert!(!accepts_slot_drop(
            SlotSurfaceKind::External,
            DragPayloadKind::DesktopItem,
            SlotSurfaceKind::Collection,
            relation
        ));
    }

    #[test]
    fn guide_never_accepts_drops() {
        assert!(!accepts_slot_drop(
            SlotSurfaceKind::Desktop,
            DragPayloadKind::DesktopItem,
            SlotSurfaceKind::Guide,
            DragRelation::CrossSurface
        ));
        assert_eq!(describe(SlotSurfaceKind::Guide).emitted_payloads, 0);
        assert!(!surface_supports(
            SlotSurfaceKind::Guide,
            InteractionCapability::Commit
        ));
    }
}
