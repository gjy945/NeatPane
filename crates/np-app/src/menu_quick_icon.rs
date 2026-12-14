//! Port of the legacy `src/menu_quick_icon.h`.

/// Two-tone vector icon used by the Windows 11 style top quick-action strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MenuQuickIcon {
    #[default]
    FontGlyph,
    Paste,
    NewItem,
    Refresh,
    Cut,
    Copy,
    Rename,
    Delete,
    Edit,
    Settings,
    Open,
}
