//! Port of the legacy `src/widgets/guide_widget_rules.h`.

/// Guide only stays as an empty-page placeholder when nothing else is visible.
pub fn should_remove(
    has_visible_desktop_item: bool,
    has_standalone_non_guide_widget: bool,
) -> bool {
    has_visible_desktop_item || has_standalone_non_guide_widget
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guide_removed_when_other_content_exists() {
        assert!(!should_remove(false, false));
        assert!(should_remove(true, false));
        assert!(should_remove(false, true));
    }
}
