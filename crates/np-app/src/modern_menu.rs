//! Shared right-click menu types (early slice of legacy `src/modern_menu.h`).

/// Right-click menu appearance, independent of widget themes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum Appearance {
    /// Choose from the Windows app/menu theme and system version.
    #[default]
    FollowSystem = 0,
    SystemLightBlur = 1,
    SystemDarkBlur = 2,
    OpaqueLight = 3,
    OpaqueDark = 4,
}

impl Appearance {
    /// Maps the persisted integer value; unknown values fall back to `FollowSystem`.
    #[must_use]
    pub const fn from_index(value: usize) -> Self {
        match value {
            1 => Self::SystemLightBlur,
            2 => Self::SystemDarkBlur,
            3 => Self::OpaqueLight,
            4 => Self::OpaqueDark,
            _ => Self::FollowSystem,
        }
    }

    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// Delay before a submenu opens, shared with the component preview.
pub const SUBMENU_OPEN_DELAY_MS: u32 = 480;
/// Delay before a submenu closes, shared with the component preview.
pub const SUBMENU_CLOSE_DELAY_MS: u32 = 420;
/// DIP overlap between a submenu and its parent panel.
pub const SUBMENU_OVERLAP_DIP: i32 = 3;
/// DIP padding between a submenu panel and the anchor item.
pub const SUBMENU_PANEL_PADDING_DIP: i32 = 5;
