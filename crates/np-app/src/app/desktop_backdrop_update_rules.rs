//! Port of the legacy `src/app/desktop_backdrop_update_rules.h`.

use windows::Win32::Foundation::RECT;

pub fn covers_client_area(update_rect: Option<&RECT>, client_rect: &RECT) -> bool {
    let Some(update_rect) = update_rect else {
        return true;
    };
    update_rect.left <= client_rect.left
        && update_rect.top <= client_rect.top
        && update_rect.right >= client_rect.right
        && update_rect.bottom >= client_rect.bottom
}

pub fn should_collect_all_panels(
    force_complete_collection: bool,
    drag_session_active: bool,
    widget_preview_active: bool,
    desktop_marquee_active: bool,
    update_rect: Option<&RECT>,
    client_rect: &RECT,
) -> bool {
    force_complete_collection
        || (!drag_session_active
            && !widget_preview_active
            && !desktop_marquee_active
            && covers_client_area(update_rect, client_rect))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn covers_client_area_checks_all_edges() {
        let client = rect(10, 20, 100, 200);
        assert!(covers_client_area(None, &client));
        assert!(covers_client_area(Some(&rect(0, 0, 200, 300)), &client));
        assert!(!covers_client_area(Some(&rect(11, 20, 100, 200)), &client));
        assert!(!covers_client_area(Some(&rect(10, 20, 99, 200)), &client));
    }

    #[test]
    fn collect_all_panels_respects_active_interactions() {
        let client = rect(0, 0, 100, 100);
        assert!(should_collect_all_panels(
            true, true, true, true, None, &client
        ));
        assert!(should_collect_all_panels(
            false, false, false, false, None, &client
        ));
        assert!(!should_collect_all_panels(
            false, true, false, false, None, &client
        ));
        assert!(!should_collect_all_panels(
            false, false, true, false, None, &client
        ));
        assert!(!should_collect_all_panels(
            false, false, false, true, None, &client
        ));
        assert!(!should_collect_all_panels(
            false,
            false,
            false,
            false,
            Some(&rect(5, 0, 100, 100)),
            &client
        ));
    }
}
