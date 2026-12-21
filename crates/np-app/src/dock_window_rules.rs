//! Port of the legacy `src/dock_window_rules.h`.

use windows::Win32::UI::WindowsAndMessaging::{
    SW_RESTORE, SW_SHOWMAXIMIZED, WPF_RESTORETOMAXIMIZED, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockClickAction {
    None,
    Launch,
    Activate,
    Minimize,
    Restore,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockWindowIconSource {
    None,
    AppUserModel,
    Executable,
    Window,
    GenericExecutable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockWindowActivationObservationAction {
    Stop,
    WaitForRestore,
    Activate,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DockRunningIndicatorColor {
    pub red: f32,
    pub green: f32,
    pub blue: f32,
    pub alpha: f32,
}

pub const fn resolve_dock_running_indicator_color(
    dark_text: bool,
    foreground: bool,
    minimized: bool,
) -> DockRunningIndicatorColor {
    if dark_text {
        if foreground {
            DockRunningIndicatorColor {
                red: 0.14,
                green: 0.16,
                blue: 0.22,
                alpha: 1.0,
            }
        } else {
            DockRunningIndicatorColor {
                red: 0.24,
                green: 0.26,
                blue: 0.32,
                alpha: if minimized { 0.82 } else { 0.90 },
            }
        }
    } else if foreground {
        DockRunningIndicatorColor {
            red: 0.12,
            green: 0.56,
            blue: 1.0,
            alpha: 1.0,
        }
    } else {
        DockRunningIndicatorColor {
            red: 0.28,
            green: 0.64,
            blue: 1.0,
            alpha: if minimized { 0.82 } else { 0.90 },
        }
    }
}

pub const fn resolve_dock_window_icon_source(
    app_user_model_icon_available: bool,
    executable_icon_available: bool,
    executable_icon_is_generic: bool,
    window_icon_available: bool,
) -> DockWindowIconSource {
    if app_user_model_icon_available {
        return DockWindowIconSource::AppUserModel;
    }
    if executable_icon_available && !executable_icon_is_generic {
        return DockWindowIconSource::Executable;
    }
    if window_icon_available {
        return DockWindowIconSource::Window;
    }
    if executable_icon_available {
        return DockWindowIconSource::GenericExecutable;
    }
    DockWindowIconSource::None
}

pub const fn resolve_dock_click_action(
    running: bool,
    minimized: bool,
    foreground: bool,
) -> DockClickAction {
    if !running {
        return DockClickAction::Launch;
    }
    if minimized {
        return DockClickAction::Restore;
    }
    if foreground {
        return DockClickAction::Minimize;
    }
    DockClickAction::Activate
}

pub const fn resolve_dock_window_preview_click_action(
    minimized: bool,
    window_foreground: bool,
) -> DockClickAction {
    if minimized {
        return DockClickAction::Restore;
    }
    if window_foreground {
        return DockClickAction::Minimize;
    }
    DockClickAction::Activate
}

pub const fn should_suppress_dock_window_command(close_pending: bool) -> bool {
    close_pending
}

pub const fn should_suppress_dock_click_release(
    pressed_entry_index: usize,
    suppressed_entry_index: usize,
) -> bool {
    pressed_entry_index != usize::MAX && pressed_entry_index == suppressed_entry_index
}

pub const fn should_dispatch_dock_double_click_press(special_double_click_handled: bool) -> bool {
    !special_double_click_handled
}

pub const fn needs_dock_minimize_system_command_fallback(show_window_accepted: bool) -> bool {
    !show_window_accepted
}

pub const fn needs_dock_close_system_command_fallback(close_message_accepted: bool) -> bool {
    !close_message_accepted
}

pub const fn needs_dock_restore_request_fallback(
    was_minimized: bool,
    show_window_accepted: bool,
) -> bool {
    was_minimized && !show_window_accepted
}

pub const fn should_switch_dock_window_after_show(
    was_minimized: bool,
    restore_completed: bool,
) -> bool {
    !was_minimized || restore_completed
}

pub const fn is_dock_window_activation_popup_eligible(
    valid: bool,
    visible: bool,
    iconic: bool,
    no_activate: bool,
) -> bool {
    valid && visible && !iconic && !no_activate
}

pub fn should_retry_dock_window_foreground_activation(
    foreground_matched: bool,
    synchronous_activation_safe: bool,
) -> bool {
    !foreground_matched && synchronous_activation_safe
}

pub const fn is_dock_window_synchronous_activation_safe(
    root_window_safe: bool,
    activation_window_safe: bool,
) -> bool {
    root_window_safe && activation_window_safe
}

pub const fn resolve_dock_window_activation_observation_action(
    window_valid: bool,
    close_pending: bool,
    root_window_safe: bool,
    awaiting_restore: bool,
    iconic: bool,
    foreground_matched: bool,
    activation_retry_expired: bool,
) -> DockWindowActivationObservationAction {
    if !window_valid || close_pending || !root_window_safe || foreground_matched {
        return DockWindowActivationObservationAction::Stop;
    }
    if iconic {
        return if awaiting_restore {
            DockWindowActivationObservationAction::WaitForRestore
        } else {
            DockWindowActivationObservationAction::Stop
        };
    }
    if activation_retry_expired {
        DockWindowActivationObservationAction::Stop
    } else {
        DockWindowActivationObservationAction::Activate
    }
}

pub const fn requires_floating_dock_minimize_capture_isolation(
    floating_dock_visible: bool,
    action: DockClickAction,
) -> bool {
    floating_dock_visible && matches!(action, DockClickAction::Minimize)
}

pub const fn should_restore_dock_window_maximized(
    placement_flags: u32,
    placement_show_command: i32,
) -> bool {
    (placement_flags & WPF_RESTORETOMAXIMIZED.0) != 0
        || placement_show_command == SW_SHOWMAXIMIZED.0
}

pub const fn resolve_dock_restore_show_command(
    placement_flags: u32,
    placement_show_command: i32,
) -> i32 {
    if should_restore_dock_window_maximized(placement_flags, placement_show_command) {
        SW_SHOWMAXIMIZED.0
    } else {
        SW_RESTORE.0
    }
}

pub const fn is_task_window_style_eligible(extended_style: isize, has_owner: bool) -> bool {
    if (extended_style as u32 & WS_EX_APPWINDOW.0) != 0 {
        return true;
    }
    ((extended_style as u32) & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0)) == 0 && !has_owner
}

pub const fn should_animate_dock_window_restore(
    minimized: bool,
    transition_available: bool,
    anchor_available: bool,
) -> bool {
    minimized && transition_available && anchor_available
}

pub const fn should_follow_dock_preview_anchor(
    preview_visible: bool,
    identity_matched: bool,
    anchor_changed: bool,
) -> bool {
    preview_visible && identity_matched && anchor_changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indicator_colors_match_palette() {
        assert_eq!(
            resolve_dock_running_indicator_color(false, true, false),
            DockRunningIndicatorColor {
                red: 0.12,
                green: 0.56,
                blue: 1.0,
                alpha: 1.0
            }
        );
        assert_eq!(
            resolve_dock_running_indicator_color(false, false, true).alpha,
            0.82
        );
        assert_eq!(
            resolve_dock_running_indicator_color(true, true, true),
            DockRunningIndicatorColor {
                red: 0.14,
                green: 0.16,
                blue: 0.22,
                alpha: 1.0
            }
        );
        assert_eq!(
            resolve_dock_running_indicator_color(true, false, false).alpha,
            0.90
        );
    }

    #[test]
    fn icon_source_priority() {
        use DockWindowIconSource::*;
        assert_eq!(
            resolve_dock_window_icon_source(true, true, true, true),
            AppUserModel
        );
        assert_eq!(
            resolve_dock_window_icon_source(false, true, false, true),
            Executable
        );
        assert_eq!(
            resolve_dock_window_icon_source(false, true, true, true),
            Window
        );
        assert_eq!(
            resolve_dock_window_icon_source(false, true, true, false),
            GenericExecutable
        );
        assert_eq!(
            resolve_dock_window_icon_source(false, false, false, false),
            None
        );
    }

    #[test]
    fn click_actions_and_suppression() {
        use DockClickAction::*;
        assert_eq!(resolve_dock_click_action(false, false, false), Launch);
        assert_eq!(resolve_dock_click_action(true, true, false), Restore);
        assert_eq!(resolve_dock_click_action(true, false, true), Minimize);
        assert_eq!(resolve_dock_click_action(true, false, false), Activate);
        assert_eq!(
            resolve_dock_window_preview_click_action(true, true),
            Restore
        );
        assert_eq!(
            resolve_dock_window_preview_click_action(false, true),
            Minimize
        );
        assert_eq!(
            resolve_dock_window_preview_click_action(false, false),
            Activate
        );
        assert!(should_suppress_dock_window_command(true));
        assert!(!should_suppress_dock_click_release(usize::MAX, usize::MAX));
        assert!(should_suppress_dock_click_release(3, 3));
        assert!(should_dispatch_dock_double_click_press(false));
        assert!(!should_dispatch_dock_double_click_press(true));
    }

    #[test]
    fn fallback_and_activation_rules() {
        use DockWindowActivationObservationAction::*;
        assert!(needs_dock_minimize_system_command_fallback(false));
        assert!(needs_dock_close_system_command_fallback(false));
        assert!(needs_dock_restore_request_fallback(true, false));
        assert!(!needs_dock_restore_request_fallback(false, false));
        assert!(should_switch_dock_window_after_show(true, true));
        assert!(!should_switch_dock_window_after_show(true, false));
        assert!(is_dock_window_activation_popup_eligible(
            true, true, false, false
        ));
        assert!(should_retry_dock_window_foreground_activation(false, true));
        assert!(is_dock_window_synchronous_activation_safe(true, true));
        assert_eq!(
            resolve_dock_window_activation_observation_action(
                true, false, true, true, true, false, false
            ),
            WaitForRestore
        );
        assert_eq!(
            resolve_dock_window_activation_observation_action(
                true, false, true, true, false, false, false
            ),
            Activate
        );
        assert_eq!(
            resolve_dock_window_activation_observation_action(
                true, false, true, true, false, false, true
            ),
            Stop
        );
        assert_eq!(
            resolve_dock_window_activation_observation_action(
                true, false, true, false, true, false, false
            ),
            Stop
        );
    }

    #[test]
    fn restore_placement_and_style_rules() {
        assert!(should_restore_dock_window_maximized(
            WPF_RESTORETOMAXIMIZED.0,
            0
        ));
        assert!(should_restore_dock_window_maximized(0, SW_SHOWMAXIMIZED.0));
        assert_eq!(
            resolve_dock_restore_show_command(WPF_RESTORETOMAXIMIZED.0, 0),
            SW_SHOWMAXIMIZED.0
        );
        assert_eq!(resolve_dock_restore_show_command(0, 0), SW_RESTORE.0);
        assert!(is_task_window_style_eligible(
            WS_EX_APPWINDOW.0 as isize,
            true
        ));
        assert!(!is_task_window_style_eligible(
            WS_EX_TOOLWINDOW.0 as isize,
            false
        ));
        assert!(!is_task_window_style_eligible(
            WS_EX_NOACTIVATE.0 as isize,
            false
        ));
        assert!(!is_task_window_style_eligible(0, true));
        assert!(is_task_window_style_eligible(0, false));
    }

    #[test]
    fn isolation_and_preview_follow_rules() {
        assert!(requires_floating_dock_minimize_capture_isolation(
            true,
            DockClickAction::Minimize
        ));
        assert!(!requires_floating_dock_minimize_capture_isolation(
            false,
            DockClickAction::Minimize
        ));
        assert!(should_animate_dock_window_restore(true, true, true));
        assert!(should_follow_dock_preview_anchor(true, true, true));
        assert!(!should_follow_dock_preview_anchor(true, true, false));
    }
}
