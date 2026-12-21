//! Pure media polling / promotion gate for the Dynamic Island.
//!
//! The UI thread feeds one SMTC observation per poll tick into [`MediaGate`]
//! and receives a [`MediaPlan`]: whether to enqueue a `Media` session, renew
//! an existing one, or ignore the sample (debounce / local toggle guard /
//! right-click dismissal / disabled). Keeping the state machine pure lets the
//! Idle -> Media promotion, re-promotion after right-click clear, mute
//! recovery and short play/pause bursts be unit tested without a window.

/// External play/pause readback must stay stable this long before it commits.
pub const MEDIA_STATE_DEBOUNCE_MS: u64 = 450;
/// A new track key must stay stable this long before promoting (coalesces
/// cross-source title/artist ping-pong).
pub const MEDIA_KEY_DEBOUNCE_MS: u64 = 500;
/// Local click guard after TogglePlayPause / NextTrack: OS readback inside
/// this window is ignored so the local flip is never bounced back.
pub const MEDIA_LOCAL_TOGGLE_GUARD_MS: u64 = 700;
/// Brief SMTC dropouts (track switch, app focus change) keep the media session
/// key alive for this long instead of immediately falling back to Idle.
pub const MEDIA_VANISH_GRACE_MS: u64 = 900;
/// Fallback title when SMTC reports a session without usable media properties.
pub const MEDIA_FALLBACK_TITLE: &str = "媒体播放";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MediaObservation<'a> {
    pub playing: bool,
    pub title: &'a str,
    pub artist: &'a str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaPromotion {
    pub key: String,
    pub title: String,
    pub detail: String,
    pub playing: bool,
    pub re_promote: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaPlan {
    /// Machine-readable decision (`promoted`, `same_key`, `key_debounce`,
    /// `missing_grace`, `vanished`).
    pub decision: &'static str,
    /// Why a sample was not promoted (`""`, `disabled`, `playing_debounce`,
    /// `toggle_guard`, `dismissed`, `key_debounce`).
    pub block: &'static str,
    pub promotion: Option<MediaPromotion>,
    /// Same key is already the active SMTC session, playback is active and not
    /// dismissed: the host may re-enqueue the Media event when no Media
    /// session is on screen (after expiry, mute recovery, right-click clear +
    /// replay).
    pub allow_re_promote: bool,
    /// The debounced local `playing` state changed this tick (needs repaint).
    pub playing_changed: bool,
    /// Playing media keeps an existing session alive.
    pub keep_alive: bool,
}

#[derive(Clone, Debug, Default)]
pub struct MediaGate {
    pub last_key: String,
    pub pending_key: String,
    pub pending_key_since_ms: u64,
    pub pending_playing: Option<(bool, u64)>,
    pub playing: bool,
    /// Raw playback state from the latest SMTC observation (not yet
    /// debounced). Re-promotion uses this so a pause right after right-click
    /// clear promotes as paused instead of flashing the stale playing state.
    pub last_observed_playing: bool,
    pub last_toggle_ms: u64,
    pub dismissed_key: String,
    pub dismissed_playing: bool,
    pub missing_since_ms: u64,
    last_title: String,
    last_detail: String,
    pub last_decision: &'static str,
    pub last_block: &'static str,
    pub promotions: u64,
    pub re_promotions: u64,
    pub toggle_guard_blocks: u64,
    pub dismissed_suppressions: u64,
}

fn clean_title(title: &str) -> String {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        MEDIA_FALLBACK_TITLE.to_string()
    } else {
        trimmed.to_string()
    }
}

fn media_detail(artist: &str, playing: bool) -> String {
    let artist = artist.trim();
    if !artist.is_empty() {
        artist.to_string()
    } else if playing {
        "正在播放".to_string()
    } else {
        "已暂停".to_string()
    }
}

impl MediaGate {
    /// Local user action (play/pause or next track). Starts the local guard;
    /// `set_playing` optionally flips the local playback state immediately.
    pub fn note_local_toggle(&mut self, now_ms: u64, set_playing: Option<bool>) {
        self.last_toggle_ms = now_ms;
        if let Some(playing) = set_playing {
            self.playing = playing;
        }
        self.pending_playing = None;
    }

    /// Marks the currently displayed media session as dismissed by right
    /// click. Replays of the same key are suppressed only while the observed
    /// playback state stays identical (a pause or a key change clears it).
    pub fn on_dismissed(&mut self) {
        if !self.last_key.is_empty() {
            self.dismissed_key = self.last_key.clone();
            self.dismissed_playing = self.playing;
        }
    }

    /// Promotes a same-key session that was previously dismissed/expired but
    /// is playing again. Returns `None` when there is no active key.
    pub fn re_promotion(&mut self) -> Option<MediaPromotion> {
        if self.last_key.is_empty() {
            return None;
        }
        self.re_promotions = self.re_promotions.saturating_add(1);
        Some(MediaPromotion {
            key: self.last_key.clone(),
            title: self.last_title.clone(),
            detail: self.last_detail.clone(),
            playing: self.last_observed_playing,
            re_promote: true,
        })
    }

    /// Observes one SMTC sample (or `None` when no session is available) at
    /// `now_ms`. `allowed` reflects settings: show_media && !mute && !hidden.
    pub fn observe(
        &mut self,
        now_ms: u64,
        observation: Option<MediaObservation<'_>>,
        allowed: bool,
    ) -> MediaPlan {
        let mut plan = MediaPlan::default();
        let Some(observation) = observation else {
            self.pending_playing = None;
            if self.last_key.is_empty() {
                plan.decision = "vanished";
                return self.finish(plan);
            } else if self.missing_since_ms == 0 {
                // Brief SMTC dropout: keep the session key during the grace
                // window so short track switches do not drop to Idle.
                self.missing_since_ms = now_ms.max(1);
                plan.decision = "missing_grace";
                return self.finish(plan);
            } else if now_ms.saturating_sub(self.missing_since_ms) < MEDIA_VANISH_GRACE_MS {
                plan.decision = "missing_grace";
                return self.finish(plan);
            }
            self.last_key.clear();
            self.pending_key.clear();
            self.pending_playing = None;
            self.dismissed_key.clear();
            self.missing_since_ms = 0;
            if self.playing {
                self.playing = false;
                plan.playing_changed = true;
            }
            plan.decision = "vanished";
            return self.finish(plan);
        };
        {
            self.missing_since_ms = 0;
            let title = clean_title(observation.title);
            let detail = media_detail(observation.artist, observation.playing);
            let key = format!("{}|{}", title, observation.artist.trim());
            let observed = observation.playing;
            self.last_observed_playing = observed;
            self.last_title = title.clone();
            self.last_detail = detail.clone();

            // 1) Play/pause local mirror: debounce external readback unless a
            // local click guard is active.
            let recent_toggle =
                now_ms.saturating_sub(self.last_toggle_ms) < MEDIA_LOCAL_TOGGLE_GUARD_MS;
            if observed == self.playing {
                self.pending_playing = None;
            } else if recent_toggle {
                self.pending_playing = None;
                self.toggle_guard_blocks = self.toggle_guard_blocks.saturating_add(1);
                plan.block = "toggle_guard";
            } else {
                match self.pending_playing {
                    Some((pending, since))
                        if pending == observed
                            && now_ms.saturating_sub(since) >= MEDIA_STATE_DEBOUNCE_MS =>
                    {
                        self.playing = observed;
                        self.pending_playing = None;
                        plan.playing_changed = true;
                    }
                    Some((pending, _)) if pending == observed => {
                        plan.block = "playing_debounce";
                    }
                    _ => {
                        self.pending_playing = Some((observed, now_ms));
                        plan.block = "playing_debounce";
                    }
                }
            }

            // 2) Right-click dismissal is cleared by a pause (observed state
            // differs from the state at dismissal) or by a different track.
            if !self.dismissed_key.is_empty()
                && (key != self.dismissed_key || observed != self.dismissed_playing)
            {
                self.dismissed_key.clear();
            }
            let dismissed = !self.dismissed_key.is_empty()
                && key == self.dismissed_key
                && observed == self.dismissed_playing;
            if dismissed {
                self.dismissed_suppressions = self.dismissed_suppressions.saturating_add(1);
            }

            // 3) Session key tracking (excludes `playing`).
            if key == self.last_key {
                self.pending_key.clear();
                plan.decision = "same_key";
                if !allowed {
                    plan.block = "disabled";
                    if dismissed {
                        plan.block = "dismissed";
                    }
                    return self.finish(plan);
                }
                if dismissed {
                    plan.block = "dismissed";
                    return self.finish(plan);
                }
                plan.keep_alive = observed && self.playing;
                // Re-promotion is allowed whenever the same session is active
                // and no dismissal holds it; the host still checks that no
                // Media event is currently displayed.
                plan.allow_re_promote = observed || self.playing;
                if plan.block.is_empty() && !plan.allow_re_promote {
                    plan.block = "paused";
                }
                return self.finish(plan);
            }

            let first_session = self.last_key.is_empty();
            let stable = if first_session {
                true
            } else if self.pending_key == key {
                now_ms.saturating_sub(self.pending_key_since_ms) >= MEDIA_KEY_DEBOUNCE_MS
            } else {
                self.pending_key = key.clone();
                self.pending_key_since_ms = now_ms;
                false
            };
            if !stable {
                plan.decision = "key_debounce";
                plan.block = "key_debounce";
                return self.finish(plan);
            }
            self.last_key = key.clone();
            self.pending_key.clear();
            self.pending_playing = None;
            self.missing_since_ms = 0;
            let playing_changed = self.playing != observed;
            self.playing = observed;
            plan.playing_changed = playing_changed;
            plan.decision = "promoted";
            if !allowed {
                plan.block = "disabled";
                return self.finish(plan);
            }
            if dismissed {
                plan.block = "dismissed";
                return self.finish(plan);
            }
            self.dismissed_key.clear();
            self.promotions = self.promotions.saturating_add(1);
            plan.promotion = Some(MediaPromotion {
                key,
                title,
                detail,
                playing: observed,
                re_promote: false,
            });
            self.finish(plan)
        }
    }

    fn finish(&mut self, mut plan: MediaPlan) -> MediaPlan {
        if plan.block == "disabled" {
            // Hosts may refine the reason from settings; keep decision intact.
        }
        self.last_decision = plan.decision;
        self.last_block = plan.block;
        plan.decision = self.last_decision;
        plan.block = self.last_block;
        plan
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs<'a>(playing: bool, title: &'a str, artist: &'a str) -> MediaObservation<'a> {
        MediaObservation {
            playing,
            title,
            artist,
        }
    }

    #[test]
    fn first_session_promotes_immediately_even_with_incomplete_metadata() {
        let mut gate = MediaGate::default();
        let plan = gate.observe(1000, Some(obs(true, "   ", "")), true);
        assert_eq!(plan.decision, "promoted");
        let promo = plan.promotion.expect("promotion");
        assert!(promo.playing);
        assert_eq!(promo.title, MEDIA_FALLBACK_TITLE);
        assert_eq!(promo.key, format!("{}|", MEDIA_FALLBACK_TITLE));
        assert_eq!(gate.last_key, promo.key);
        assert!(gate.playing);
        // Paused videos still promote so the resident capsule is shown.
        let mut paused_gate = MediaGate::default();
        let plan = paused_gate.observe(2000, Some(obs(false, "Video", "Author")), true);
        assert_eq!(plan.decision, "promoted");
        assert!(!plan.promotion.unwrap().playing);
    }

    #[test]
    fn local_toggle_guard_suppresses_readback_then_debounces() {
        let mut gate = MediaGate::default();
        gate.observe(1000, Some(obs(true, "Song", "Artist")), true);
        assert!(gate.playing);
        // User pauses locally: immediate local state + 700ms guard.
        gate.note_local_toggle(1200, Some(false));
        assert!(!gate.playing);
        // OS still reports playing inside the guard: ignored.
        let plan = gate.observe(1500, Some(obs(true, "Song", "Artist")), true);
        assert_eq!(plan.block, "toggle_guard");
        assert!(!gate.playing);
        assert!(!plan.playing_changed);
        // After the guard, external readback must stay stable for 450ms.
        let plan = gate.observe(1950, Some(obs(true, "Song", "Artist")), true);
        assert_eq!(plan.block, "playing_debounce");
        assert!(!gate.playing);
        let plan = gate.observe(2400, Some(obs(true, "Song", "Artist")), true);
        assert!(plan.playing_changed);
        assert!(gate.playing);
    }

    #[test]
    fn right_click_dismiss_clears_on_pause_or_track_change_not_stuck() {
        let mut gate = MediaGate::default();
        gate.observe(1000, Some(obs(true, "Song", "Artist")), true);
        gate.on_dismissed();
        // Still playing the same track: suppressed (no immediate re-promote).
        let plan = gate.observe(1200, Some(obs(true, "Song", "Artist")), true);
        assert_eq!(plan.decision, "same_key");
        assert_eq!(plan.block, "dismissed");
        assert!(!plan.allow_re_promote);
        // Pause clears the dismissal immediately; the same key can already
        // re-promote as paused (no stale playing flash), then playing again
        // re-promotes the same key.
        let plan = gate.observe(1700, Some(obs(false, "Song", "Artist")), true);
        assert!(plan.block != "dismissed");
        assert!(
            plan.allow_re_promote,
            "pause after clear must recover Media"
        );
        let promo = gate.re_promotion().expect("re-promote on pause");
        assert!(!promo.playing, "promoted state follows observed pause");
        let plan = gate.observe(2200, Some(obs(true, "Song", "Artist")), true);
        assert_eq!(plan.decision, "same_key");
        assert!(plan.allow_re_promote);
        let promo = gate.re_promotion().expect("re-promote");
        assert!(promo.re_promote);
        assert!(promo.playing);
        assert_eq!(promo.key, "Song|Artist");
        assert_eq!(gate.re_promotions, 2);
    }

    #[test]
    fn paused_dismiss_promotes_on_play_and_new_track_promotes_after_debounce() {
        let mut gate = MediaGate::default();
        gate.observe(1000, Some(obs(false, "Clip", "Author")), true);
        gate.on_dismissed();
        let plan = gate.observe(1200, Some(obs(false, "Clip", "Author")), true);
        assert!(plan.block == "dismissed" || plan.block == "paused");
        assert!(!plan.allow_re_promote);
        // Press play: state differs from dismissal -> allowed again.
        let plan = gate.observe(1700, Some(obs(true, "Clip", "Author")), true);
        assert_eq!(plan.decision, "same_key");
        assert!(plan.allow_re_promote);
        // Track switch needs 500ms stable key.
        let plan = gate.observe(2000, Some(obs(true, "Next", "Author")), true);
        assert_eq!(plan.decision, "key_debounce");
        let plan = gate.observe(2400, Some(obs(true, "Next", "Author")), true);
        assert_eq!(plan.decision, "key_debounce");
        let plan = gate.observe(2501, Some(obs(true, "Next", "Author")), true);
        assert_eq!(plan.decision, "promoted");
        assert_eq!(plan.promotion.unwrap().key, "Next|Author");
    }

    #[test]
    fn mute_or_hidden_recovery_repromotes_same_key() {
        let mut gate = MediaGate::default();
        // While muted the session is tracked but not promoted.
        let plan = gate.observe(1000, Some(obs(true, "Song", "Artist")), false);
        assert_eq!(plan.decision, "promoted");
        assert!(plan.promotion.is_none());
        assert_eq!(plan.block, "disabled");
        assert_eq!(gate.last_key, "Song|Artist");
        // Unmute: same key is allowed to re-promote without a new debounce.
        let plan = gate.observe(1500, Some(obs(true, "Song", "Artist")), true);
        assert_eq!(plan.decision, "same_key");
        assert!(plan.allow_re_promote);
        assert!(gate.re_promotion().is_some());
    }

    #[test]
    fn short_smtc_dropout_uses_grace_window() {
        let mut gate = MediaGate::default();
        gate.observe(1000, Some(obs(true, "Song", "Artist")), true);
        let plan = gate.observe(1400, None, true);
        assert_eq!(plan.decision, "missing_grace");
        assert!(!plan.playing_changed);
        assert_eq!(gate.last_key, "Song|Artist");
        // Back within grace: key unchanged, no new promotion needed.
        let plan = gate.observe(1800, Some(obs(true, "Song", "Artist")), true);
        assert_eq!(plan.decision, "same_key");
        assert!(plan.allow_re_promote);
        // A long absence after grace clears the key and local playback state.
        let _ = gate.observe(2400, None, true);
        let plan = gate.observe(3800, None, true);
        assert_eq!(plan.decision, "vanished");
        assert!(plan.playing_changed);
        assert!(!gate.playing);
        assert!(gate.last_key.is_empty());
        // Returning later promotes fresh (first session, no debounce).
        let plan = gate.observe(4000, Some(obs(true, "Song", "Artist")), true);
        assert_eq!(plan.decision, "promoted");
        assert!(plan.promotion.is_some());
    }

    #[test]
    fn key_ping_pong_before_debounce_is_discarded() {
        let mut gate = MediaGate::default();
        gate.observe(1000, Some(obs(true, "A", "x")), true);
        assert_eq!(
            gate.observe(1200, Some(obs(true, "B", "x")), true).decision,
            "key_debounce"
        );
        assert_eq!(
            gate.observe(1400, Some(obs(true, "C", "x")), true).decision,
            "key_debounce"
        );
        // B/C never stable, A reappears as the same key.
        let plan = gate.observe(1600, Some(obs(true, "A", "x")), true);
        assert_eq!(plan.decision, "same_key");
        assert!(plan.allow_re_promote);
        assert_eq!(gate.last_key, "A|x");
    }

    #[test]
    fn idle_to_media_promotion_and_right_click_replay_recovery_end_to_end() {
        use crate::island::model::{EventKind, IslandEvent, IslandModel, IslandPhase};
        let mut gate = MediaGate::default();
        let mut model = IslandModel::default();
        assert_eq!(model.phase(), IslandPhase::Idle);
        // Idle + playing media -> first session promotes immediately.
        let plan = gate.observe(1000, Some(obs(true, "Song", "Artist")), true);
        let promo = plan.promotion.expect("Idle -> Media promotion");
        model.enqueue(
            IslandEvent::new(EventKind::Media, promo.title, promo.detail).with_source_key("media"),
            1000,
        );
        assert_eq!(model.phase(), IslandPhase::Expanded);
        assert!(model.update(1000, 0.016, 380.0, false));
        model.arbitrate_collapse(1000, crate::island::model::CollapseReason::Manual);
        assert_eq!(model.phase(), IslandPhase::Resident);
        // Right click clears Media: gate records dismissal, model goes Idle.
        gate.on_dismissed();
        model.dismiss_current(1200);
        assert_eq!(model.phase(), IslandPhase::Idle);
        // Same playing state keeps it suppressed (no flicker back).
        let plan = gate.observe(1500, Some(obs(true, "Song", "Artist")), true);
        assert_eq!(plan.block, "dismissed");
        assert!(plan.promotion.is_none() && !plan.allow_re_promote);
        // Pause clears the dismissal; replaying (play) re-promotes the same
        // track without waiting for a new-key debounce or cooldown.
        let _ = gate.observe(1800, Some(obs(false, "Song", "Artist")), true);
        let plan = gate.observe(2100, Some(obs(true, "Song", "Artist")), true);
        assert!(plan.allow_re_promote, "replay must not stay locked in Idle");
        let promo = gate.re_promotion().expect("re-promote after replay");
        assert!(promo.re_promote);
        model.enqueue(
            IslandEvent::new(EventKind::Media, promo.title, promo.detail).with_source_key("media"),
            2100,
        );
        assert_ne!(model.phase(), IslandPhase::Idle);
        assert_eq!(gate.re_promotions, 1);
    }
}
