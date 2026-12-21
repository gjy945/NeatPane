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
/// real monitor DPI without inflating the shell itself. Raised 1.24 -> 1.45
/// (+~17%) so every expression/weather mood reads slightly larger; the
/// compact resident eye slot is widened to 24 DIP to keep the same 12 DIP
/// left cap clearance and expanded uses the matching 24 DIP slot.
pub const EYE_VECTOR_SCALE: f32 = 1.45;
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

/// Cross-expression pose transition duration in ms (anticipation + settle).
pub const EXPRESSION_TRANSITION_MS: u64 = 280;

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
        !matches!(self, Self::Idle | Self::Focus | Self::Loading | Self::Sleep)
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
/// Canonical safe ranges for the parametric eye pose. Every script output and
/// every spring target is clamped here before reaching the renderer.
pub const EYE_OPEN_MIN: f32 = 0.00;
pub const EYE_OPEN_MAX: f32 = 1.45;
pub const EYE_PUPIL_MIN: f32 = -1.00;
pub const EYE_PUPIL_MAX: f32 = 1.00;
pub const EYE_PUPIL_SCALE_MIN: f32 = 0.55;
pub const EYE_PUPIL_SCALE_MAX: f32 = 1.40;
pub const EYE_LID_CURVE_MIN: f32 = -1.00;
pub const EYE_LID_CURVE_MAX: f32 = 1.00;
pub const EYE_BROW_TILT_MIN_DEG: f32 = -32.0;
pub const EYE_BROW_TILT_MAX_DEG: f32 = 32.0;
pub const EYE_SQUASH_MIN: f32 = 0.78;
pub const EYE_SQUASH_MAX: f32 = 1.16;
pub const EYE_GLINT_MIN: f32 = 0.00;
pub const EYE_GLINT_MAX: f32 = 1.00;

/// Baseline 60 FPS frame duration used by every expression screenplay. At
/// 120 Hz the engine advances dt naturally so timelines are frame-rate
/// independent instead of stepping a coarse 60 Hz counter.
pub const EYE_SCRIPT_FRAME_MS: f32 = 1000.0 / 60.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EyeMorph {
    /// Half width of one eye.
    pub width: f32,
    /// Base half height of one eye before the `open_*` lid opening factor.
    pub height: f32,
    /// Upward bow of the eye crescent; kept for weather mood and legacy
    /// profile compatibility, composed with `lid_curve_*` in the renderer.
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
    /// Legacy ambient sparkle amount (kept for compatibility; the renderer
    /// uses a single per-eye glint instead of stacked side stars).
    pub sparkle: f32,
    /// Eye opacity 0..1 (Sleep dims it).
    pub alpha: f32,
    /// Legacy border flow token (neutralized: no moving border flow is drawn).
    pub border_flow: f32,
    // ── Parametric expression channels (SSOT for the eye renderer) ─────────
    /// Left/right eye opening: 0 closed, 1 neutral, 1.45 wide alert.
    pub open_l: f32,
    pub open_r: f32,
    /// Pupil/highlight offset: -1..+1 relative to the eye slot.
    pub pupil_x: f32,
    pub pupil_y: f32,
    /// Left/right pupil scale: 0.55 focused .. 1.40 surprised.
    pub pupil_scale_l: f32,
    pub pupil_scale_r: f32,
    /// Upper/lower lid curvature: -1 smile arc (`^^`), +1 alert/angry.
    pub lid_curve_l: f32,
    pub lid_curve_r: f32,
    /// Brow/lid tilt in degrees: -32..+32. Continuous interpolation only.
    pub brow_tilt_l: f32,
    pub brow_tilt_r: f32,
    /// Vertical squash inside the eye slot only (never inflates the shell).
    pub squash_y: f32,
    /// Single glint strength 0..1 (auto-contrast per theme).
    pub glint_mix: f32,
}

impl EyeMorph {
    fn parametric_defaults() -> Self {
        Self {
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
            border_flow: 0.0,
            open_l: 1.0,
            open_r: 1.0,
            pupil_x: 0.0,
            pupil_y: 0.0,
            pupil_scale_l: 1.0,
            pupil_scale_r: 1.0,
            lid_curve_l: 0.0,
            lid_curve_r: 0.0,
            brow_tilt_l: 0.0,
            brow_tilt_r: 0.0,
            squash_y: 1.0,
            glint_mix: 0.55,
        }
    }

    /// Clamps every parametric channel to its documented safe range.
    pub fn clamped(mut self) -> Self {
        self.open_l = self.open_l.clamp(EYE_OPEN_MIN, EYE_OPEN_MAX);
        self.open_r = self.open_r.clamp(EYE_OPEN_MIN, EYE_OPEN_MAX);
        self.pupil_x = self.pupil_x.clamp(EYE_PUPIL_MIN, EYE_PUPIL_MAX);
        self.pupil_y = self.pupil_y.clamp(EYE_PUPIL_MIN, EYE_PUPIL_MAX);
        self.pupil_scale_l = self
            .pupil_scale_l
            .clamp(EYE_PUPIL_SCALE_MIN, EYE_PUPIL_SCALE_MAX);
        self.pupil_scale_r = self
            .pupil_scale_r
            .clamp(EYE_PUPIL_SCALE_MIN, EYE_PUPIL_SCALE_MAX);
        self.lid_curve_l = self.lid_curve_l.clamp(EYE_LID_CURVE_MIN, EYE_LID_CURVE_MAX);
        self.lid_curve_r = self.lid_curve_r.clamp(EYE_LID_CURVE_MIN, EYE_LID_CURVE_MAX);
        self.brow_tilt_l = self
            .brow_tilt_l
            .clamp(EYE_BROW_TILT_MIN_DEG, EYE_BROW_TILT_MAX_DEG);
        self.brow_tilt_r = self
            .brow_tilt_r
            .clamp(EYE_BROW_TILT_MIN_DEG, EYE_BROW_TILT_MAX_DEG);
        self.squash_y = self.squash_y.clamp(EYE_SQUASH_MIN, EYE_SQUASH_MAX);
        self.glint_mix = self.glint_mix.clamp(EYE_GLINT_MIN, EYE_GLINT_MAX);
        self.width = self.width.clamp(0.6, 4.2);
        self.height = self.height.clamp(0.12, 4.8);
        self.arch = self.arch.clamp(-4.0, 4.0);
        self.slant = self.slant.clamp(0.0, 3.0);
        self.spacing = self.spacing.clamp(2.5, 7.5);
        self.y_offset = self.y_offset.clamp(-2.2, 2.2);
        self.gaze_x = self.gaze_x.clamp(-4.0, 4.0);
        self.glow = self.glow.clamp(0.0, 1.0);
        self.sparkle = self.sparkle.clamp(0.0, 1.0);
        self.alpha = self.alpha.clamp(0.0, 1.0);
        self.border_flow = 0.0;
        self
    }

    /// Smooth component-wise interpolation used by cross-expression fades and
    /// the breathing / anticipation curves. Spacing and glow are blended too
    /// so no stale `^^` arc or warning brow can jump or linger from a previous
    /// pose.
    pub fn lerp(previous: EyeMorph, next: EyeMorph, t: f32) -> Self {
        // Allow a small negative blend so the first 3 frames of a regular
        // emotion transition can perform the 12% reverse anticipation.
        let t = t.clamp(-0.25, 1.25);
        let mix = |a: f32, b: f32| a + (b - a) * t;
        Self {
            width: mix(previous.width, next.width),
            height: mix(previous.height, next.height),
            arch: mix(previous.arch, next.arch),
            slant: mix(previous.slant, next.slant),
            spacing: mix(previous.spacing, next.spacing),
            y_offset: mix(previous.y_offset, next.y_offset),
            gaze_x: mix(previous.gaze_x, next.gaze_x),
            glow: mix(previous.glow, next.glow),
            sparkle: mix(previous.sparkle, next.sparkle),
            alpha: mix(previous.alpha, next.alpha),
            border_flow: 0.0,
            open_l: mix(previous.open_l, next.open_l),
            open_r: mix(previous.open_r, next.open_r),
            pupil_x: mix(previous.pupil_x, next.pupil_x),
            pupil_y: mix(previous.pupil_y, next.pupil_y),
            pupil_scale_l: mix(previous.pupil_scale_l, next.pupil_scale_l),
            pupil_scale_r: mix(previous.pupil_scale_r, next.pupil_scale_r),
            lid_curve_l: mix(previous.lid_curve_l, next.lid_curve_l),
            lid_curve_r: mix(previous.lid_curve_r, next.lid_curve_r),
            brow_tilt_l: mix(previous.brow_tilt_l, next.brow_tilt_l),
            brow_tilt_r: mix(previous.brow_tilt_r, next.brow_tilt_r),
            squash_y: mix(previous.squash_y, next.squash_y),
            glint_mix: mix(previous.glint_mix, next.glint_mix),
        }
        .clamped()
    }

    /// Largest absolute parametric delta between two poses; used by the
    /// crossfade diagnostics to prove transitions stay continuous.
    pub fn max_delta(previous: &EyeMorph, next: &EyeMorph) -> f32 {
        [
            previous.open_l - next.open_l,
            previous.open_r - next.open_r,
            previous.pupil_x - next.pupil_x,
            previous.pupil_y - next.pupil_y,
            previous.pupil_scale_l - next.pupil_scale_l,
            previous.pupil_scale_r - next.pupil_scale_r,
            previous.lid_curve_l - next.lid_curve_l,
            previous.lid_curve_r - next.lid_curve_r,
            (previous.brow_tilt_l - next.brow_tilt_l) / 32.0,
            (previous.brow_tilt_r - next.brow_tilt_r) / 32.0,
            previous.squash_y - next.squash_y,
            previous.glint_mix - next.glint_mix,
        ]
        .into_iter()
        .map(f32::abs)
        .fold(0.0, f32::max)
    }
}

/// Cubic smoothstep (`smoothstep3`) used by cross-expression blends.
pub fn smoothstep3(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Regular emotion transition curve: a small 12% anticipation over the first
/// 3 frames (0-50 ms) then an over-damped ease into the target over ~230 ms,
/// for a ~280 ms total transition. A negative blend means "overshoot back
/// toward the previous pose" (anticipation) rather than jumping forward.
pub fn emotion_transition_blend(elapsed_ms: f32) -> f32 {
    const ANTICIPATION_MS: f32 = 50.0;
    const TOTAL_MS: f32 = 280.0;
    if elapsed_ms <= 0.0 {
        return 0.0;
    }
    if elapsed_ms < ANTICIPATION_MS {
        return -0.12 * (PI * elapsed_ms / ANTICIPATION_MS).sin();
    }
    if elapsed_ms >= TOTAL_MS {
        return 1.0;
    }
    let t = (elapsed_ms - ANTICIPATION_MS) / (TOTAL_MS - ANTICIPATION_MS);
    smoothstep3(t)
}

/// Piecewise smooth keyframe sampler for frame-numbered screenplays.
pub fn sample_track(frame: f32, keys: &[(f32, f32)]) -> f32 {
    if keys.is_empty() {
        return 0.0;
    }
    if frame <= keys[0].0 {
        return keys[0].1;
    }
    for pair in keys.windows(2) {
        let (f0, v0) = pair[0];
        let (f1, v1) = pair[1];
        if frame <= f1 {
            let span = (f1 - f0).max(0.0001);
            let t = ((frame - f0) / span).clamp(0.0, 1.0);
            return v0 + (v1 - v0) * smoothstep3(t);
        }
    }
    keys[keys.len() - 1].1
}

impl EyeMorph {
    pub fn for_expression(expression: EyeExpression) -> Self {
        let mut morph = Self::for_expression_base(expression);
        morph.apply_parametric_profile(expression);
        morph.clamped()
    }

    fn for_expression_base(expression: EyeExpression) -> Self {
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
                ..Self::parametric_defaults()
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
                ..Self::parametric_defaults()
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
                ..Self::parametric_defaults()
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
                ..Self::parametric_defaults()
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
                ..Self::parametric_defaults()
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
                ..Self::parametric_defaults()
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
                ..Self::parametric_defaults()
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
                ..Self::parametric_defaults()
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
                ..Self::parametric_defaults()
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
                ..Self::parametric_defaults()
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
                ..Self::parametric_defaults()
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
                ..Self::parametric_defaults()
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
                ..Self::parametric_defaults()
            },
        }
    }

    /// Parametric profiles (SSOT) consumed by the continuous eye renderer.
    /// Legacy geometry fields stay for layout/weather compatibility, while
    /// every visible emotional nuance lives in the channels below.
    fn apply_parametric_profile(&mut self, expression: EyeExpression) {
        self.border_flow = 0.0;
        match expression {
            EyeExpression::Idle => {
                self.open_l = 1.0;
                self.open_r = 1.0;
                self.squash_y = 1.0;
                self.glint_mix = 0.55;
            }
            EyeExpression::Happy => {
                self.open_l = 0.24;
                self.open_r = 0.24;
                self.lid_curve_l = -1.0;
                self.lid_curve_r = -1.0;
                self.squash_y = 1.06;
                self.glint_mix = 0.78;
            }
            EyeExpression::Focus => {
                self.open_l = 0.58;
                self.open_r = 0.58;
                self.pupil_scale_l = 0.68;
                self.pupil_scale_r = 0.68;
                self.lid_curve_l = 0.16;
                self.lid_curve_r = 0.16;
                self.brow_tilt_l = 12.0;
                self.brow_tilt_r = -12.0;
                self.squash_y = 0.96;
                self.glint_mix = 0.48;
            }
            EyeExpression::Surprised => {
                self.open_l = 1.25;
                self.open_r = 1.25;
                self.pupil_scale_l = 1.25;
                self.pupil_scale_r = 1.25;
                self.brow_tilt_l = 10.0;
                self.brow_tilt_r = -10.0;
                self.squash_y = 1.12;
                self.glint_mix = 0.95;
            }
            EyeExpression::Sleep => {
                self.open_l = 0.12;
                self.open_r = 0.12;
                self.lid_curve_l = 0.45;
                self.lid_curve_r = 0.45;
                self.pupil_y = 0.65;
                self.pupil_scale_l = 0.72;
                self.pupil_scale_r = 0.72;
                self.squash_y = 0.92;
                self.glint_mix = 0.10;
            }
            EyeExpression::Listening => {
                self.open_l = 1.24;
                self.open_r = 1.24;
                self.pupil_scale_l = 1.20;
                self.pupil_scale_r = 1.20;
                self.pupil_y = -0.22;
                self.squash_y = 1.02;
                self.glint_mix = 0.68;
            }
            EyeExpression::Loading => {
                // Curious / Scanning: asymmetric winking inspection + head tilt.
                self.open_l = 0.46;
                self.open_r = 1.36;
                self.pupil_scale_l = 0.86;
                self.pupil_scale_r = 1.28;
                self.brow_tilt_l = -14.0;
                self.brow_tilt_r = 18.0;
                self.squash_y = 1.02;
                self.glint_mix = 0.62;
            }
            EyeExpression::Done => {
                self.open_l = 0.22;
                self.open_r = 0.22;
                self.lid_curve_l = -1.0;
                self.lid_curve_r = -1.0;
                self.squash_y = 1.05;
                self.glint_mix = 0.85;
            }
            EyeExpression::Warning => {
                self.open_l = 0.72;
                self.open_r = 0.72;
                self.pupil_scale_l = 0.72;
                self.pupil_scale_r = 0.72;
                self.brow_tilt_l = 24.0;
                self.brow_tilt_r = -24.0;
                self.lid_curve_l = 0.22;
                self.lid_curve_r = 0.22;
                self.squash_y = 0.98;
                self.glint_mix = 0.48;
            }
            EyeExpression::Peek => {
                self.open_l = 1.1;
                self.open_r = 1.14;
                self.pupil_x = 0.85;
                self.brow_tilt_r = -16.0;
                self.squash_y = 1.02;
                self.glint_mix = 0.58;
            }
            EyeExpression::Dizzy => {
                self.open_l = 1.0;
                self.open_r = 1.0;
                self.pupil_scale_l = 1.08;
                self.pupil_scale_r = 1.08;
                self.squash_y = 1.02;
                self.glint_mix = 0.64;
            }
            EyeExpression::Smug => {
                self.open_l = 0.70;
                self.open_r = 0.60;
                self.pupil_scale_l = 0.90;
                self.pupil_scale_r = 0.86;
                self.lid_curve_l = -0.22;
                self.lid_curve_r = -0.32;
                self.brow_tilt_l = -8.0;
                self.brow_tilt_r = -16.0;
                self.squash_y = 1.0;
                self.glint_mix = 0.52;
            }
            EyeExpression::Pocket => {
                self.open_l = 0.86;
                self.open_r = 0.86;
                self.pupil_scale_l = 0.86;
                self.pupil_scale_r = 0.86;
                self.squash_y = 0.95;
                self.glint_mix = 0.46;
            }
        }
        // Base half-height per expression; `open_*` multiplies this to produce
        // the final slot height (so 0.72 warning ~= 1.7 DIP half-height, 1.45
        // surprise ~= 4.5 DIP half-height — readable inside the safe box).
        self.height = match expression {
            EyeExpression::Idle => 2.20,
            EyeExpression::Happy => 0.82,
            EyeExpression::Focus => 2.00,
            EyeExpression::Surprised => 3.10,
            EyeExpression::Sleep => 1.80,
            EyeExpression::Listening => 2.10,
            EyeExpression::Loading => 2.20,
            EyeExpression::Done => 0.82,
            EyeExpression::Warning => 2.35,
            EyeExpression::Peek => 2.30,
            EyeExpression::Dizzy => 2.20,
            EyeExpression::Smug => 2.10,
            EyeExpression::Pocket => 2.00,
        };
    }
}

/// Calm, non-repetitive-looking Idle ambient beat. Most of each cycle is
/// centered rest; short smooth bells add one blink, one single glance (side
/// alternates per cycle) and one micro-expression accent (soft `^^` smile /
/// curious widen / gentle droop, cycling every three cycles). This replaces
/// the old continuous sine/ping-pong scan that looked like two dots endlessly
/// sliding left and right.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IdleAmbient {
    pub cycle_index: u64,
    pub blink: f32,
    pub glance: f32,
    pub smile: f32,
    pub widen: f32,
    pub droop: f32,
}

fn ambient_bell(phase: f32, start: f32, width: f32) -> f32 {
    if phase <= start || phase >= start + width || width <= 0.0 {
        return 0.0;
    }
    let t = (phase - start) / width;
    let s = (PI * t).sin();
    s * s
}

pub fn idle_ambient(seconds: f32, cycle_s: f32) -> IdleAmbient {
    let cycle = cycle_s.max(4.0);
    let total = seconds.max(0.0) / cycle;
    let cycle_index = total.floor() as u64;
    let phase = total - total.floor();
    // Slight deterministic jitter so the blink does not feel metronomic.
    let jitter = ((cycle_index % 4) as f32) * 0.012;
    let blink = ambient_bell(phase, 0.07 + jitter, 0.07);
    let dir = if cycle_index % 2 == 0 { 1.0 } else { -1.0 };
    let glance = dir * ambient_bell(phase, 0.28, 0.16);
    let accent = ambient_bell(phase, 0.58, 0.16);
    let (smile, widen, droop) = match cycle_index % 3 {
        0 => (accent, 0.0, 0.0),
        1 => (0.0, accent, 0.0),
        _ => (0.0, 0.0, accent),
    };
    IdleAmbient {
        cycle_index,
        blink,
        glance,
        smile,
        widen,
        droop,
    }
}

/// Evaluates one expression's frame-numbered screenplay at `elapsed_ms`.
/// All outputs are clamped to the safe parametric ranges so no timeline can
/// push an eye outside the slot or leave a stale arc after a switch.
pub fn scripted_pose(expression: EyeExpression, elapsed_ms: f32, now_ms: u64) -> EyeMorph {
    let mut m = EyeMorph::for_expression(expression);
    let frame = (elapsed_ms.max(0.0) / EYE_SCRIPT_FRAME_MS).max(0.0);
    match expression {
        EyeExpression::Idle => {
            // Calm ambient beat: centered open dots for most of the cycle,
            // with a quick blink, one brief side glance and a rotating
            // micro-expression accent (smile / widen / droop). Timeline is
            // driven by wall time so it stays continuous across loop wraps.
            let seconds = now_ms as f32 / 1000.0;
            let ambient = idle_ambient(seconds, 8.8);
            let mut open = 1.0 * (1.0 - 0.94 * ambient.blink);
            let mut lid = 0.0;
            let mut squash = 1.0;
            let mut spacing = 6.0;
            let mut scale = 1.0;
            if ambient.smile > 0.001 {
                let w = ambient.smile;
                open = open * (1.0 - w) + 0.20 * w;
                lid = lid * (1.0 - w) + -w;
                squash = squash * (1.0 - w) + 1.05 * w;
            }
            if ambient.widen > 0.001 {
                let w = ambient.widen;
                open *= 1.0 + 0.18 * w;
                squash += 0.04 * w;
                spacing *= 1.0 + 0.03 * w;
                scale *= 1.0 + 0.05 * w;
            }
            if ambient.droop > 0.001 {
                let w = ambient.droop;
                open *= 1.0 - 0.24 * w;
                squash *= 1.0 - 0.03 * w;
            }
            let open = open.clamp(0.0, 1.35);
            let breathe =
                1.0 + 0.035 * (seconds * 2.0 * PI / (EXPRESSION_BREATH_PERIOD_MS / 1000.0)).sin();
            m.width *= breathe;
            m.height *= breathe;
            m.spacing = spacing;
            m.open_l = open;
            m.open_r = open;
            m.squash_y = squash.clamp(0.88, 1.12);
            m.pupil_x = ambient.glance * 0.72;
            m.pupil_y = 0.0;
            m.pupil_scale_l = scale;
            m.pupil_scale_r = scale;
            m.lid_curve_l = lid;
            m.lid_curve_r = lid;
            m.brow_tilt_l = 0.0;
            m.brow_tilt_r = 0.0;
            m.glint_mix = 0.55 + 0.08 * (seconds * 2.0 * PI / 2.6).sin().abs();
            m.gaze_x = ambient.glance * 1.8;
            m.glow *=
                0.92 + 0.08 * (seconds * 2.0 * PI / (EXPRESSION_BREATH_PERIOD_MS / 1000.0)).sin();
        }
        EyeExpression::Loading => {
            // Curious / Scanning (108 frames, loops seamlessly).
            let f = frame % 108.0;
            m.open_l = sample_track(f, &[(0.0, 1.0), (24.0, 0.42), (73.0, 0.42), (108.0, 1.0)]);
            m.open_r = sample_track(f, &[(0.0, 1.0), (24.0, 1.42), (73.0, 1.42), (108.0, 1.0)]);
            m.pupil_scale_r =
                sample_track(f, &[(0.0, 1.0), (24.0, 1.32), (73.0, 1.32), (108.0, 1.0)]);
            m.pupil_scale_l = sample_track(f, &[(0.0, 1.0), (24.0, 0.86), (108.0, 1.0)]);
            m.pupil_x = sample_track(
                f,
                &[
                    (0.0, 0.0),
                    (25.0, -0.75),
                    (72.0, 0.75),
                    (96.0, 0.0),
                    (108.0, 0.0),
                ],
            );
            m.pupil_y = sample_track(f, &[(0.0, 0.0), (73.0, 0.0), (96.0, -0.65), (108.0, 0.0)]);
            m.brow_tilt_l =
                sample_track(f, &[(0.0, 0.0), (25.0, -14.0), (73.0, -14.0), (108.0, 0.0)]);
            m.brow_tilt_r =
                sample_track(f, &[(0.0, 0.0), (25.0, 18.0), (73.0, 18.0), (108.0, 0.0)]);
            m.squash_y = sample_track(
                f,
                &[
                    (0.0, 1.0),
                    (24.0, 1.12),
                    (73.0, 1.0),
                    (95.0, 1.14),
                    (108.0, 1.0),
                ],
            );
            m.glint_mix = 0.62;
            let seconds = now_ms as f32 / 1000.0;
            m.y_offset += 0.12 * (seconds * 3.0).sin();
        }
        EyeExpression::Happy => {
            // Happy / Ack / MediaSwitch (52 frames).
            m.open_l = sample_track(
                frame,
                &[
                    (0.0, 1.0),
                    (1.0, 0.65),
                    (4.0, 0.65),
                    (12.0, 0.25),
                    (36.0, 0.25),
                    (37.0, 0.25),
                    (44.0, 1.15),
                    (52.0, 1.0),
                ],
            );
            m.open_r = m.open_l;
            m.squash_y = sample_track(
                frame,
                &[
                    (0.0, 1.0),
                    (1.0, 0.84),
                    (4.0, 0.84),
                    (12.0, 1.12),
                    (36.0, 1.08),
                    (52.0, 1.0),
                ],
            );
            let lid = sample_track(
                frame,
                &[
                    (0.0, 0.0),
                    (4.0, 0.0),
                    (12.0, -1.0),
                    (36.0, -1.0),
                    (52.0, 0.0),
                ],
            );
            m.lid_curve_l = lid;
            m.lid_curve_r = lid;
            m.glint_mix = sample_track(
                frame,
                &[
                    (0.0, 0.55),
                    (12.0, 0.65),
                    (24.0, 0.90),
                    (36.0, 0.70),
                    (52.0, 0.55),
                ],
            );
            let bounce_elapsed = elapsed_ms.min(EXPRESSION_HAPPY_BOUNCE_MS);
            let bounce = -2.2 * (-bounce_elapsed * 5.5).exp() * (bounce_elapsed * 15.0).sin();
            m.y_offset += bounce;
        }
        EyeExpression::Done => {
            // Done (40 frames): smile arc holds, single soft glint, releases.
            let lid = sample_track(
                frame,
                &[
                    (0.0, 0.0),
                    (1.0, 0.0),
                    (8.0, -1.0),
                    (24.0, -1.0),
                    (40.0, 0.0),
                ],
            );
            m.lid_curve_l = lid;
            m.lid_curve_r = lid;
            m.open_l = sample_track(
                frame,
                &[
                    (0.0, 1.0),
                    (8.0, 0.22),
                    (24.0, 0.22),
                    (33.0, 1.05),
                    (40.0, 1.0),
                ],
            );
            m.open_r = m.open_l;
            m.glint_mix = sample_track(
                frame,
                &[(0.0, 0.55), (8.0, 0.85), (24.0, 0.85), (40.0, 0.55)],
            );
            m.squash_y = sample_track(frame, &[(0.0, 1.0), (8.0, 1.08), (24.0, 1.06), (40.0, 1.0)]);
        }
        EyeExpression::Listening => {
            // Listening (60-frame opening envelope, then a continuous soft
            // audio envelope). No modulo reset, so the loop boundary at frame
            // 60 has zero positional jump.
            let ramp = sample_track(
                frame,
                &[(0.0, 0.0), (15.0, 1.0), (45.0, 0.90), (60.0, 0.86)],
            );
            let breath = (frame / 60.0 * 2.0 * PI).sin();
            m.open_l = 1.0 + 0.28 * ramp + 0.04 * breath * ramp;
            m.open_r = m.open_l;
            m.pupil_scale_l = 1.0 + 0.25 * ramp + 0.04 * breath * ramp;
            m.pupil_scale_r = m.pupil_scale_l;
            m.pupil_y = -0.35 * ramp + 0.08 * breath * ramp;
            let env = (frame / 45.0 * PI).sin().abs() * ramp.min(1.0);
            m.squash_y = 1.02 + 0.11 * env;
            m.pupil_x = 0.35 * (frame / 45.0 * 2.0 * PI).sin() * env;
            m.glint_mix = 0.68 + 0.12 * env;
            let seconds = now_ms as f32 / 1000.0;
            m.gaze_x += 0.25 * (seconds * 2.2).sin();
        }
        EyeExpression::Surprised => {
            // Surprised / Alert: 1-3 frame wide pop, damped tremble, alert hold.
            m.open_l = sample_track(
                frame,
                &[
                    (0.0, 1.0),
                    (1.0, 1.45),
                    (3.0, 1.45),
                    (16.0, 1.30),
                    (22.0, 1.22),
                    (40.0, 1.22),
                ],
            );
            m.open_r = m.open_l;
            m.pupil_scale_l = sample_track(
                frame,
                &[(0.0, 1.0), (3.0, 1.40), (16.0, 1.28), (40.0, 1.22)],
            );
            m.pupil_scale_r = m.pupil_scale_l;
            m.squash_y = sample_track(
                frame,
                &[(0.0, 1.0), (3.0, 1.16), (16.0, 1.06), (40.0, 1.04)],
            );
            m.glint_mix = sample_track(
                frame,
                &[(0.0, 0.55), (3.0, 1.0), (16.0, 0.90), (40.0, 0.82)],
            );
            let tremble_frames = (frame - 4.0).clamp(0.0, 12.0);
            let decay = (1.0 - tremble_frames / 12.0).clamp(0.0, 1.0);
            m.pupil_x = 0.28 * decay * (tremble_frames * 0.9).sin();
            let brow = sample_track(
                frame,
                &[(0.0, 0.0), (3.0, 24.0), (16.0, 10.0), (40.0, 10.0)],
            );
            m.brow_tilt_l = brow;
            m.brow_tilt_r = -brow;
        }
        EyeExpression::Warning => {
            // Warning: furrowed warning brows, focused pupils, amber pulse and
            // continuous periodic ±0.45 alert side-glances. The scan uses a
            // continuous sine after its intro ramp instead of a modulo reset,
            // so frame 120 never snaps the brows/pupils back to neutral.
            let brow = sample_track(frame, &[(0.0, 0.0), (18.0, 24.0), (120.0, 24.0)]);
            m.brow_tilt_l = brow;
            m.brow_tilt_r = -brow;
            let settle = sample_track(frame, &[(0.0, 1.0), (18.0, 0.72), (120.0, 0.72)]);
            m.open_l = settle;
            m.open_r = settle;
            m.pupil_scale_l = settle;
            m.pupil_scale_r = settle;
            let scan_ramp = sample_track(frame, &[(18.0, 0.0), (24.0, 1.0), (120.0, 1.0)]);
            let scan = ((frame - 18.0).max(0.0) / 30.0 * PI).sin();
            m.pupil_x = 0.45 * scan * scan_ramp;
            m.glint_mix = 0.48 + 0.14 * (frame / 30.0 * PI).sin().abs();
            m.glow *= 0.88 + 0.12 * (now_ms as f32 / 1200.0 * PI).sin();
        }
        EyeExpression::Sleep => {
            // Sleepy / LowPower: 40 frames droop, 41-110 slow doze loop.
            let f = if frame <= 110.0 {
                frame
            } else {
                40.0 + (frame - 110.0) % 70.0
            };
            m.open_l = sample_track(
                f,
                &[
                    (0.0, 1.0),
                    (40.0, 0.28),
                    (55.0, 0.08),
                    (67.0, 0.08),
                    (85.0, 0.22),
                    (110.0, 0.28),
                ],
            );
            m.open_r = m.open_l;
            m.lid_curve_l = sample_track(f, &[(0.0, 0.0), (40.0, 0.45), (110.0, 0.45)]);
            m.lid_curve_r = m.lid_curve_l;
            m.pupil_y = sample_track(f, &[(0.0, 0.0), (40.0, 0.65), (110.0, 0.65)]);
            m.glint_mix = sample_track(f, &[(0.0, 0.55), (40.0, 0.16), (110.0, 0.16)]);
            m.squash_y = sample_track(f, &[(0.0, 1.0), (40.0, 0.92), (110.0, 0.92)]);
        }
        EyeExpression::Focus => {
            let seconds = now_ms as f32 / 1000.0;
            let pulse = 0.5 + 0.5 * (seconds * 1.8).sin();
            m.open_l = 0.58 + 0.05 * pulse;
            m.open_r = m.open_l;
            m.pupil_x = 0.18 * (seconds * 1.2).sin();
            m.squash_y = 0.96;
        }
        EyeExpression::Peek => {
            let seconds = now_ms as f32 / 1000.0;
            m.pupil_x += 0.12 * (seconds * 3.0).sin();
            m.open_l = 1.10 + 0.04 * (seconds * 2.2).sin();
            m.open_r = m.open_l + 0.04;
        }
        EyeExpression::Dizzy => {
            let seconds = now_ms as f32 / 1000.0;
            m.pupil_x = 0.75 * (seconds * 5.2).sin();
            m.pupil_y = 0.55 * (seconds * 4.1).cos();
            m.lid_curve_l = 0.25 * (seconds * 3.4).sin();
            m.lid_curve_r = -m.lid_curve_l;
            m.brow_tilt_l = 14.0 * (seconds * 3.0).sin();
            m.brow_tilt_r = -m.brow_tilt_l;
            m.squash_y = 1.0 + 0.08 * (seconds * 4.4).sin();
        }
        EyeExpression::Smug => {
            let seconds = now_ms as f32 / 1000.0;
            m.open_l = 0.70 + 0.04 * (seconds * 1.6).sin();
            m.open_r = 0.60 + 0.04 * (seconds * 1.6).sin();
            m.pupil_x += 0.18 * (seconds * 1.8).sin();
            m.y_offset += 0.12 * (seconds * 1.7).sin();
        }
        EyeExpression::Pocket => {
            let seconds = now_ms as f32 / 1000.0;
            m.spacing *= 1.0 - 0.06 * (seconds * 2.2).sin().abs();
            m.squash_y = 0.95 + 0.03 * (seconds * 2.2).sin();
        }
    }
    m.clamped()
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
    /// Pose source for the smooth crossfade during the first ~280 ms after a
    /// switch. Blending through `smoothstep3` prevents stale smile arcs (`^^`)
    /// or warning brows from popping in/out across expression states.
    pub previous: EyeExpression,
    pub previous_started_at_ms: u64,
    /// Number of expression switches and the largest single transition delta
    /// (diagnostics for the signature/regression tests).
    pub transitions: u64,
    pub last_crossfade_delta: f32,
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
            previous: EyeExpression::Idle,
            previous_started_at_ms: 0,
            transitions: 0,
            last_crossfade_delta: 0.0,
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
        if self.current != next {
            let delta = EyeMorph::max_delta(
                &EyeMorph::for_expression(self.current),
                &EyeMorph::for_expression(next),
            );
            self.previous = self.current;
            self.previous_started_at_ms = self.started_at_ms;
            self.transitions = self.transitions.saturating_add(1);
            self.last_crossfade_delta = delta;
        }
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
            Some(overlay)
                if !(base == EyeExpression::Surprised && overlay != EyeExpression::Surprised) =>
            {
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

    /// True while the current expression still has a live crossfade from the
    /// previous pose; used to keep the 16 ms cadence during transitions and
    /// release it once the ~280 ms blend has settled.
    pub fn transition_active(&self, now_ms: u64) -> bool {
        self.previous != self.current
            && now_ms.saturating_sub(self.started_at_ms) < EXPRESSION_TRANSITION_MS
    }

    /// Snapshot of the eye morph targets at `now_ms`, driven by the
    /// frame-numbered screenplays and a smooth crossfade from the previous
    /// pose. The renderer consumes these targets through per-channel springs.
    pub fn eye_target(&self, now_ms: u64) -> EyeMorph {
        let elapsed_ms = now_ms.saturating_sub(self.started_at_ms) as f32;
        let current = scripted_pose(self.current, elapsed_ms, now_ms);
        if self.previous == self.current || elapsed_ms >= EXPRESSION_TRANSITION_MS as f32 {
            return current;
        }
        let previous = scripted_pose(
            self.previous,
            now_ms.saturating_sub(self.previous_started_at_ms) as f32,
            now_ms,
        );
        let blend = emotion_transition_blend(elapsed_ms);
        EyeMorph::lerp(previous, current, blend)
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
        // Idle rests centered most of the time with one brief single glance
        // per 8.8 s cycle (not a constant left/right ping-pong).
        let gaze_rest = machine.eye_target(0);
        let glance_ms = (8.8_f32 * 0.36 * 1000.0) as u64;
        let gaze_side = machine.eye_target(glance_ms);
        assert!(gaze_rest.gaze_x.abs() < 0.01);
        assert!(
            gaze_side.gaze_x.abs() > 1.0,
            "expected single glance, got {}",
            gaze_side.gaze_x
        );
        let after_glance = machine.eye_target((8.8_f32 * 0.50 * 1000.0) as u64);
        assert!(
            after_glance.gaze_x.abs() < 0.05,
            "gaze returns to center after glance"
        );
        // Different cycles vary expression (blink / smile / widen / droop).
        let blink_probe = machine.eye_target((8.8_f32 * 0.105 * 1000.0) as u64);
        assert!(blink_probe.open_l < 0.4, "idle should blink once per cycle");
        let smile_probe = machine.eye_target((8.8_f32 * 0.66 * 1000.0) as u64);
        let widen_probe = machine.eye_target((8.8_f32 * 1.66 * 1000.0) as u64);
        let droop_probe = machine.eye_target((8.8_f32 * 2.66 * 1000.0) as u64);
        assert!(
            smile_probe.lid_curve_l < -0.7,
            "cycle 0 accent should be a soft smile arc"
        );
        assert!(widen_probe.open_l > smile_probe.open_l && widen_probe.open_l > 1.0);
        assert!(droop_probe.open_l < widen_probe.open_l);
        let start = 1250;
        let blink = machine.blink_at(start + EXPRESSION_IDLE_BLINK_MS / 2);
        assert!(blink > 0.9, "expected gentle idle blink, got {blink}");
        assert!(machine.blink_at(100) < 0.05);
        let mut happy = ExpressionMachine::default();
        let media = event(EventKind::Media, "Song");
        happy.sync(1000, Some(&media), false);
        let early = happy.eye_target(1000 + 200);
        let late = happy.eye_target(1000 + 1500).y_offset;
        assert!(
            early.lid_curve_l < -0.05,
            "expected smile arc to be crossfading in: {}",
            early.lid_curve_l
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
        assert!(focus.slant > 0.4 && focus.border_flow == 0.0);
        assert!(focus.open_l < 0.7 && focus.brow_tilt_l.abs() > 8.0);
        assert!(surprised.height > idle.height * 1.4);
        assert_eq!(surprised.sparkle, 0.0, "sparkle is a transient peak only");
        assert!(sleep.alpha > 0.0 && sleep.alpha < 0.5);
        assert!(sleep.open_l <= 0.2 && sleep.lid_curve_l > 0.3 && sleep.pupil_y > 0.5);
        assert!(listening.gaze_x > 0.5 && listening.open_l > 1.1);
        assert!(loading.open_l < 0.6 && loading.open_r > 1.2);
        assert!(loading.brow_tilt_l < 0.0 && loading.brow_tilt_r > 0.0);
        assert!(done.arch > 1.0 && done.lid_curve_l <= -0.9);
        assert_eq!(done.sparkle, 0.0, "done keeps a clean arc without stickers");
        assert!(
            warning.open_l < 0.85 && warning.pupil_scale_l < 0.8 && warning.brow_tilt_l >= 20.0
        );
        assert!(peek.gaze_x > 1.5 && peek.pupil_x > 0.5);
        assert!(dizzy.width < idle.width);
        assert!(smug.arch > 0.8 && smug.open_l > smug.open_r);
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
    fn parametric_channels_clamp_to_safe_ranges_and_screenplays_stay_in_bounds() {
        let wild = EyeMorph {
            open_l: -4.0,
            open_r: 9.0,
            pupil_x: -3.0,
            pupil_y: 3.0,
            pupil_scale_l: 0.01,
            pupil_scale_r: 9.0,
            lid_curve_l: -9.0,
            lid_curve_r: 9.0,
            brow_tilt_l: -90.0,
            brow_tilt_r: 90.0,
            squash_y: 0.01,
            glint_mix: 5.0,
            ..EyeMorph::for_expression(EyeExpression::Idle)
        }
        .clamped();
        assert_eq!(wild.open_l, EYE_OPEN_MIN);
        assert_eq!(wild.open_r, EYE_OPEN_MAX);
        assert_eq!(wild.pupil_x, EYE_PUPIL_MIN);
        assert_eq!(wild.pupil_y, EYE_PUPIL_MAX);
        assert_eq!(wild.pupil_scale_l, EYE_PUPIL_SCALE_MIN);
        assert_eq!(wild.pupil_scale_r, EYE_PUPIL_SCALE_MAX);
        assert_eq!(wild.lid_curve_l, EYE_LID_CURVE_MIN);
        assert_eq!(wild.lid_curve_r, EYE_LID_CURVE_MAX);
        assert_eq!(wild.brow_tilt_l, EYE_BROW_TILT_MIN_DEG);
        assert_eq!(wild.brow_tilt_r, EYE_BROW_TILT_MAX_DEG);
        assert_eq!(wild.squash_y, EYE_SQUASH_MIN);
        assert_eq!(wild.glint_mix, EYE_GLINT_MAX);
        assert_eq!(wild.border_flow, 0.0);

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
        for expression in all {
            for step in 0..=260u64 {
                let frame_ms = step as f32 * EYE_SCRIPT_FRAME_MS;
                for now in [0u64, 1000, 2500, 4000, 7777] {
                    let pose = scripted_pose(expression, frame_ms, now);
                    assert!(
                        (EYE_OPEN_MIN..=EYE_OPEN_MAX).contains(&pose.open_l),
                        "{expression:?} open_l"
                    );
                    assert!(
                        (EYE_OPEN_MIN..=EYE_OPEN_MAX).contains(&pose.open_r),
                        "{expression:?} open_r"
                    );
                    assert!(
                        (EYE_PUPIL_MIN..=EYE_PUPIL_MAX).contains(&pose.pupil_x),
                        "{expression:?} pupil_x"
                    );
                    assert!(
                        (EYE_PUPIL_MIN..=EYE_PUPIL_MAX).contains(&pose.pupil_y),
                        "{expression:?} pupil_y"
                    );
                    assert!(
                        (EYE_PUPIL_SCALE_MIN..=EYE_PUPIL_SCALE_MAX).contains(&pose.pupil_scale_l)
                    );
                    assert!(
                        (EYE_PUPIL_SCALE_MIN..=EYE_PUPIL_SCALE_MAX).contains(&pose.pupil_scale_r)
                    );
                    assert!((EYE_LID_CURVE_MIN..=EYE_LID_CURVE_MAX).contains(&pose.lid_curve_l));
                    assert!((EYE_LID_CURVE_MIN..=EYE_LID_CURVE_MAX).contains(&pose.lid_curve_r));
                    assert!(
                        (EYE_BROW_TILT_MIN_DEG..=EYE_BROW_TILT_MAX_DEG).contains(&pose.brow_tilt_l)
                    );
                    assert!(
                        (EYE_BROW_TILT_MIN_DEG..=EYE_BROW_TILT_MAX_DEG).contains(&pose.brow_tilt_r)
                    );
                    assert!((EYE_SQUASH_MIN..=EYE_SQUASH_MAX).contains(&pose.squash_y));
                    assert!((EYE_GLINT_MIN..=EYE_GLINT_MAX).contains(&pose.glint_mix));
                    assert_eq!(pose.border_flow, 0.0);
                }
            }
        }
    }

    #[test]
    fn screenplays_loop_without_boundary_jumps() {
        for (expression, loop_ms) in [
            (EyeExpression::Idle, 4000u64),
            (EyeExpression::Loading, 108 * 16),
            (EyeExpression::Warning, 120 * 16),
            (EyeExpression::Sleep, 110 * 16),
        ] {
            let before = scripted_pose(expression, loop_ms as f32 - 1.0, 0);
            let after = scripted_pose(expression, loop_ms as f32 + 1.0, 0);
            let delta = EyeMorph::max_delta(&before, &after);
            assert!(
                delta < 0.06,
                "{expression:?} loop boundary jump too large: {delta}"
            );
        }
        // Warning keeps continuous scan phases across repeated periods.
        let w0 = scripted_pose(EyeExpression::Warning, 120.0 * EYE_SCRIPT_FRAME_MS, 0);
        let w1 = scripted_pose(EyeExpression::Warning, 121.0 * EYE_SCRIPT_FRAME_MS, 0);
        assert!(EyeMorph::max_delta(&w0, &w1) < 0.08);
        assert!(
            w0.brow_tilt_l > 20.0,
            "warning brows must not reset at frame 120"
        );
    }

    #[test]
    fn transition_active_covers_anticipation_and_settle_window() {
        let mut machine = ExpressionMachine::default();
        let media = event(EventKind::Media, "Song").with_lifetime_ms(10_000);
        assert!(machine.sync(1000, Some(&media), false));
        assert!(machine.transition_active(1000));
        assert!(machine.transition_active(1000 + EXPRESSION_TRANSITION_MS - 1));
        assert!(!machine.transition_active(1000 + EXPRESSION_TRANSITION_MS));
        assert!(!ExpressionMachine::default().transition_active(5000));
    }

    #[test]
    fn expression_switch_crossfades_with_anticipation_and_never_keeps_stale_arc() {
        let mut machine = ExpressionMachine::default();
        let media = event(EventKind::Media, "Song").with_lifetime_ms(10_000);
        let t0 = 2000u64;
        assert!(machine.sync(t0, Some(&media), false));
        assert_eq!(machine.current, EyeExpression::Happy);
        assert_eq!(machine.transitions, 1);
        assert!(machine.last_crossfade_delta > 0.0);
        // First 50 ms is reverse anticipation: the pose moves slightly back
        // toward the previous (Idle) pose before easing into Happy.
        let start = scripted_pose(EyeExpression::Idle, 0.0, t0);
        let early = machine.eye_target(t0 + 25);
        let mid = machine.eye_target(t0 + 140);
        let end = machine.eye_target(t0 + 300);
        let happy = EyeMorph::for_expression(EyeExpression::Happy);
        assert!(
            early.open_l > start.open_l,
            "anticipation should overshoot slightly back toward the previous pose: {} vs {}",
            early.open_l,
            start.open_l
        );
        assert!(
            (early.open_l - happy.open_l).abs() > 0.2,
            "25 ms is still near the previous pose"
        );
        assert!(
            mid.lid_curve_l < -0.05,
            "crossfade should interpolate the smile arc"
        );
        assert!(end.lid_curve_l < -0.5 || end.open_l < 0.8);
        // Reset back to Idle while the smile is still on screen: the `^^` arc
        // crossfades to zero instead of popping or lingering as a stale frame.
        machine.reset(t0 + 300);
        assert_eq!(machine.current, EyeExpression::Idle);
        let a = machine.eye_target(t0 + 303);
        let b = machine.eye_target(t0 + 470);
        let c = machine.eye_target(t0 + 590);
        assert!(
            a.lid_curve_l < -0.05,
            "previous pose is still present at crossfade start"
        );
        assert!(
            b.lid_curve_l.abs() < a.lid_curve_l.abs(),
            "smile arc must be fading out"
        );
        assert!(c.lid_curve_l.abs() < 0.08, "no stale ^^ arc after 280 ms");
    }

    #[test]
    fn enlarged_idle_eyes_keep_a_higher_share_of_the_capsule() {
        use crate::island::model::{IDLE_HEIGHT_DIP, IDLE_WIDTH_DIP};
        let idle = EyeMorph::for_expression(EyeExpression::Idle);
        let pair_width = 2.0 * (idle.spacing + idle.width);
        let pair_height = 2.0 * idle.height;
        assert!(pair_width / IDLE_WIDTH_DIP > 10.8 / 60.0);
        assert!(pair_height / IDLE_HEIGHT_DIP > 3.0 / 20.0);
        assert!((1.4..=1.5).contains(&EYE_VECTOR_SCALE));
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
