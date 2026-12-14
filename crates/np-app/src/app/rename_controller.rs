//! Port of the legacy `src/app/rename_controller.h`.

pub fn rename_initial_selection_end(name: &str, is_directory: bool) -> i32 {
    if is_directory || name.is_empty() {
        return -1;
    }
    let units: Vec<u16> = name.encode_utf16().collect();
    let Some(dot) = units.iter().rposition(|&unit| unit == u16::from(b'.')) else {
        return -1;
    };
    if dot == 0 || dot + 1 >= units.len() {
        return -1;
    }
    dot as i32
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RenameTargetKind {
    #[default]
    None,
    DesktopItem,
    Widget,
    FolderEntry,
    DockFolderEntry,
}

/// Keeps rename targets mutually exclusive across every application surface.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RenameController {
    kind: RenameTargetKind,
    index: usize,
    owner_index: usize,
    quick_navigation_presentation: bool,
}

impl RenameController {
    pub const INVALID_INDEX: usize = usize::MAX;

    #[must_use]
    pub fn new() -> Self {
        Self {
            kind: RenameTargetKind::None,
            index: Self::INVALID_INDEX,
            owner_index: Self::INVALID_INDEX,
            quick_navigation_presentation: false,
        }
    }

    pub fn begin_desktop_item(&mut self, item_index: usize) {
        self.begin(RenameTargetKind::DesktopItem, item_index, Self::INVALID_INDEX);
    }

    pub fn begin_widget(&mut self, widget_index: usize) {
        self.begin(RenameTargetKind::Widget, widget_index, Self::INVALID_INDEX);
    }

    pub fn begin_folder_entry(&mut self, widget_index: usize, entry_index: usize) {
        self.begin(RenameTargetKind::FolderEntry, entry_index, widget_index);
    }

    pub fn begin_dock_folder_entry(&mut self, entry_index: usize) {
        self.begin(RenameTargetKind::DockFolderEntry, entry_index, Self::INVALID_INDEX);
    }

    pub fn set_quick_navigation_presentation(&mut self, value: bool) {
        self.quick_navigation_presentation = value && self.kind != RenameTargetKind::None;
    }

    pub fn reset(&mut self) {
        self.kind = RenameTargetKind::None;
        self.index = Self::INVALID_INDEX;
        self.owner_index = Self::INVALID_INDEX;
        self.quick_navigation_presentation = false;
    }

    #[must_use]
    pub fn kind(&self) -> RenameTargetKind {
        self.kind
    }

    #[must_use]
    pub fn index(&self) -> usize {
        self.index
    }

    #[must_use]
    pub fn owner_index(&self) -> usize {
        self.owner_index
    }

    #[must_use]
    pub fn is_active(&self) -> bool {
        self.kind != RenameTargetKind::None
    }

    #[must_use]
    pub fn is_desktop_item(&self) -> bool {
        self.kind == RenameTargetKind::DesktopItem
    }

    #[must_use]
    pub fn is_widget(&self) -> bool {
        self.kind == RenameTargetKind::Widget
    }

    #[must_use]
    pub fn is_folder_entry(&self) -> bool {
        matches!(
            self.kind,
            RenameTargetKind::FolderEntry | RenameTargetKind::DockFolderEntry
        )
    }

    #[must_use]
    pub fn is_dock_folder_entry(&self) -> bool {
        self.kind == RenameTargetKind::DockFolderEntry
    }

    #[must_use]
    pub fn is_quick_navigation_presentation(&self) -> bool {
        self.quick_navigation_presentation
    }

    #[must_use]
    pub fn blocks_scrolling(&self) -> bool {
        self.is_active()
    }

    fn begin(&mut self, kind: RenameTargetKind, index: usize, owner_index: usize) {
        self.kind = kind;
        self.index = index;
        self.owner_index = owner_index;
        self.quick_navigation_presentation = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_selection_skips_extension() {
        assert_eq!(rename_initial_selection_end("report.txt", false), 6);
        assert_eq!(rename_initial_selection_end("archive.tar.gz", false), 11);
        assert_eq!(rename_initial_selection_end(".hidden", false), -1);
        assert_eq!(rename_initial_selection_end("trailing.", false), -1);
        assert_eq!(rename_initial_selection_end("plain", false), -1);
        assert_eq!(rename_initial_selection_end("dir.name", true), -1);
        assert_eq!(rename_initial_selection_end("", false), -1);
    }

    #[test]
    fn rename_targets_and_presentation_flag() {
        let mut controller = RenameController::default();
        assert!(!controller.is_active());
        controller.begin_folder_entry(3, 7);
        assert!(controller.is_active());
        assert!(controller.is_folder_entry());
        assert!(!controller.is_dock_folder_entry());
        assert_eq!(controller.owner_index(), 3);
        assert_eq!(controller.index(), 7);
        assert!(controller.blocks_scrolling());
        controller.set_quick_navigation_presentation(true);
        assert!(controller.is_quick_navigation_presentation());
        controller.begin_dock_folder_entry(2);
        assert!(!controller.is_quick_navigation_presentation());
        assert!(controller.is_dock_folder_entry());
        assert_eq!(controller.owner_index(), RenameController::INVALID_INDEX);
        controller.set_quick_navigation_presentation(true);
        controller.reset();
        assert!(!controller.is_active());
        assert!(!controller.is_quick_navigation_presentation());
        controller.set_quick_navigation_presentation(true);
        assert!(!controller.is_quick_navigation_presentation());
    }
}
