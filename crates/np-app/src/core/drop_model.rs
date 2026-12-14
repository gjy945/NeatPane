//! Early slice of the legacy `src/core/drop_model.h` (drop action helpers).
//! Remaining payload/preview/landing types are ported together with the core
//! item/widget models.

/// `MK_SHIFT` from `winuser.h`.
pub const MK_SHIFT: i32 = 0x0004;
/// `MK_CONTROL` from `winuser.h`.
pub const MK_CONTROL: i32 = 0x0008;
/// `MK_ALT` from `winuser.h`.
pub const MK_ALT: i32 = 0x0020;

/// Drag-and-drop operation semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DropAction {
    #[default]
    Move,
    Copy,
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
