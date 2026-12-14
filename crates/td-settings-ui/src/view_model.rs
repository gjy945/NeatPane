use std::cell::RefCell;
use std::rc::Rc;

use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use td_core::{WallpaperAction, WallpaperPlaybackSettings, WallpaperRule};

use crate::{AppWindow, RuleRow};

/// Combo box order in the Slint UI: Keep, Pause, Stop, MuteOnly.
fn action_from_ui_index(index: i32) -> WallpaperAction {
    match index {
        1 => WallpaperAction::Pause,
        2 => WallpaperAction::Stop,
        3 => WallpaperAction::MuteOnly,
        _ => WallpaperAction::Keep,
    }
}

fn ui_index(action: WallpaperAction) -> i32 {
    match action {
        WallpaperAction::Keep => 0,
        WallpaperAction::Pause => 1,
        WallpaperAction::Stop => 2,
        WallpaperAction::MuteOnly => 3,
    }
}

fn rule_title(rule: WallpaperRule) -> &'static str {
    match rule {
        WallpaperRule::ForegroundWindow => "前台窗口",
        WallpaperRule::Maximized => "窗口最大化",
        WallpaperRule::Fullscreen => "窗口全屏",
        WallpaperRule::OtherAudio => "其他程序播放音频",
        WallpaperRule::Suspend => "系统休眠",
        WallpaperRule::ScreenSaver => "屏幕保护",
        WallpaperRule::OnBattery => "使用电池",
        WallpaperRule::BatterySaver => "节电模式",
    }
}

fn rule_rows(settings: &WallpaperPlaybackSettings) -> Vec<RuleRow> {
    WallpaperRule::ALL
        .iter()
        .map(|rule| {
            let policy = settings.rules.policy(*rule);
            RuleRow {
                key: SharedString::from(rule.key()),
                title: SharedString::from(rule_title(*rule)),
                action: ui_index(policy.action),
                enabled: policy.enabled,
                triggered: false,
            }
        })
        .collect()
}

/// Owns settings state and creates the Slint window only while it is open.
pub struct SettingsWindow {
    window: Option<AppWindow>,
    settings: Rc<RefCell<WallpaperPlaybackSettings>>,
}

impl SettingsWindow {
    /// Creates the view model without creating any window.
    #[must_use]
    pub fn new() -> Self {
        Self::with_settings(WallpaperPlaybackSettings::default())
    }

    /// Creates the view model from persisted settings.
    #[must_use]
    pub fn with_settings(settings: WallpaperPlaybackSettings) -> Self {
        Self {
            window: None,
            settings: Rc::new(RefCell::new(settings)),
        }
    }

    /// Returns whether the Slint window currently exists.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.window.is_some()
    }

    /// Creates and shows the window on demand. Repeated calls are no-ops.
    pub fn open(&mut self) -> Result<(), slint::PlatformError> {
        if self.window.is_some() {
            return Ok(());
        }
        let ui = AppWindow::new()?;
        self.bind(&ui);
        ui.window().on_close_requested(|| {
            let _ = slint::quit_event_loop();
            slint::CloseRequestResponse::HideWindow
        });
        ui.show()?;
        self.window = Some(ui);
        Ok(())
    }

    /// Drops the Slint window and every callback it owns.
    pub fn close(&mut self) {
        self.window = None;
    }

    /// Returns a snapshot of the current settings.
    #[must_use]
    pub fn settings(&self) -> WallpaperPlaybackSettings {
        self.settings.borrow().clone()
    }

    fn bind(&self, ui: &AppWindow) {
        let initial = self.settings.borrow().clone();
        ui.set_volume(initial.volume);
        ui.set_muted(initial.muted);
        ui.set_grid_columns(6);
        ui.set_grid_rows(4);

        let rows_model = Rc::new(VecModel::from(rule_rows(&initial)));
        ui.set_rules(ModelRc::new(rows_model.clone()));

        let settings = self.settings.clone();
        ui.on_volume_changed(move |value| {
            settings.borrow_mut().set_volume(value);
        });

        let settings = self.settings.clone();
        ui.on_muted_changed(move |muted| {
            settings.borrow_mut().muted = muted;
        });

        let settings = self.settings.clone();
        let rows_for_action = rows_model.clone();
        ui.on_rule_action_changed(move |index, action| {
            let Some(rule) = WallpaperRule::ALL.get(index as usize).copied() else {
                return;
            };
            let action = action_from_ui_index(action);
            {
                let mut settings = settings.borrow_mut();
                let mut policy = settings.rules.policy(rule);
                policy.action = action;
                settings.rules.set_policy(rule, policy);
            }
            if let Some(mut row) = rows_for_action.row_data(index as usize) {
                row.action = ui_index(action);
                rows_for_action.set_row_data(index as usize, row);
            }
        });

        let settings = self.settings.clone();
        let rows_for_enabled = rows_model.clone();
        ui.on_rule_enabled_changed(move |index, enabled| {
            let Some(rule) = WallpaperRule::ALL.get(index as usize).copied() else {
                return;
            };
            {
                let mut settings = settings.borrow_mut();
                let mut policy = settings.rules.policy(rule);
                policy.enabled = enabled;
                settings.rules.set_policy(rule, policy);
            }
            if let Some(mut row) = rows_for_enabled.row_data(index as usize) {
                row.enabled = enabled;
                rows_for_enabled.set_row_data(index as usize, row);
            }
        });
    }
}

impl Default for SettingsWindow {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for SettingsWindow {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::{action_from_ui_index, ui_index};
    use td_core::WallpaperAction;

    #[test]
    fn combo_box_order_matches_the_ui() {
        assert_eq!(action_from_ui_index(0), WallpaperAction::Keep);
        assert_eq!(action_from_ui_index(1), WallpaperAction::Pause);
        assert_eq!(action_from_ui_index(2), WallpaperAction::Stop);
        assert_eq!(action_from_ui_index(3), WallpaperAction::MuteOnly);
        for action in [
            WallpaperAction::Keep,
            WallpaperAction::Pause,
            WallpaperAction::Stop,
            WallpaperAction::MuteOnly,
        ] {
            let index = ui_index(action);
            assert_eq!(action_from_ui_index(index), action);
        }
    }

    #[test]
    fn out_of_range_actions_fall_back_to_keep() {
        assert_eq!(action_from_ui_index(-1), WallpaperAction::Keep);
        assert_eq!(action_from_ui_index(99), WallpaperAction::Keep);
    }
}
