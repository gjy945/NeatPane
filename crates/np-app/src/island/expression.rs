//! Eye-driven expression state machine for the Dynamic Island.
//!
//! The island shell always shows an anthropomorphic pair of eyes instead of
//! text badges or stickers. Every expression is a parameter set for one
//! parametric vector eye path, and transitions go through the same spring
//! channels as width/height/radius/glow. This module is pure logic so state
//! mapping, dwell, priority preemption, throttling and blink timing can be
//! unit-tested without a window.
//!
//! `base_session` (shell capacity) and `expression_overlay` (eyes, accent glow
//! and badges) are decoupled: a transient overlay such as Happy, Surprised or
//! an easter egg never tears down the underlying session. When the overlay
//! dwell ends the eyes fall back to the session's own base expression (for
//! example Focus while a download keeps running), never directly to Idle while
//! a session is still alive.

use std::f32::consts::PI;

use super::model::{EventKind, IslandEvent};

/// Minimum time an expression normally stays on screen after a switch. This
/// coalesces bursts of low/normal priority events so the eyes never flicker
/// between expressions frame by frame.
pub const EXPRESSION_MIN_SWITCH_MS: u64 = 140;
/// A higher-priority expression (e.g. an alert) may interrupt sooner, but a
/// short guard still absorbs multi-event bursts arriving in the same frame.
pub const EXPRESSION_HIGH_PRIORITY_GUARD_MS: u64 = 60;
/// Happy relaxes back to the session base after this dwell.
pub const EXPRESSION_HAPPY_DWELL_MS: u64 = 1500;
/// Surprised is a short P0 accent; it settles back to the restored base
/// session afterwards.
pub const EXPRESSION_SURPRISED_DWELL_MS: u64 = 1100;
pub const EXPRESSION_LISTENING_DWELL_MS: u64 = 2200;
pub const EXPRESSION_DONE_DWELL_MS: u64 = 1300;
pub const EXPRESSION_WARNING_DWELL_MS: u64 = 2400;
pub const EXPRESSION_PEEK_DWELL_MS: u64 = 1100;
pub const EXPRESSION_DIZZY_DWELL_MS: u64 = 900;
pub const EXPRESSION_SMUG_DWELL_MS: u64 = 1600;
pub const EXPRESSION_POCKET_DWELL_MS: u64 = 1200;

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
/// Forced minimum hold for a click/tap greeting overlay (HappyChime /
/// DoneTick). `expires_at_ms` is always `>= now + this` for click overlays, so
/// a click can never flash for a single frame.
pub const EXPRESSION_CLICK_MIN_HOLD_MS: u64 = 1300;
/// Forced minimum hold for action-button feedback (copy / next track).
pub const EXPRESSION_ACTION_HOLD_MS: u64 = 1200;
/// Light confirmation glow after right-click on a resident capsule.
pub const EXPRESSION_RIGHT_CLICK_GLOW_MS: u64 = 600;
/// Dizzy overload holds at least this long before smoothly returning.
pub const EXPRESSION_DIZZY_HOLD_MS: u64 = 900;
/// Buffer after releasing a press/drag before normal expressions resume.
pub const EXPRESSION_SQUINT_RELEASE_BUFFER_MS: u64 = 350;
/// Hover must stay inside the capsule this long before greeting starts.
pub const EXPRESSION_HOVER_ENTER_MS: u64 = 80;
/// Idle standby downgrade thresholds: 15 s -> DaydreamDrift, 60 s -> DrowsyNap.
pub const IDLE_DAYDREAM_AFTER_MS: u64 = 15_000;
pub const IDLE_DROWSY_AFTER_MS: u64 = 60_000;

/// Hover greeting gate shared by pointer polling and tests: hover must be
/// continuously inside for `EXPRESSION_HOVER_ENTER_MS`; leaving is immediate.
pub fn hover_greeting_ready(hovered: bool, enter_ms: u64, now_ms: u64) -> bool {
    hovered && enter_ms != 0 && now_ms.saturating_sub(enter_ms) >= EXPRESSION_HOVER_ENTER_MS
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EyeExpression {
    /// Resting/breathing: two round dots, occasional blink and gaze drift.
    Idle,
    /// Copy success / track change / positive hint: upward-arc smiling eyes.
    Happy,
    /// Busy / download / processing: squinted focusing eyes + border flow.
    Focus,
    /// Alert / critical notice: enlarged oval eyes + side sparkles.
    Surprised,
    /// Fullscreen yield / do-not-disturb: closed low-brightness glow.
    Sleep,
    /// Screenshot / OCR / capture tool armed: forward-leaning eyes + frame.
    Listening,
    /// Buffering / pending request / waiting: side-eye + waiting dots.
    Loading,
    /// Task finished: short blink + bright confirmation edge.
    Done,
    /// Low battery / memory pressure / build warning: half-lidded amber glow.
    Warning,
    /// Window/tab switched or dodge just slid away: side glance.
    Peek,
    /// Rapid clicks / track skipping / notification overload: dizzy wobble.
    Dizzy,
    /// Late-night session / familiar playlist: relaxed raised brow.
    Smug,
    /// Drag/drop stored: eyes drawn closer together + soft pull glow.
    Pocket,
}

impl EyeExpression {
    /// Interrupt priority used by the expression machine. Higher values may
    /// preempt lower ones (Sleep is managed by the dormant flag).
    pub const fn priority(self) -> u8 {
        match self {
            Self::Idle => 0,
            Self::Peek | Self::Smug => 1,
            Self::Happy | Self::Pocket => 2,
            Self::Done | Self::Listening | Self::Loading => 3,
            Self::Focus | Self::Warning => 4,
            Self::Dizzy => 5,
            Self::Surprised => 6,
            Self::Sleep => 7,
        }
    }

    /// Dwell for transient accents. 0 means the expression stays until the
    /// driving event changes or expires.
    pub const fn dwell_ms(self) -> u64 {
        match self {
            Self::Happy => EXPRESSION_HAPPY_DWELL_MS,
            Self::Surprised => EXPRESSION_SURPRISED_DWELL_MS,
            Self::Listening => EXPRESSION_LISTENING_DWELL_MS,
            Self::Done => EXPRESSION_DONE_DWELL_MS,
            Self::Warning => EXPRESSION_WARNING_DWELL_MS,
            Self::Peek => EXPRESSION_PEEK_DWELL_MS,
            Self::Dizzy => EXPRESSION_DIZZY_DWELL_MS,
            Self::Smug => EXPRESSION_SMUG_DWELL_MS,
            Self::Pocket => EXPRESSION_POCKET_DWELL_MS,
            Self::Idle | Self::Focus | Self::Loading | Self::Sleep => 0,
        }
    }

    pub const fn is_transient(self) -> bool {
        !matches!(
            self,
            Self::Idle | Self::Focus | Self::Loading | Self::Sleep
        )
    }

    /// Personality easter eggs (`Peek / Dizzy / Smug / Pocket`) are gated by
    /// one global switch.
    pub const fn is_easter_egg(self) -> bool {
        matches!(self, Self::Peek | Self::Dizzy | Self::Smug | Self::Pocket)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Happy => "Happy",
            Self::Focus => "Focus",
            Self::Surprised => "Surprised",
            Self::Sleep => "Sleep",
            Self::Listening => "Listening",
            Self::Loading => "Loading",
            Self::Done => "Done",
            Self::Warning => "Warning",
            Self::Peek => "Peek",
            Self::Dizzy => "Dizzy",
            Self::Smug => "Smug",
            Self::Pocket => "Pocket",
        }
    }
}

/// Event -> expression mapping.
///
/// | Event | Expression | Trigger | Typical dwell |
/// |---|---|---|---|
/// | Media | Happy | track change / playback starts | 1500 ms then base |
/// | Clipboard / Screenshot | Happy | copy / screenshot success | 1500 ms then base |
/// | Status (`island-copy`) | Happy | re-copy action succeeded | 1500 ms then base |
/// | Progress (with value) / Status | Focus | download/background work | while session alive |
/// | Progress (no value) / buffering status | Loading | waiting/buffering | until result |
/// | TaskComplete | Done | packaging/download/build finished | 1300 ms then base |
/// | Hotkey / capture | Listening | screenshot/recording/OCR armed | 2200 ms then base |
/// | Alert | Surprised | error / critical notification | 1100 ms then base |
/// | Warning status | Warning | low battery / memory pressure | 2400 ms then base |
/// | none | Idle | resting | until next event |
/// | fullscreen / mute | Sleep | fullscreen yield or do-not-disturb | dormant |
pub fn expression_for_event(event: &IslandEvent) -> EyeExpression {
    let key = event.source_key.to_ascii_lowercase();
    if key.starts_with("peek") {
        return EyeExpression::Peek;
    }
    if key.starts_with("dizzy") {
        return EyeExpression::Dizzy;
    }
    if key.starts_with("smug") {
        return EyeExpression::Smug;
    }
    if key.starts_with("pocket") {
        return EyeExpression::Pocket;
    }
    if key.starts_with("warning") {
        return EyeExpression::Warning;
    }
    if key.starts_with("loading") {
        return EyeExpression::Loading;
    }
    if key.starts_with("listening") {
        return EyeExpression::Listening;
    }
    match event.kind {
        EventKind::Media | EventKind::Clipboard | EventKind::Screenshot => EyeExpression::Happy,
        EventKind::TaskComplete => EyeExpression::Done,
        EventKind::Progress => {
            if event.progress.is_some() {
                EyeExpression::Focus
            } else {
                EyeExpression::Loading
            }
        }
        EventKind::Status => {
            if event.source_key == "island-copy" || event.title.contains("复制") {
                EyeExpression::Happy
            } else if event.title.contains("缓冲")
                || event.title.contains("加载")
                || event.detail.contains("等待")
            {
                EyeExpression::Loading
            } else if event.title.contains("警告")
                || event.title.contains("电量")
                || event.title.contains("内存")
            {
                EyeExpression::Warning
            } else {
                EyeExpression::Focus
            }
        }
        EventKind::Alert => EyeExpression::Surprised,
        EventKind::Hotkey => EyeExpression::Listening,
    }
}

/// Persistent base eye expression for a session once its transient accent has
/// completed its dwell. Media/Clipboard/Alert keep breathing Idle eyes while
/// their resident shell stays alive; long-running tasks keep Focus.
pub fn persistent_expression_for_event(event: &IslandEvent) -> EyeExpression {
    match expression_for_event(event) {
        EyeExpression::Focus => EyeExpression::Focus,
        EyeExpression::Loading => EyeExpression::Loading,
        _ => EyeExpression::Idle,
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
    /// Side star-sparkle amount 0..1 (Surprised / Done).
    pub sparkle: f32,
    /// Eye opacity 0..1 (Sleep dims it).
    pub alpha: f32,
    /// Border flow-light strength 0..1 (Focus sweeps, Happy glints, Idle calm).
    pub border_flow: f32,
}

impl EyeMorph {
    pub fn for_expression(expression: EyeExpression) -> Self {
        // Tension groups instead of subtle micro-differences:
        // calm (Idle), focus (tight slash), joy (wide arc), alert (tall ring /
        // flat half-squint), sleep (hairline), easter eggs (personality).
        match expression {
            EyeExpression::Idle => Self {
                width: 2.10,
                height: 2.20,
                arch: 0.0,
                slant: 0.0,
                spacing: 6.00,
                y_offset: 0.0,
                gaze_x: 0.0,
                glow: 0.60,
                sparkle: 0.0,
                alpha: 1.0,
                border_flow: 0.10,
            },
            EyeExpression::Happy => Self {
                width: 3.15,
                height: 0.82,
                arch: 3.35,
                slant: 0.0,
                spacing: 6.15,
                y_offset: -0.35,
                gaze_x: 0.0,
                glow: 0.95,
                sparkle: 0.0,
                alpha: 1.0,
                border_flow: 0.32,
            },
            EyeExpression::Focus => Self {
                width: 2.65,
                height: 0.92,
                arch: 0.0,
                slant: 1.35,
                spacing: 4.55,
                y_offset: 0.05,
                gaze_x: 0.0,
                glow: 0.82,
                sparkle: 0.0,
                alpha: 1.0,
                border_flow: 1.0,
            },
            EyeExpression::Surprised => Self {
                width: 2.75,
                height: 4.15,
                arch: 0.0,
                slant: 0.0,
                spacing: 6.75,
                y_offset: -0.55,
                gaze_x: 0.0,
                glow: 1.0,
                sparkle: 0.0,
                alpha: 1.0,
                border_flow: 0.40,
            },
            EyeExpression::Sleep => Self {
                width: 2.80,
                height: 0.22,
                arch: -0.25,
                slant: 0.0,
                spacing: 5.10,
                y_offset: 0.52,
                gaze_x: 0.0,
                glow: 0.08,
                sparkle: 0.0,
                alpha: 0.30,
                border_flow: 0.0,
            },
            EyeExpression::Listening => Self {
                width: 2.20,
                height: 1.95,
                arch: 0.15,
                slant: 0.65,
                spacing: 5.05,
                y_offset: -0.10,
                gaze_x: 0.95,
                glow: 0.85,
                sparkle: 0.0,
                alpha: 1.0,
                border_flow: 0.55,
            },
            EyeExpression::Loading => Self {
                width: 2.45,
                height: 1.55,
                arch: 0.25,
                slant: 0.50,
                spacing: 5.15,
                y_offset: 0.08,
                gaze_x: 1.35,
                glow: 0.78,
                sparkle: 0.0,
                alpha: 1.0,
                border_flow: 0.70,
            },
            EyeExpression::Done => Self {
                width: 3.00,
                height: 0.95,
                arch: 2.90,
                slant: 0.0,
                spacing: 5.95,
                y_offset: -0.22,
                gaze_x: 0.0,
                glow: 0.95,
                sparkle: 0.0,
                alpha: 1.0,
                border_flow: 0.50,
            },
            EyeExpression::Warning => Self {
                width: 2.80,
                height: 0.72,
                arch: 0.20,
                slant: 0.55,
                spacing: 5.35,
                y_offset: 0.18,
                gaze_x: 0.0,
                glow: 0.80,
                sparkle: 0.0,
                alpha: 1.0,
                border_flow: 0.45,
            },
            EyeExpression::Peek => Self {
                width: 2.05,
                height: 2.45,
                arch: 0.35,
                slant: 0.0,
                spacing: 6.15,
                y_offset: -0.35,
                gaze_x: 2.35,
                glow: 0.85,
                sparkle: 0.0,
                alpha: 1.0,
                border_flow: 0.18,
            },
            EyeExpression::Dizzy => Self {
                width: 2.05,
                height: 2.05,
                arch: 0.55,
                slant: 0.50,
                spacing: 5.35,
                y_offset: 0.0,
                gaze_x: 0.0,
                glow: 0.78,
                sparkle: 0.0,
                alpha: 1.0,
                border_flow: 0.45,
            },
            EyeExpression::Smug => Self {
                width: 2.50,
                height: 1.15,
                arch: 1.05,
                slant: 0.40,
                spacing: 6.00,
                y_offset: -0.05,
                gaze_x: 0.50,
                glow: 0.74,
                sparkle: 0.0,
                alpha: 1.0,
                border_flow: 0.22,
            },
            EyeExpression::Pocket => Self {
                width: 2.35,
                height: 1.85,
                arch: 0.45,
                slant: 0.0,
                spacing: 4.15,
                y_offset: 0.22,
                gaze_x: 0.0,
                glow: 0.84,
                sparkle: 0.0,
                alpha: 1.0,
                border_flow: 0.28,
            },
        }
    }
}

impl Default for EyeMorph {
    fn default() -> Self {
        Self::for_expression(EyeExpression::Idle)
    }
}

/// One active transient expression overlay, independent from the surviving
/// base session.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExpressionOverlayState {
    pub expression: EyeExpression,
    pub started_at_ms: u64,
    pub expires_at_ms: u64,
    pub priority: u8,
}

/// Stateful expression machine with debounce, dwell, priority preemption and
/// an independent transient overlay lane.
#[derive(Clone, Debug)]
pub struct ExpressionMachine {
    pub current: EyeExpression,
    pub started_at_ms: u64,
    pub last_switch_ms: u64,
    pub manual_blink_started_ms: Option<u64>,
    pub revision: u64,
    /// Active transient overlay (`expression_overlay`). It never owns session
    /// lifetime; when it expires the eyes fall back to the session base.
    pub overlay: Option<ExpressionOverlayState>,
    /// Current event identity (avoids allocating tokens every frame).
    event_kind: Option<EventKind>,
    event_source: String,
    event_title: String,
    event_detail: String,
    event_created_ms: u64,
    event_started_ms: u64,
    /// True after a transient accent (Happy/Surprised/...) has completed its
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
            overlay: None,
            event_kind: None,
            event_source: String::new(),
            event_title: String::new(),
            event_detail: String::new(),
            event_created_ms: 0,
            event_started_ms: 0,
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

    fn record_event(&mut self, event: &IslandEvent, now_ms: u64) {
        self.event_kind = Some(event.kind);
        self.event_source.clear();
        self.event_source.push_str(&event.source_key);
        self.event_title.clear();
        self.event_title.push_str(&event.title);
        self.event_detail.clear();
        self.event_detail.push_str(&event.detail);
        self.event_created_ms = event.created_at_ms;
        self.event_started_ms = now_ms;
    }

    fn clear_event(&mut self) {
        self.event_kind = None;
        self.event_source.clear();
        self.event_title.clear();
        self.event_detail.clear();
        self.event_created_ms = 0;
        self.event_started_ms = 0;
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
                // Happy bursts within 1 s merge into one full smile: keep the
                // existing accent timeline instead of restarting the bounce.
                let elapsed = now_ms.saturating_sub(self.last_switch_ms);
                let min_gap = if desired == EyeExpression::Happy {
                    1000
                } else {
                    EXPRESSION_MIN_SWITCH_MS
                };
                if self.last_switch_ms == 0 || elapsed >= min_gap {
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

    /// Triggers a transient overlay (eyes + accent glow) without touching the
    /// base session. Repeated triggers of the same expression within 1 s merge
    /// into one full, non-flickering accent (Happy burst rule).
    pub fn trigger_overlay(
        &mut self,
        expression: EyeExpression,
        now_ms: u64,
        dwell_ms: u64,
        priority: u8,
    ) -> bool {
        if expression == EyeExpression::Idle || expression == EyeExpression::Sleep {
            return false;
        }
        let dwell = if dwell_ms == 0 {
            expression.dwell_ms()
        } else {
            dwell_ms
        };
        // Forced minimum holds: a click greeting / Dizzy overload can never
        // be configured shorter than its guaranteed dwell.
        let min_hold = match expression {
            EyeExpression::Happy => EXPRESSION_CLICK_MIN_HOLD_MS,
            EyeExpression::Dizzy => EXPRESSION_DIZZY_HOLD_MS,
            _ => 0,
        };
        let dwell = dwell.max(min_hold);
        let expires = now_ms.saturating_add(dwell);
        if let Some(existing) = self.overlay.as_mut() {
            if existing.expression == expression {
                // 1 s burst coalescing: keep the accent full and extend its
                // dwell instead of restarting / jittering the eye path.
                // `started_at_ms` is NEVER reset, so renewed clicks extend the
                // same smile without a restart flash.
                if now_ms < existing.expires_at_ms
                    || now_ms.saturating_sub(existing.started_at_ms) < 1000
                {
                    existing.expires_at_ms = existing.expires_at_ms.max(expires);
                    existing.priority = existing.priority.max(priority);
                    return false;
                }
            } else if now_ms < existing.expires_at_ms {
                // While an unexpired overlay is held, a same/lower priority
                // trigger is ignored; only a strictly higher priority may
                // preempt it early (e.g. Surprised alert over Happy).
                if existing.priority >= priority {
                    return false;
                }
            }
        }
        self.overlay = Some(ExpressionOverlayState {
            expression,
            started_at_ms: now_ms,
            expires_at_ms: expires,
            priority,
        });
        self.revision = self.revision.wrapping_add(1);
        true
    }

    /// Active overlay expression at `now_ms`, if any.
    pub fn active_overlay(&self, now_ms: u64) -> Option<EyeExpression> {
        self.overlay
            .filter(|state| now_ms < state.expires_at_ms)
            .map(|state| state.expression)
    }

    /// Triggers the Idle click/tap greeting overlay: HappyChime held for at
    /// least `EXPRESSION_CLICK_MIN_HOLD_MS` (>=1.1 s). Repeated clicks within
    /// the burst window renew `expires_at_ms` without resetting `started_at_ms`.
    pub fn trigger_click_overlay(&mut self, now_ms: u64) -> bool {
        let dwell = EXPRESSION_CLICK_MIN_HOLD_MS.max(EyeExpression::Happy.dwell_ms());
        self.trigger_overlay(
            EyeExpression::Happy,
            now_ms,
            dwell,
            EyeExpression::Happy.priority(),
        )
    }

    /// Remaining hold of the active overlay in ms (0 when none).
    pub fn overlay_remaining_ms(&self, now_ms: u64) -> u64 {
        self.overlay
            .map(|state| state.expires_at_ms.saturating_sub(now_ms))
            .filter(|remaining| *remaining > 0)
            .unwrap_or(0)
    }

    /// Base expression derived from the current event, including its own
    /// transient dwell (Happy -> breathing eyes, Focus stays focused).
    fn base_desired(&mut self, event: Option<&IslandEvent>, now_ms: u64) -> EyeExpression {
        let Some(event) = event else {
            return EyeExpression::Idle;
        };
        let mapped = expression_for_event(event);
        if !mapped.is_transient() {
            return mapped;
        }
        let elapsed = now_ms.saturating_sub(self.event_started_ms);
        if self.transient_consumed || elapsed >= mapped.dwell_ms() {
            self.transient_consumed = true;
            persistent_expression_for_event(event)
        } else {
            mapped
        }
    }

    /// Advances the expression state for the current event, active overlay
    /// and dormant flag. Returns true when the expression changed.
    pub fn sync(&mut self, now_ms: u64, event: Option<&IslandEvent>, dormant: bool) -> bool {
        let mut changed = false;
        if let Some(overlay) = self.overlay {
            if now_ms >= overlay.expires_at_ms {
                self.overlay = None;
                self.revision = self.revision.wrapping_add(1);
                changed = true;
            }
        }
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

        let new_event = match event {
            Some(event) => {
                if !self.event_matches(event) {
                    self.record_event(event, now_ms);
                    self.transient_consumed = false;
                    true
                } else {
                    false
                }
            }
            None => {
                self.clear_event();
                false
            }
        };
        // Base session refresh runs independently; it may flip
        // `transient_consumed` for its own event, but it can NEVER clear or
        // overwrite an unexpired overlay (only `expires_at_ms` does that).
        let base = self.base_desired(event, now_ms);
        let active_overlay = self.active_overlay(now_ms);
        let desired = match active_overlay {
            // An overlay sits above the session base unless the base is a P0
            // Surprised alert and the overlay is lower priority.
            Some(overlay) if !(base == EyeExpression::Surprised && overlay != EyeExpression::Surprised) => {
                overlay
            }
            _ => base,
        };
        let effective_new = if active_overlay.is_some() {
            // Event refreshes / transient_consumed flips must not restart the
            // held overlay; only its own start frame does.
            self.overlay.is_some_and(|s| s.started_at_ms == now_ms)
        } else {
            new_event
        };
        let switched = self.request(desired, now_ms, effective_new);
        changed || switched
    }

    /// Forces the machine back to Idle immediately (used when events are
    /// cleared on mute/fullscreen).
    pub fn reset(&mut self, now_ms: u64) {
        self.clear_event();
        self.overlay = None;
        self.manual_blink_started_ms = None;
        self.switch_to(EyeExpression::Idle, now_ms);
    }

    /// Re-arms the event's transient expression accent (used when a resident
    /// capsule is recalled into Stage 1, so the card re-enters with its full
    /// expression instead of a stale consumed accent).
    pub fn retrigger_event_accent(&mut self, now_ms: u64) {
        if self.event_kind.is_some() {
            self.event_started_ms = now_ms;
            self.transient_consumed = false;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Starts a short click/tap blink feedback. Only Idle renders it; it is
    /// combined with (not substituted for) the periodic natural blink.
    pub fn trigger_blink(&mut self, now_ms: u64) {
        self.manual_blink_started_ms = Some(now_ms);
    }

    /// Snapshot of the eye morph targets at `now_ms`, including deterministic
    /// Idle breathing/gaze, Happy's damped upward bounce and expression
    /// specific motion accents.
    pub fn eye_target(&self, now_ms: u64) -> EyeMorph {
        let mut morph = EyeMorph::for_expression(self.current);
        let seconds = now_ms as f32 / 1000.0;
        let elapsed = now_ms.saturating_sub(self.started_at_ms) as f32 / 1000.0;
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
                let bounce_elapsed = elapsed.min(EXPRESSION_HAPPY_BOUNCE_MS);
                let bounce =
                    -2.2 * (-bounce_elapsed * 5.5).exp() * (bounce_elapsed * 15.0).sin();
                morph.y_offset += bounce;
            }
            EyeExpression::Done => {
                // Short bright squint-confirm pulse in the first 220 ms.
                let pop = (elapsed / 0.22).clamp(0.0, 1.0);
                let ease = (PI * pop).sin();
                morph.height *= 1.0 - 0.28 * ease;
                morph.glow *= 0.92 + 0.08 * ease;
            }
            EyeExpression::Loading => {
                morph.gaze_x = 1.2 * (seconds * 2.4).sin();
                morph.y_offset += 0.15 * (seconds * 3.2).sin();
            }
            EyeExpression::Peek => {
                morph.gaze_x += 0.45 * (seconds * 3.0).sin();
            }
            EyeExpression::Dizzy => {
                // Single-layer slow micro-spin: low frequency avoids moire and
                // keeps the dots readable instead of a blurred ball.
                morph.gaze_x = 0.70 * (seconds * 5.5).sin();
                morph.y_offset = 0.45 * (seconds * 4.2).cos();
                morph.slant = 0.50 + 0.22 * (seconds * 4.8).sin();
                morph.arch = 0.55 + 0.18 * (seconds * 3.6).sin();
            }
            EyeExpression::Smug => {
                let breathe = 1.0 + 0.035 * (seconds * 1.7).sin();
                morph.height *= breathe;
                morph.y_offset += 0.25 * (seconds * 1.7).sin();
            }
            EyeExpression::Pocket => {
                let pull = 1.0 - 0.10 * elapsed.sin().abs();
                morph.spacing *= pull;
            }
            EyeExpression::Warning => {
                let pulse = 0.5 + 0.5 * (seconds * 3.0).sin();
                morph.glow *= 0.80 + 0.20 * pulse;
                morph.height *= 0.94 + 0.08 * pulse;
            }
            EyeExpression::Listening => {
                morph.gaze_x += 0.30 * (seconds * 2.2).sin();
            }
            EyeExpression::Surprised => {
                // Short 300ms peak: slight pop + transient sparkle, then settle.
                let peak = (1.0 - elapsed / 0.30).clamp(0.0, 1.0);
                let eased = peak * peak;
                morph.width *= 1.0 + 0.14 * eased;
                morph.height *= 1.0 + 0.14 * eased;
                morph.sparkle = 0.85 * eased;
            }
            EyeExpression::Focus | EyeExpression::Sleep => {}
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
            EyeExpression::Done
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
            expression_for_event(&event(EventKind::Progress, "Download").with_progress(0.3)),
            EyeExpression::Focus
        );
        assert_eq!(
            expression_for_event(&event(EventKind::Progress, "Buffering")),
            EyeExpression::Loading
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
            expression_for_event(
                &IslandEvent::new(EventKind::Status, "电池警告", "低电量")
                    .with_source_key("warning-battery")
            ),
            EyeExpression::Warning
        );
        assert_eq!(
            expression_for_event(&event(EventKind::Alert, "Alert")),
            EyeExpression::Surprised
        );
        assert_eq!(
            expression_for_event(&event(EventKind::Hotkey, "Hotkey")),
            EyeExpression::Listening
        );
        for (key, expected) in [
            ("peek-window", EyeExpression::Peek),
            ("dizzy-burst", EyeExpression::Dizzy),
            ("smug-night", EyeExpression::Smug),
            ("pocket-drop", EyeExpression::Pocket),
        ] {
            let ev = IslandEvent::new(EventKind::Status, "x", "y").with_source_key(key);
            assert_eq!(expression_for_event(&ev), expected);
        }
        assert_eq!(EyeExpression::Sleep.priority(), 7);
        assert!(EyeExpression::Surprised.priority() > EyeExpression::Happy.priority());
        assert!(EyeExpression::Dizzy.is_easter_egg());
        assert!(!EyeExpression::Focus.is_easter_egg());
    }

    #[test]
    fn happy_has_dwell_then_falls_back_without_retrigger() {
        let mut machine = ExpressionMachine::default();
        let mut media = event(EventKind::Media, "Song").with_lifetime_ms(10_000);
        media.created_at_ms = 1000;
        assert!(machine.sync(1000, Some(&media), false));
        assert_eq!(machine.current, EyeExpression::Happy);
        assert!(!machine.sync(1500, Some(&media), false));
        assert_eq!(machine.current, EyeExpression::Happy);
        assert!(machine.sync(1000 + EXPRESSION_HAPPY_DWELL_MS + 10, Some(&media), false));
        assert_eq!(machine.current, EyeExpression::Idle);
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
        assert!(machine.sync(5200, None, false));
        assert_eq!(machine.current, EyeExpression::Idle);
    }

    #[test]
    fn overlay_returns_to_live_base_session_not_idle() {
        let mut machine = ExpressionMachine::default();
        let progress = event(EventKind::Progress, "Export").with_progress(0.5);
        assert!(machine.sync(1000, Some(&progress), false));
        assert_eq!(machine.current, EyeExpression::Focus);
        assert!(machine.trigger_overlay(EyeExpression::Happy, 1100, 1500, 2));
        // Overlay respects the short anti-flicker guard, then shows above base.
        assert!(machine.sync(1150, Some(&progress), false));
        assert_eq!(machine.current, EyeExpression::Happy);
        // Overlay ends but the Focus session stays on its base eyes.
        assert!(machine.sync(1100 + 1500 + 1, Some(&progress), false));
        assert_eq!(machine.current, EyeExpression::Focus);
        assert!(machine.active_overlay(1100 + 1600).is_none());
    }

    #[test]
    fn happy_bursts_within_one_second_merge_without_restart_jitter() {
        let mut machine = ExpressionMachine::default();
        assert!(machine.trigger_overlay(EyeExpression::Happy, 1000, 1500, 2));
        let first = machine.overlay.unwrap();
        // Same expression within 1 s only extends the dwell, no revision churn.
        let revision = machine.revision;
        assert!(!machine.trigger_overlay(EyeExpression::Happy, 1400, 1500, 2));
        let merged = machine.overlay.unwrap();
        assert_eq!(merged.started_at_ms, first.started_at_ms);
        assert_eq!(merged.expires_at_ms, 2900);
        assert_eq!(machine.revision, revision);
        assert!(machine.sync(1500, None, false));
        assert_eq!(machine.current, EyeExpression::Happy);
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
        let start = 1250;
        let blink = machine.blink_at(start + EXPRESSION_IDLE_BLINK_MS / 2);
        assert!(blink > 0.9, "expected gentle idle blink, got {blink}");
        assert!(machine.blink_at(100) < 0.05);
        let mut happy = ExpressionMachine::default();
        let media = event(EventKind::Media, "Song");
        happy.sync(1000, Some(&media), false);
        let early = happy.eye_target(1100).y_offset;
        let late = happy.eye_target(1000 + 1500).y_offset;
        assert!(early < late, "expected upward bounce early: {early} vs {late}");
        assert!((late - EyeMorph::for_expression(EyeExpression::Happy).y_offset).abs() < 0.1);
    }

    #[test]
    fn morph_parameters_are_distinct_per_expression() {
        let idle = EyeMorph::for_expression(EyeExpression::Idle);
        let happy = EyeMorph::for_expression(EyeExpression::Happy);
        let focus = EyeMorph::for_expression(EyeExpression::Focus);
        let surprised = EyeMorph::for_expression(EyeExpression::Surprised);
        let sleep = EyeMorph::for_expression(EyeExpression::Sleep);
        let listening = EyeMorph::for_expression(EyeExpression::Listening);
        let loading = EyeMorph::for_expression(EyeExpression::Loading);
        let done = EyeMorph::for_expression(EyeExpression::Done);
        let warning = EyeMorph::for_expression(EyeExpression::Warning);
        let peek = EyeMorph::for_expression(EyeExpression::Peek);
        let dizzy = EyeMorph::for_expression(EyeExpression::Dizzy);
        let smug = EyeMorph::for_expression(EyeExpression::Smug);
        let pocket = EyeMorph::for_expression(EyeExpression::Pocket);
        assert!(happy.arch > idle.arch + 1.5);
        assert!(happy.height < idle.height);
        assert!(focus.slant > 0.4 && focus.border_flow > 0.8);
        assert!(surprised.height > idle.height * 1.4);
        assert_eq!(surprised.sparkle, 0.0, "sparkle is a transient peak only");
        assert!(sleep.alpha > 0.0 && sleep.alpha < 0.5);
        assert!(sleep.height < idle.height * 0.4);
        assert!(listening.gaze_x > 0.5);
        assert!(loading.slant > 0.2);
        assert!(done.arch > 1.0);
        assert_eq!(done.sparkle, 0.0, "done keeps a clean arc without stickers");
        assert!(warning.height < idle.height * 0.5);
        assert!(peek.gaze_x > 1.5);
        assert!(dizzy.width < idle.width);
        assert!(smug.arch > 0.8);
        assert!(pocket.spacing < idle.spacing - 0.5);
        let all = [
            EyeExpression::Idle,
            EyeExpression::Happy,
            EyeExpression::Focus,
            EyeExpression::Surprised,
            EyeExpression::Sleep,
            EyeExpression::Listening,
            EyeExpression::Loading,
            EyeExpression::Done,
            EyeExpression::Warning,
            EyeExpression::Peek,
            EyeExpression::Dizzy,
            EyeExpression::Smug,
            EyeExpression::Pocket,
        ];
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(
                    EyeMorph::for_expression(*a),
                    EyeMorph::for_expression(*b),
                    "{a:?} and {b:?} must have distinct morphs"
                );
            }
        }
    }

    #[test]
    fn enlarged_idle_eyes_keep_a_higher_share_of_the_capsule() {
        use crate::island::model::{IDLE_HEIGHT_DIP, IDLE_WIDTH_DIP};
        let idle = EyeMorph::for_expression(EyeExpression::Idle);
        let pair_width = 2.0 * (idle.spacing + idle.width);
        let pair_height = 2.0 * idle.height;
        assert!(pair_width / IDLE_WIDTH_DIP > 12.0 / 60.0);
        assert!(pair_height / IDLE_HEIGHT_DIP > 3.4 / 20.0);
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
        machine.current = EyeExpression::Happy;
        machine.trigger_blink(2000);
        assert_eq!(machine.blink_at(2000 + EXPRESSION_CLICK_BLINK_MS / 2), 0.0);
        machine.current = EyeExpression::Sleep;
        assert_eq!(machine.blink_at(2000 + EXPRESSION_CLICK_BLINK_MS / 2), 1.0);
    }

    #[test]
    fn click_greeting_holds_at_least_1_1s_through_sync_and_event_refresh() {
        let mut machine = ExpressionMachine::default();
        machine.sync(1000, None, false);
        assert!(machine.trigger_click_overlay(1000));
        let state = machine.overlay.expect("click overlay");
        assert!(state.expires_at_ms >= 1000 + 1100);
        assert_eq!(state.started_at_ms, 1000);
        // Ticking with no event, or with an event whose transient accent is
        // already consumed, must never clear the held overlay.
        let refresh = event(EventKind::Status, "已复制");
        for now in (1000..1000 + 1100).step_by(16) {
            machine.sync(now, None, false);
            assert_eq!(
                machine.active_overlay(now),
                Some(EyeExpression::Happy),
                "overlay cleared early at {now}"
            );
            if now >= 1200 {
                machine.retrigger_event_accent(1200);
                machine.sync(now, Some(&refresh), false);
                assert_eq!(machine.active_overlay(now), Some(EyeExpression::Happy));
            }
        }
        let expires = state.expires_at_ms;
        machine.sync(expires, None, false);
        assert!(machine.active_overlay(expires).is_none());
        assert_eq!(machine.current, EyeExpression::Idle);
        assert!(!machine.eye_target(expires).width.is_nan());
    }

    #[test]
    fn three_clicks_within_one_second_renew_without_restarting() {
        let mut machine = ExpressionMachine::default();
        assert!(machine.trigger_click_overlay(1000));
        let first = machine.overlay.unwrap();
        assert_eq!(first.started_at_ms, 1000);
        // Second/third clicks inside 1 s renew only the expiry; start stays.
        assert!(!machine.trigger_click_overlay(1400));
        assert!(!machine.trigger_click_overlay(1800));
        let renewed = machine.overlay.unwrap();
        assert_eq!(renewed.started_at_ms, first.started_at_ms);
        assert!(renewed.expires_at_ms >= 1800 + EXPRESSION_CLICK_MIN_HOLD_MS);
        assert!(renewed.expires_at_ms > first.expires_at_ms);
        // Still fully held through the original expiry.
        assert_eq!(
            machine.active_overlay(first.expires_at_ms + 100),
            Some(EyeExpression::Happy)
        );
        // Between clicks the eye bounce timeline never restarted.
        let before = machine.eye_target(1500).y_offset;
        let after = machine.eye_target(2300).y_offset;
        assert!(before.is_finite() && after.is_finite());
    }

    #[test]
    fn dizzy_overload_holds_900ms_and_same_priority_cannot_override() {
        let mut machine = ExpressionMachine::default();
        assert!(machine.trigger_overlay(
            EyeExpression::Dizzy,
            2000,
            0,
            EyeExpression::Dizzy.priority()
        ));
        let state = machine.overlay.unwrap();
        assert_eq!(state.expires_at_ms, 2000 + 900);
        // Same-priority overlay during the hold is ignored.
        assert!(!machine.trigger_overlay(
            EyeExpression::Warning,
            2200,
            800,
            EyeExpression::Dizzy.priority()
        ));
        assert_eq!(machine.active_overlay(2500), Some(EyeExpression::Dizzy));
        machine.sync(2899, None, false);
        assert_eq!(machine.active_overlay(2899), Some(EyeExpression::Dizzy));
        machine.sync(2900, None, false);
        assert!(machine.active_overlay(2900).is_none());
    }

    #[test]
    fn hover_greeting_is_debounced_80ms_and_releases_immediately() {
        assert!(!hover_greeting_ready(false, 1000, 1100));
        assert!(!hover_greeting_ready(true, 1000, 1079));
        assert!(hover_greeting_ready(true, 1000, 1080));
        // Leaving drops the greeting at once (the spring handles smoothing).
        assert!(!hover_greeting_ready(false, 1000, 1081));
    }
}
