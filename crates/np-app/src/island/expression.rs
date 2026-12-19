//! Eye-driven expression state machine for the Dynamic Island.
//!
//! The island shell always shows an anthropomorphic pair of eyes instead of
//! text badges or stickers. Every expression is a parameter set for one
//! parametric vector eye path, and transitions go through the same spring
//! channels as width/height/radius/glow. This module is pure logic so state
//! mapping, dwell, priority preemption, throttling and blink timing can be
//! unit-tested without a window.

use std::f32::consts::PI;

use super::model::{EventKind, IslandEvent};

/// Minimum time an expression normally stays on screen after a switch. This
/// coalesces bursts of low/normal priority events so the eyes never flicker
/// between expressions frame by frame.
pub const EXPRESSION_MIN_SWITCH_MS: u64 = 140;
/// A higher-priority expression (e.g. an alert) may interrupt sooner, but a
/// short guard still absorbs multi-event bursts arriving in the same frame.
pub const EXPRESSION_HIGH_PRIORITY_GUARD_MS: u64 = 60;
/// Happy relaxes back to Idle after this dwell even while the event capsule
/// remains visible (e.g. a media track stays on screen longer than the smile).
pub const EXPRESSION_HAPPY_DWELL_MS: u64 = 1500;
/// Surprised is a short accent; it settles smoothly back to rest afterwards.
pub const EXPRESSION_SURPRISED_DWELL_MS: u64 = 1100;

pub const EXPRESSION_BREATH_PERIOD_MS: f32 = 2800.0;
pub const EXPRESSION_GAZE_PERIOD_MS: f32 = 5200.0;
pub const EXPRESSION_IDLE_BLINK_PERIOD_MS: u64 = 4800;
pub const EXPRESSION_IDLE_BLINK_MS: u64 = 150;
pub const EXPRESSION_HAPPY_BOUNCE_MS: f32 = 26.0;
/// Extra visual scale applied to the whole parametric eye vector in the
/// renderer (Idle + expanded top-left eyes) so expressions read clearly at
/// real monitor DPI without inflating the shell itself.
pub const EYE_VECTOR_SCALE: f32 = 1.24;
/// Short closed-eye accent triggered by an Idle click/tap.
pub const EXPRESSION_CLICK_BLINK_MS: u64 = 180;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EyeExpression {
    /// Resting/breathing: two round dots, occasional blink and gaze drift.
    Idle,
    /// Track change / completion / copy success: upward-arc smiling eyes.
    Happy,
    /// Busy / download / processing: squinted focusing eyes + border flow.
    Focus,
    /// Alert / new message / trigger: enlarged oval eyes + side sparkles.
    Surprised,
    /// Fullscreen yield / do-not-disturb: closed low-brightness glow.
    Sleep,
}

impl EyeExpression {
    /// Interrupt priority used by the expression machine. Higher values may
    /// preempt lower ones (Sleep is managed by the dormant flag).
    pub const fn priority(self) -> u8 {
        match self {
            Self::Idle => 0,
            Self::Happy => 1,
            Self::Focus => 2,
            Self::Surprised => 3,
            Self::Sleep => 4,
        }
    }

    /// Dwell for transient accents. 0 means the expression stays until the
    /// driving event changes or expires.
    pub const fn dwell_ms(self) -> u64 {
        match self {
            Self::Happy => EXPRESSION_HAPPY_DWELL_MS,
            Self::Surprised => EXPRESSION_SURPRISED_DWELL_MS,
            Self::Idle | Self::Focus | Self::Sleep => 0,
        }
    }

    pub const fn is_transient(self) -> bool {
        matches!(self, Self::Happy | Self::Surprised)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Happy => "Happy",
            Self::Focus => "Focus",
            Self::Surprised => "Surprised",
            Self::Sleep => "Sleep",
        }
    }
}

/// Event -> expression mapping.
///
/// | Event | Expression | Trigger | Typical dwell |
/// |---|---|---|---|
/// | Media / TaskComplete / Clipboard / Screenshot | Happy | track change, task done, copy/screenshot success | 1500 ms then Idle |
/// | Status (`island-copy`) | Happy | re-copy action succeeded | 1500 ms then Idle |
/// | Progress / Status | Focus | download/background work/progress sync | while event alive |
/// | Alert / Hotkey | Surprised | alert, new message, hotkey/trigger | 1100 ms then Idle |
/// | none | Idle | resting | until next event |
/// | fullscreen / mute | Sleep | fullscreen yield or do-not-disturb | dormant |
pub fn expression_for_event(event: &IslandEvent) -> EyeExpression {
    match event.kind {
        EventKind::Media
        | EventKind::TaskComplete
        | EventKind::Clipboard
        | EventKind::Screenshot => EyeExpression::Happy,
        EventKind::Progress => EyeExpression::Focus,
        EventKind::Status => {
            if event.source_key == "island-copy" || event.title.contains("复制") {
                EyeExpression::Happy
            } else {
                EyeExpression::Focus
            }
        }
        EventKind::Alert | EventKind::Hotkey => EyeExpression::Surprised,
    }
}

/// All target parameters of the parametric eye path, in DIP. The renderer
/// maps them through spring channels and scales by monitor DPI.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EyeMorph {
    /// Half width of one eye.
    pub width: f32,
    /// Half height of one eye (drives open/closed shape).
    pub height: f32,
    /// Upward bow of the eye crescent; > 0 = happy arc, < 0 = sleepy curve.
    pub arch: f32,
    /// Inward tilt for a focused squint (DIP).
    pub slant: f32,
    /// Half distance between the two eye centers.
    pub spacing: f32,
    /// Vertical offset of the pair from the shell center.
    pub y_offset: f32,
    /// Horizontal gaze shift applied to both eyes.
    pub gaze_x: f32,
    /// Eye glow intensity 0..1.
    pub glow: f32,
    /// Side star-sparkle amount 0..1 (Surprised).
    pub sparkle: f32,
    /// Eye opacity 0..1 (Sleep dims it).
    pub alpha: f32,
    /// Border flow-light strength 0..1 (Focus sweeps, Happy glints, Idle calm).
    pub border_flow: f32,
}

impl EyeMorph {
    pub fn for_expression(expression: EyeExpression) -> Self {
        match expression {
            EyeExpression::Idle => Self {
                width: 2.05,
                height: 2.35,
                arch: 0.0,
                slant: 0.0,
                spacing: 5.75,
                y_offset: 0.0,
                gaze_x: 0.0,
                glow: 0.72,
                sparkle: 0.0,
                alpha: 1.0,
                border_flow: 0.12,
            },
            EyeExpression::Happy => Self {
                width: 2.85,
                height: 1.15,
                arch: 2.95,
                slant: 0.0,
                spacing: 5.90,
                y_offset: -0.28,
                gaze_x: 0.0,
                glow: 1.0,
                sparkle: 0.0,
                alpha: 1.0,
                border_flow: 0.35,
            },
            EyeExpression::Focus => Self {
                width: 2.40,
                height: 1.20,
                arch: 0.0,
                slant: 0.95,
                spacing: 5.20,
                y_offset: 0.12,
                gaze_x: 0.0,
                glow: 0.86,
                sparkle: 0.0,
                alpha: 1.0,
                border_flow: 1.0,
            },
            EyeExpression::Surprised => Self {
                width: 2.20,
                height: 3.60,
                arch: 0.0,
                slant: 0.0,
                spacing: 6.40,
                y_offset: -0.45,
                gaze_x: 0.0,
                glow: 1.0,
                sparkle: 1.0,
                alpha: 1.0,
                border_flow: 0.45,
            },
            EyeExpression::Sleep => Self {
                width: 2.20,
                height: 0.36,
                arch: -0.40,
                slant: 0.0,
                spacing: 5.00,
                y_offset: 0.45,
                gaze_x: 0.0,
                glow: 0.12,
                sparkle: 0.0,
                alpha: 0.34,
                border_flow: 0.0,
            },
        }
    }
}

impl Default for EyeMorph {
    fn default() -> Self {
        Self::for_expression(EyeExpression::Idle)
    }
}

/// Stateful expression machine with debounce, dwell and priority preemption.
#[derive(Clone, Debug)]
pub struct ExpressionMachine {
    pub current: EyeExpression,
    pub started_at_ms: u64,
    pub last_switch_ms: u64,
    pub manual_blink_started_ms: Option<u64>,
    pub revision: u64,
    /// Current event identity (avoids allocating tokens every frame).
    event_kind: Option<EventKind>,
    event_source: String,
    event_title: String,
    event_detail: String,
    event_created_ms: u64,
    /// True after a transient accent (Happy/Surprised) has completed its
    /// dwell for the current event; prevents re-triggering every tick.
    transient_consumed: bool,
}

impl Default for ExpressionMachine {
    fn default() -> Self {
        Self {
            current: EyeExpression::Idle,
            started_at_ms: 0,
            last_switch_ms: 0,
            manual_blink_started_ms: None,
            revision: 0,
            event_kind: None,
            event_source: String::new(),
            event_title: String::new(),
            event_detail: String::new(),
            event_created_ms: 0,
            transient_consumed: false,
        }
    }
}

impl ExpressionMachine {
    fn event_matches(&self, event: &IslandEvent) -> bool {
        self.event_kind == Some(event.kind)
            && self.event_created_ms == event.created_at_ms
            && self.event_source == event.source_key
            && self.event_title == event.title
            && self.event_detail == event.detail
    }

    fn record_event(&mut self, event: &IslandEvent) {
        self.event_kind = Some(event.kind);
        self.event_source.clear();
        self.event_source.push_str(&event.source_key);
        self.event_title.clear();
        self.event_title.push_str(&event.title);
        self.event_detail.clear();
        self.event_detail.push_str(&event.detail);
        self.event_created_ms = event.created_at_ms;
    }

    fn clear_event(&mut self) {
        self.event_kind = None;
        self.event_source.clear();
        self.event_title.clear();
        self.event_detail.clear();
        self.event_created_ms = 0;
        self.transient_consumed = false;
    }

    fn switch_to(&mut self, next: EyeExpression, now_ms: u64) {
        self.current = next;
        self.started_at_ms = now_ms;
        self.last_switch_ms = now_ms;
        self.revision = self.revision.wrapping_add(1);
    }

    fn request(&mut self, desired: EyeExpression, now_ms: u64, new_event: bool) -> bool {
        if desired == self.current {
            if new_event && desired.is_transient() {
                // Restart the bounce for a genuinely new trigger, but throttle
                // repeated same-expression triggers so bursts do not flicker.
                let elapsed = now_ms.saturating_sub(self.last_switch_ms);
                if self.last_switch_ms == 0 || elapsed >= EXPRESSION_MIN_SWITCH_MS {
                    self.started_at_ms = now_ms;
                    self.last_switch_ms = now_ms;
                    self.revision = self.revision.wrapping_add(1);
                    return true;
                }
            }
            return false;
        }
        let elapsed = now_ms.saturating_sub(self.last_switch_ms);
        if self.current == EyeExpression::Sleep {
            // Waking from fullscreen/mute is driven by the host, not an event
            // interrupt; allow it immediately without masking the eyes.
            self.switch_to(desired, now_ms);
            return true;
        }
        let higher = desired.priority() > self.current.priority();
        let guard = if higher {
            EXPRESSION_HIGH_PRIORITY_GUARD_MS
        } else {
            EXPRESSION_MIN_SWITCH_MS
        };
        if self.last_switch_ms != 0 && elapsed < guard {
            return false;
        }
        self.switch_to(desired, now_ms);
        true
    }

    /// Advances the expression state for the current event and dormant flag.
    /// Returns true when the expression changed.
    pub fn sync(&mut self, now_ms: u64, event: Option<&IslandEvent>, dormant: bool) -> bool {
        let mut changed = false;
        if dormant {
            if self.current != EyeExpression::Sleep {
                self.switch_to(EyeExpression::Sleep, now_ms);
                changed = true;
            }
            return changed;
        }
        if self.current == EyeExpression::Sleep {
            // Wake: fall through so a still-live event can select its state.
            changed = true;
        }

        let Some(event) = event else {
            self.clear_event();
            if self.current != EyeExpression::Idle {
                let desired = EyeExpression::Idle;
                if self.current == EyeExpression::Sleep {
                    self.switch_to(desired, now_ms);
                } else {
                    changed |= self.request(desired, now_ms, false);
                }
                return changed || self.current == EyeExpression::Idle;
            }
            return changed;
        };

        let new_event = !self.event_matches(event);
        if new_event {
            self.record_event(event);
            self.transient_consumed = false;
        }
        let base = expression_for_event(event);
        let desired = if self.current == EyeExpression::Sleep {
            base
        } else if new_event {
            base
        } else if self.current.is_transient() {
            if now_ms.saturating_sub(self.started_at_ms) >= self.current.dwell_ms() {
                self.transient_consumed = true;
                EyeExpression::Idle
            } else if base == self.current {
                self.current
            } else {
                base
            }
        } else if self.transient_consumed && base.is_transient() {
            EyeExpression::Idle
        } else {
            base
        };
        if desired == EyeExpression::Idle && self.current.is_transient() {
            // Dwell completed; mark consumed so the same event won't restart
            // the accent on the next tick.
            self.transient_consumed = true;
        }
        let switched = self.request(desired, now_ms, new_event);
        changed || switched
    }

    /// Forces the machine back to Idle immediately (used when events are
    /// cleared on mute/fullscreen).
    pub fn reset(&mut self, now_ms: u64) {
        self.clear_event();
        self.manual_blink_started_ms = None;
        self.switch_to(EyeExpression::Idle, now_ms);
    }

    /// Starts a short click/tap blink feedback. Only Idle renders it; it is
    /// combined with (not substituted for) the periodic natural blink.
    pub fn trigger_blink(&mut self, now_ms: u64) {
        self.manual_blink_started_ms = Some(now_ms);
    }

    /// Snapshot of the eye morph targets at `now_ms`, including deterministic
    /// Idle breathing/gaze and Happy's damped upward bounce.
    pub fn eye_target(&self, now_ms: u64) -> EyeMorph {
        let mut morph = EyeMorph::for_expression(self.current);
        let seconds = now_ms as f32 / 1000.0;
        match self.current {
            EyeExpression::Idle => {
                let breathe = 1.0
                    + 0.055 * (seconds * 2.0 * PI / (EXPRESSION_BREATH_PERIOD_MS / 1000.0)).sin();
                morph.width *= breathe;
                morph.height *= breathe;
                morph.gaze_x =
                    0.65 * (seconds * 2.0 * PI / (EXPRESSION_GAZE_PERIOD_MS / 1000.0)).sin();
                morph.glow *= 0.90
                    + 0.10 * (seconds * 2.0 * PI / (EXPRESSION_BREATH_PERIOD_MS / 1000.0)).sin();
            }
            EyeExpression::Happy => {
                let elapsed = (now_ms.saturating_sub(self.started_at_ms) as f32 / 1000.0)
                    .min(EXPRESSION_HAPPY_BOUNCE_MS);
                let bounce = -2.2 * (-elapsed * 5.5).exp() * (elapsed * 15.0).sin();
                morph.y_offset += bounce;
            }
            _ => {}
        }
        morph
    }

    /// Blink mask 0..1. Idle gets a deterministic natural blink every cycle;
    /// expression switches get a short 1-2 frame mask to hide path crossings.
    /// Gentle blink curve 0..1 for Idle only. Happy / Focus / Surprised are
    /// never masked or cropped: eyes stay open and non-zero alpha at all times.
    pub fn blink_at(&self, now_ms: u64) -> f32 {
        if self.current == EyeExpression::Sleep {
            return 1.0;
        }
        if self.current != EyeExpression::Idle {
            return 0.0;
        }
        let cycle = now_ms / EXPRESSION_IDLE_BLINK_PERIOD_MS;
        let position = now_ms % EXPRESSION_IDLE_BLINK_PERIOD_MS;
        // Pseudo-random start offset per cycle (1.25–2.3 s) so blinks feel
        // natural instead of metronomic.
        let start = 1250 + (cycle.wrapping_mul(37) % 4) * 350;
        let periodic = if position >= start && position < start + EXPRESSION_IDLE_BLINK_MS {
            let t = (position - start) as f32 / EXPRESSION_IDLE_BLINK_MS as f32;
            (PI * t).sin().powf(0.65).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let manual = self
            .manual_blink_started_ms
            .map(|start_ms| {
                let elapsed = now_ms.saturating_sub(start_ms);
                if elapsed < EXPRESSION_CLICK_BLINK_MS {
                    let t = elapsed as f32 / EXPRESSION_CLICK_BLINK_MS as f32;
                    (PI * t).sin().powf(0.65).clamp(0.0, 1.0)
                } else {
                    0.0
                }
            })
            .unwrap_or(0.0);
        periodic.max(manual)
    }

    /// Continuous gentle animation keeps Idle breathing/blinking alive.
    pub fn is_animating(&self) -> bool {
        self.current != EyeExpression::Sleep
    }

    /// Border flow strength from the current expression (before spring).
    pub fn border_flow(&self) -> f32 {
        EyeMorph::for_expression(self.current).border_flow
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::island::model::Priority;

    fn event(kind: EventKind, title: &str) -> IslandEvent {
        IslandEvent::new(kind, title, "detail").with_source_key("test")
    }

    #[test]
    fn event_mapping_covers_all_expressions() {
        assert_eq!(
            expression_for_event(&event(EventKind::Media, "Song")),
            EyeExpression::Happy
        );
        assert_eq!(
            expression_for_event(&event(EventKind::TaskComplete, "Done")),
            EyeExpression::Happy
        );
        assert_eq!(
            expression_for_event(&event(EventKind::Clipboard, "Copied")),
            EyeExpression::Happy
        );
        assert_eq!(
            expression_for_event(&event(EventKind::Screenshot, "Shot")),
            EyeExpression::Happy
        );
        assert_eq!(
            expression_for_event(&event(EventKind::Progress, "Download")),
            EyeExpression::Focus
        );
        assert_eq!(
            expression_for_event(&event(EventKind::Status, "Status")),
            EyeExpression::Focus
        );
        assert_eq!(
            expression_for_event(
                &IslandEvent::new(EventKind::Status, "已复制", "ok").with_source_key("island-copy")
            ),
            EyeExpression::Happy
        );
        assert_eq!(
            expression_for_event(&event(EventKind::Alert, "Alert")),
            EyeExpression::Surprised
        );
        assert_eq!(
            expression_for_event(&event(EventKind::Hotkey, "Hotkey")),
            EyeExpression::Surprised
        );
        assert_eq!(EyeExpression::Sleep.priority(), 4);
        assert!(EyeExpression::Surprised.priority() > EyeExpression::Happy.priority());
    }

    #[test]
    fn happy_has_dwell_then_falls_back_to_idle_without_retrigger() {
        let mut machine = ExpressionMachine::default();
        let mut media = event(EventKind::Media, "Song").with_lifetime_ms(10_000);
        media.created_at_ms = 1000;
        assert!(machine.sync(1000, Some(&media), false));
        assert_eq!(machine.current, EyeExpression::Happy);
        // Before dwell expiry, repeated sync stays Happy.
        assert!(!machine.sync(1500, Some(&media), false));
        assert_eq!(machine.current, EyeExpression::Happy);
        // After dwell, Happy relaxes to Idle even while event remains.
        assert!(machine.sync(1000 + EXPRESSION_HAPPY_DWELL_MS + 10, Some(&media), false));
        assert_eq!(machine.current, EyeExpression::Idle);
        // Same event must not retrigger Happy on subsequent ticks.
        assert!(!machine.sync(1000 + EXPRESSION_HAPPY_DWELL_MS + 50, Some(&media), false));
        assert_eq!(machine.current, EyeExpression::Idle);
    }

    #[test]
    fn focus_persists_while_progress_event_alive() {
        let mut machine = ExpressionMachine::default();
        let progress = event(EventKind::Progress, "Download").with_progress(0.4);
        assert!(machine.sync(0, Some(&progress), false));
        assert_eq!(machine.current, EyeExpression::Focus);
        assert!(!machine.sync(5000, Some(&progress), false));
        assert_eq!(machine.current, EyeExpression::Focus);
        // A new event title/update keeps Focus; expiration returns to Idle.
        assert!(machine.sync(5200, None, false));
        assert_eq!(machine.current, EyeExpression::Idle);
    }

    #[test]
    fn high_priority_alert_interrupts_happy_quickly() {
        let mut machine = ExpressionMachine::default();
        let media = event(EventKind::Media, "Song").with_lifetime_ms(10_000);
        assert!(machine.sync(1000, Some(&media), false));
        assert_eq!(machine.current, EyeExpression::Happy);
        let alert = IslandEvent::new(EventKind::Alert, "Alert", "disk")
            .with_priority(Priority::High)
            .with_source_key("alert");
        // Within the short guard the burst is absorbed, then it preempts.
        assert!(!machine.sync(1010, Some(&alert), false));
        assert!(machine.sync(1080, Some(&alert), false));
        assert_eq!(machine.current, EyeExpression::Surprised);
    }

    #[test]
    fn same_level_bursts_are_throttled_to_avoid_flicker() {
        let mut machine = ExpressionMachine::default();
        let mut first =
            IslandEvent::new(EventKind::Clipboard, "copy 1", "a").with_source_key("clipboard");
        first.created_at_ms = 1000;
        assert!(machine.sync(1000, Some(&first), false));
        assert_eq!(machine.current, EyeExpression::Happy);
        // Different transient event arriving in the same frame window: no
        // flicker, no switch; after the guard the new Surprised can land.
        let alert = IslandEvent::new(EventKind::Alert, "alert", "x")
            .with_priority(Priority::High)
            .with_source_key("alert");
        assert!(!machine.sync(1010, Some(&alert), false));
        assert_eq!(machine.current, EyeExpression::Happy);
        assert!(machine.sync(1000 + EXPRESSION_MIN_SWITCH_MS + 5, Some(&alert), false));
        assert_eq!(machine.current, EyeExpression::Surprised);
    }

    #[test]
    fn sleep_is_highest_and_wakes_smoothly() {
        let mut machine = ExpressionMachine::default();
        let media = event(EventKind::Media, "Song");
        assert!(machine.sync(1000, Some(&media), false));
        assert_eq!(machine.current, EyeExpression::Happy);
        assert!(machine.sync(1200, Some(&media), true));
        assert_eq!(machine.current, EyeExpression::Sleep);
        assert_eq!(machine.blink_at(1200), 1.0);
        assert!(!machine.is_animating());
        // Waking returns to the event expression (media -> Happy) without
        // masking the eyes: Happy/Focus/Surprised stay fully open.
        assert!(machine.sync(2000, Some(&media), false));
        assert_eq!(machine.current, EyeExpression::Happy);
        assert_eq!(machine.blink_at(2010), 0.0);
    }

    #[test]
    fn eye_morph_breathing_gaze_and_blink_are_deterministic() {
        let machine = ExpressionMachine::default();
        let a = machine.eye_target(500);
        let b = machine.eye_target(500 + EXPRESSION_BREATH_PERIOD_MS as u64 / 4);
        assert!((a.width - b.width).abs() > 0.02);
        let gaze_a = machine.eye_target(0);
        let gaze_b = machine.eye_target(EXPRESSION_GAZE_PERIOD_MS as u64 / 4);
        assert!(gaze_a.gaze_x.abs() < 0.01);
        assert!(gaze_b.gaze_x.abs() > 0.5);
        // Natural blink occurs near the middle of the first blink window.
        let start = 1250;
        let blink = machine.blink_at(start + EXPRESSION_IDLE_BLINK_MS / 2);
        assert!(blink > 0.9, "expected gentle idle blink, got {blink}");
        assert!(machine.blink_at(100) < 0.05);
        // Happy bounce is damped and eventually settles.
        let mut happy = ExpressionMachine::default();
        let media = event(EventKind::Media, "Song");
        happy.sync(1000, Some(&media), false);
        let early = happy.eye_target(1100).y_offset;
        let late = happy.eye_target(1000 + 1500).y_offset;
        assert!(
            early < late,
            "expected upward bounce early: {early} vs {late}"
        );
        assert!((late - EyeMorph::for_expression(EyeExpression::Happy).y_offset).abs() < 0.1);
    }

    #[test]
    fn morph_parameters_are_distinct_per_expression() {
        let idle = EyeMorph::for_expression(EyeExpression::Idle);
        let happy = EyeMorph::for_expression(EyeExpression::Happy);
        let focus = EyeMorph::for_expression(EyeExpression::Focus);
        let surprised = EyeMorph::for_expression(EyeExpression::Surprised);
        let sleep = EyeMorph::for_expression(EyeExpression::Sleep);
        assert!(happy.arch > idle.arch + 1.5);
        assert!(happy.height < idle.height);
        assert!(focus.slant > 0.4 && focus.border_flow > 0.8);
        assert!(surprised.height > idle.height * 1.4 && surprised.sparkle > 0.8);
        assert!(sleep.alpha > 0.0 && sleep.alpha < 0.5);
        assert!(sleep.height < idle.height * 0.4);
    }

    #[test]
    fn enlarged_idle_eyes_keep_a_higher_share_of_the_capsule() {
        use crate::island::model::{IDLE_HEIGHT_DIP, IDLE_WIDTH_DIP};
        let idle = EyeMorph::for_expression(EyeExpression::Idle);
        let pair_width = 2.0 * (idle.spacing + idle.width);
        let pair_height = 2.0 * idle.height;
        // v1 anchor was 60x20 DIP with a 12.0 DIP eye pair and 3.7 DIP height.
        assert!(pair_width / IDLE_WIDTH_DIP > 12.0 / 60.0);
        assert!(pair_height / IDLE_HEIGHT_DIP > 3.7 / 20.0);
        assert!((1.2..=1.3).contains(&EYE_VECTOR_SCALE));
    }

    #[test]
    fn click_blink_is_an_idle_accent_and_composes_with_natural_blink() {
        let mut machine = ExpressionMachine::default();
        machine.trigger_blink(1000);
        assert_eq!(machine.blink_at(1000), 0.0);
        let peak = machine.blink_at(1000 + EXPRESSION_CLICK_BLINK_MS / 2);
        assert!(peak > 0.9, "click blink peaks mid-way: {peak}");
        assert!(peak <= 1.0);
        assert_eq!(machine.blink_at(1000 + EXPRESSION_CLICK_BLINK_MS + 1), 0.0);
        // Non-Idle expressions are never masked by the click accent.
        machine.current = EyeExpression::Happy;
        machine.trigger_blink(2000);
        assert_eq!(machine.blink_at(2000 + EXPRESSION_CLICK_BLINK_MS / 2), 0.0);
        machine.current = EyeExpression::Sleep;
        assert_eq!(machine.blink_at(2000 + EXPRESSION_CLICK_BLINK_MS / 2), 1.0);
    }
}
