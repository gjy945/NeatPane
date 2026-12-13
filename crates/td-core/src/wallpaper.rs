//! Wallpaper playback rules and arbitration.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// One of the eight configurable playback rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum WallpaperRule {
    /// A non-desktop foreground window exists.
    ForegroundWindow,
    /// The foreground window is maximized.
    Maximized,
    /// The foreground window is fullscreen.
    Fullscreen,
    /// Another application is playing audio.
    OtherAudio,
    /// The system is suspended.
    Suspend,
    /// A screen saver is active.
    ScreenSaver,
    /// The device is running on battery.
    OnBattery,
    /// Battery saver is enabled.
    BatterySaver,
}

impl WallpaperRule {
    /// Every rule, in UI order.
    pub const ALL: [Self; 8] = [
        Self::ForegroundWindow,
        Self::Maximized,
        Self::Fullscreen,
        Self::OtherAudio,
        Self::Suspend,
        Self::ScreenSaver,
        Self::OnBattery,
        Self::BatterySaver,
    ];

    /// Stable key used by settings files and the UI bridge.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::ForegroundWindow => "foreground_window",
            Self::Maximized => "maximized",
            Self::Fullscreen => "fullscreen",
            Self::OtherAudio => "other_audio",
            Self::Suspend => "suspend",
            Self::ScreenSaver => "screen_saver",
            Self::OnBattery => "on_battery",
            Self::BatterySaver => "battery_saver",
        }
    }
}

/// Action applied when a rule triggers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WallpaperAction {
    /// Leave playback unchanged.
    Keep,
    /// Mute audio but keep video playing.
    MuteOnly,
    /// Pause playback and keep the frame.
    Pause,
    /// Stop playback and release the media session.
    Stop,
}

impl WallpaperAction {
    /// Arbitration priority. Higher wins.
    #[must_use]
    pub const fn priority(self) -> u8 {
        match self {
            Self::Keep => 0,
            Self::MuteOnly => 1,
            Self::Pause => 2,
            Self::Stop => 3,
        }
    }

    /// Stable key used by settings files and the UI bridge.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Keep => "keep",
            Self::MuteOnly => "mute_only",
            Self::Pause => "pause",
            Self::Stop => "stop",
        }
    }
}

/// Per-rule configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RulePolicy {
    /// Whether the rule participates in arbitration.
    pub enabled: bool,
    /// Action applied when the rule triggers.
    pub action: WallpaperAction,
}

impl RulePolicy {
    /// Creates a policy.
    #[must_use]
    pub const fn new(enabled: bool, action: WallpaperAction) -> Self {
        Self { enabled, action }
    }
}

impl Default for RulePolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            action: WallpaperAction::Keep,
        }
    }
}

/// All eight rule policies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WallpaperRules {
    /// Policies keyed by rule.
    pub policies: BTreeMap<WallpaperRule, RulePolicy>,
}

impl WallpaperRules {
    /// Creates the default policy set.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the policy for a rule, falling back to enabled/keep.
    #[must_use]
    pub fn policy(&self, rule: WallpaperRule) -> RulePolicy {
        self.policies.get(&rule).copied().unwrap_or_default()
    }

    /// Replaces the policy for a rule.
    pub fn set_policy(&mut self, rule: WallpaperRule, policy: RulePolicy) {
        self.policies.insert(rule, policy);
    }

    /// Arbitrates the strongest action for a system snapshot.
    ///
    /// Priority is `Stop > Pause > MuteOnly > Keep`. Every enabled, triggered
    /// rule is returned in `triggered`, including rules configured as `Keep`,
    /// so the settings UI can render their badges.
    #[must_use]
    pub fn arbitrate(&self, state: &SystemState) -> PlaybackDecision {
        let mut action = WallpaperAction::Keep;
        let mut triggered = Vec::new();
        for rule in WallpaperRule::ALL {
            let policy = self.policy(rule);
            if policy.enabled && state.is_triggered(rule) {
                triggered.push(rule);
                if policy.action.priority() > action.priority() {
                    action = policy.action;
                }
            }
        }
        PlaybackDecision { action, triggered }
    }
}

impl Default for WallpaperRules {
    fn default() -> Self {
        let mut policies = BTreeMap::new();
        for rule in WallpaperRule::ALL {
            let action = match rule {
                WallpaperRule::ForegroundWindow | WallpaperRule::Maximized => WallpaperAction::Keep,
                WallpaperRule::OtherAudio => WallpaperAction::Pause,
                WallpaperRule::Fullscreen
                | WallpaperRule::Suspend
                | WallpaperRule::ScreenSaver
                | WallpaperRule::OnBattery
                | WallpaperRule::BatterySaver => WallpaperAction::Stop,
            };
            policies.insert(rule, RulePolicy::new(true, action));
        }
        Self { policies }
    }
}

/// A snapshot of the system signals used by the eight rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SystemState {
    /// A non-desktop foreground window exists.
    pub foreground_window: bool,
    /// The foreground window is maximized.
    pub maximized: bool,
    /// The foreground window is fullscreen.
    pub fullscreen: bool,
    /// Another application is playing audio.
    pub other_audio: bool,
    /// The system is suspended.
    pub suspended: bool,
    /// A screen saver is active.
    pub screen_saver: bool,
    /// The device is running on battery.
    pub on_battery: bool,
    /// Battery saver is enabled.
    pub battery_saver: bool,
}

impl SystemState {
    /// Returns whether a rule is currently triggered.
    #[must_use]
    pub const fn is_triggered(&self, rule: WallpaperRule) -> bool {
        match rule {
            WallpaperRule::ForegroundWindow => self.foreground_window,
            WallpaperRule::Maximized => self.maximized,
            WallpaperRule::Fullscreen => self.fullscreen,
            WallpaperRule::OtherAudio => self.other_audio,
            WallpaperRule::Suspend => self.suspended,
            WallpaperRule::ScreenSaver => self.screen_saver,
            WallpaperRule::OnBattery => self.on_battery,
            WallpaperRule::BatterySaver => self.battery_saver,
        }
    }
}

/// Result of rule arbitration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaybackDecision {
    /// The strongest action.
    pub action: WallpaperAction,
    /// Every enabled rule that triggered, including `Keep` rules.
    pub triggered: Vec<WallpaperRule>,
}

impl PlaybackDecision {
    /// Returns whether video should keep rendering.
    #[must_use]
    pub const fn is_playing(&self) -> bool {
        matches!(
            self.action,
            WallpaperAction::Keep | WallpaperAction::MuteOnly
        )
    }

    /// Returns whether audio should be muted without pausing.
    #[must_use]
    pub const fn is_muted(&self) -> bool {
        matches!(self.action, WallpaperAction::MuteOnly)
    }

    /// Returns whether playback should be paused.
    #[must_use]
    pub const fn is_paused(&self) -> bool {
        matches!(self.action, WallpaperAction::Pause)
    }

    /// Returns whether the media session should be stopped.
    #[must_use]
    pub const fn is_stopped(&self) -> bool {
        matches!(self.action, WallpaperAction::Stop)
    }
}

/// Persisted wallpaper playback settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WallpaperPlaybackSettings {
    /// Volume in `[0, 1]`; defaults to 50% audible.
    pub volume: f32,
    /// Whether audio is muted.
    pub muted: bool,
    /// Frame-rate limit: 15, 24, 30, or 60.
    pub fps_limit: u32,
    /// Rule policies.
    pub rules: WallpaperRules,
}

impl Default for WallpaperPlaybackSettings {
    fn default() -> Self {
        Self {
            volume: 0.5,
            muted: false,
            fps_limit: 30,
            rules: WallpaperRules::default(),
        }
    }
}

impl WallpaperPlaybackSettings {
    /// Sets a clamped volume.
    pub fn set_volume(&mut self, volume: f32) {
        self.volume = clamp_volume(volume);
    }

    /// Sets a supported frame-rate limit, falling back to 30.
    pub fn set_fps_limit(&mut self, fps_limit: u32) {
        self.fps_limit = if is_supported_fps(fps_limit) {
            fps_limit
        } else {
            30
        };
    }
}

/// Clamps a volume to `[0, 1]`, mapping non-finite values to 50%.
#[must_use]
pub fn clamp_volume(volume: f32) -> f32 {
    if volume.is_finite() {
        volume.clamp(0.0, 1.0)
    } else {
        0.5
    }
}

/// Returns whether a frame-rate limit is supported.
#[must_use]
pub const fn is_supported_fps(fps: u32) -> bool {
    matches!(fps, 15 | 24 | 30 | 60)
}

#[cfg(test)]
mod tests {
    use super::{
        clamp_volume, RulePolicy, SystemState, WallpaperAction, WallpaperPlaybackSettings,
        WallpaperRule, WallpaperRules,
    };

    fn state_for(rule: WallpaperRule) -> SystemState {
        let mut state = SystemState::default();
        match rule {
            WallpaperRule::ForegroundWindow => state.foreground_window = true,
            WallpaperRule::Maximized => state.maximized = true,
            WallpaperRule::Fullscreen => state.fullscreen = true,
            WallpaperRule::OtherAudio => state.other_audio = true,
            WallpaperRule::Suspend => state.suspended = true,
            WallpaperRule::ScreenSaver => state.screen_saver = true,
            WallpaperRule::OnBattery => state.on_battery = true,
            WallpaperRule::BatterySaver => state.battery_saver = true,
        }
        state
    }

    #[test]
    fn every_rule_triggers_its_action() {
        for rule in WallpaperRule::ALL {
            let mut rules = WallpaperRules::default();
            rules.set_policy(rule, RulePolicy::new(true, WallpaperAction::Pause));
            let decision = rules.arbitrate(&state_for(rule));
            assert_eq!(decision.action, WallpaperAction::Pause);
            assert!(decision.triggered.contains(&rule));
        }
    }

    #[test]
    fn stop_wins_over_pause_and_mute_only() {
        let mut rules = WallpaperRules::default();
        rules.set_policy(
            WallpaperRule::ForegroundWindow,
            RulePolicy::new(true, WallpaperAction::Stop),
        );
        rules.set_policy(
            WallpaperRule::Fullscreen,
            RulePolicy::new(true, WallpaperAction::Pause),
        );
        rules.set_policy(
            WallpaperRule::OtherAudio,
            RulePolicy::new(true, WallpaperAction::MuteOnly),
        );
        let state = SystemState {
            foreground_window: true,
            fullscreen: true,
            other_audio: true,
            ..SystemState::default()
        };
        let decision = rules.arbitrate(&state);
        assert_eq!(decision.action, WallpaperAction::Stop);
        assert_eq!(decision.triggered.len(), 3);
    }

    #[test]
    fn pause_wins_over_mute_only() {
        let mut rules = WallpaperRules::default();
        rules.set_policy(
            WallpaperRule::ForegroundWindow,
            RulePolicy::new(true, WallpaperAction::Pause),
        );
        rules.set_policy(
            WallpaperRule::OtherAudio,
            RulePolicy::new(true, WallpaperAction::MuteOnly),
        );
        let state = SystemState {
            foreground_window: true,
            other_audio: true,
            ..SystemState::default()
        };
        assert_eq!(rules.arbitrate(&state).action, WallpaperAction::Pause);
    }

    #[test]
    fn mute_only_keeps_playing() {
        let mut rules = WallpaperRules::default();
        rules.set_policy(
            WallpaperRule::OtherAudio,
            RulePolicy::new(true, WallpaperAction::MuteOnly),
        );
        let decision = rules.arbitrate(&state_for(WallpaperRule::OtherAudio));
        assert_eq!(decision.action, WallpaperAction::MuteOnly);
        assert!(decision.is_playing());
        assert!(decision.is_muted());
        assert!(!decision.is_paused());
        assert!(!decision.is_stopped());
    }

    #[test]
    fn disabled_rules_are_ignored() {
        let mut rules = WallpaperRules::default();
        rules.set_policy(
            WallpaperRule::Fullscreen,
            RulePolicy::new(false, WallpaperAction::Stop),
        );
        let decision = rules.arbitrate(&state_for(WallpaperRule::Fullscreen));
        assert_eq!(decision.action, WallpaperAction::Keep);
        assert!(decision.triggered.is_empty());
    }

    #[test]
    fn keep_rules_are_reported_without_changing_action() {
        let mut rules = WallpaperRules::default();
        rules.set_policy(
            WallpaperRule::ForegroundWindow,
            RulePolicy::new(true, WallpaperAction::Keep),
        );
        let decision = rules.arbitrate(&state_for(WallpaperRule::ForegroundWindow));
        assert_eq!(decision.action, WallpaperAction::Keep);
        assert_eq!(decision.triggered, vec![WallpaperRule::ForegroundWindow]);
    }

    #[test]
    fn default_policies_match_the_legacy_baseline() {
        let rules = WallpaperRules::default();
        assert_eq!(
            rules.policy(WallpaperRule::ForegroundWindow).action,
            WallpaperAction::Keep
        );
        assert_eq!(
            rules.policy(WallpaperRule::Maximized).action,
            WallpaperAction::Keep
        );
        assert_eq!(
            rules.policy(WallpaperRule::Fullscreen).action,
            WallpaperAction::Stop
        );
        assert_eq!(
            rules.policy(WallpaperRule::OtherAudio).action,
            WallpaperAction::Pause
        );
        for rule in [
            WallpaperRule::Suspend,
            WallpaperRule::ScreenSaver,
            WallpaperRule::OnBattery,
            WallpaperRule::BatterySaver,
        ] {
            assert_eq!(rules.policy(rule).action, WallpaperAction::Stop);
        }
    }

    #[test]
    fn settings_default_to_half_volume_and_unmuted() {
        let settings = WallpaperPlaybackSettings::default();
        assert!((settings.volume - 0.5).abs() < f32::EPSILON);
        assert!(!settings.muted);
        assert_eq!(settings.fps_limit, 30);
    }

    #[test]
    fn volume_is_clamped_and_nan_falls_back() {
        assert!((clamp_volume(-1.0) - 0.0).abs() < f32::EPSILON);
        assert!((clamp_volume(2.0) - 1.0).abs() < f32::EPSILON);
        assert!((clamp_volume(f32::NAN) - 0.5).abs() < f32::EPSILON);
    }

    #[test]
    fn unsupported_fps_falls_back_to_thirty() {
        let mut settings = WallpaperPlaybackSettings::default();
        settings.set_fps_limit(144);
        assert_eq!(settings.fps_limit, 30);
        settings.set_fps_limit(60);
        assert_eq!(settings.fps_limit, 60);
    }
}
