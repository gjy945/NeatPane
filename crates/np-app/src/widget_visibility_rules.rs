//! Port of the legacy `src/widget_visibility_rules.h`.

/// Whether a widget should be rendered this frame.
#[must_use]
pub const fn should_render_widget(
    show_on_hover_only: bool,
    item_drag_active: bool,
    external_drag_active: bool,
    widget_move_active: bool,
    widget_selected: bool,
    interaction_retained: bool,
    pointer_inside: bool,
) -> bool {
    !show_on_hover_only
        || item_drag_active
        || external_drag_active
        || widget_move_active
        || widget_selected
        || interaction_retained
        || pointer_inside
}

#[cfg(test)]
mod tests {
    use super::should_render_widget;

    #[test]
    fn always_visible_widgets_render() {
        assert!(should_render_widget(
            false, false, false, false, false, false, false
        ));
    }

    #[test]
    fn hover_only_widgets_need_a_reason() {
        assert!(!should_render_widget(
            true, false, false, false, false, false, false
        ));
        assert!(should_render_widget(
            true, true, false, false, false, false, false
        ));
        assert!(should_render_widget(
            true, false, false, false, false, false, true
        ));
        assert!(should_render_widget(
            true, false, false, false, true, false, false
        ));
    }
}
