//! Port of the legacy `src/right_click_contract.h`.

use crate::core::slot_contract::SlotSurfaceKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SlotItemKind {
    None,
    DesktopItem,
    FolderEntry,
    CollectionGroupLabel,
    FileGroupLabel,
    Widget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ContextMenuKind {
    None,
    DesktopItem,
    ShellDesktopItem,
    FolderEntry,
    Widget,
    Dock,
    DockRunningApp,
    Background,
    FileGroupSourceTab,
    CollectionGroupTab,
}

pub const fn resolve_slot_item_menu(
    surface: SlotSurfaceKind,
    item: SlotItemKind,
    protected_desktop_item: bool,
) -> ContextMenuKind {
    use ContextMenuKind as Menu;
    use SlotSurfaceKind as Surface;

    if matches!(item, SlotItemKind::DesktopItem) {
        return match surface {
            Surface::Desktop
            | Surface::Dock
            | Surface::Collection
            | Surface::FileCategories
            | Surface::CollectionGroup
            | Surface::FileGroup => {
                if protected_desktop_item {
                    Menu::ShellDesktopItem
                } else {
                    Menu::DesktopItem
                }
            }
            _ => Menu::None,
        };
    }

    if matches!(item, SlotItemKind::FolderEntry) {
        return match surface {
            Surface::Dock | Surface::FolderMapping | Surface::FileGroup => Menu::FolderEntry,
            _ => Menu::None,
        };
    }

    if matches!(item, SlotItemKind::Widget) {
        return match surface {
            Surface::Desktop | Surface::Dock | Surface::CollectionGroup | Surface::FileGroup => {
                Menu::Widget
            }
            _ => Menu::None,
        };
    }

    if matches!(item, SlotItemKind::CollectionGroupLabel)
        && matches!(surface, Surface::CollectionGroup)
    {
        return Menu::CollectionGroupTab;
    }

    if matches!(item, SlotItemKind::FileGroupLabel) && matches!(surface, Surface::FileGroup) {
        return Menu::FileGroupSourceTab;
    }

    Menu::None
}

pub const fn resolve_container_menu(surface: SlotSurfaceKind) -> ContextMenuKind {
    use ContextMenuKind as Menu;
    use SlotSurfaceKind as Surface;

    match surface {
        Surface::Desktop => Menu::Background,
        Surface::Dock => Menu::Dock,
        Surface::Collection
        | Surface::FileCategories
        | Surface::FolderMapping
        | Surface::CollectionGroup
        | Surface::FileGroup
        | Surface::Guide => Menu::Widget,
        _ => Menu::None,
    }
}

pub const fn should_preserve_selection_on_right_click(item_already_selected: bool) -> bool {
    item_already_selected
}

pub const fn should_restore_interaction_focus_after_menu(inline_editor_started: bool) -> bool {
    !inline_editor_started
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::slot_contract::SlotSurfaceKind as Surface;

    #[test]
    fn desktop_items_use_shell_menu_when_protected() {
        assert_eq!(
            resolve_slot_item_menu(Surface::Desktop, SlotItemKind::DesktopItem, false),
            ContextMenuKind::DesktopItem
        );
        assert_eq!(
            resolve_slot_item_menu(Surface::Dock, SlotItemKind::DesktopItem, true),
            ContextMenuKind::ShellDesktopItem
        );
        assert_eq!(
            resolve_slot_item_menu(Surface::Guide, SlotItemKind::DesktopItem, true),
            ContextMenuKind::None
        );
    }

    #[test]
    fn labels_and_widgets_resolve_by_surface() {
        assert_eq!(
            resolve_slot_item_menu(Surface::FileGroup, SlotItemKind::FolderEntry, false),
            ContextMenuKind::FolderEntry
        );
        assert_eq!(
            resolve_slot_item_menu(Surface::Collection, SlotItemKind::FolderEntry, false),
            ContextMenuKind::None
        );
        assert_eq!(
            resolve_slot_item_menu(Surface::CollectionGroup, SlotItemKind::Widget, false),
            ContextMenuKind::Widget
        );
        assert_eq!(
            resolve_slot_item_menu(
                Surface::CollectionGroup,
                SlotItemKind::CollectionGroupLabel,
                false
            ),
            ContextMenuKind::CollectionGroupTab
        );
        assert_eq!(
            resolve_slot_item_menu(Surface::FileGroup, SlotItemKind::FileGroupLabel, false),
            ContextMenuKind::FileGroupSourceTab
        );
    }

    #[test]
    fn container_menu_matches_surface() {
        assert_eq!(
            resolve_container_menu(Surface::Desktop),
            ContextMenuKind::Background
        );
        assert_eq!(resolve_container_menu(Surface::Dock), ContextMenuKind::Dock);
        assert_eq!(
            resolve_container_menu(Surface::Guide),
            ContextMenuKind::Widget
        );
        assert_eq!(
            resolve_container_menu(Surface::External),
            ContextMenuKind::None
        );
        assert!(should_preserve_selection_on_right_click(true));
        assert!(should_restore_interaction_focus_after_menu(false));
        assert!(!should_restore_interaction_focus_after_menu(true));
    }
}
