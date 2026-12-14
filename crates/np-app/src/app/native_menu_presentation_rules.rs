//! Port of the legacy `src/app/native_menu_presentation_rules.h`.

/// Native Shell menus run their own modal message loop; presentation may flush
/// after an owner message unless a composition surface is inside draw.
pub const fn should_flush_after_owner_message(
    native_menu_active: bool,
    desktop_paint_in_progress: bool,
    quick_navigation_paint_in_progress: bool,
    floating_dock_paint_in_progress: bool,
) -> bool {
    native_menu_active
        && !desktop_paint_in_progress
        && !quick_navigation_paint_in_progress
        && !floating_dock_paint_in_progress
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flushes_only_when_no_paint_in_progress() {
        assert!(should_flush_after_owner_message(true, false, false, false));
        assert!(!should_flush_after_owner_message(true, true, false, false));
        assert!(!should_flush_after_owner_message(true, false, true, false));
        assert!(!should_flush_after_owner_message(true, false, false, true));
        assert!(!should_flush_after_owner_message(false, false, false, false));
    }
}
