//! Port of the legacy `src/dock_drop_rules.h`.

use windows::Win32::System::Ole::{
    DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE,
};

use crate::core::drop_model::DropAction;

/// External resources pinned to Dock use a managed-desktop shortcut.
#[must_use]
pub const fn external_mapping_action() -> DropAction {
    DropAction::Link
}

/// Prefers the native link cursor, falling back to copy; move-only is rejected.
#[must_use]
pub fn choose_external_mapping_effect(allowed: u32) -> u32 {
    let available = allowed & (DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0 | DROPEFFECT_LINK.0);
    if available & DROPEFFECT_LINK.0 != 0 {
        return DROPEFFECT_LINK.0;
    }
    if available & DROPEFFECT_COPY.0 != 0 {
        return DROPEFFECT_COPY.0;
    }
    DROPEFFECT_NONE.0
}

/// Fixed-placement sources ignore sortable insertion indices.
#[must_use]
pub const fn should_draw_sortable_insertion_indicator(fixed_placement_source: bool) -> bool {
    !fixed_placement_source
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapping_action_is_link() {
        assert_eq!(external_mapping_action(), DropAction::Link);
    }

    #[test]
    fn effect_prefers_link_then_copy() {
        assert_eq!(
            choose_external_mapping_effect(DROPEFFECT_LINK.0 | DROPEFFECT_COPY.0),
            DROPEFFECT_LINK.0
        );
        assert_eq!(
            choose_external_mapping_effect(DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0),
            DROPEFFECT_COPY.0
        );
        assert_eq!(
            choose_external_mapping_effect(DROPEFFECT_MOVE.0),
            DROPEFFECT_NONE.0
        );
        assert_eq!(
            choose_external_mapping_effect(DROPEFFECT_NONE.0),
            DROPEFFECT_NONE.0
        );
    }

    #[test]
    fn insertion_indicator_hidden_for_fixed_sources() {
        assert!(!should_draw_sortable_insertion_indicator(true));
        assert!(should_draw_sortable_insertion_indicator(false));
    }
}
