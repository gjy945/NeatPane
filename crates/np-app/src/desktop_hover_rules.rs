//! Port of the legacy `src/desktop_hover_rules.h`.

/// Whether `capture_window` is the desktop or floating-dock window.
pub fn owns_interaction_capture<T: PartialEq + Default>(
    capture_window: T,
    desktop_window: T,
    floating_dock_window: T,
) -> bool {
    let null = T::default();
    capture_window != null
        && (capture_window == desktop_window || capture_window == floating_dock_window)
}

/// Whether passive hover can be cleared.
#[must_use]
pub const fn can_clear_passive_hover(
    owns_interaction_capture: bool,
    mouse_down: bool,
    drag_active: bool,
    widget_interaction_active: bool,
) -> bool {
    !owns_interaction_capture && !mouse_down && !drag_active && !widget_interaction_active
}

/// Whether the hover surface must be presented synchronously.
#[must_use]
pub const fn should_present_synchronously(
    hover_target_changed: bool,
    continuous_pointer_surface: bool,
) -> bool {
    hover_target_changed || continuous_pointer_surface
}

#[cfg(test)]
mod tests {
    use super::{can_clear_passive_hover, owns_interaction_capture, should_present_synchronously};

    #[test]
    fn capture_is_owned_only_by_desktop_or_floating_dock() {
        assert!(owns_interaction_capture(10usize, 10, 20));
        assert!(owns_interaction_capture(20usize, 10, 20));
        assert!(!owns_interaction_capture(30usize, 10, 20));
        assert!(!owns_interaction_capture(0usize, 0, 20));
    }

    #[test]
    fn passive_hover_requires_a_quiet_pointer() {
        assert!(can_clear_passive_hover(false, false, false, false));
        assert!(!can_clear_passive_hover(true, false, false, false));
        assert!(!can_clear_passive_hover(false, true, false, false));
        assert!(!can_clear_passive_hover(false, false, true, false));
        assert!(!can_clear_passive_hover(false, false, false, true));
    }

    #[test]
    fn synchronous_presentation_has_two_triggers() {
        assert!(should_present_synchronously(true, false));
        assert!(should_present_synchronously(false, true));
        assert!(!should_present_synchronously(false, false));
    }
}
