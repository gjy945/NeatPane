//! Port of the legacy `src/dock_settings_rules.h`.

/// Running applications and hover previews are unconditional Dock features.
pub fn normalize_always_enabled_features(
    show_running_apps: &mut bool,
    show_window_previews: &mut bool,
) {
    *show_running_apps = true;
    *show_window_previews = true;
}

#[cfg(test)]
mod tests {
    use super::normalize_always_enabled_features;

    #[test]
    fn running_apps_and_previews_are_forced_on() {
        let mut running = false;
        let mut previews = false;
        normalize_always_enabled_features(&mut running, &mut previews);
        assert!(running);
        assert!(previews);
    }
}
