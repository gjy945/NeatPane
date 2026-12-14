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
