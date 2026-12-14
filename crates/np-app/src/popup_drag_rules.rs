//! Port of the legacy `src/popup_drag_rules.h`.

use windows::Win32::Foundation::RECT;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DropPreviewLayer {
    #[default]
    Background,
    Popup,
}

/// Keeps non-popup hit feedback below a foreground popup.
#[must_use]
pub const fn resolve_drop_preview_layer(popup_target: bool) -> DropPreviewLayer {
    if popup_target {
        DropPreviewLayer::Popup
    } else {
        DropPreviewLayer::Background
    }
}

/// Uses the same forgiving icon-sized activation area for every popup host.
#[must_use]
pub const fn handoff_activation_bounds(icon_bounds: RECT) -> RECT {
    RECT {
        left: icon_bounds.left - 4,
        top: icon_bounds.top - 2,
        right: icon_bounds.right + 4,
        bottom: icon_bounds.bottom + 4,
    }
}

/// Selected source items must remain sortable instead of targeting themselves.
#[must_use]
pub const fn can_handoff_to_item(item_available: bool, item_selected: bool) -> bool {
    item_available && !item_selected
}

/// Popup handoff activation may be icon-sized, but its feedback is cell-sized.
#[must_use]
pub const fn handoff_indicator_bounds(item_bounds: RECT) -> RECT {
    item_bounds
}

/// Expands the insertion clip horizontally into the popup gutter.
#[must_use]
pub const fn expand_insertion_clip_horizontally(
    mut content: RECT,
    popup: RECT,
    gutter: i32,
) -> RECT {
    let gutter = if gutter < 0 { 0 } else { gutter };
    let expanded_left = content.left - gutter;
    content.left = if expanded_left < popup.left {
        popup.left
    } else {
        expanded_left
    };
    let expanded_right = content.right + gutter;
    content.right = if expanded_right > popup.right {
        popup.right
    } else {
        expanded_right
    };
    content
}

#[cfg(test)]
mod tests {
    use super::{
        can_handoff_to_item, expand_insertion_clip_horizontally, handoff_activation_bounds,
        resolve_drop_preview_layer, DropPreviewLayer,
    };
    use windows::Win32::Foundation::RECT;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn preview_layer_follows_the_target() {
        assert_eq!(
            resolve_drop_preview_layer(true),
            DropPreviewLayer::Popup
        );
        assert_eq!(
            resolve_drop_preview_layer(false),
            DropPreviewLayer::Background
        );
    }

    #[test]
    fn activation_bounds_expand_asymmetrically() {
        assert_eq!(
            handoff_activation_bounds(rect(10, 20, 30, 40)),
            rect(6, 18, 34, 44)
        );
    }

    #[test]
    fn selected_items_cannot_handoff_to_themselves() {
        assert!(can_handoff_to_item(true, false));
        assert!(!can_handoff_to_item(true, true));
        assert!(!can_handoff_to_item(false, false));
    }

    #[test]
    fn insertion_clip_expands_only_into_the_gutter() {
        let content = rect(10, 0, 90, 100);
        let popup = rect(0, 0, 100, 100);
        assert_eq!(
            expand_insertion_clip_horizontally(content, popup, 8),
            rect(2, 0, 98, 100)
        );
        assert_eq!(
            expand_insertion_clip_horizontally(content, popup, 50),
            rect(0, 0, 100, 100)
        );
    }
}
