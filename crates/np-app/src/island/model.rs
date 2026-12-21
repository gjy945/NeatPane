//! Dynamic Island state machine, priority queue and spring engine.
//!
//! Pure data/logic so every transition, preemption rule and spring parameter
//! can be unit-tested without a window. The window/render integration lives in
//! `app/app_island.rs`.

use super::expression::{
    sample_track, ExpressionMachine, EyeExpression, EyeMorph, EXPRESSION_SQUINT_RELEASE_BUFFER_MS,
};
use super::weather::{apply_weather_mood, WeatherIcon};

/// Unified spring stiffness (`k`) shared by width, height, radius, padding,
/// content opacity, progress fill and highlight glow.
pub const SPRING_STIFFNESS: f32 = 400.0;
/// Slightly under-damped (zeta < 1) for a short, soft ~2 % overshoot with no
/// ringing (tuned closer to tactile hover/press response). The same curve is
/// used for every morph channel and stays stable at 60–240 Hz frames.
pub const SPRING_DAMPING_RATIO: f32 = 0.78;
pub const SPRING_MASS: f32 = 1.0;
/// Fixed integration substep; multiple substeps keep the ODE stable at any
/// timer jitter (16–50 ms frames).
pub const SPRING_SUBSTEP_SECONDS: f32 = 1.0 / 120.0;

/// Horizontal safe margin on each side of the monitor work area.
pub const SAFE_MARGIN_DIP: f32 = 24.0;
/// Absolute max width of the island (Compact and Split are clamped lower).
pub const MAX_WIDTH_DIP: f32 = 380.0;
pub const COMPACT_MAX_WIDTH_DIP: f32 = 320.0;
/// Idle capsule (v5.9): 88x26 keeps the two idle eyes readable and matches
/// the first resident tier so Idle <-> Resident never changes capsule length.
pub const IDLE_WIDTH_DIP: f32 = 88.0;
/// Hidden idle form: a slim flush strip attached to the docked edge.
pub const HIDDEN_LINE_HEIGHT_DIP: f32 = 10.0;
pub const HIDDEN_LINE_RADIUS_DIP: f32 = 5.0;
/// Idle shares the 28 DIP resident height (v5.9) so Idle <-> Resident never
/// bounces 26/28 on promotion/collapse.
pub const IDLE_HEIGHT_DIP: f32 = 28.0;
pub const IDLE_RADIUS_DIP: f32 = 14.0;
pub const EXPANDED_SINGLE_WIDTH_DIP: f32 = 376.0;
pub const EXPANDED_SINGLE_HEIGHT_DIP: f32 = 60.0;
pub const EXPANDED_DUAL_WIDTH_DIP: f32 = 380.0;
pub const EXPANDED_DUAL_HEIGHT_DIP: f32 = 76.0;
/// Right spectrum strip: a narrow 64 DIP strip at the far right of the 380 DIP
/// single island (16.8% <= 18% total width). There is no separate cabin shell.
pub const EXPANDED_DUAL_SECOND_WIDTH_DIP: f32 = 64.0;
/// Single source of truth for the rounded shell radii and inner paddings
/// (DIP). `layout_for` and every renderer measure use these tokens.
pub const EXPANDED_DUAL_RADIUS_DIP: f32 = 22.0;
pub const EXPANDED_DUAL_PAD_X_DIP: f32 = 14.0;
pub const EXPANDED_DUAL_PAD_Y_DIP: f32 = 8.0;
pub const EXPANDED_SINGLE_RADIUS_DIP: f32 = 30.0;
pub const EXPANDED_SINGLE_PAD_X_DIP: f32 = 18.0;
pub const EXPANDED_SINGLE_PAD_Y_DIP: f32 = 10.0;
pub const RESIDENT_PAD_X_DIP: f32 = 12.0;
pub const RESIDENT_PAD_Y_DIP: f32 = 4.0;
/// Expanded eyes scale down mildly to 0.94 of the resident vector.
pub const EXPANDED_EYE_SCALE_DIP: f32 = 0.94;
/// Expanded card yields back automatically when the pointer stays away this
/// long (only for user-pinned expanded cards).
pub const EXPANDED_AWAY_COLLAPSE_MS: u64 = 900;
/// Kept for callers/tests that refer to the maximum expanded footprint.
pub const EXPANDED_WIDTH_DIP: f32 = EXPANDED_DUAL_WIDTH_DIP;
pub const EXPANDED_HEIGHT_DIP: f32 = EXPANDED_DUAL_HEIGHT_DIP;
pub const SPLIT_HEIGHT_DIP: f32 = 48.0;
pub const COMPACT_HEIGHT_DIP: f32 = 40.0;
/// No visual gap between the left info column and the far-right spectrum
/// strip: both live inside one continuous rounded island body.
pub const SPLIT_GAP_DIP: f32 = 0.0;
/// Idle-only pointer micro-interaction. Hover gently inflates the resting
/// capsule; pressing compresses it for an elastic release rebound. Hover never
/// opens the large dual-cabin card.
pub const IDLE_HOVER_SCALE: f32 = 1.08;
pub const IDLE_PRESS_SCALE: f32 = 0.94;
pub const IDLE_HOVER_TOLERANCE_DIP: f32 = 3.0;
/// Gaze follow tuning (DIP unless noted). The sensing radius and max eye
/// offset are scaled by monitor DPI in physical pixels.
pub const GAZE_RADIUS_DIP: f32 = 192.0;
pub const GAZE_MAX_OFFSET_DIP: f32 = 2.6;
pub const GAZE_VERTICAL_FACTOR: f32 = 0.55;
pub const GAZE_STILL_TIMEOUT_MS: u64 = 1200;
pub const GAZE_STIFFNESS: f32 = 80.0;
pub const GAZE_DAMPING_RATIO: f32 = 0.62;
pub const GAZE_MASS: f32 = 1.0;
pub const GAZE_SUBSTEP_SECONDS: f32 = 1.0 / 120.0;
pub const EXPANDED_TIMEOUT_MS: u64 = 6000;
pub const ECHO_DURATION_MS: u64 = 560;
pub const MAX_QUEUE_LEN: usize = 8;
/// Bounded persisted notification history (most recent last).
pub const MAX_HISTORY_LEN: usize = 32;

/// Resident ("收口驻留") slim shell dimensions. Stage 2 keeps a light visual
/// anchor (mini waveform / progress dot / breathing eyes) without covering
/// captions or tabs underneath.
pub const RESIDENT_HEIGHT_DIP: f32 = 28.0;
pub const RESIDENT_RADIUS_DIP: f32 = 14.0;
// v5.9 resident width tiers (DIP):
// - pure Idle / emotion overlay without indicator: 84-88 (exactly Idle 88)
// - regular indicator (Progress / TaskComplete/Done / expression glyph): 96-104
// - Alert indicator: 96
// - Media (eyes + 7-bar spectrum): 112-120 (116)
pub const RESIDENT_MEDIA_WIDTH_DIP: f32 = 116.0;
pub const RESIDENT_TASK_WIDTH_DIP: f32 = 100.0;
/// Alert keeps a distinct 92 DIP width (8 DIP narrower than the regular
/// 100 DIP Progress/Done tier) so warning capsules read differently.
pub const RESIDENT_ALERT_WIDTH_DIP: f32 = 92.0;
pub const RESIDENT_DONE_WIDTH_DIP: f32 = 100.0;
pub const RESIDENT_DEFAULT_WIDTH_DIP: f32 = IDLE_WIDTH_DIP;
/// Horizontal eye slot from the left content padding (DIP) and per-kind
/// indicator slot widths; kept here so drawing and tests share one source.
pub const RESIDENT_EYE_SLOT_DIP: f32 = 24.0;
pub const RESIDENT_MEDIA_SLOT_DIP: f32 = 42.0;
pub const RESIDENT_PROGRESS_SLOT_DIP: f32 = 32.0;
pub const RESIDENT_GLYPH_SLOT_DIP: f32 = 20.0;
/// Vertical (left/right edge) Idle anchor: a slim side pill.
/// Side-docked anchors are the exact 90° rotation of the top/bottom ones:
/// a 28 DIP wide vertical capsule whose length equals the horizontal width
/// (Idle 88, Media 116, Progress/Done 100, Alert 92). Same radius 14.
pub const IDLE_VERTICAL_WIDTH_DIP: f32 = IDLE_HEIGHT_DIP;
pub const IDLE_VERTICAL_HEIGHT_DIP: f32 = IDLE_WIDTH_DIP;
/// Rotated resident slots: eye slot at the top (24 DIP), indicator slot at
/// the bottom (Media 42 / Progress 32 / glyph 20 DIP), end padding 12 DIP,
/// cross-axis padding 5 DIP (mirrors the horizontal 12/5 paddings).
pub const RESIDENT_VERTICAL_END_PAD_DIP: f32 = 12.0;
pub const RESIDENT_VERTICAL_CROSS_PAD_DIP: f32 = 5.0;

/// Resident TTL (阶段 3 宽容期) before a session is finally recycled.
/// Media keeps refreshing while playback continues; once paused/stopped it
/// stays resident for the generous pause tolerance before returning to Idle.
pub const MEDIA_PAUSED_TTL_MS: u64 = 25_000;
pub const MEDIA_PLAYING_KEEPALIVE_MS: u64 = 30_000;
pub const FOCUS_TTL_MS: u64 = 60_000;
pub const HAPPY_TTL_MS: u64 = 1_800;
pub const DONE_TTL_MS: u64 = 3_000;
pub const ALERT_UNREAD_TTL_MS: u64 = 45_000;
pub const HOTKEY_TTL_MS: u64 = 4_000;

/// Dizzy easter egg: 4 triggers within 1 s + short input throttle/cooldown.
/// Dizzy is a rare explicit burst egg (v5.8): 6 clicks inside 1 s and a long
/// cooldown so ordinary rapid clicks only renew the Held smile instead of
/// flickering into DizzyOverload.
pub const DIZZY_BURST_WINDOW_MS: u64 = 1_000;
pub const DIZZY_BURST_COUNT: usize = 6;
pub const DIZZY_COOLDOWN_MS: u64 = 5_000;
pub const DIZZY_INPUT_THROTTLE_MS: u64 = 250;
/// "调皮微闪避" (idle-only spring dodge) tuning in DIP / ms.
pub const DODGE_TRIGGER_DISTANCE_DIP: f32 = 18.0;
pub const DODGE_SHIFT_DIP: f32 = 46.0;
pub const DODGE_HOLD_MS: u64 = 1_400;
pub const DODGE_COOLDOWN_MS: u64 = 1_800;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpringConfig {
    pub stiffness: f32,
    pub damping_ratio: f32,
    pub mass: f32,
    pub substep_seconds: f32,
}

pub const ISLAND_SPRING: SpringConfig = SpringConfig {
    stiffness: SPRING_STIFFNESS,
    damping_ratio: SPRING_DAMPING_RATIO,
    mass: SPRING_MASS,
    substep_seconds: SPRING_SUBSTEP_SECONDS,
};

/// Regular emotion-pose spring: over-damped, slightly elastic, ~280 ms settle.
pub const EMOTION_SPRING: SpringConfig = SpringConfig {
    stiffness: 280.0,
    damping_ratio: 0.84,
    mass: 1.0,
    substep_seconds: SPRING_SUBSTEP_SECONDS,
};

/// Biological blink channels: closing is fast and decisive, opening is soft.
pub const EYE_BLINK_CLOSE_SPRING: SpringConfig = SpringConfig {
    stiffness: 680.0,
    damping_ratio: 0.92,
    mass: 1.0,
    substep_seconds: SPRING_SUBSTEP_SECONDS,
};
pub const EYE_BLINK_OPEN_SPRING: SpringConfig = SpringConfig {
    stiffness: 240.0,
    damping_ratio: 0.76,
    mass: 1.0,
    substep_seconds: SPRING_SUBSTEP_SECONDS,
};

/// Low-damping smoothing used by the Idle gaze follower and its return to
/// center. Kept separate from the shell spring so the eyes can lag softly
/// behind the cursor without affecting capsule geometry.
pub const GAZE_SPRING: SpringConfig = SpringConfig {
    stiffness: GAZE_STIFFNESS,
    damping_ratio: GAZE_DAMPING_RATIO,
    mass: GAZE_MASS,
    substep_seconds: GAZE_SUBSTEP_SECONDS,
};

/// One damped harmonic oscillator channel.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SpringValue {
    pub value: f32,
    pub target: f32,
    pub velocity: f32,
}

impl SpringValue {
    pub fn new(value: f32) -> Self {
        Self {
            value,
            target: value,
            velocity: 0.0,
        }
    }

    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    pub fn snap(&mut self, value: f32) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
    }

    pub fn is_settled(&self) -> bool {
        (self.value - self.target).abs() < 0.01 && self.velocity.abs() < 0.05
    }

    /// Semi-implicit Euler integration in fixed substeps.
    pub fn step(&mut self, dt_seconds: f32, config: SpringConfig) {
        if dt_seconds <= 0.0 || self.is_settled() {
            self.value = self.target;
            self.velocity = 0.0;
            return;
        }
        let damping = 2.0 * config.damping_ratio * (config.stiffness * config.mass).sqrt();
        let mut remaining = dt_seconds.min(0.1);
        while remaining > 0.0 {
            let h = remaining.min(config.substep_seconds);
            let acceleration = (-config.stiffness * (self.value - self.target)
                - damping * self.velocity)
                / config.mass;
            self.velocity += acceleration * h;
            self.value += self.velocity * h;
            remaining -= h;
        }
        if self.is_settled() {
            self.value = self.target;
            self.velocity = 0.0;
        }
    }
}

/// Smooth gaze target from a cursor offset in DIP. Zero at the capsule center
/// and at/beyond the sensing radius, peaking at half the radius with a
/// continuous `4·s·(1-s)` envelope so the eyes never snap at the boundary.
pub fn gaze_offset_dip(dx_dip: f32, dy_dip: f32) -> (f32, f32) {
    let radius = GAZE_RADIUS_DIP.max(1.0);
    let distance = (dx_dip * dx_dip + dy_dip * dy_dip).sqrt();
    if distance <= 0.001 || distance >= radius {
        return (0.0, 0.0);
    }
    let s = distance / radius;
    let amplitude = 4.0 * s * (1.0 - s);
    let ux = dx_dip / distance;
    let uy = dy_dip / distance;
    (
        GAZE_MAX_OFFSET_DIP * ux * amplitude,
        GAZE_MAX_OFFSET_DIP * uy * amplitude * GAZE_VERTICAL_FACTOR,
    )
}

/// Stateful Idle gaze follower: tracks global cursor movement, returns to
/// center after the cursor stays still or leaves the sensing radius, and
/// integrates with the low-damping `GAZE_SPRING`.
#[derive(Clone, Debug)]
pub struct GazeFollow {
    pub x: SpringValue,
    pub y: SpringValue,
    last_cursor_px: Option<(i32, i32)>,
    last_moved_ms: u64,
}

impl Default for GazeFollow {
    fn default() -> Self {
        Self {
            x: SpringValue::new(0.0),
            y: SpringValue::new(0.0),
            last_cursor_px: None,
            last_moved_ms: 0,
        }
    }
}

impl GazeFollow {
    /// Clears the current target but lets the spring glide back to center.
    pub fn clear_target(&mut self) {
        self.x.set_target(0.0);
        self.y.set_target(0.0);
        self.last_cursor_px = None;
    }

    /// Snaps back to center immediately (fullscreen / dormancy reset).
    pub fn reset(&mut self) {
        self.x.snap(0.0);
        self.y.snap(0.0);
        self.last_cursor_px = None;
        self.last_moved_ms = 0;
    }

    /// Feeds one cursor sample in physical pixels. `center_px` is the Idle
    /// capsule center; positions are converted to DIP with `scale`.
    pub fn update_cursor(
        &mut self,
        now_ms: u64,
        cursor_px: Option<(i32, i32)>,
        center_px: Option<(i32, i32)>,
        scale: f32,
    ) {
        let Some(cursor) = cursor_px else {
            self.clear_target();
            return;
        };
        let moved = match self.last_cursor_px {
            Some(previous) => previous != cursor,
            None => true,
        };
        self.last_cursor_px = Some(cursor);
        if moved {
            self.last_moved_ms = now_ms;
        }
        let Some(center) = center_px else {
            self.x.set_target(0.0);
            self.y.set_target(0.0);
            return;
        };
        if now_ms.saturating_sub(self.last_moved_ms) >= GAZE_STILL_TIMEOUT_MS {
            self.x.set_target(0.0);
            self.y.set_target(0.0);
            return;
        }
        let scale = scale.max(0.5);
        let dx_dip = (cursor.0 - center.0) as f32 / scale;
        let dy_dip = (cursor.1 - center.1) as f32 / scale;
        let (target_x, target_y) = gaze_offset_dip(dx_dip, dy_dip);
        self.x.set_target(target_x);
        self.y.set_target(target_y);
    }

    pub fn step(&mut self, dt_seconds: f32) -> bool {
        let before = (self.x.value, self.x.velocity, self.y.value, self.y.velocity);
        self.x.step(dt_seconds, GAZE_SPRING);
        self.y.step(dt_seconds, GAZE_SPRING);
        before != (self.x.value, self.x.velocity, self.y.value, self.y.velocity)
    }

    pub fn is_settled(&self) -> bool {
        self.x.is_settled() && self.y.is_settled()
    }

    /// Snaps both gaze axes to their current target (reduced motion).
    pub fn snap_to_targets(&mut self) -> bool {
        let before = (self.x.value, self.x.velocity, self.y.value, self.y.velocity);
        self.x.snap(self.x.target);
        self.y.snap(self.y.target);
        before != (self.x.value, self.x.velocity, self.y.value, self.y.velocity)
    }
}

impl IslandSprings {
    /// Snaps every channel (and clears velocity) to its current target. Used
    /// by reduced motion so transitions complete immediately.
    pub fn snap_to_targets(&mut self) -> bool {
        let before = *self;
        let channels = [
            &mut self.main_width,
            &mut self.second_width,
            &mut self.gap,
            &mut self.height,
            &mut self.radius,
            &mut self.pad_x,
            &mut self.pad_y,
            &mut self.alpha,
            &mut self.content_alpha,
            &mut self.glow,
            &mut self.progress,
            &mut self.eye_width,
            &mut self.eye_height,
            &mut self.eye_arch,
            &mut self.eye_slant,
            &mut self.eye_spacing,
            &mut self.eye_y,
            &mut self.eye_gaze,
            &mut self.eye_glow,
            &mut self.eye_sparkle,
            &mut self.eye_alpha,
            &mut self.border_flow,
            &mut self.eye_open_l,
            &mut self.eye_open_r,
            &mut self.eye_pupil_x,
            &mut self.eye_pupil_y,
            &mut self.eye_pupil_scale_l,
            &mut self.eye_pupil_scale_r,
            &mut self.eye_lid_curve_l,
            &mut self.eye_lid_curve_r,
            &mut self.eye_brow_tilt_l,
            &mut self.eye_brow_tilt_r,
            &mut self.eye_squash_y,
            &mut self.eye_glint_mix,
            &mut self.expanded_mix,
            &mut self.vertical_mix,
            &mut self.hover_mix,
            &mut self.press_mix,
            &mut self.dodge_x,
            &mut self.hidden_mix,
        ];
        for channel in channels {
            channel.snap(channel.target);
        }
        *self != before
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Priority {
    Low = 0,
    Normal = 1,
    High = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EventKind {
    Media,
    Clipboard,
    Screenshot,
    Hotkey,
    Status,
    Progress,
    Alert,
    TaskComplete,
}

impl EventKind {
    pub fn default_priority(self) -> Priority {
        match self {
            Self::Clipboard | Self::Screenshot | Self::Hotkey | Self::Status => Priority::Low,
            Self::Media | Self::Progress => Priority::Normal,
            Self::Alert | Self::TaskComplete => Priority::High,
        }
    }

    pub fn uses_split(self) -> bool {
        matches!(
            self,
            Self::Media | Self::Progress | Self::Alert | Self::TaskComplete
        )
    }

    /// Expanded-Dual keeps two cabins (left main + right complement) and
    /// never leaves the right cabin empty. Hotkey joins Media/Progress/Alert/
    /// TaskComplete here so its shortcut badge gets a dedicated right cabin.
    pub fn uses_expanded_dual(self) -> bool {
        matches!(
            self,
            Self::Media | Self::Progress | Self::Alert | Self::TaskComplete | Self::Hotkey
        )
    }

    /// Stage 1 (transient expanded) dwell `T` in milliseconds.
    pub fn default_lifetime_ms(self, progress: Option<f32>) -> u64 {
        match self {
            Self::Clipboard => 2400,
            Self::Screenshot => 3600,
            Self::Hotkey => 2200,
            Self::Status => 2600,
            Self::Media => 4600,
            Self::Progress => 5000,
            Self::Alert => 5000,
            Self::TaskComplete => 4000,
        }
        .max(if progress.is_some() { 5000 } else { 0 })
    }

    /// Resident TTL (阶段 3 grace period) after stage 1 ends.
    pub fn resident_ttl_ms(self) -> u64 {
        match self {
            Self::Media => MEDIA_PAUSED_TTL_MS,
            Self::Progress => FOCUS_TTL_MS,
            Self::Alert => ALERT_UNREAD_TTL_MS,
            Self::TaskComplete => DONE_TTL_MS,
            Self::Hotkey => HOTKEY_TTL_MS,
            Self::Clipboard | Self::Screenshot | Self::Status => HAPPY_TTL_MS,
        }
    }

    /// Segoe MDL2 Assets glyph.
    pub fn glyph(self) -> &'static str {
        match self {
            Self::Media => "\u{E768}",
            Self::Clipboard => "\u{E8C8}",
            Self::Screenshot => "\u{E722}",
            Self::Hotkey => "\u{E765}",
            Self::Status => "\u{E946}",
            Self::Progress => "\u{E895}",
            Self::Alert => "\u{E7BA}",
            Self::TaskComplete => "\u{E930}",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IslandPhase {
    Idle,
    /// Legacy compact capsule phase (kept for compatibility).
    Compact,
    /// Legacy split capsule phase (kept for compatibility).
    Split,
    Expanded,
    /// Stage 2 slim resident anchor: session alive, expanded card closed.
    Resident,
}

/// Underlying session capacity, decoupled from the eye expression overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BaseSession {
    None,
    Media,
    Task,
    Pocket,
}

#[derive(Clone, Debug, PartialEq)]
pub struct IslandEvent {
    pub kind: EventKind,
    pub priority: Priority,
    pub title: String,
    pub detail: String,
    pub progress: Option<f32>,
    /// Coalescing key; events with the same key replace/merge instead of
    /// stacking. Empty falls back to the event kind.
    pub source_key: String,
    pub lifetime_ms: u64,
    /// Optional local folder/file opened by the "打开目录" action.
    pub open_path: Option<String>,
    /// Optional text re-copied by the "复制" action.
    pub copy_text: Option<String>,
    pub created_at_ms: u64,
    /// Stage 1 end (transient expanded dwell `T`).
    pub expires_at_ms: u64,
    /// Stage 3 end: resident session is recycled after this deadline unless
    /// refreshed by the session source (e.g. media keeps playing).
    pub resident_until_ms: u64,
    /// Immediate-priority notification: bypasses the auto-popup switch and
    /// preempts non-immediate events even at equal priority.
    pub immediate: bool,
}

impl IslandEvent {
    pub fn new(kind: EventKind, title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            kind,
            priority: kind.default_priority(),
            title: title.into(),
            detail: detail.into(),
            progress: None,
            source_key: String::new(),
            lifetime_ms: 0,
            open_path: None,
            copy_text: None,
            created_at_ms: 0,
            expires_at_ms: 0,
            resident_until_ms: 0,
            immediate: false,
        }
    }

    pub fn with_priority(mut self, priority: Priority) -> Self {
        self.priority = priority;
        self
    }

    pub fn with_progress(mut self, progress: f32) -> Self {
        self.progress = Some(progress.clamp(0.0, 1.0));
        self
    }

    pub fn with_source_key(mut self, key: impl Into<String>) -> Self {
        self.source_key = key.into();
        self
    }

    pub fn with_lifetime_ms(mut self, lifetime_ms: u64) -> Self {
        self.lifetime_ms = lifetime_ms;
        self
    }

    pub fn with_open_path(mut self, path: impl Into<String>) -> Self {
        self.open_path = Some(path.into());
        self
    }

    pub fn with_copy_text(mut self, text: impl Into<String>) -> Self {
        self.copy_text = Some(text.into());
        self
    }

    pub fn with_immediate(mut self, immediate: bool) -> Self {
        self.immediate = immediate;
        self
    }

    /// Alerts and task-complete notifications are urgent by default; other
    /// events opt in explicitly. Immediate events always pop the card.
    pub fn is_immediate(&self) -> bool {
        self.immediate || matches!(self.kind, EventKind::Alert | EventKind::TaskComplete)
    }

    pub fn coalesce_key(&self) -> String {
        if self.source_key.is_empty() {
            format!("{:?}", self.kind)
        } else {
            self.source_key.clone()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnqueueOutcome {
    Started,
    Preempted,
    Queued,
    Coalesced,
    Ignored,
}

/// One persistent notification history record (coalesced per source key).
#[derive(Clone, Debug, PartialEq)]
pub struct IslandHistoryEntry {
    pub event: IslandEvent,
    pub recorded_at_ms: u64,
    pub read: bool,
}

impl IslandHistoryEntry {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "kind": format!("{:?}", self.event.kind),
            "priority": self.event.priority as u8,
            "title": self.event.title,
            "detail": self.event.detail,
            "progress": self.event.progress,
            "sourceKey": self.event.source_key,
            "lifetimeMs": self.event.lifetime_ms,
            "openPath": self.event.open_path,
            "copyText": self.event.copy_text,
            "createdAtMs": self.event.created_at_ms,
            "expiresAtMs": self.event.expires_at_ms,
            "residentUntilMs": self.event.resident_until_ms,
            "immediate": self.event.immediate,
            "recordedAtMs": self.recorded_at_ms,
            "read": self.read,
        })
    }

    pub fn from_json(value: &serde_json::Value) -> Option<Self> {
        let kind = match value.get("kind")?.as_str()? {
            "Media" => EventKind::Media,
            "Clipboard" => EventKind::Clipboard,
            "Screenshot" => EventKind::Screenshot,
            "Hotkey" => EventKind::Hotkey,
            "Status" => EventKind::Status,
            "Progress" => EventKind::Progress,
            "Alert" => EventKind::Alert,
            "TaskComplete" => EventKind::TaskComplete,
            _ => return None,
        };
        let priority = match value.get("priority").and_then(serde_json::Value::as_u64) {
            Some(0) => Priority::Low,
            Some(2) => Priority::High,
            _ => Priority::Normal,
        };
        let title = value
            .get("title")
            .and_then(serde_json::Value::as_str)?
            .to_owned();
        let mut event = IslandEvent::new(
            kind,
            title,
            value
                .get("detail")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(""),
        );
        event.priority = priority;
        event.progress = value
            .get("progress")
            .and_then(serde_json::Value::as_f64)
            .map(|p| p.clamp(0.0, 1.0) as f32);
        event.source_key = value
            .get("sourceKey")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_owned();
        event.lifetime_ms = value
            .get("lifetimeMs")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        event.open_path = value
            .get("openPath")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        event.copy_text = value
            .get("copyText")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        event.created_at_ms = value
            .get("createdAtMs")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        event.expires_at_ms = value
            .get("expiresAtMs")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        event.resident_until_ms = value
            .get("residentUntilMs")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        event.immediate = value
            .get("immediate")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let recorded_at_ms = value
            .get("recordedAtMs")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(event.created_at_ms);
        let read = value
            .get("read")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        Some(Self {
            event,
            recorded_at_ms,
            read,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IslandAction {
    TogglePlayPause,
    NextTrack,
    Copy,
    OpenFolder,
    Collapse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActionButton {
    pub action: IslandAction,
    pub label: &'static str,
}

/// Contextual quick actions shown inside the Expanded card. Kept minimal to
/// preserve the transient-capsule feel: Media only exposes play/pause and
/// next-track; other events expose only the real contextual action (copy /
/// open folder) when available. Collapse lives on the capsule click, right
/// click, outside click, focus loss and timeout rather than a permanent
/// bottom button.
pub fn event_actions(event: &IslandEvent, media_playing: bool) -> Vec<ActionButton> {
    let mut actions = Vec::new();
    match event.kind {
        EventKind::Media => {
            actions.push(ActionButton {
                action: IslandAction::TogglePlayPause,
                label: if media_playing { "暂停" } else { "播放" },
            });
            actions.push(ActionButton {
                action: IslandAction::NextTrack,
                label: "下一首",
            });
        }
        _ => {
            if event.open_path.is_some() {
                actions.push(ActionButton {
                    action: IslandAction::OpenFolder,
                    label: "打开目录",
                });
            }
            if event.copy_text.is_some() || event.kind == EventKind::Clipboard {
                actions.push(ActionButton {
                    action: IslandAction::Copy,
                    label: "复制",
                });
            }
        }
    }
    actions
}

/// Target dimensions (in DIP) for one phase. All channels are physically
/// interpolated by `IslandSprings`; nothing in the renderer jumps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IslandLayout {
    pub main_width: f32,
    pub second_width: f32,
    pub gap: f32,
    pub height: f32,
    pub radius: f32,
    pub pad_x: f32,
    pub pad_y: f32,
    pub alpha: f32,
    pub content_alpha: f32,
    pub glow: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IslandSprings {
    pub main_width: SpringValue,
    pub second_width: SpringValue,
    pub gap: SpringValue,
    pub height: SpringValue,
    pub radius: SpringValue,
    pub pad_x: SpringValue,
    pub pad_y: SpringValue,
    pub alpha: SpringValue,
    pub content_alpha: SpringValue,
    pub glow: SpringValue,
    pub progress: SpringValue,
    // Eye expression channels share the exact same ISLAND_SPRING curve so
    // width/height/radius/glow and eye path morph move as one physical body.
    pub eye_width: SpringValue,
    pub eye_height: SpringValue,
    pub eye_arch: SpringValue,
    pub eye_slant: SpringValue,
    pub eye_spacing: SpringValue,
    pub eye_y: SpringValue,
    pub eye_gaze: SpringValue,
    pub eye_glow: SpringValue,
    pub eye_sparkle: SpringValue,
    pub eye_alpha: SpringValue,
    pub border_flow: SpringValue,
    /// Parametric pose channels (SSOT for the continuous eye renderer).
    pub eye_open_l: SpringValue,
    pub eye_open_r: SpringValue,
    pub eye_pupil_x: SpringValue,
    pub eye_pupil_y: SpringValue,
    pub eye_pupil_scale_l: SpringValue,
    pub eye_pupil_scale_r: SpringValue,
    pub eye_lid_curve_l: SpringValue,
    pub eye_lid_curve_r: SpringValue,
    pub eye_brow_tilt_l: SpringValue,
    pub eye_brow_tilt_r: SpringValue,
    pub eye_squash_y: SpringValue,
    pub eye_glint_mix: SpringValue,
    /// 0 = capsule content, 1 = expanded content; crossfades text/controls
    /// while position/width/height morph via the same spring.
    pub expanded_mix: SpringValue,
    /// 0 = horizontal top/bottom anchor, 1 = 90° rotated side-dock anchor.
    /// Driven by the same spring curve as width/height so a top<->side drag
    /// morphs the capsule and its eye-pair orientation together instead of
    /// snapping orientation while the rect is still horizontal.
    pub vertical_mix: SpringValue,
    /// Idle-only pointer micro-interaction (hover inflate, press compress).
    pub hover_mix: SpringValue,
    pub press_mix: SpringValue,
    /// Idle-only playful dodge offset in DIP (positive = slide right).
    pub dodge_x: SpringValue,
    /// 0 = resting capsule offset from the screen edge, 1 = flush hidden
    /// strip glued to the docked edge. Drives the fold-up / slide-in margin.
    pub hidden_mix: SpringValue,
}

impl Default for IslandSprings {
    fn default() -> Self {
        let idle = layout_for(None, false, 380.0);
        let eyes = EyeMorph::for_expression(EyeExpression::Idle);
        Self {
            main_width: SpringValue::new(idle.main_width),
            second_width: SpringValue::new(idle.second_width),
            gap: SpringValue::new(idle.gap),
            height: SpringValue::new(idle.height),
            radius: SpringValue::new(idle.radius),
            pad_x: SpringValue::new(idle.pad_x),
            pad_y: SpringValue::new(idle.pad_y),
            alpha: SpringValue::new(idle.alpha),
            content_alpha: SpringValue::new(idle.content_alpha),
            glow: SpringValue::new(idle.glow),
            progress: SpringValue::new(0.0),
            eye_width: SpringValue::new(eyes.width),
            eye_height: SpringValue::new(eyes.height),
            eye_arch: SpringValue::new(eyes.arch),
            eye_slant: SpringValue::new(eyes.slant),
            eye_spacing: SpringValue::new(eyes.spacing),
            eye_y: SpringValue::new(eyes.y_offset),
            eye_gaze: SpringValue::new(eyes.gaze_x),
            eye_glow: SpringValue::new(eyes.glow),
            eye_sparkle: SpringValue::new(eyes.sparkle),
            eye_alpha: SpringValue::new(eyes.alpha),
            border_flow: SpringValue::new(eyes.border_flow),
            eye_open_l: SpringValue::new(eyes.open_l),
            eye_open_r: SpringValue::new(eyes.open_r),
            eye_pupil_x: SpringValue::new(eyes.pupil_x),
            eye_pupil_y: SpringValue::new(eyes.pupil_y),
            eye_pupil_scale_l: SpringValue::new(eyes.pupil_scale_l),
            eye_pupil_scale_r: SpringValue::new(eyes.pupil_scale_r),
            eye_lid_curve_l: SpringValue::new(eyes.lid_curve_l),
            eye_lid_curve_r: SpringValue::new(eyes.lid_curve_r),
            eye_brow_tilt_l: SpringValue::new(eyes.brow_tilt_l),
            eye_brow_tilt_r: SpringValue::new(eyes.brow_tilt_r),
            eye_squash_y: SpringValue::new(eyes.squash_y),
            eye_glint_mix: SpringValue::new(eyes.glint_mix),
            expanded_mix: SpringValue::new(0.0),
            vertical_mix: SpringValue::new(0.0),
            hover_mix: SpringValue::new(0.0),
            press_mix: SpringValue::new(0.0),
            dodge_x: SpringValue::new(0.0),
            hidden_mix: SpringValue::new(0.0),
        }
    }
}

impl IslandSprings {
    pub fn set_layout(&mut self, layout: &IslandLayout, progress: f32) {
        self.main_width.set_target(layout.main_width);
        self.second_width.set_target(layout.second_width);
        self.gap.set_target(layout.gap);
        self.height.set_target(layout.height);
        self.radius.set_target(layout.radius);
        self.pad_x.set_target(layout.pad_x);
        self.pad_y.set_target(layout.pad_y);
        self.alpha.set_target(layout.alpha);
        self.content_alpha.set_target(layout.content_alpha);
        self.glow.set_target(layout.glow);
        self.progress.set_target(progress.clamp(0.0, 1.0));
    }

    pub fn set_eye_morph(&mut self, morph: &EyeMorph) {
        self.eye_width.set_target(morph.width);
        self.eye_height.set_target(morph.height);
        self.eye_arch.set_target(morph.arch);
        self.eye_slant.set_target(morph.slant);
        self.eye_spacing.set_target(morph.spacing);
        self.eye_y.set_target(morph.y_offset);
        self.eye_gaze.set_target(morph.gaze_x);
        self.eye_glow.set_target(morph.glow);
        self.eye_sparkle.set_target(morph.sparkle);
        self.eye_alpha.set_target(morph.alpha);
        self.border_flow.set_target(morph.border_flow);
        self.eye_open_l.set_target(morph.open_l);
        self.eye_open_r.set_target(morph.open_r);
        self.eye_pupil_x.set_target(morph.pupil_x);
        self.eye_pupil_y.set_target(morph.pupil_y);
        self.eye_pupil_scale_l.set_target(morph.pupil_scale_l);
        self.eye_pupil_scale_r.set_target(morph.pupil_scale_r);
        self.eye_lid_curve_l.set_target(morph.lid_curve_l);
        self.eye_lid_curve_r.set_target(morph.lid_curve_r);
        self.eye_brow_tilt_l.set_target(morph.brow_tilt_l);
        self.eye_brow_tilt_r.set_target(morph.brow_tilt_r);
        self.eye_squash_y.set_target(morph.squash_y);
        self.eye_glint_mix.set_target(morph.glint_mix);
    }

    pub fn step(&mut self, dt_seconds: f32) -> bool {
        let channels = [
            &mut self.main_width,
            &mut self.second_width,
            &mut self.gap,
            &mut self.height,
            &mut self.radius,
            &mut self.pad_x,
            &mut self.pad_y,
            &mut self.alpha,
            &mut self.content_alpha,
            &mut self.glow,
            &mut self.progress,
            &mut self.eye_width,
            &mut self.eye_height,
            &mut self.eye_arch,
            &mut self.eye_slant,
            &mut self.eye_spacing,
            &mut self.eye_y,
            &mut self.eye_gaze,
            &mut self.eye_glow,
            &mut self.eye_sparkle,
            &mut self.eye_alpha,
            &mut self.border_flow,
            &mut self.expanded_mix,
            &mut self.vertical_mix,
            &mut self.hover_mix,
            &mut self.press_mix,
            &mut self.dodge_x,
            &mut self.hidden_mix,
        ];
        let mut moved = false;
        for channel in channels {
            let before = *channel;
            channel.step(dt_seconds, ISLAND_SPRING);
            if *channel != before {
                moved = true;
            }
        }
        // Parametric eye pose uses the emotion spring; opening channels pick
        // the fast close / soft open curves according to their target.
        for channel in [
            &mut self.eye_pupil_x,
            &mut self.eye_pupil_y,
            &mut self.eye_pupil_scale_l,
            &mut self.eye_pupil_scale_r,
            &mut self.eye_lid_curve_l,
            &mut self.eye_lid_curve_r,
            &mut self.eye_brow_tilt_l,
            &mut self.eye_brow_tilt_r,
            &mut self.eye_squash_y,
            &mut self.eye_glint_mix,
        ] {
            let before = *channel;
            channel.step(dt_seconds, EMOTION_SPRING);
            if *channel != before {
                moved = true;
            }
        }
        for channel in [&mut self.eye_open_l, &mut self.eye_open_r] {
            let before = *channel;
            let closing = channel.target <= 0.12 || channel.target < channel.value - 0.01;
            channel.step(
                dt_seconds,
                if closing {
                    EYE_BLINK_CLOSE_SPRING
                } else {
                    EYE_BLINK_OPEN_SPRING
                },
            );
            if *channel != before {
                moved = true;
            }
        }
        moved
    }

    /// Shell/transition channels only (excludes eye_* breathing/wave targets
    /// that pulse continuously in Idle). Used by the 16 ms cadence gate and
    /// the GDI region envelope so Idle breathing does not pin the high-rate
    /// timer or rebuild the window region forever.
    pub fn shell_is_settled(&self) -> bool {
        self.main_width.is_settled()
            && self.second_width.is_settled()
            && self.gap.is_settled()
            && self.height.is_settled()
            && self.radius.is_settled()
            && self.pad_x.is_settled()
            && self.pad_y.is_settled()
            && self.alpha.is_settled()
            && self.content_alpha.is_settled()
            && self.glow.is_settled()
            && self.progress.is_settled()
            && self.expanded_mix.is_settled()
            && self.vertical_mix.is_settled()
            && self.hover_mix.is_settled()
            && self.press_mix.is_settled()
            && self.dodge_x.is_settled()
            && self.hidden_mix.is_settled()
    }

    pub fn is_settled(&self) -> bool {
        self.main_width.is_settled()
            && self.second_width.is_settled()
            && self.gap.is_settled()
            && self.height.is_settled()
            && self.radius.is_settled()
            && self.pad_x.is_settled()
            && self.pad_y.is_settled()
            && self.alpha.is_settled()
            && self.content_alpha.is_settled()
            && self.glow.is_settled()
            && self.progress.is_settled()
            && self.eye_width.is_settled()
            && self.eye_height.is_settled()
            && self.eye_arch.is_settled()
            && self.eye_slant.is_settled()
            && self.eye_spacing.is_settled()
            && self.eye_y.is_settled()
            && self.eye_gaze.is_settled()
            && self.eye_glow.is_settled()
            && self.eye_sparkle.is_settled()
            && self.eye_alpha.is_settled()
            && self.border_flow.is_settled()
            && self.eye_open_l.is_settled()
            && self.eye_open_r.is_settled()
            && self.eye_pupil_x.is_settled()
            && self.eye_pupil_y.is_settled()
            && self.eye_pupil_scale_l.is_settled()
            && self.eye_pupil_scale_r.is_settled()
            && self.eye_lid_curve_l.is_settled()
            && self.eye_lid_curve_r.is_settled()
            && self.eye_brow_tilt_l.is_settled()
            && self.eye_brow_tilt_r.is_settled()
            && self.eye_squash_y.is_settled()
            && self.eye_glint_mix.is_settled()
            && self.expanded_mix.is_settled()
            && self.vertical_mix.is_settled()
            && self.hover_mix.is_settled()
            && self.press_mix.is_settled()
            && self.dodge_x.is_settled()
            && self.hidden_mix.is_settled()
    }
}

#[allow(dead_code)]
fn estimate_text_width_dip(text: &str, size_dip: f32) -> f32 {
    let mut width = 0.0;
    for character in text.chars().take(40) {
        let wide = character as u32 >= 0x2E80;
        width += if wide { size_dip } else { size_dip * 0.56 };
    }
    width
}

/// Computes the target layout for a phase in DIP, clamped to the configured
/// max width (which the host already clamped to monitor work area minus safe
/// margins).
/// Whether the resident slim anchor shows a compact right-side indicator
/// (waveform / progress bar / glyph). Emotional-only overlays keep the eye
/// pair centered instead of leaving one side empty.
pub fn resident_has_indicator(expression: EyeExpression, event: &IslandEvent) -> bool {
    matches!(
        event.kind,
        EventKind::Media | EventKind::Progress | EventKind::TaskComplete | EventKind::Hotkey
    ) || matches!(
        expression,
        EyeExpression::Focus
            | EyeExpression::Loading
            | EyeExpression::Listening
            | EyeExpression::Warning
            | EyeExpression::Done
    )
}

pub fn layout_for(event: Option<&IslandEvent>, expanded: bool, max_width_dip: f32) -> IslandLayout {
    let max_width = max_width_dip.max(160.0);
    let idle = IslandLayout {
        // Enlarged resting capsule: +26.7% width and +20% height compared to
        // the original 60x20 anchor so two breathing eyes stay legible.
        main_width: IDLE_WIDTH_DIP.min(max_width),
        second_width: 0.0,
        gap: 0.0,
        height: IDLE_HEIGHT_DIP,
        radius: IDLE_RADIUS_DIP,
        pad_x: 0.0,
        pad_y: 0.0,
        alpha: 0.94,
        content_alpha: 0.0,
        glow: 0.42,
    };
    let Some(event) = event else {
        return idle;
    };
    if expanded {
        if event.kind.uses_expanded_dual() {
            // Expanded-Dual ("two cabins"): left main + right complement with
            // preserved gap; the right cabin is always populated by the
            // renderer (waveform / progress / alert badge / shortcut badge).
            let total = EXPANDED_DUAL_WIDTH_DIP.min(max_width);
            let gap = SPLIT_GAP_DIP;
            let second_width = EXPANDED_DUAL_SECOND_WIDTH_DIP
                .min((total * 0.36).max(72.0))
                .min((total - gap - 96.0).max(64.0));
            let main_width = (total - gap - second_width).max(96.0);
            return IslandLayout {
                main_width,
                second_width,
                gap,
                height: EXPANDED_DUAL_HEIGHT_DIP,
                radius: EXPANDED_DUAL_RADIUS_DIP,
                pad_x: EXPANDED_DUAL_PAD_X_DIP,
                pad_y: EXPANDED_DUAL_PAD_Y_DIP,
                alpha: 1.0,
                content_alpha: 1.0,
                glow: 0.9,
            };
        }
        // Expanded-Single: one capsule extending mainly horizontally with a
        // mild vertical rebound, carrying short hints / status feedback.
        return IslandLayout {
            main_width: EXPANDED_SINGLE_WIDTH_DIP.min(max_width),
            second_width: 0.0,
            gap: 0.0,
            height: EXPANDED_SINGLE_HEIGHT_DIP,
            radius: EXPANDED_SINGLE_RADIUS_DIP,
            pad_x: EXPANDED_SINGLE_PAD_X_DIP,
            pad_y: EXPANDED_SINGLE_PAD_Y_DIP,
            alpha: 1.0,
            content_alpha: 1.0,
            glow: 0.9,
        };
    }
    let width = match event.kind {
        EventKind::Media => RESIDENT_MEDIA_WIDTH_DIP,
        EventKind::Progress => RESIDENT_TASK_WIDTH_DIP,
        EventKind::Alert => RESIDENT_ALERT_WIDTH_DIP,
        EventKind::TaskComplete => RESIDENT_DONE_WIDTH_DIP,
        _ => RESIDENT_DEFAULT_WIDTH_DIP,
    };
    IslandLayout {
        main_width: width.min(max_width),
        second_width: 0.0,
        gap: 0.0,
        height: RESIDENT_HEIGHT_DIP,
        radius: RESIDENT_RADIUS_DIP,
        // 12 DIP keeps the eye pair clear of the 14 DIP rounded cap and
        // mirrors the 12 DIP right margin around the indicator.
        pad_x: RESIDENT_PAD_X_DIP,
        pad_y: RESIDENT_PAD_Y_DIP,
        alpha: 0.90,
        content_alpha: 0.9,
        glow: 0.36,
    }
}

/// Base session temporarily suspended by a short P0 insert (e.g. an alert
/// while media is playing). It is restored when the P0 stage 1 ends.
#[derive(Clone, Debug)]
pub struct SuspendedBase {
    pub event: IslandEvent,
    pub was_expanded: bool,
    pub remaining_stage1_ms: u64,
}

/// Edge-docked layout: same shell tokens as [`layout_for`], but the Idle and
/// Resident anchors become a compact vertical capsule hugging the screen edge.
/// Expanded cards keep the normal horizontal shell (they slide inward).
pub fn layout_for_docked(
    event: Option<&IslandEvent>,
    expanded: bool,
    max_width_dip: f32,
    vertical: bool,
) -> IslandLayout {
    let layout = layout_for(event, expanded, max_width_dip);
    if !vertical || expanded {
        return layout;
    }
    if event.is_some() {
        // Exact 90° rotation of the horizontal resident pill: the thin axis
        // (28 DIP, radius 14) matches the horizontal height/radius and the
        // long axis matches the horizontal width tier (88/92/100/116 DIP).
        // Eye slot sits in the top 24 DIP, indicator slot in the bottom
        // 42/32/20 DIP, preserving the same gap along the capsule.
        return IslandLayout {
            main_width: layout.height,
            second_width: 0.0,
            gap: 0.0,
            height: layout.main_width,
            radius: layout.radius,
            pad_x: layout.pad_y,
            pad_y: layout.pad_x,
            alpha: layout.alpha,
            content_alpha: layout.content_alpha,
            glow: layout.glow,
        };
    }
    IslandLayout {
        main_width: IDLE_VERTICAL_WIDTH_DIP,
        second_width: 0.0,
        gap: 0.0,
        height: IDLE_VERTICAL_HEIGHT_DIP,
        radius: IDLE_RADIUS_DIP,
        pad_x: 0.0,
        pad_y: 0.0,
        alpha: layout.alpha,
        content_alpha: 0.0,
        glow: layout.glow,
    }
}

/// Result of a right-button click on the Island capsule.
///
/// Expanded: right click always folds the card back to Resident first (never
/// expands or dismisses the session). Resident: right click clears the current
/// session (alert acknowledged / media dismissed) and only falls back to Idle
/// when neither a suspended base nor the queue carries another session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RightClickOutcome {
    /// Nothing happened (Idle, dragging or the card refused to fold).
    Ignored,
    /// Expanded card folded back to Resident via the shared arbitration funnel.
    Collapsed {
        reason: CollapseReason,
        /// Session that remains on the Resident capsule after folding.
        remaining: Option<EventKind>,
    },
    /// Resident capsule cleared the current session.
    Cleared {
        /// Kind that was cleared (Media triggers `MediaGate::on_dismissed`).
        cleared: EventKind,
        /// Phase landed on: Resident/Expanded when queue/base remains, Idle
        /// only when the queue and suspended base are both empty.
        landed_phase: IslandPhase,
        landed_base: BaseSession,
    },
}

/// Why an expanded card is asked to collapse. Every source funnels through
/// [`IslandModel::arbitrate_collapse`] so there is one time source and one
/// guard policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollapseReason {
    /// Stage 1 dwell elapsed (auto fold; may restore a suspended base).
    Stage1Timeout,
    /// User click/right-click inside the expanded card.
    Manual,
    /// Global mouse click outside the card.
    OutsideClick,
    /// Foreground window changed away from the one captured at expand.
    FocusLoss,
    /// Pinned card: pointer stayed away for `EXPANDED_AWAY_COLLAPSE_MS`.
    HoverLeave,
}

/// Runtime state machine + queue + springs.
pub struct IslandModel {
    pub current: Option<IslandEvent>,
    pub queue: Vec<IslandEvent>,
    pub expanded: bool,
    pub expanded_pinned: bool,
    pub expanded_at_ms: u64,
    /// Stage 1 expiry for the current trigger (`T`). Reaching it only moves
    /// the shell into Resident; it never clears the session or returns Idle.
    pub stage1_until_ms: u64,
    pub expanded_timeout_ms: u64,
    pub suspended_base: Option<SuspendedBase>,
    /// Unread alert badge persists on the restored base session until
    /// acknowledged or its TTL elapses.
    pub unread_alert_until_ms: u64,
    /// Idle-only micro interaction booleans driven by global cursor polling.
    pub idle_hover: bool,
    pub idle_pressed: bool,
    pub gaze: GazeFollow,
    pub echo_started_ms: Option<u64>,
    pub max_width_dip: f32,
    pub springs: IslandSprings,
    pub expression: ExpressionMachine,
    /// Fullscreen yield or do-not-disturb collapses the island into Sleep.
    pub expression_dormant: bool,
    /// Reduced motion: snap all spring channels, disable gaze/dodge/echo.
    pub reduced_motion: bool,
    /// Auto-popup switch: when false, non-immediate notifications stay in the
    /// resident capsule (no Stage 1 expand) but are still recorded in history.
    pub auto_popup: bool,
    /// Bounded notification history, coalesced per source key.
    pub history: Vec<IslandHistoryEntry>,
    pub history_revision: u64,
    /// Global "性格彩蛋" switch (Peek / Dizzy / Smug / Pocket).
    pub easter_eggs_enabled: bool,
    /// Current weather family driving the ambient Idle eye mood (only while
    /// the weather capsule is visible; `None` restores the neutral Idle face).
    pub weather_mood: Option<WeatherIcon>,
    pub recent_trigger_times: Vec<u64>,
    pub dizzy_cooldown_until_ms: u64,
    pub input_throttle_until_ms: u64,
    pub dodge_hold_until_ms: u64,
    pub dodge_cooldown_until_ms: u64,
    pub dodge_direction: f32,
    /// Docked on a left/right edge: Idle/Resident anchors are vertical.
    pub dock_vertical: bool,
    /// True while the user drags the capsule along the edge; Stage 1 timer is
    /// frozen and restored on release.
    pub dragging: bool,
    /// Optional idle auto-hide: the resting capsule folds into a slim flush
    /// strip on the docked edge while no session is active; any event or
    /// pointer entry clears the flag so the shell springs back.
    pub idle_hidden: bool,
    /// User-forced hidden strip (dragging the island outward past the docked
    /// edge): persists independently of the auto-hide timer until woken by a
    /// click or an event.
    pub manual_hidden: bool,
    /// Timestamp of a hidden-strip wake so the first 14 frames open the eyes
    /// from 0 -> 1.30 -> 1.00 while the shell unfolds from its pressed line.
    pub hidden_wake_started_ms: u64,
    /// Live outward-drag intent while `dragging` is true; folds the capsule
    /// immediately and converts to `manual_hidden` on release.
    pub drag_hide: bool,
    /// Target width of the resting horizontal capsule in DIP (158 with the
    /// weather strip, 88 without). The hidden strip inherits the same length.
    pub idle_width_dip: f32,
    pub drag_paused_stage1_remaining_ms: Option<u64>,
    /// SquintGrip stays locked through a press/drag and for a short buffer
    /// (350 ms) after release so the release does not flicker back to Idle.
    pub squint_until_ms: u64,
    /// Single arbitration guard shared by Stage 1 timeout, hover-leave,
    /// outside-click and focus-loss collapse. Media/action holds extend it via
    /// `defer_stage1_collapse` so independent timers can never fight.
    pub collapse_guard_until_ms: u64,
    pub revision: u64,
    pub last_update_ms: u64,
}

impl Default for IslandModel {
    fn default() -> Self {
        Self {
            current: None,
            queue: Vec::new(),
            expanded: false,
            expanded_pinned: false,
            expanded_at_ms: 0,
            stage1_until_ms: 0,
            expanded_timeout_ms: EXPANDED_TIMEOUT_MS,
            suspended_base: None,
            unread_alert_until_ms: 0,
            idle_hover: false,
            idle_pressed: false,
            gaze: GazeFollow::default(),
            echo_started_ms: None,
            max_width_dip: MAX_WIDTH_DIP,
            springs: IslandSprings::default(),
            expression: ExpressionMachine::default(),
            expression_dormant: false,
            reduced_motion: false,
            auto_popup: true,
            history: Vec::new(),
            history_revision: 0,
            easter_eggs_enabled: true,
            weather_mood: None,
            recent_trigger_times: Vec::new(),
            dizzy_cooldown_until_ms: 0,
            input_throttle_until_ms: 0,
            dodge_hold_until_ms: 0,
            dodge_cooldown_until_ms: 0,
            dodge_direction: 1.0,
            dock_vertical: false,
            dragging: false,
            idle_hidden: false,
            manual_hidden: false,
            hidden_wake_started_ms: 0,
            drag_hide: false,
            idle_width_dip: IDLE_WIDTH_DIP,
            drag_paused_stage1_remaining_ms: None,
            squint_until_ms: 0,
            collapse_guard_until_ms: 0,
            revision: 0,
            last_update_ms: 0,
        }
    }
}

impl IslandModel {
    pub fn phase(&self) -> IslandPhase {
        match (&self.current, self.expanded) {
            (None, _) => IslandPhase::Idle,
            (Some(_), true) => IslandPhase::Expanded,
            (Some(_), false) => IslandPhase::Resident,
        }
    }

    /// Decoupled base session (shell capacity) currently alive.
    pub fn base_session(&self) -> BaseSession {
        let Some(event) = self.current.as_ref() else {
            return BaseSession::None;
        };
        if event.kind == EventKind::Media {
            BaseSession::Media
        } else if event.source_key.to_ascii_lowercase().starts_with("pocket") {
            BaseSession::Pocket
        } else {
            BaseSession::Task
        }
    }

    /// Active transient eye overlay at `now_ms`, independent of session life.
    pub fn expression_overlay(&self, now_ms: u64) -> Option<EyeExpression> {
        self.expression.active_overlay(now_ms)
    }

    pub fn has_unread_alert(&self, now_ms: u64) -> bool {
        now_ms < self.unread_alert_until_ms
    }

    pub fn clear_unread_alert(&mut self) {
        if self.unread_alert_until_ms != 0 {
            self.unread_alert_until_ms = 0;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn input_throttled(&self, now_ms: u64) -> bool {
        now_ms < self.input_throttle_until_ms
    }

    pub fn set_easter_eggs_enabled(&mut self, enabled: bool) {
        self.easter_eggs_enabled = enabled;
        if !enabled {
            if self
                .expression
                .overlay
                .is_some_and(|state| state.expression.is_easter_egg())
            {
                self.expression.overlay = None;
                self.revision = self.revision.wrapping_add(1);
            }
            self.recent_trigger_times.clear();
        }
    }

    /// Triggers a transient eye/badge overlay while keeping the base session
    /// intact. Easter-egg expressions are ignored when their global switch is
    /// off.
    pub fn trigger_expression_overlay(
        &mut self,
        expression: EyeExpression,
        now_ms: u64,
        dwell_ms: u64,
        priority: u8,
    ) -> bool {
        if expression.is_easter_egg() && !self.easter_eggs_enabled {
            return false;
        }
        if self.expression_dormant {
            return false;
        }
        let changed = self
            .expression
            .trigger_overlay(expression, now_ms, dwell_ms, priority);
        if changed {
            self.revision = self.revision.wrapping_add(1);
        }
        changed
    }

    /// Records one user/event trigger and fires the Dizzy easter egg when the
    /// burst threshold (4 triggers / 1 s) is crossed.
    pub fn note_trigger(&mut self, now_ms: u64) {
        let window_start = now_ms.saturating_sub(DIZZY_BURST_WINDOW_MS);
        self.recent_trigger_times
            .retain(|stamp| *stamp >= window_start);
        self.recent_trigger_times.push(now_ms);
        if self.easter_eggs_enabled
            && self.recent_trigger_times.len() >= DIZZY_BURST_COUNT
            && now_ms >= self.dizzy_cooldown_until_ms
        {
            self.recent_trigger_times.clear();
            self.dizzy_cooldown_until_ms = now_ms.saturating_add(DIZZY_COOLDOWN_MS);
            self.input_throttle_until_ms = now_ms.saturating_add(DIZZY_INPUT_THROTTLE_MS);
            let _ = self.trigger_expression_overlay(
                EyeExpression::Dizzy,
                now_ms,
                EyeExpression::Dizzy.dwell_ms(),
                EyeExpression::Dizzy.priority(),
            );
        }
    }

    pub fn is_visible(&self) -> bool {
        self.current.is_some()
            || !self.springs.main_width.is_settled()
            || self.echo_active(self.last_update_ms)
    }

    pub fn echo_intensity(&self, now_ms: u64) -> f32 {
        if self.reduced_motion {
            return 0.0;
        }
        let Some(started) = self.echo_started_ms else {
            return 0.0;
        };
        let elapsed = now_ms.saturating_sub(started) as f32;
        if elapsed >= ECHO_DURATION_MS as f32 {
            return 0.0;
        }
        let t = 1.0 - elapsed / ECHO_DURATION_MS as f32;
        t * t
    }

    pub fn echo_active(&self, now_ms: u64) -> bool {
        self.echo_intensity(now_ms) > 0.001
    }

    fn trigger_echo(&mut self, now_ms: u64) {
        self.echo_started_ms = if self.reduced_motion {
            None
        } else {
            Some(now_ms)
        };
    }

    fn prepare(event: &mut IslandEvent, now_ms: u64) {
        let lifetime = if event.lifetime_ms == 0 {
            event.kind.default_lifetime_ms(event.progress)
        } else {
            event.lifetime_ms
        };
        event.lifetime_ms = lifetime;
        if event.created_at_ms == 0 {
            event.created_at_ms = now_ms;
        }
        event.expires_at_ms = now_ms.saturating_add(lifetime);
        event.resident_until_ms = event
            .expires_at_ms
            .saturating_add(event.kind.resident_ttl_ms());
        if let Some(progress) = event.progress {
            event.progress = Some(progress.clamp(0.0, 1.0));
        }
        if event.title.trim().is_empty() {
            event.title = format!("{:?}", event.kind);
        }
    }

    fn stage1_dwell_ms(event: &IslandEvent) -> u64 {
        if event.lifetime_ms > 0 {
            event.lifetime_ms
        } else {
            event.kind.default_lifetime_ms(event.progress)
        }
    }

    /// Enqueues an event with priority preemption and same-key coalescing.
    /// Every new trigger starts Stage 1 (auto-expanded) for its `T` dwell.
    pub fn enqueue(&mut self, mut event: IslandEvent, now_ms: u64) -> EnqueueOutcome {
        if event.title.trim().is_empty() && event.detail.trim().is_empty() {
            return EnqueueOutcome::Ignored;
        }
        Self::prepare(&mut event, now_ms);
        let key = event.coalesce_key();
        self.record_history(&event, now_ms);

        let Some(current) = self.current.as_mut() else {
            self.current = Some(event);
            self.present_current(now_ms, true);
            self.revision = self.revision.wrapping_add(1);
            return EnqueueOutcome::Started;
        };

        let event_is_immediate = event.is_immediate();
        if event.priority > current.priority || (event_is_immediate && !current.is_immediate()) {
            let interrupted = self.current.take().expect("current exists");
            let interrupted_was_expanded = self.expanded;
            let keep_as_suspended = event.priority == Priority::High
                && matches!(interrupted.kind, EventKind::Media | EventKind::Progress)
                && self.suspended_base.is_none();
            if keep_as_suspended {
                // P0 short insert: keep the base session and restore it as
                // soon as the alert's Stage 1 ends (never fall back to Idle).
                self.suspended_base = Some(SuspendedBase {
                    remaining_stage1_ms: interrupted.expires_at_ms.saturating_sub(now_ms),
                    was_expanded: interrupted_was_expanded,
                    event: interrupted,
                });
            } else if interrupted.resident_until_ms > now_ms.saturating_add(450)
                && interrupted.priority != Priority::Low
                && self.queue.len() < MAX_QUEUE_LEN
            {
                self.queue.insert(0, interrupted);
            }
            self.current = Some(event);
            self.present_current(now_ms, true);
            self.revision = self.revision.wrapping_add(1);
            return EnqueueOutcome::Preempted;
        }

        let current = self.current.as_mut().expect("current exists");
        if current.coalesce_key() == key {
            let signature_changed = current.title != event.title || current.detail != event.detail;
            current.title = event.title;
            current.detail = event.detail;
            current.progress = event.progress.or(current.progress);
            current.lifetime_ms = event.lifetime_ms;
            current.expires_at_ms = event.expires_at_ms;
            current.resident_until_ms = current.resident_until_ms.max(event.resident_until_ms);
            current.priority = current.priority.max(event.priority);
            current.open_path = event.open_path.or(current.open_path.take());
            current.copy_text = event.copy_text.or(current.copy_text.take());
            if signature_changed {
                // New track / progress step: recall Stage 1 when popups are
                // allowed (or the card is already open); quiet mode keeps the
                // resident capsule and only refreshes history/echo.
                let should_popup = self.expanded || self.auto_popup || current.is_immediate();
                if should_popup {
                    self.start_stage1(now_ms);
                }
                self.note_trigger(now_ms);
                self.trigger_echo(now_ms);
            }
            self.revision = self.revision.wrapping_add(1);
            return EnqueueOutcome::Coalesced;
        }

        if let Some(existing) = self
            .queue
            .iter_mut()
            .find(|item| item.coalesce_key() == key)
        {
            let created = existing.created_at_ms;
            *existing = event;
            existing.created_at_ms = created;
            self.revision = self.revision.wrapping_add(1);
            return EnqueueOutcome::Coalesced;
        }

        if self.queue.len() >= MAX_QUEUE_LEN {
            if let Some((index, _)) = self
                .queue
                .iter()
                .enumerate()
                .min_by_key(|(index, item)| (item.priority, item.created_at_ms, *index))
            {
                self.queue.remove(index);
            }
        }
        self.queue.push(event);
        self.revision = self.revision.wrapping_add(1);
        EnqueueOutcome::Queued
    }

    /// Stage 1: expand the card and start the transient `T` dwell.
    fn start_stage1(&mut self, now_ms: u64) {
        let dwell = self
            .current
            .as_ref()
            .map(Self::stage1_dwell_ms)
            .unwrap_or(0);
        self.expanded = true;
        self.expanded_pinned = false;
        self.expanded_at_ms = now_ms;
        self.stage1_until_ms = now_ms.saturating_add(dwell);
        self.idle_hover = false;
        self.idle_pressed = false;
        self.gaze.clear_target();
        self.trigger_echo(now_ms);
    }

    fn advance(&mut self, now_ms: u64) {
        if let Some(mut suspended) = self.suspended_base.take() {
            let ttl = suspended.event.kind.resident_ttl_ms();
            suspended.event.expires_at_ms =
                now_ms.saturating_add(Self::stage1_dwell_ms(&suspended.event));
            suspended.event.resident_until_ms = suspended
                .event
                .expires_at_ms
                .saturating_add(ttl)
                .max(now_ms.saturating_add(ttl));
            self.current = Some(suspended.event);
            self.present_current(now_ms, true);
            self.revision = self.revision.wrapping_add(1);
            return;
        }
        if self.queue.is_empty() {
            self.mark_current_history_read();
            self.current = None;
            self.expanded = false;
            self.expanded_pinned = false;
            self.stage1_until_ms = 0;
            return;
        }
        let index = self
            .queue
            .iter()
            .enumerate()
            .max_by(|(ia, a), (ib, b)| {
                a.priority
                    .cmp(&b.priority)
                    .then_with(|| b.created_at_ms.cmp(&a.created_at_ms))
                    .then_with(|| ib.cmp(ia))
            })
            .map(|(index, _)| index)
            .unwrap_or(0);
        let mut next = self.queue.remove(index);
        next.created_at_ms = now_ms;
        next.expires_at_ms = now_ms.saturating_add(Self::stage1_dwell_ms(&next));
        next.resident_until_ms = next
            .expires_at_ms
            .saturating_add(next.kind.resident_ttl_ms());
        self.current = Some(next);
        self.present_current(now_ms, true);
        self.revision = self.revision.wrapping_add(1);
    }

    /// Refreshes the resident grace deadline for the live session (used while
    /// media keeps playing or a task keeps reporting progress).
    pub fn touch_session(&mut self, now_ms: u64, extension_ms: u64) {
        if let Some(current) = self.current.as_mut() {
            current.resident_until_ms = current
                .resident_until_ms
                .max(now_ms.saturating_add(extension_ms));
        }
    }

    /// Right-button semantics shared by the window host and unit tests.
    ///
    /// * Expanded: prioritize collapse back to Resident; the session, queue
    ///   and base are untouched.
    /// * Resident: clear the current session (alert marked read / media
    ///   dismissed by the host). A queued event or a suspended base session is
    ///   promoted by `advance`, so the Island only drops to Idle when both are
    ///   empty.
    pub fn handle_right_click(&mut self, now_ms: u64) -> RightClickOutcome {
        if self.dragging {
            return RightClickOutcome::Ignored;
        }
        if self.expanded {
            if self.arbitrate_collapse(now_ms, CollapseReason::Manual) {
                RightClickOutcome::Collapsed {
                    reason: CollapseReason::Manual,
                    remaining: self.current.as_ref().map(|event| event.kind),
                }
            } else {
                RightClickOutcome::Ignored
            }
        } else if let Some(current) = self.current.as_ref() {
            let cleared = current.kind;
            self.dismiss_current(now_ms);
            RightClickOutcome::Cleared {
                cleared,
                landed_phase: self.phase(),
                landed_base: self.base_session(),
            }
        } else {
            RightClickOutcome::Ignored
        }
    }

    pub fn dismiss_current(&mut self, now_ms: u64) {
        if self.current.is_none() {
            return;
        }
        self.unread_alert_until_ms = 0;
        self.mark_current_history_read();
        self.current = None;
        self.advance(now_ms);
        self.revision = self.revision.wrapping_add(1);
    }

    /// Clears the current event and every queued event (fullscreen yield,
    /// do-not-disturb). The next update relaxes the island back to Idle.
    pub fn clear_events(&mut self, now_ms: u64) {
        self.current = None;
        self.queue.clear();
        self.suspended_base = None;
        self.expanded = false;
        self.expanded_pinned = false;
        self.stage1_until_ms = 0;
        self.unread_alert_until_ms = 0;
        self.recent_trigger_times.clear();
        self.expression.overlay = None;
        let _ = now_ms;
        self.revision = self.revision.wrapping_add(1);
    }

    /// Sets whether fullscreen avoidance or do-not-disturb should park the
    /// expression machine in Sleep (low-brightness closed-eye glow).
    pub fn set_expression_dormant(&mut self, dormant: bool) {
        if self.expression_dormant != dormant {
            self.expression_dormant = dormant;
            if dormant {
                self.reset_pointer_interaction();
            }
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn set_idle_hover(&mut self, hovered: bool) {
        self.idle_hover = hovered;
    }

    /// Enables/disables reduced motion. Turning it on immediately snaps all
    /// spring channels and cancels the echo so the next frame is at rest.
    pub fn set_reduced_motion(&mut self, reduced: bool) {
        if self.reduced_motion == reduced {
            return;
        }
        self.reduced_motion = reduced;
        if reduced {
            self.echo_started_ms = None;
            self.dodge_hold_until_ms = 0;
            self.dodge_cooldown_until_ms = 0;
            self.springs.snap_to_targets();
            self.gaze.reset();
        }
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn set_auto_popup(&mut self, auto_popup: bool) {
        self.auto_popup = auto_popup;
    }

    /// Read-only view of the bounded notification history (oldest first).
    pub fn history(&self) -> &[IslandHistoryEntry] {
        &self.history
    }

    pub fn unread_history_count(&self) -> usize {
        self.history.iter().filter(|entry| !entry.read).count()
    }

    /// Replaces history from persisted storage (already bounded).
    pub fn set_history(&mut self, mut entries: Vec<IslandHistoryEntry>) {
        if entries.len() > MAX_HISTORY_LEN {
            let start = entries.len() - MAX_HISTORY_LEN;
            entries.drain(0..start);
        }
        self.history = entries;
        self.history_revision = self.history_revision.wrapping_add(1);
    }

    /// Marks every history entry as read (e.g. when opening history UI).
    pub fn mark_history_read(&mut self) {
        let mut changed = false;
        for entry in &mut self.history {
            if !entry.read {
                entry.read = true;
                changed = true;
            }
        }
        if changed {
            self.history_revision = self.history_revision.wrapping_add(1);
        }
    }

    pub fn clear_history(&mut self) {
        if self.history.is_empty() {
            return;
        }
        self.history.clear();
        self.history_revision = self.history_revision.wrapping_add(1);
    }

    fn record_history(&mut self, event: &IslandEvent, now_ms: u64) {
        let key = event.coalesce_key();
        if let Some(index) = self
            .history
            .iter()
            .position(|entry| entry.event.coalesce_key() == key)
        {
            let mut entry = self.history.remove(index);
            entry.event = event.clone();
            entry.recorded_at_ms = now_ms;
            entry.read = false;
            self.history.push(entry);
        } else {
            self.history.push(IslandHistoryEntry {
                event: event.clone(),
                recorded_at_ms: now_ms,
                read: false,
            });
            if self.history.len() > MAX_HISTORY_LEN {
                let overflow = self.history.len() - MAX_HISTORY_LEN;
                self.history.drain(0..overflow);
            }
        }
        self.history_revision = self.history_revision.wrapping_add(1);
    }

    fn mark_current_history_read(&mut self) {
        let Some(current) = self.current.as_ref() else {
            return;
        };
        let key = current.coalesce_key();
        for entry in &mut self.history {
            if entry.event.coalesce_key() == key && !entry.read {
                entry.read = true;
                self.history_revision = self.history_revision.wrapping_add(1);
                break;
            }
        }
    }

    /// Presents `current` either as a Stage 1 popup (normal or immediate) or
    /// as a quiet Resident session when auto-popup is disabled.
    fn present_current(&mut self, now_ms: u64, allow_popup: bool) {
        let popup = allow_popup
            && (self.auto_popup || self.current.as_ref().is_some_and(IslandEvent::is_immediate));
        if popup {
            self.start_stage1(now_ms);
        } else {
            self.expanded = false;
            self.expanded_pinned = false;
            self.expanded_at_ms = now_ms;
            self.stage1_until_ms = 0;
            self.idle_hover = false;
            self.idle_pressed = false;
            self.gaze.clear_target();
            self.echo_started_ms = None;
        }
        self.note_trigger(now_ms);
    }

    /// Enables/disables idle auto-hide. Any active session, expanded card,
    /// hover/press or drag clears it immediately so events never render into
    /// an invisible shell.
    pub fn set_idle_hidden(&mut self, hidden: bool) {
        let hidden = hidden
            && self.current.is_none()
            && !self.expanded
            && !self.dragging
            && !self.expression_dormant;
        if self.idle_hidden != hidden {
            self.idle_hidden = hidden;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Live fold intent while dragging outward past the docked edge. Works in
    /// every state (idle, resident, expanded, muted) so pulling the island
    /// outward always hides it into the thin strip.
    pub fn set_drag_hide(&mut self, hide: bool) {
        let hide = hide && self.dragging;
        if self.drag_hide != hide {
            self.drag_hide = hide;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn set_idle_pressed(&mut self, pressed: bool) {
        self.idle_pressed = pressed;
    }

    /// Immediately unfolds the hidden strip (click wake, event wake fallback).
    pub fn wake_from_hidden(&mut self) {
        if self.idle_hidden || self.manual_hidden || self.drag_hide {
            self.idle_hidden = false;
            self.manual_hidden = false;
            self.drag_hide = false;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Wakes the strip and records the wake timestamp for the 14-frame
    /// 0 -> 1.30 -> 1.00 eye-open transition (press/fold -> capsule).
    pub fn note_hidden_wake(&mut self, now_ms: u64) {
        let was_hidden = self.idle_hidden || self.manual_hidden || self.drag_hide;
        self.wake_from_hidden();
        if was_hidden {
            self.hidden_wake_started_ms = now_ms.max(1);
        }
    }

    /// Triggers the click/tap greeting on the resting island: blink accent,
    /// burst detection (Dizzy at the threshold) and a HappyChime overlay held
    /// for at least `EXPRESSION_CLICK_MIN_HOLD_MS`. Rapid clicks renew the
    /// overlay's `expires_at_ms` without restarting its start time.
    pub fn trigger_idle_click(&mut self, now_ms: u64) {
        self.idle_pressed = false;
        // Clicking the hidden strip must wake it even when the press and
        // release both happen between two low-rate tick frames.
        self.wake_from_hidden();
        self.squint_until_ms = now_ms.saturating_add(EXPRESSION_SQUINT_RELEASE_BUFFER_MS);
        self.expression.trigger_blink(now_ms);
        self.note_trigger(now_ms);
        let _ = self.expression.trigger_click_overlay(now_ms);
    }

    /// True while SquintGrip should stay locked: an active press/drag or the
    /// short release buffer after letting go.
    pub fn squint_locked(&self, now_ms: u64, dragging_or_pressed: bool) -> bool {
        dragging_or_pressed || now_ms < self.squint_until_ms
    }

    /// Marks the press/drag release buffer start (keeps SquintGrip for
    /// `EXPRESSION_SQUINT_RELEASE_BUFFER_MS`).
    pub fn note_press_release(&mut self, now_ms: u64) {
        self.squint_until_ms = now_ms.saturating_add(EXPRESSION_SQUINT_RELEASE_BUFFER_MS);
    }

    /// Stops gaze/hover/press work immediately (fullscreen avoidance / mute).
    pub fn reset_pointer_interaction(&mut self) {
        self.idle_hover = false;
        self.idle_pressed = false;
        self.gaze.reset();
        self.springs.hover_mix.snap(0.0);
        self.springs.press_mix.snap(0.0);
        self.dodge_hold_until_ms = 0;
        self.springs.dodge_x.snap(0.0);
    }

    /// Focus loss / cancel-mode / lock clear: drop hover, press, gaze, dodge
    /// and any residual brow or lid-arc spring on the very same frame so no
    /// stale expression accent survives into the next interaction.
    pub fn clear_pointer_and_arcs(&mut self) {
        self.reset_pointer_interaction();
        self.springs.eye_lid_curve_l.snap(0.0);
        self.springs.eye_lid_curve_r.snap(0.0);
        self.springs.eye_brow_tilt_l.snap(0.0);
        self.springs.eye_brow_tilt_r.snap(0.0);
    }

    /// Recalls an expanded card from resident (or pins an already expanded
    /// card). Only the `expanded` flag and Stage 1 dwell change: session
    /// context and `base_session` remain alive, so the card can always be
    /// pulled out again (no `shownForCurrentTrack` / `isDismissed` lock).
    pub fn expand(&mut self, now_ms: u64, pinned: bool) -> bool {
        let Some(event) = self.current.as_ref() else {
            return false;
        };
        if self.expanded {
            if pinned {
                self.expanded_pinned = true;
            }
            return false;
        }
        let dwell = Self::stage1_dwell_ms(event);
        let ttl = event.kind.resident_ttl_ms();
        self.expanded = true;
        self.expanded_pinned = pinned;
        self.expanded_at_ms = now_ms;
        self.stage1_until_ms = now_ms.saturating_add(dwell);
        self.collapse_guard_until_ms = 0;
        if let Some(current) = self.current.as_mut() {
            current.resident_until_ms = current
                .resident_until_ms
                .max(self.stage1_until_ms.saturating_add(ttl));
        }
        self.unread_alert_until_ms = 0;
        self.expression.retrigger_event_accent(now_ms);
        self.note_trigger(now_ms);
        self.trigger_echo(now_ms);
        self.revision = self.revision.wrapping_add(1);
        true
    }

    /// Auto-collapse (Stage 1 -> Stage 2 resident) or manual close. It only
    /// clears `expanded`; the session survives and stays recallable.
    pub fn collapse(&mut self) -> bool {
        if !self.expanded {
            return false;
        }
        self.expanded = false;
        self.expanded_pinned = false;
        self.stage1_until_ms = 0;
        self.collapse_guard_until_ms = 0;
        self.revision = self.revision.wrapping_add(1);
        true
    }

    /// Single collapse arbitration funnel. All collapse sources (Stage 1
    /// timeout, outside click, focus loss, hover-leave) pass through here and
    /// share `collapse_guard_until_ms` (extended by media/action holds) and
    /// the drag freeze. `Manual` always wins. Returns true when the card was
    /// actually collapsed.
    pub fn arbitrate_collapse(&mut self, now_ms: u64, reason: CollapseReason) -> bool {
        if !self.expanded || self.dragging {
            return false;
        }
        if reason != CollapseReason::Manual && now_ms < self.collapse_guard_until_ms {
            return false;
        }
        match reason {
            CollapseReason::Manual => self.collapse(),
            CollapseReason::OutsideClick | CollapseReason::FocusLoss => self.collapse(),
            CollapseReason::HoverLeave => {
                if !self.expanded_pinned {
                    return false;
                }
                self.collapse()
            }
            CollapseReason::Stage1Timeout => {
                if self.stage1_until_ms == 0 || now_ms < self.stage1_until_ms {
                    return false;
                }
                self.expanded = false;
                self.expanded_pinned = false;
                self.stage1_until_ms = 0;
                self.revision = self.revision.wrapping_add(1);
                if let Some(suspended) = self.suspended_base.take() {
                    // P0 short insert ends: restore the original base session
                    // instead of dropping to Idle.
                    let inserted_kind = self.current.as_ref().map(|event| event.kind);
                    if inserted_kind == Some(EventKind::Alert) {
                        self.unread_alert_until_ms = now_ms.saturating_add(ALERT_UNREAD_TTL_MS);
                    }
                    let ttl = suspended.event.kind.resident_ttl_ms();
                    let restored_remaining = suspended.remaining_stage1_ms.max(1200);
                    self.current = Some(suspended.event);
                    if suspended.was_expanded {
                        self.expanded = true;
                        self.expanded_pinned = false;
                        self.expanded_at_ms = now_ms;
                        self.stage1_until_ms = now_ms.saturating_add(restored_remaining);
                    } else {
                        self.stage1_until_ms = now_ms;
                    }
                    if let Some(current) = self.current.as_mut() {
                        current.resident_until_ms =
                            current.resident_until_ms.max(now_ms.saturating_add(ttl));
                    }
                    self.revision = self.revision.wrapping_add(1);
                }
                true
            }
        }
    }

    /// Minimum-dwell guard for media play/pause/track actions: keeps the
    /// already expanded card open for at least `hold_ms` from `now_ms`
    /// without restarting the whole Stage 1 animation or rebuilding the card.
    /// Returns true when the Stage 1 deadline was extended.
    pub fn defer_stage1_collapse(&mut self, now_ms: u64, hold_ms: u64) -> bool {
        if !self.expanded {
            return false;
        }
        let target = now_ms.saturating_add(hold_ms);
        if target <= self.stage1_until_ms {
            return false;
        }
        self.stage1_until_ms = target;
        self.collapse_guard_until_ms = self.collapse_guard_until_ms.max(target);
        if let Some(current) = self.current.as_mut() {
            let ttl = current.kind.resident_ttl_ms();
            current.resident_until_ms = current.resident_until_ms.max(target.saturating_add(ttl));
        }
        true
    }

    pub fn toggle_expanded(&mut self, now_ms: u64, pinned: bool) -> bool {
        if self.expanded {
            self.collapse()
        } else {
            self.expand(now_ms, pinned)
        }
    }

    /// Advances timers, updates spring targets and integrates one frame.
    /// Returns true when a repaint is needed. Hover is intentionally a visual
    /// micro-interaction only; `_allow_hover_expand` is kept for call-site
    /// compatibility and never auto-opens the large expanded card.
    pub fn update(
        &mut self,
        now_ms: u64,
        dt_seconds: f32,
        max_width_dip: f32,
        _allow_hover_expand: bool,
    ) -> bool {
        let mut changed = false;
        self.last_update_ms = now_ms;
        self.max_width_dip = max_width_dip.clamp(160.0, MAX_WIDTH_DIP);
        self.update_dodge(now_ms);

        if self
            .current
            .as_ref()
            .is_some_and(|event| now_ms >= event.resident_until_ms)
        {
            self.advance(now_ms);
            changed = true;
        }
        if self.arbitrate_collapse(now_ms, CollapseReason::Stage1Timeout) {
            changed = true;
        }
        if self
            .expression
            .sync(now_ms, self.current.as_ref(), self.expression_dormant)
        {
            changed = true;
        }

        let idle_active = self.current.is_none();
        // Auto-hide only applies to Idle; a user-forced hide (outward drag)
        // overrides every state and only wakes via click/event wake.
        if !idle_active
            || self.expanded
            || self.expression_dormant
            || self.idle_hover
            || self.idle_pressed
        {
            self.idle_hidden = false;
        }
        let hover_target = if idle_active && self.idle_hover {
            1.0
        } else {
            0.0
        };
        let press_target = if idle_active && self.idle_pressed {
            1.0
        } else {
            0.0
        };
        let forced_hidden = self.manual_hidden || (self.dragging && self.drag_hide);
        let fold_hidden = forced_hidden || (idle_active && self.idle_hidden);
        self.springs.hover_mix.set_target(hover_target);
        self.springs.press_mix.set_target(press_target);
        self.springs
            .hidden_mix
            .set_target(if fold_hidden { 1.0 } else { 0.0 });

        let mut eye_target = self.expression.eye_target(now_ms);
        if idle_active && self.expression.current == EyeExpression::Idle && !self.expression_dormant
        {
            if let Some(icon) = self.weather_mood {
                apply_weather_mood(&mut eye_target, icon, now_ms);
            }
            if hover_target > 0.0 {
                // Hover is carried by the eyes only: wide curious eyes, a
                // slight vertical squash and a fast pupil lock toward cursor.
                // The shell width/height never inflate (no blank tail / growth).
                eye_target.open_l = eye_target.open_l.max(1.32);
                eye_target.open_r = eye_target.open_r.max(1.32);
                eye_target.squash_y = (eye_target.squash_y + 0.10 * hover_target).clamp(0.78, 1.16);
                let gx = (self.gaze.x.value / GAZE_MAX_OFFSET_DIP).clamp(-1.0, 1.0);
                let gy = (self.gaze.y.value / GAZE_MAX_OFFSET_DIP).clamp(-1.0, 1.0);
                eye_target.pupil_x =
                    (eye_target.pupil_x + gx * 0.92 * hover_target).clamp(-0.92, 0.92);
                eye_target.pupil_y =
                    (eye_target.pupil_y + gy * 0.92 * hover_target).clamp(-0.92, 0.92);
                eye_target.glint_mix = (eye_target.glint_mix + 0.08 * hover_target).clamp(0.0, 1.0);
            }
            if press_target > 0.0 {
                // Press squashes only the eye slot and narrows the lids; the
                // capsule itself does not jump or flash.
                eye_target.open_l = 0.35;
                eye_target.open_r = 0.35;
                eye_target.squash_y =
                    eye_target.squash_y + (0.78 - eye_target.squash_y) * press_target;
                eye_target.glint_mix = 0.72;
            }
        }
        if self.hidden_wake_started_ms != 0 {
            let elapsed = now_ms.saturating_sub(self.hidden_wake_started_ms) as f32;
            if elapsed < 14.0 * 16.667 {
                let f = elapsed / 16.667;
                let open = sample_track(f, &[(0.0, 0.0), (4.0, 0.0), (10.0, 1.30), (14.0, 1.0)]);
                eye_target.open_l = open;
                eye_target.open_r = open;
                eye_target.squash_y =
                    sample_track(f, &[(0.0, 0.95), (4.0, 0.95), (10.0, 1.04), (14.0, 1.0)]);
                eye_target.glint_mix = sample_track(f, &[(0.0, 0.3), (10.0, 0.9), (14.0, 0.55)]);
            } else {
                self.hidden_wake_started_ms = 0;
            }
        }
        self.springs.set_eye_morph(&eye_target);

        if idle_active && !self.expression_dormant && self.expression.current == EyeExpression::Idle
        {
            // Target is fed by app cursor polling; keep integrating here.
        } else {
            self.gaze.clear_target();
        }
        if self.reduced_motion {
            if self.gaze.snap_to_targets() {
                changed = true;
            }
        } else if self.gaze.step(dt_seconds) {
            changed = true;
        }

        self.springs.dodge_x.set_target(
            if self.reduced_motion || !idle_active || self.expression_dormant {
                0.0
            } else {
                self.dodge_target_dip()
            },
        );
        let mut layout = layout_for_docked(
            self.current.as_ref(),
            self.expanded,
            self.max_width_dip,
            self.dock_vertical,
        );
        if !self.expanded && !self.dock_vertical {
            if let Some(event) = self.current.as_ref() {
                if !resident_has_indicator(self.expression.current, event) {
                    // Eye-centered resident: tier-1 capsule (same as Idle).
                    layout.main_width = RESIDENT_DEFAULT_WIDTH_DIP.min(layout.main_width);
                } else if layout.main_width < RESIDENT_TASK_WIDTH_DIP
                    && !matches!(
                        event.kind,
                        EventKind::Media | EventKind::Alert | EventKind::TaskComplete
                    )
                {
                    // Expression-driven glyph indicator (Done / Focus / ...)
                    // uses the regular indicator tier.
                    layout.main_width = RESIDENT_TASK_WIDTH_DIP;
                }
            }
        }
        if idle_active {
            if !self.dock_vertical && !self.expanded {
                layout.main_width = self.idle_width_dip.min(self.max_width_dip);
            }
            // Hover/press feedback lives entirely in the parametric eye pose
            // (open / pupil lock / squash_y). The shell keeps its resting
            // width and height so it never inflates or leaves a blank tail.
            layout.alpha = (layout.alpha + 0.02 * hover_target).clamp(0.0, 1.0);
        }
        if fold_hidden {
            // Fold into a slim flush strip (Nofish-style) from any phase:
            // keep the resting capsule length (or weather length if idle),
            // shrink only the cross axis, and drop any expanded second cabin.
            let length = if idle_active {
                self.idle_width_dip.min(self.max_width_dip)
            } else {
                IDLE_WIDTH_DIP.min(self.max_width_dip)
            };
            layout.second_width = 0.0;
            layout.gap = 0.0;
            if self.dock_vertical {
                layout.main_width = HIDDEN_LINE_HEIGHT_DIP;
                layout.height = length;
            } else {
                layout.main_width = length;
                layout.height = HIDDEN_LINE_HEIGHT_DIP;
            }
            layout.radius = HIDDEN_LINE_RADIUS_DIP;
            layout.pad_x = 0.0;
            layout.pad_y = 0.0;
            layout.alpha = 1.0;
            layout.content_alpha = 0.0;
            layout.glow = 0.28;
        }
        let progress = self
            .current
            .as_ref()
            .and_then(|event| event.progress)
            .unwrap_or(0.0);
        let targets_before = self.current_layout_targets();
        self.springs.set_layout(&layout, progress);
        self.springs
            .expanded_mix
            .set_target(if self.expanded { 1.0 } else { 0.0 });
        self.springs
            .vertical_mix
            .set_target(if self.dock_vertical && !self.expanded {
                1.0
            } else {
                0.0
            });
        if !layout_eq(&layout, &targets_before) {
            changed = true;
        }
        if self.reduced_motion {
            if self.springs.snap_to_targets() {
                changed = true;
            }
        } else if self.springs.step(dt_seconds) {
            changed = true;
        }
        changed
    }

    /// Requests an idle-only playful dodge toward `direction` (+1 = right).
    /// Cooldown and hold-time gating happen here so repeated cursor jitter
    /// cannot chatter the capsule.
    pub fn request_dodge(&mut self, direction: f32, now_ms: u64) {
        if !self.reduced_motion
            && !self.expanded
            && !self.dock_vertical
            && self.current.is_none()
            && !self.expression_dormant
            && now_ms >= self.dodge_hold_until_ms
            && now_ms >= self.dodge_cooldown_until_ms
        {
            self.dodge_direction = if direction >= 0.0 { 1.0 } else { -1.0 };
            self.dodge_hold_until_ms = now_ms.saturating_add(DODGE_HOLD_MS);
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Releases an expired dodge and starts its cooldown window.
    pub fn update_dodge(&mut self, now_ms: u64) {
        if self.dodge_hold_until_ms > 0 && now_ms >= self.dodge_hold_until_ms {
            self.dodge_hold_until_ms = 0;
            self.dodge_cooldown_until_ms = now_ms.saturating_add(DODGE_COOLDOWN_MS);
        }
        if self.current.is_some() || self.expanded || self.expression_dormant {
            self.dodge_hold_until_ms = 0;
        }
    }

    pub fn is_dodging(&self) -> bool {
        self.dodge_hold_until_ms > 0
    }

    pub fn dodge_target_dip(&self) -> f32 {
        if self.dodge_hold_until_ms > 0 {
            self.dodge_direction * DODGE_SHIFT_DIP
        } else {
            0.0
        }
    }

    pub fn set_dock_vertical(&mut self, vertical: bool) {
        if self.dock_vertical != vertical {
            self.dock_vertical = vertical;
            if self.last_update_ms == 0 {
                // Startup / settings reload before the visible loop: start in
                // the persisted orientation instead of animating from 0.
                self.springs
                    .vertical_mix
                    .snap(if vertical { 1.0 } else { 0.0 });
                let layout = layout_for_docked(
                    self.current.as_ref(),
                    self.expanded,
                    self.max_width_dip,
                    vertical,
                );
                self.springs.main_width.snap(layout.main_width);
                self.springs.height.snap(layout.height);
                self.springs.radius.snap(layout.radius);
                self.springs.pad_x.snap(layout.pad_x);
                self.springs.pad_y.snap(layout.pad_y);
            }
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Starts an edge drag: freezes the Stage 1 auto-collapse countdown so the
    /// card does not fold while the user is still holding the capsule.
    pub fn begin_drag(&mut self, now_ms: u64) {
        if self.dragging {
            return;
        }
        self.dragging = true;
        self.drag_hide = false;
        if self.expanded && self.stage1_until_ms > now_ms {
            self.drag_paused_stage1_remaining_ms = Some(self.stage1_until_ms - now_ms);
        }
        self.idle_pressed = false;
        self.springs.press_mix.snap(0.0);
    }

    /// Ends the edge drag and resumes the paused Stage 1 countdown from the
    /// remaining time (never restarting it, so dragging cannot keep a card
    /// open indefinitely).
    pub fn end_drag(&mut self, now_ms: u64) {
        if !self.dragging {
            return;
        }
        self.dragging = false;
        if self.drag_hide {
            self.drag_hide = false;
            self.manual_hidden = true;
            if self.current.is_none() && !self.expanded && !self.expression_dormant {
                self.idle_hidden = true;
            }
        }
        self.squint_until_ms = now_ms.saturating_add(EXPRESSION_SQUINT_RELEASE_BUFFER_MS);
        if let Some(remaining) = self.drag_paused_stage1_remaining_ms.take() {
            if self.expanded {
                self.stage1_until_ms = now_ms.saturating_add(remaining);
            }
        }
    }

    fn current_layout_targets(&self) -> IslandLayout {
        let s = &self.springs;
        IslandLayout {
            main_width: s.main_width.target,
            second_width: s.second_width.target,
            gap: s.gap.target,
            height: s.height.target,
            radius: s.radius.target,
            pad_x: s.pad_x.target,
            pad_y: s.pad_y.target,
            alpha: s.alpha.target,
            content_alpha: s.content_alpha.target,
            glow: s.glow.target,
        }
    }

    pub fn is_animating(&self, now_ms: u64) -> bool {
        !self.springs.is_settled()
            || !self.gaze.is_settled()
            || self.echo_active(now_ms)
            || self.expression.is_animating()
    }

    /// Unified high-rate (16 ms) cadence gate: true while an expression
    /// overlay is active, any shell/eye/hover spring is still converging,
    /// gaze follow is moving, the trigger echo is alive, or the island is
    /// mid expand/collapse. When false the tick may fall back to the
    /// low-power / idle / sleep interval.
    pub fn needs_high_rate(&self, now_ms: u64) -> bool {
        if self.reduced_motion {
            return false;
        }
        self.expression
            .overlay
            .is_some_and(|state| now_ms < state.expires_at_ms)
            || self.expression.transition_active(now_ms)
            || !self.springs.shell_is_settled()
            || !self.gaze.is_settled()
            || self.echo_active(now_ms)
            || self.dragging
    }

    pub fn current_phase_layout(&self) -> IslandLayout {
        layout_for_docked(
            self.current.as_ref(),
            self.expanded,
            self.max_width_dip,
            self.dock_vertical,
        )
    }

    /// Clamps the allowed island width given the monitor work width in DIP.
    pub fn clamp_width_for_work_area(&self, work_width_dip: f32) -> f32 {
        (work_width_dip - SAFE_MARGIN_DIP * 2.0)
            .min(self.max_width_dip)
            .max(160.0)
    }
}

fn layout_eq(a: &IslandLayout, b: &IslandLayout) -> bool {
    (a.main_width - b.main_width).abs() < 0.001
        && (a.second_width - b.second_width).abs() < 0.001
        && (a.gap - b.gap).abs() < 0.001
        && (a.height - b.height).abs() < 0.001
        && (a.radius - b.radius).abs() < 0.001
        && (a.pad_x - b.pad_x).abs() < 0.001
        && (a.pad_y - b.pad_y).abs() < 0.001
        && (a.alpha - b.alpha).abs() < 0.001
        && (a.content_alpha - b.content_alpha).abs() < 0.001
        && (a.glow - b.glow).abs() < 0.001
}

/// Persists the notification history beside the island settings.
pub const HISTORY_FILE_NAME: &str = "NeatPane.island-history.json";

pub fn history_to_json(entries: &[IslandHistoryEntry]) -> serde_json::Value {
    serde_json::Value::Array(entries.iter().map(IslandHistoryEntry::to_json).collect())
}

pub fn history_from_json(value: &serde_json::Value) -> Vec<IslandHistoryEntry> {
    let Some(array) = value.as_array() else {
        return Vec::new();
    };
    let mut entries: Vec<IslandHistoryEntry> = array
        .iter()
        .filter_map(IslandHistoryEntry::from_json)
        .collect();
    if entries.len() > MAX_HISTORY_LEN {
        let start = entries.len() - MAX_HISTORY_LEN;
        entries.drain(0..start);
    }
    entries
}

pub fn load_history_file() -> Vec<IslandHistoryEntry> {
    let path = crate::data_paths::get_data_file_path(HISTORY_FILE_NAME);
    let Ok(contents) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&contents) else {
        return Vec::new();
    };
    history_from_json(&value)
}

pub fn save_history_file(entries: &[IslandHistoryEntry]) -> Result<(), String> {
    let path = crate::data_paths::get_data_file_path(HISTORY_FILE_NAME);
    let json =
        serde_json::to_vec_pretty(&history_to_json(entries)).map_err(|error| error.to_string())?;
    let mut error = None;
    if !crate::atomic_file::write_all(&path, &json, None, &mut error) {
        return Err(error.unwrap_or_else(|| "atomic write failed".to_string()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: EventKind, title: &str) -> IslandEvent {
        IslandEvent::new(kind, title, "detail")
    }

    #[test]
    fn spring_overshoots_slightly_and_settles_without_ringing() {
        let mut spring = SpringValue::new(0.0);
        spring.set_target(100.0);
        let mut max_value = 0.0_f32;
        let mut reversals = 0;
        let mut last_direction = 0.0_f32;
        for _ in 0..240 {
            spring.step(1.0 / 120.0, ISLAND_SPRING);
            max_value = max_value.max(spring.value);
            let direction = if spring.velocity.abs() > 1.0e-4 {
                spring.velocity.signum()
            } else {
                0.0
            };
            if direction != 0.0 && last_direction != 0.0 && direction != last_direction {
                reversals += 1;
            }
            if direction != 0.0 {
                last_direction = direction;
            }
        }
        assert!(
            max_value > 100.0,
            "expected slight overshoot, got {max_value}"
        );
        assert!(
            max_value < 104.0,
            "overshoot must stay subtle, got {max_value}"
        );
        assert!(
            reversals <= 1,
            "spring must not ring, reversals={reversals}"
        );
        assert!((spring.value - 100.0).abs() < 0.1);
    }

    #[test]
    fn spring_response_is_rate_independent_across_refresh_rates() {
        let mut values = Vec::new();
        for hz in [60u32, 90, 120, 144, 165, 240] {
            let mut spring = SpringValue::new(0.0);
            spring.set_target(100.0);
            let dt = 1.0 / hz as f32;
            let steps = (0.45 * hz as f32).round() as usize;
            for _ in 0..steps {
                spring.step(dt, ISLAND_SPRING);
            }
            values.push(spring.value);
            assert!(
                (spring.value - 100.0).abs() < 0.5,
                "{hz} Hz: settled value {}",
                spring.value
            );
        }
        let min = values.iter().copied().fold(f32::INFINITY, f32::min);
        let max = values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        assert!(max - min < 0.35, "refresh-rate samples diverge: {values:?}");
    }

    #[test]
    fn idle_anchor_is_small_but_clearly_visible() {
        let layout = layout_for(None, false, 380.0);
        // +26.7% width / +20% height vs. the original 60x20 anchor.
        assert!(layout.main_width >= 64.0 && layout.main_width <= 92.0);
        assert!(layout.height >= 20.0 && layout.height <= 30.0);
        assert_eq!(layout.main_width, IDLE_WIDTH_DIP);
        assert_eq!(layout.height, IDLE_HEIGHT_DIP);
        assert!(layout.alpha >= 0.65, "idle anchor must be visible");
        assert_eq!(layout.content_alpha, 0.0);
        assert_eq!(layout.second_width, 0.0);
    }

    #[test]
    fn expanded_single_vs_dual_layouts() {
        let clipboard = IslandEvent::new(EventKind::Clipboard, "已复制文本", "hello");
        let single = layout_for(Some(&clipboard), true, 380.0);
        assert_eq!(single.second_width, 0.0);
        assert_eq!(single.height, EXPANDED_SINGLE_HEIGHT_DIP);
        assert!(single.main_width > layout_for(Some(&clipboard), false, 380.0).main_width);

        let progress = IslandEvent::new(EventKind::Progress, "Download", "62%").with_progress(0.62);
        let dual = layout_for(Some(&progress), true, 380.0);
        assert!(dual.second_width >= 64.0);
        assert_eq!(dual.gap, SPLIT_GAP_DIP);
        assert_eq!(dual.height, EXPANDED_DUAL_HEIGHT_DIP);
        assert!(dual.main_width + dual.second_width + dual.gap <= 380.0 + 0.01);

        let hotkey = IslandEvent::new(EventKind::Hotkey, "截图工具已唤起", "Win + Shift + S");
        assert!(hotkey.kind.uses_expanded_dual());
        assert!(layout_for(Some(&hotkey), true, 380.0).second_width > 0.0);
    }

    #[test]
    fn idle_starts_hidden_anchor_then_event_triggers_expanded_stage1() {
        let mut model = IslandModel::default();
        assert_eq!(model.phase(), IslandPhase::Idle);
        assert_eq!(
            model.enqueue(event(EventKind::Clipboard, "已复制文本"), 1000),
            EnqueueOutcome::Started
        );
        assert_eq!(model.phase(), IslandPhase::Expanded);
        assert_eq!(model.base_session(), BaseSession::Task);
        assert!(model.echo_intensity(1000) > 0.9);
        assert_eq!(model.echo_intensity(1000 + ECHO_DURATION_MS), 0.0);
    }

    #[test]
    fn media_and_progress_expand_and_keep_their_base_session() {
        let mut model = IslandModel::default();
        model.enqueue(event(EventKind::Media, "Song"), 0);
        assert_eq!(model.phase(), IslandPhase::Expanded);
        assert_eq!(model.base_session(), BaseSession::Media);
        let mut model = IslandModel::default();
        model.enqueue(event(EventKind::Progress, "Export").with_progress(0.4), 0);
        assert_eq!(model.phase(), IslandPhase::Expanded);
        assert_eq!(model.base_session(), BaseSession::Task);
    }

    #[test]
    fn high_priority_preempts_low_and_low_is_dropped() {
        let mut model = IslandModel::default();
        model.enqueue(event(EventKind::Clipboard, "copy"), 0);
        let mut high = event(EventKind::Alert, "磁盘空间不足").with_priority(Priority::High);
        high.lifetime_ms = 5000;
        let outcome = model.enqueue(high, 100);
        assert_eq!(outcome, EnqueueOutcome::Preempted);
        assert_eq!(model.current.as_ref().unwrap().title, "磁盘空间不足");
        assert_eq!(model.phase(), IslandPhase::Expanded);
        // Low-priority copy is dropped on preemption (no base to restore).
        model.dismiss_current(200);
        assert_eq!(model.phase(), IslandPhase::Idle);
    }

    #[test]
    fn same_priority_queues_and_coalesces_duplicates() {
        let mut model = IslandModel::default();
        model.enqueue(event(EventKind::Clipboard, "first"), 0);
        let mut second = event(EventKind::Clipboard, "second");
        second.source_key = "clipboard".into();
        assert_eq!(model.enqueue(second.clone(), 50), EnqueueOutcome::Queued);
        // Coalesce into the queued item with the same key.
        let mut third = event(EventKind::Clipboard, "second updated");
        third.source_key = "clipboard".into();
        assert_eq!(model.enqueue(third, 60), EnqueueOutcome::Coalesced);
        assert_eq!(model.queue.len(), 1);
        assert_eq!(model.queue[0].title, "second updated");
        model.dismiss_current(100);
        assert_eq!(model.current.as_ref().unwrap().title, "second updated");
    }

    #[test]
    fn same_key_updates_current_in_place() {
        let mut model = IslandModel::default();
        model.enqueue(
            event(EventKind::Progress, "Export")
                .with_progress(0.1)
                .with_source_key("export"),
            0,
        );
        let outcome = model.enqueue(
            event(EventKind::Progress, "Export")
                .with_progress(0.6)
                .with_source_key("export"),
            100,
        );
        assert_eq!(outcome, EnqueueOutcome::Coalesced);
        assert_eq!(model.queue.len(), 0);
        assert_eq!(model.current.as_ref().unwrap().progress, Some(0.6));
    }

    #[test]
    fn stage1_timeout_enters_resident_never_idle_and_can_be_recalled() {
        let mut model = IslandModel::default();
        model.enqueue(event(EventKind::Media, "Song").with_lifetime_ms(4000), 0);
        assert_eq!(model.phase(), IslandPhase::Expanded);
        // Stage 1 timeout: collapse only; session and base stay alive.
        model.update(4000, 0.016, 380.0, true);
        assert_eq!(model.phase(), IslandPhase::Resident);
        assert!(model.current.is_some());
        assert_eq!(model.base_session(), BaseSession::Media);
        // Stage 2 resident remains until its TTL, not the Stage 1 timer.
        model.update(4000 + MEDIA_PAUSED_TTL_MS - 1, 0.016, 380.0, true);
        assert_eq!(model.phase(), IslandPhase::Resident);
        // Recall from resident restarts Stage 1 without any lock flag.
        assert!(model.expand(10_000, true));
        assert_eq!(model.phase(), IslandPhase::Expanded);
        model.update(10_000 + 4000, 0.016, 380.0, true);
        assert_eq!(model.phase(), IslandPhase::Resident);
        // Manual close also only clears expanded, never the session.
        model.collapse();
        assert_eq!(model.phase(), IslandPhase::Resident);
        // Context end / TTL expiry finally advances to Idle.
        model.touch_session(40_000, 500);
        let deadline = model.current.as_ref().unwrap().resident_until_ms;
        assert_eq!(deadline, 40_500);
        model.update(deadline + 1, 0.016, 380.0, true);
        assert_eq!(model.phase(), IslandPhase::Idle);
        assert_eq!(model.base_session(), BaseSession::None);
    }

    #[test]
    fn media_keepalive_extends_resident_while_playing() {
        let mut model = IslandModel::default();
        model.enqueue(event(EventKind::Media, "Song").with_lifetime_ms(1000), 0);
        model.update(1000, 0.016, 380.0, true);
        assert_eq!(model.phase(), IslandPhase::Resident);
        let before = model.current.as_ref().unwrap().resident_until_ms;
        model.touch_session(5000, MEDIA_PLAYING_KEEPALIVE_MS);
        let after = model.current.as_ref().unwrap().resident_until_ms;
        assert!(after >= 5000 + MEDIA_PLAYING_KEEPALIVE_MS);
        assert!(after > before);
        model.update(before + 10, 0.016, 380.0, true);
        assert_eq!(model.phase(), IslandPhase::Resident);
    }

    #[test]
    fn p0_alert_short_insert_restores_base_session_not_idle() {
        let mut model = IslandModel::default();
        model.enqueue(
            IslandEvent::new(EventKind::Media, "Song", "Artist")
                .with_source_key("media")
                .with_lifetime_ms(4000),
            0,
        );
        model.update(4000, 0.016, 380.0, true);
        assert_eq!(model.phase(), IslandPhase::Resident);
        let mut alert = IslandEvent::new(EventKind::Alert, "磁盘空间不足", "C:")
            .with_priority(Priority::High)
            .with_source_key("alert");
        alert.lifetime_ms = 2000;
        assert_eq!(model.enqueue(alert, 5000), EnqueueOutcome::Preempted);
        assert_eq!(model.phase(), IslandPhase::Expanded);
        assert_eq!(model.current.as_ref().unwrap().kind, EventKind::Alert);
        // Alert Stage 1 ends -> original media base returns (never Idle) with
        // an unread alert badge.
        model.update(7000, 0.016, 380.0, true);
        assert_eq!(model.current.as_ref().unwrap().kind, EventKind::Media);
        assert_eq!(model.base_session(), BaseSession::Media);
        assert!(model.phase() == IslandPhase::Resident || model.phase() == IslandPhase::Expanded);
        assert!(model.has_unread_alert(7000));
        model.clear_unread_alert();
        assert!(!model.has_unread_alert(7000));
    }

    #[test]
    fn hover_never_auto_expands_and_only_moves_idle_eyes() {
        let mut model = IslandModel::default();
        model.set_idle_hover(true);
        model.update(100, 0.016, 380.0, true);
        assert_eq!(model.phase(), IslandPhase::Idle);
        // Hover is eyes-only: shell width/height/radius stay locked with no
        // unidirectional growth and no blank tail on content-hugging pills.
        assert!((model.springs.main_width.target - IDLE_WIDTH_DIP).abs() < 0.01);
        assert!((model.springs.height.target - IDLE_HEIGHT_DIP).abs() < 0.01);
        assert!((model.springs.radius.target - IDLE_RADIUS_DIP).abs() < 0.01);
        assert!(model.springs.eye_open_l.target >= 1.31);
        assert!(model.springs.eye_open_r.target >= 1.31);
        assert!(model.springs.eye_squash_y.target > 1.05);
        // No amplified outer glow; hover only nudges alpha by +0.02.
        assert!((model.springs.glow.target - 0.42).abs() < 0.01);
        assert!((model.springs.alpha.target - 0.96).abs() < 0.01);

        // Active events start Stage 1 Expanded (auto), then leave Idle
        // hover/press untouched and settle into the slim Resident anchor.
        model.enqueue(event(EventKind::Clipboard, "copy"), 200);
        assert_eq!(model.phase(), IslandPhase::Expanded);
        for step in 1..=80 {
            let at = 200 + step * 16;
            let mut changed = model.update(at, 0.016, 380.0, true);
            if model.expanded {
                // Keep explicit Stage 1 dwell so it does not collapse early.
                model.stage1_until_ms = at + 1600;
            } else {
                changed |= false;
            }
            let _ = changed;
        }
        // Stage 1 elapsed -> slim resident; recalling still works.
        model.collapse();
        assert_eq!(model.phase(), IslandPhase::Resident);
        assert!(model.expand(2000, true));
        assert_eq!(model.phase(), IslandPhase::Expanded);
    }

    #[test]
    fn resident_layout_is_slimmer_than_stage1() {
        let media = IslandEvent::new(EventKind::Media, "Song", "Artist");
        let resident = layout_for(Some(&media), false, 380.0);
        let expanded = layout_for(Some(&media), true, 380.0);
        assert_eq!(resident.height, RESIDENT_HEIGHT_DIP);
        assert_eq!(resident.second_width, 0.0);
        assert!(resident.height < expanded.height);
        assert!(
            resident.main_width + resident.second_width
                < expanded.main_width + expanded.second_width + expanded.gap
        );
        assert!(resident.glow < expanded.glow);
    }

    #[test]
    #[allow(clippy::assertions_on_constants)]
    fn easter_egg_switch_and_dizzy_burst_cooldown() {
        let mut model = IslandModel::default();
        model.set_easter_eggs_enabled(false);
        assert!(!model.trigger_expression_overlay(EyeExpression::Peek, 1000, 1100, 1));
        model.set_easter_eggs_enabled(true);
        assert!(model.trigger_expression_overlay(EyeExpression::Peek, 1000, 1100, 1));
        assert_eq!(model.expression_overlay(1100), Some(EyeExpression::Peek));
        assert_eq!(model.expression_overlay(2200), None);
        // v5.8: three or four quick clicks never trip Dizzy; six triggers
        // within one second do, with a long 5 s cooldown.
        model.recent_trigger_times.clear();
        for offset in [0, 100, 200, 300] {
            model.note_trigger(5000 + offset);
            assert_eq!(model.expression_overlay(5000 + offset), None);
        }
        model.recent_trigger_times.clear();
        for offset in [0, 100, 200, 300, 400, 500] {
            model.note_trigger(7000 + offset);
        }
        assert_eq!(model.expression_overlay(7500), Some(EyeExpression::Dizzy));
        assert!(model.input_throttled(7500));
        // During the 5 s cooldown another burst does not re-fire.
        model.expression.overlay = None;
        model.expression.current = EyeExpression::Idle;
        for offset in [0, 100, 200, 300, 400, 500] {
            model.note_trigger(11_000 + offset);
        }
        assert_eq!(model.expression_overlay(11_200), None);
        assert!(11_200 < 7500 + DIZZY_COOLDOWN_MS);
    }

    #[test]
    fn dodge_holds_then_returns_with_cooldown() {
        let mut model = IslandModel::default();
        model.request_dodge(1.0, 1000);
        assert!(model.is_dodging());
        assert_eq!(model.dodge_target_dip(), DODGE_SHIFT_DIP);
        // Cooldown/hold prevents re-request chatter.
        model.request_dodge(-1.0, 1500);
        assert_eq!(model.dodge_target_dip(), DODGE_SHIFT_DIP);
        model.update_dodge(1000 + DODGE_HOLD_MS);
        assert!(!model.is_dodging());
        assert_eq!(model.dodge_target_dip(), 0.0);
        // Within cooldown no new dodge.
        model.request_dodge(-1.0, 1000 + DODGE_HOLD_MS + 100);
        assert!(!model.is_dodging());
        // After cooldown it may dodge the other way.
        model.request_dodge(-1.0, 1000 + DODGE_HOLD_MS + DODGE_COOLDOWN_MS + 1);
        assert!(model.is_dodging());
        assert_eq!(model.dodge_target_dip(), -DODGE_SHIFT_DIP);
    }

    #[test]
    fn idle_press_squashes_only_the_eye_slot_and_release_rebounds() {
        let mut model = IslandModel::default();
        model.set_idle_pressed(true);
        model.update(100, 0.016, 380.0, false);
        // Press squashes the eye slot (open .35, squash .78) and never scales
        // or flashes the shell itself.
        assert!((model.springs.main_width.target - IDLE_WIDTH_DIP).abs() < 0.01);
        assert!((model.springs.height.target - IDLE_HEIGHT_DIP).abs() < 0.01);
        assert!((model.springs.eye_open_l.target - 0.35).abs() < 0.01);
        assert!((model.springs.eye_squash_y.target - 0.78).abs() < 0.02);
        assert!(model.springs.press_mix.target > 0.99);
        assert!(model.springs.hover_mix.target < 0.01);
        // Press still wins while the cursor remains over the capsule (hover true).
        model.set_idle_hover(true);
        model.set_idle_pressed(true);
        model.update(120, 0.016, 380.0, false);
        assert!((model.springs.main_width.target - IDLE_WIDTH_DIP).abs() < 0.01);
        // Press does not flash alpha/edge: it stays at the idle+0.02 ceiling.
        assert!(model.springs.alpha.target <= 0.961);
        model.set_idle_hover(false);
        model.set_idle_pressed(false);
        model.update(200, 0.016, 380.0, false);
        assert!((model.springs.main_width.target - IDLE_WIDTH_DIP).abs() < 0.01);
        assert!(model.springs.press_mix.target < 0.01);
        // Soft-open spring rebounds through neutral (~1.08) on release.
        model.springs.eye_open_l.snap(0.35);
        model.springs.eye_open_l.set_target(1.0);
        let mut peak = 0.0_f32;
        for _ in 0..80 {
            model.springs.eye_open_l.step(0.008, EYE_BLINK_OPEN_SPRING);
            peak = peak.max(model.springs.eye_open_l.value);
        }
        assert!(
            peak > 1.004 && peak < 1.05,
            "expected soft >1.0 rebound, got {peak}"
        );
    }

    #[test]
    fn idle_auto_hide_folds_into_strip_and_hover_or_event_unfolds_it() {
        let mut model = IslandModel::default();
        model.update(100, 0.016, 380.0, false);
        model.set_idle_hidden(true);
        assert!(model.idle_hidden);
        let mut now = 120;
        for _ in 0..180 {
            model.update(now, 0.016, 380.0, false);
            now += 16;
        }
        assert!(
            (model.springs.height.value - HIDDEN_LINE_HEIGHT_DIP).abs() < 0.05,
            "hidden capsule folds into a slim strip, got {}",
            model.springs.height.value
        );
        assert!(
            (model.springs.main_width.value - IDLE_WIDTH_DIP).abs() < 0.05,
            "hidden strip keeps the compact length"
        );
        assert!(
            model.springs.alpha.value > 0.95,
            "hidden strip stays visible"
        );

        model.set_idle_hover(true);
        for _ in 0..120 {
            model.update(now, 0.016, 380.0, false);
            now += 16;
        }
        assert!(!model.idle_hidden, "hover reveals the capsule");
        assert!(model.springs.alpha.value > 0.90);

        model.set_idle_hover(false);
        model.set_idle_hidden(true);
        let event = event(EventKind::Clipboard, "Copied");
        model.enqueue(event, now);
        model.update(now + 16, 0.016, 380.0, false);
        assert!(!model.idle_hidden, "active session always clears hide");
        assert!(model.springs.alpha.target >= 0.9);
    }

    #[test]
    fn idle_weather_width_and_hidden_strip_follow_dock_orientation() {
        let mut model = IslandModel::default();
        let weather_width = crate::island::weather::idle_weather_width_dip("-3°C", "晴朗");
        model.idle_width_dip = weather_width;
        model.update(100, 0.016, 380.0, false);
        assert!((model.springs.main_width.target - weather_width).abs() < 0.01);
        // Hover must not widen the content-hugging weather pill (or it would
        // grow a blank tail on the right); height/radius still inflate.
        model.set_idle_hover(true);
        model.update(110, 0.016, 380.0, false);
        assert!((model.springs.main_width.target - weather_width).abs() < 0.01);
        assert!((model.springs.height.target - IDLE_HEIGHT_DIP).abs() < 0.01);
        assert!((model.springs.radius.target - IDLE_RADIUS_DIP).abs() < 0.01);
        assert!(model.springs.eye_open_l.target >= 1.31);
        model.set_idle_hover(false);
        model.update(115, 0.016, 380.0, false);
        assert!((model.springs.main_width.target - weather_width).abs() < 0.01);
        model.set_idle_hidden(true);
        model.update(120, 0.016, 380.0, false);
        assert!((model.springs.main_width.target - weather_width).abs() < 0.01);
        assert!((model.springs.height.target - HIDDEN_LINE_HEIGHT_DIP).abs() < 0.01);
        assert!(model.springs.hidden_mix.target > 0.99);

        // Side-docked hidden strip rotates: thin cross-axis, long along edge.
        model.set_idle_hidden(false);
        model.set_dock_vertical(true);
        model.idle_width_dip = IDLE_WIDTH_DIP;
        model.set_idle_hidden(true);
        model.update(160, 0.016, 380.0, false);
        assert!((model.springs.main_width.target - HIDDEN_LINE_HEIGHT_DIP).abs() < 0.01);
        assert!((model.springs.height.target - IDLE_WIDTH_DIP).abs() < 0.01);
    }

    #[test]
    fn outward_drag_folds_live_and_stays_hidden_after_release_until_click_or_event() {
        let mut model = IslandModel::default();
        model.update(100, 0.016, 380.0, false);
        model.begin_drag(120);
        model.set_drag_hide(true);
        assert!(model.drag_hide);
        let mut now = 130;
        for _ in 0..200 {
            model.update(now, 0.016, 380.0, false);
            now += 16;
        }
        assert!(
            (model.springs.height.value - HIDDEN_LINE_HEIGHT_DIP).abs() < 0.05,
            "outward drag folds the capsule live to a thin strip"
        );
        assert!(model.springs.hidden_mix.value > 0.95);
        model.end_drag(now);
        assert!(model.manual_hidden);
        assert!(model.idle_hidden);
        assert!(!model.drag_hide);
        // Auto-hide off clears idle_hidden each tick but must not clear a
        // user-forced hidden strip.
        model.set_idle_hidden(false);
        model.update(now + 16, 0.016, 380.0, false);
        assert!(model.manual_hidden);
        assert!((model.springs.height.target - HIDDEN_LINE_HEIGHT_DIP).abs() < 0.01);
        // Pressing the hidden strip wakes (and unfolds) it immediately.
        model.wake_from_hidden();
        assert!(!model.manual_hidden);
        assert!(!model.idle_hidden);
        model.update(now + 32, 0.016, 380.0, false);
        assert!(model.springs.height.target > 20.0);
        // Re-hide via drag and verify a fast click greet also wakes.
        model.begin_drag(now + 40);
        model.set_drag_hide(true);
        model.end_drag(now + 48);
        assert!(model.manual_hidden);
        model.trigger_idle_click(now + 56);
        assert!(!model.manual_hidden && !model.idle_hidden);

        // Forced hide overrides active sessions too: an event arriving while
        // manually hidden stays folded until the user clicks or wakes it.
        model.set_idle_pressed(false);
        model.update(now + 48, 0.016, 380.0, false);
        model.begin_drag(now + 64);
        model.set_drag_hide(true);
        model.end_drag(now + 80);
        assert!(model.manual_hidden);
        let event = event(EventKind::Clipboard, "Copied");
        model.enqueue(event, now + 96);
        model.update(now + 112, 0.016, 380.0, false);
        assert!(model.manual_hidden);
        assert!(model.current.is_some());
        assert!(model.springs.hidden_mix.target > 0.99);
        assert!((model.springs.height.target - HIDDEN_LINE_HEIGHT_DIP).abs() < 0.01);
        // Click-wake restores the active session.
        model.wake_from_hidden();
        model.update(now + 128, 0.016, 380.0, false);
        assert!(!model.manual_hidden);
        assert!(model.current.is_some());
        assert!(model.springs.height.target > COMPACT_HEIGHT_DIP);
    }

    #[test]
    fn outward_drag_can_force_hide_from_resident_and_expanded_states() {
        let mut model = IslandModel::default();
        let event = event(EventKind::Media, "Track");
        model.enqueue(event, 100);
        model.update(100, 0.016, 380.0, false);
        assert!(model.current.is_some());
        model.begin_drag(120);
        model.set_drag_hide(true);
        model.update(136, 0.016, 380.0, false);
        assert!(model.springs.hidden_mix.target > 0.99);
        assert!((model.springs.height.target - HIDDEN_LINE_HEIGHT_DIP).abs() < 0.01);
        assert!(model.springs.second_width.target < 0.01);
        model.end_drag(160);
        assert!(model.manual_hidden);
        assert!(!model.idle_hidden);
        model.update(176, 0.016, 380.0, false);
        assert!((model.springs.height.target - HIDDEN_LINE_HEIGHT_DIP).abs() < 0.01);
        // Expanded dual card can also be dragged out into the single strip.
        model.wake_from_hidden();
        model.expand(200, true);
        model.update(216, 0.016, 380.0, false);
        assert!(model.expanded);
        assert!(model.springs.second_width.target > 20.0);
        model.begin_drag(232);
        model.set_drag_hide(true);
        model.update(248, 0.016, 380.0, false);
        assert!(model.springs.hidden_mix.target > 0.99);
        assert!(model.springs.second_width.target < 0.01);
        assert!((model.springs.height.target - HIDDEN_LINE_HEIGHT_DIP).abs() < 0.01);
        model.end_drag(264);
        assert!(model.manual_hidden);
    }

    #[test]
    fn gaze_offset_is_zero_at_center_and_boundary_and_soft_inside() {
        assert_eq!(gaze_offset_dip(0.0, 0.0), (0.0, 0.0));
        assert_eq!(gaze_offset_dip(GAZE_RADIUS_DIP, 0.0), (0.0, 0.0));
        assert_eq!(gaze_offset_dip(0.0, -GAZE_RADIUS_DIP), (0.0, 0.0));
        let (x, y) = gaze_offset_dip(GAZE_RADIUS_DIP * 0.5, 0.0);
        assert!((x - GAZE_MAX_OFFSET_DIP).abs() < 0.001);
        assert!(y.abs() < 0.001);
        let (_, vertical) = gaze_offset_dip(0.0, GAZE_RADIUS_DIP * 0.5);
        assert!((vertical - GAZE_MAX_OFFSET_DIP * GAZE_VERTICAL_FACTOR).abs() < 0.001);
        let (near_edge, _) = gaze_offset_dip(GAZE_RADIUS_DIP * 0.99, 0.0);
        assert!(near_edge.abs() < 0.2, "smoothly fades out at radius edge");
        let (left, _) = gaze_offset_dip(-GAZE_RADIUS_DIP * 0.5, 0.0);
        assert!((left + GAZE_MAX_OFFSET_DIP).abs() < 0.001);
    }

    #[test]
    fn gaze_follow_tracks_cursor_still_timeout_and_returns_smoothly() {
        let mut gaze = GazeFollow::default();
        gaze.update_cursor(1000, Some((96, 0)), Some((0, 0)), 1.0);
        assert!((gaze.x.target - GAZE_MAX_OFFSET_DIP).abs() < 0.001);
        assert_eq!(gaze.y.target, 0.0);
        for _ in 0..40 {
            gaze.step(1.0 / 60.0);
        }
        assert!(gaze.x.value > 1.0, "eyes ease toward the cursor");
        // Stationary cursor longer than the timeout returns the target to 0.
        gaze.update_cursor(
            1000 + GAZE_STILL_TIMEOUT_MS + 1,
            Some((96, 0)),
            Some((0, 0)),
            1.0,
        );
        assert_eq!(gaze.x.target, 0.0);
        let before = gaze.x.value;
        for _ in 0..6 {
            gaze.step(1.0 / 60.0);
        }
        assert!(gaze.x.value < before, "returns smoothly, not snapping");
        // Leaving the sensing radius also returns to center.
        gaze.update_cursor(
            3000,
            Some((GAZE_RADIUS_DIP as i32 + 40, 0)),
            Some((0, 0)),
            1.0,
        );
        assert_eq!(gaze.x.target, 0.0);
        gaze.reset();
        assert_eq!(gaze.x.value, 0.0);
    }

    #[test]
    fn media_toggle_defer_keeps_card_open_without_rebuilding() {
        let mut model = IslandModel::default();
        let media = IslandEvent::new(EventKind::Media, "Song", "Artist").with_lifetime_ms(3200);
        model.enqueue(media, 1000);
        assert!(model.expanded);
        let expires = model.current.as_ref().expect("media current").expires_at_ms;
        let revision_before = model.revision;
        let extended = model.defer_stage1_collapse(3000, 1600);
        assert!(extended);
        assert!(model.expanded, "toggle never collapses the expanded card");
        assert_eq!(
            model.current.as_ref().expect("media current").expires_at_ms,
            expires,
            "track/session lifetime untouched"
        );
        assert_eq!(model.revision, revision_before, "no rebuild/revision bump");
        assert!(model.stage1_until_ms >= 4600);
        // A second toggle inside the window only pushes the deadline again.
        assert!(model.defer_stage1_collapse(3500, 1600));
        assert!(model.stage1_until_ms >= 5100);
        // Once the operator stops and the cooldown ends, Stage 1 collapses
        // through the existing three-stage path.
        model.update(model.stage1_until_ms, 16.0, 380.0, false);
        assert!(!model.expanded);
        assert_eq!(model.phase(), IslandPhase::Resident);
    }

    #[test]
    fn edge_magnet_drag_pauses_and_resumes_stage1_countdown() {
        let mut model = IslandModel::default();
        let media = IslandEvent::new(EventKind::Media, "Song", "Artist").with_lifetime_ms(4000);
        model.enqueue(media, 1000);
        assert!(model.expanded);
        let expiry = model.stage1_until_ms;
        assert!(expiry > 1500);
        model.begin_drag(1500);
        assert!(model.dragging);
        model.update(expiry + 600, 16.0, 380.0, false);
        assert!(
            model.expanded,
            "Stage 1 timer must be frozen while dragging"
        );
        model.end_drag(expiry + 600);
        assert!(!model.dragging);
        assert_eq!(
            model.stage1_until_ms,
            expiry + 600 + (expiry - 1500),
            "remaining Stage 1 time resumes instead of restarting"
        );
        model.update(model.stage1_until_ms, 16.0, 380.0, false);
        assert!(
            !model.expanded,
            "release resumes collapse at the paused remainder"
        );
    }

    #[test]
    fn side_docked_layout_switches_resident_to_vertical_pill() {
        let media = IslandEvent::new(EventKind::Media, "Song", "Artist");
        let horizontal = layout_for_docked(Some(&media), false, 380.0, false);
        let vertical = layout_for_docked(Some(&media), false, 380.0, true);
        assert_eq!(vertical.second_width, 0.0);
        assert!(vertical.main_width < horizontal.main_width);
        // Exact 90° rotation: width = horizontal height (28), height =
        // horizontal width tier, same radius/padding swapped.
        assert_eq!(vertical.main_width, horizontal.height);
        assert_eq!(vertical.height, horizontal.main_width);
        assert_eq!(vertical.main_width, 28.0);
        assert_eq!(vertical.height, 116.0);
        assert_eq!(vertical.radius, horizontal.radius);
        assert_eq!(vertical.pad_x, horizontal.pad_y);
        assert_eq!(vertical.pad_y, horizontal.pad_x);
        assert!(vertical.height >= vertical.main_width * 4.0);
        for (event, expected_len) in [
            (IslandEvent::new(EventKind::Media, "Song", "Artist"), 116.0),
            (IslandEvent::new(EventKind::Progress, "Job", "50%"), 100.0),
            (IslandEvent::new(EventKind::Alert, "Alert", "detail"), 92.0),
            (
                IslandEvent::new(EventKind::TaskComplete, "Done", "ok"),
                100.0,
            ),
            (
                IslandEvent::new(EventKind::Clipboard, "Copied", "text"),
                88.0,
            ),
        ] {
            let rotated = layout_for_docked(Some(&event), false, 380.0, true);
            assert_eq!(rotated.main_width, 28.0);
            assert_eq!(rotated.height, expected_len, "{:?}", event.kind);
            assert_eq!(rotated.radius, 14.0);
        }
        let idle_h = layout_for_docked(None, false, 380.0, false);
        let idle_v = layout_for_docked(None, false, 380.0, true);
        assert_eq!(idle_v.main_width, IDLE_VERTICAL_WIDTH_DIP);
        assert_eq!(idle_v.height, IDLE_VERTICAL_HEIGHT_DIP);
        assert_eq!(idle_v.main_width, idle_h.height);
        assert_eq!(idle_v.height, idle_h.main_width);
        assert_eq!(idle_v.radius, idle_h.radius);
        assert!(idle_v.height > idle_h.height);
        // Expanded cards always use the horizontal dual cabin shell.
        let expanded = layout_for_docked(Some(&media), true, 380.0, true);
        assert_eq!(expanded.second_width, EXPANDED_DUAL_SECOND_WIDTH_DIP);
        assert_eq!(expanded.height, EXPANDED_DUAL_HEIGHT_DIP);
    }

    #[test]
    fn resident_widths_are_tiered_and_keep_idle_length() {
        let idle = layout_for(None, false, 380.0);
        assert_eq!(idle.main_width, IDLE_WIDTH_DIP);
        assert!((84.0..=88.0).contains(&idle.main_width));
        assert_eq!(idle.height, IDLE_HEIGHT_DIP);
        assert_eq!(idle.height, 28.0);
        assert_eq!(idle.radius, IDLE_RADIUS_DIP);

        let media = IslandEvent::new(EventKind::Media, "Song", "Artist");
        let progress = IslandEvent::new(EventKind::Progress, "Job", "50%").with_progress(0.5);
        let alert = IslandEvent::new(EventKind::Alert, "Alert", "detail");
        let done = IslandEvent::new(EventKind::TaskComplete, "Done", "ok");
        let clipboard = IslandEvent::new(EventKind::Clipboard, "Copied", "text");

        let media_layout = layout_for(Some(&media), false, 380.0);
        assert_eq!(media_layout.main_width, 116.0);
        assert!((112.0..=120.0).contains(&media_layout.main_width));

        for (event, expected) in [
            (&progress, 100.0_f32),
            (&alert, 92.0_f32),
            (&done, 100.0_f32),
            (&clipboard, IDLE_WIDTH_DIP),
        ] {
            let layout = layout_for(Some(event), false, 380.0);
            assert_eq!(layout.main_width, expected, "{:?}", event.kind);
            assert_eq!(layout.pad_x, 12.0);
            assert_eq!(
                layout.height, 28.0,
                "{:?} height must stay uniform",
                event.kind
            );
            // Alert is its own distinct tier (92, sits between Idle 88 and
            // the 100 progress/done tier); others sit in 96..=104.
            if matches!(event.kind, EventKind::Alert) {
                assert_eq!(layout.main_width, RESIDENT_ALERT_WIDTH_DIP);
                assert!(layout.main_width > IDLE_WIDTH_DIP);
                assert!(layout.main_width < 100.0);
            } else if layout.main_width > IDLE_WIDTH_DIP {
                assert!(
                    (96.0..=104.0).contains(&layout.main_width),
                    "{:?}",
                    event.kind
                );
            }
        }
        // Pure Idle / emotion overlay without indicator shares tier 1 (88).
        assert_eq!(RESIDENT_DEFAULT_WIDTH_DIP, IDLE_WIDTH_DIP);
        assert!((84.0..=88.0).contains(&RESIDENT_DEFAULT_WIDTH_DIP));
        let mut model = IslandModel::default();
        model.enqueue(clipboard.clone(), 1000);
        model.update(1000, 0.016, 380.0, false);
        model.collapse();
        assert!(model.trigger_expression_overlay(
            EyeExpression::Happy,
            1200,
            1500,
            EyeExpression::Happy.priority()
        ));
        model.update(1210, 0.016, 380.0, false);
        assert_eq!(model.expression.current, EyeExpression::Happy);
        assert_eq!(model.springs.main_width.target, IDLE_WIDTH_DIP);
        // Done on Clipboard (expression glyph indicator) uses tier 2 (100).
        model.expression.overlay = None;
        model.expression.current = EyeExpression::Idle;
        assert!(model.trigger_expression_overlay(
            EyeExpression::Done,
            1400,
            1300,
            EyeExpression::Done.priority()
        ));
        model.update(1410, 0.016, 380.0, false);
        assert_eq!(model.expression.current, EyeExpression::Done);
        assert_eq!(model.springs.main_width.target, 100.0);
    }

    #[test]
    fn resident_indicator_table_keeps_emotional_states_eye_centered() {
        let clipboard = IslandEvent::new(EventKind::Clipboard, "Copied", "text");
        let media = IslandEvent::new(EventKind::Media, "Song", "Artist");
        let progress = IslandEvent::new(EventKind::Progress, "Job", "50%").with_progress(0.5);
        for expression in [
            EyeExpression::Focus,
            EyeExpression::Loading,
            EyeExpression::Listening,
            EyeExpression::Warning,
            EyeExpression::Done,
        ] {
            assert!(
                resident_has_indicator(expression, &clipboard),
                "{expression:?}"
            );
        }
        for expression in [
            EyeExpression::Happy,
            EyeExpression::Surprised,
            EyeExpression::Sleep,
            EyeExpression::Peek,
            EyeExpression::Dizzy,
            EyeExpression::Pocket,
        ] {
            assert!(
                !resident_has_indicator(expression, &clipboard),
                "{expression:?} must stay eye-centered"
            );
        }
        assert!(resident_has_indicator(EyeExpression::Happy, &media));
        assert!(resident_has_indicator(EyeExpression::Focus, &progress));
        assert!(!resident_has_indicator(
            EyeExpression::Idle,
            &IslandEvent::new(EventKind::Alert, "Alert", "detail")
        ));
    }

    #[test]
    fn expanded_dual_is_single_body_with_narrow_right_strip() {
        let progress = IslandEvent::new(EventKind::Progress, "Download", "62%").with_progress(0.62);
        let dual = layout_for(Some(&progress), true, 380.0);
        assert_eq!(dual.second_width, 64.0);
        assert_eq!(dual.gap, 0.0, "no visual seam between columns");
        assert_eq!(dual.main_width, 316.0);
        assert_eq!(dual.main_width + dual.gap + dual.second_width, 380.0);
        assert!(
            dual.second_width / 380.0 <= 0.18,
            "spectrum strip must stay within 18% of total width"
        );
        assert!(
            dual.second_width < dual.height,
            "narrow right strip, not a near-square block"
        );
    }

    #[test]
    fn expanded_dual_is_slimmer_with_tighter_vertical_padding() {
        let progress = IslandEvent::new(EventKind::Progress, "Download", "62%").with_progress(0.62);
        let dual = layout_for(Some(&progress), true, 380.0);
        assert_eq!(dual.height, 76.0);
        assert_eq!(dual.pad_y, 8.0);
        assert_eq!(dual.pad_x, 14.0);
        assert_eq!(dual.radius, 22.0);
        assert_eq!(dual.gap, SPLIT_GAP_DIP);
    }

    #[test]
    fn layout_strictly_clamps_to_max_width_and_safe_area() {
        let long = IslandEvent::new(
            EventKind::Media,
            "很长的歌曲标题".repeat(8),
            "很长的艺术家".repeat(8),
        );
        let layout = layout_for(Some(&long), false, 300.0);
        assert!(layout.main_width + layout.second_width + layout.gap <= 300.0 + 0.01);
        let layout = layout_for(Some(&long), true, 220.0);
        assert!(layout.main_width <= 220.0);
        assert!(layout.main_width + layout.second_width + layout.gap <= 220.0 + 0.01);
        let single_event = IslandEvent::new(EventKind::Clipboard, "已复制文本", "hello");
        let single = layout_for(Some(&single_event), true, 220.0);
        assert!(single.main_width <= 220.0);
        assert_eq!(single.second_width, 0.0);
        let model = IslandModel::default();
        assert_eq!(model.clamp_width_for_work_area(400.0), 352.0);
        assert_eq!(model.clamp_width_for_work_area(1920.0), MAX_WIDTH_DIP);
    }

    #[test]
    fn progress_clamps_and_actions_are_contextual_without_permanent_collapse() {
        let event = IslandEvent::new(EventKind::Progress, "Download", "50%")
            .with_progress(2.0)
            .with_open_path("C:\\Downloads");
        assert_eq!(event.progress, Some(1.0));
        let actions = event_actions(&event, true);
        assert!(actions.iter().any(|a| a.action == IslandAction::OpenFolder));
        assert!(actions.iter().all(|a| a.action != IslandAction::Collapse));
        let media = event_actions(&IslandEvent::new(EventKind::Media, "Song", "Artist"), true);
        assert_eq!(media.len(), 2);
        assert_eq!(media[0].label, "暂停");
        assert_eq!(media[1].label, "下一首");
        let media = event_actions(&IslandEvent::new(EventKind::Media, "Song", "Artist"), false);
        assert_eq!(media[0].label, "播放");
        let clipboard = event_actions(
            &IslandEvent::new(EventKind::Clipboard, "Copied", "hi"),
            false,
        );
        assert_eq!(clipboard.len(), 1);
        assert_eq!(clipboard[0].action, IslandAction::Copy);
        let alert = event_actions(&IslandEvent::new(EventKind::Alert, "Alert", "disk"), false);
        assert!(alert.is_empty());
    }

    #[test]
    fn focus_clear_drops_hover_press_gaze_and_residual_arcs_immediately() {
        let mut model = IslandModel::default();
        model.set_idle_hover(true);
        model.set_idle_pressed(true);
        model.request_dodge(1.0, 1000);
        model.update(1000, 0.016, 380.0, false);
        assert!(model.idle_hover && model.idle_pressed && model.is_dodging());
        assert!(model.springs.hover_mix.value > 0.0 || model.springs.hover_mix.target > 0.0);
        assert!(model.springs.press_mix.target > 0.0);
        model
            .gaze
            .update_cursor(1000, Some((120, 14)), Some((0, 0)), 1.0);
        assert!(model.gaze.x.target.abs() > 0.1);
        {
            let s = &mut model.springs;
            s.eye_lid_curve_l.snap(-1.0);
            s.eye_lid_curve_r.snap(-1.0);
            s.eye_brow_tilt_l.snap(24.0);
            s.eye_brow_tilt_r.snap(-24.0);
        }
        model.clear_pointer_and_arcs();
        assert!(!model.idle_hover && !model.idle_pressed && !model.is_dodging());
        assert_eq!(model.dodge_target_dip(), 0.0);
        assert_eq!(model.springs.hover_mix.value, 0.0);
        assert_eq!(model.springs.hover_mix.target, 0.0);
        assert_eq!(model.springs.press_mix.value, 0.0);
        assert_eq!(model.springs.press_mix.target, 0.0);
        assert_eq!(model.springs.eye_lid_curve_l.value, 0.0);
        assert_eq!(model.springs.eye_lid_curve_r.value, 0.0);
        assert_eq!(model.springs.eye_brow_tilt_l.value, 0.0);
        assert_eq!(model.springs.eye_brow_tilt_r.value, 0.0);
        assert_eq!(model.gaze.x.target, 0.0);
        assert_eq!(model.gaze.y.target, 0.0);
    }

    #[test]
    fn model_expression_tracks_events_dormant_and_clear() {
        let mut model = IslandModel::default();
        assert_eq!(model.expression.current, EyeExpression::Idle);
        model.enqueue(
            IslandEvent::new(EventKind::Media, "Song", "Artist")
                .with_source_key("media")
                .with_lifetime_ms(10_000),
            1000,
        );
        model.update(1000, 0.016, 380.0, false);
        assert_eq!(model.expression.current, EyeExpression::Happy);
        // Let the 52-frame screenplay + 280 ms crossfade reach its closed-smile
        // hold (frame 18 at 300 ms).
        model.update(1300, 0.016, 380.0, false);
        assert!(
            model.springs.eye_lid_curve_l.target <= -0.9,
            "{}",
            model.springs.eye_lid_curve_l.target
        );
        assert!(
            model.springs.eye_open_l.target <= 0.4,
            "{}",
            model.springs.eye_open_l.target
        );
        // Higher-priority alert interrupts the transient Happy expression.
        model.enqueue(
            IslandEvent::new(EventKind::Alert, "Alert", "disk")
                .with_priority(Priority::High)
                .with_source_key("alert")
                .with_lifetime_ms(10_000),
            1400,
        );
        model.update(1400, 0.016, 380.0, false);
        assert_eq!(model.expression.current, EyeExpression::Surprised);
        // Mute/fullscreen dormancy parks the eyes in Sleep.
        model.set_expression_dormant(true);
        model.update(1500, 0.016, 380.0, false);
        assert_eq!(model.expression.current, EyeExpression::Sleep);
        assert!(!model.expression.is_animating());
        // Clearing events and waking returns to Idle.
        model.clear_events(1300);
        model.set_expression_dormant(false);
        model.update(1300, 0.016, 380.0, false);
        assert_eq!(model.phase(), IslandPhase::Idle);
        assert_eq!(model.expression.current, EyeExpression::Idle);
    }

    #[test]
    fn idle_click_greeting_never_flashes_for_one_frame() {
        use crate::island::expression::EXPRESSION_CLICK_MIN_HOLD_MS;
        let mut model = IslandModel::default();
        model.trigger_idle_click(1000);
        let expires = model
            .expression
            .overlay
            .expect("click overlay")
            .expires_at_ms;
        assert!(expires >= 1000 + EXPRESSION_CLICK_MIN_HOLD_MS);
        let mut saw_any = false;
        for now in (1000..1000 + 1100).step_by(16) {
            model.update(now, 0.016, 380.0, false);
            assert_eq!(model.expression_overlay(now), Some(EyeExpression::Happy));
            assert_eq!(model.expression.current, EyeExpression::Happy);
            saw_any = true;
        }
        assert!(saw_any);
        // Rapid clicks renew the expiry without restarting the start stamp.
        let started = model.expression.overlay.unwrap().started_at_ms;
        model.trigger_idle_click(1400);
        model.trigger_idle_click(1800);
        let renewed = model.expression.overlay.unwrap();
        assert_eq!(renewed.started_at_ms, started);
        assert!(renewed.expires_at_ms >= 1800 + EXPRESSION_CLICK_MIN_HOLD_MS);
    }

    #[test]
    fn squint_grip_stays_locked_350ms_after_drag_release() {
        use crate::island::expression::EXPRESSION_SQUINT_RELEASE_BUFFER_MS;
        let mut model = IslandModel::default();
        model.begin_drag(1000);
        assert!(model.squint_locked(1050, true));
        model.end_drag(1200);
        assert!(model.squint_locked(1200, false));
        assert!(model.squint_locked(1200 + EXPRESSION_SQUINT_RELEASE_BUFFER_MS - 1, false));
        assert!(!model.squint_locked(1200 + EXPRESSION_SQUINT_RELEASE_BUFFER_MS, false));
    }

    #[test]
    fn right_click_expanded_collapses_to_resident_without_dismissing() {
        let mut model = IslandModel::default();
        let media = IslandEvent::new(EventKind::Media, "Song", "Artist");
        model.enqueue(media, 1000);
        assert!(model.expanded);
        assert_eq!(model.phase(), IslandPhase::Expanded);
        // Right click while expanded only folds the card back to Resident:
        // session/queue/base stay intact and the current event survives.
        let outcome = model.handle_right_click(1100);
        assert_eq!(
            outcome,
            RightClickOutcome::Collapsed {
                reason: CollapseReason::Manual,
                remaining: Some(EventKind::Media),
            }
        );
        assert!(!model.expanded);
        assert_eq!(model.phase(), IslandPhase::Resident);
        assert_eq!(
            model.current.as_ref().map(|e| e.kind),
            Some(EventKind::Media)
        );
    }

    #[test]
    fn right_click_resident_clears_and_only_falls_back_when_empty() {
        // 1) Empty queue/base -> Idle.
        let mut model = IslandModel::default();
        let clip = IslandEvent::new(EventKind::Clipboard, "Copied", "text");
        model.enqueue(clip, 1000);
        model.arbitrate_collapse(1000, CollapseReason::Manual);
        assert_eq!(model.phase(), IslandPhase::Resident);
        let outcome = model.handle_right_click(1200);
        assert_eq!(
            outcome,
            RightClickOutcome::Cleared {
                cleared: EventKind::Clipboard,
                landed_phase: IslandPhase::Idle,
                landed_base: BaseSession::None,
            }
        );
        assert_eq!(model.phase(), IslandPhase::Idle);
        assert!(model.current.is_none());

        // 2) Queued next session -> advances to it, never Idle.
        let mut model = IslandModel::default();
        let alert = IslandEvent::new(EventKind::Alert, "Alert", "detail");
        let progress = IslandEvent::new(EventKind::Progress, "Job", "50%").with_progress(0.5);
        model.enqueue(alert, 1000);
        model.enqueue(progress.clone(), 1000);
        model.arbitrate_collapse(1000, CollapseReason::Manual);
        assert_eq!(model.phase(), IslandPhase::Resident);
        let outcome = model.handle_right_click(1300);
        match outcome {
            RightClickOutcome::Cleared {
                cleared,
                landed_phase,
                ..
            } => {
                assert_eq!(cleared, EventKind::Alert);
                assert_ne!(landed_phase, IslandPhase::Idle);
            }
            other => panic!("unexpected outcome {other:?}"),
        }
        assert_eq!(
            model.current.as_ref().map(|e| e.kind),
            Some(EventKind::Progress)
        );
        assert_ne!(model.phase(), IslandPhase::Idle);

        // 3) P0 alert over a suspended base session restores the base on
        // right click instead of dropping to Idle.
        let mut model = IslandModel::default();
        let media = IslandEvent::new(EventKind::Media, "Song", "Artist");
        model.enqueue(media, 1000);
        model.arbitrate_collapse(1000, CollapseReason::Manual);
        let base_alert = IslandEvent::new(EventKind::Alert, "Alert", "detail");
        model.enqueue(base_alert, 1100);
        model.arbitrate_collapse(1100, CollapseReason::Manual);
        assert_eq!(model.phase(), IslandPhase::Resident);
        assert!(model.suspended_base.is_some());
        let outcome = model.handle_right_click(1400);
        match outcome {
            RightClickOutcome::Cleared {
                cleared,
                landed_phase,
                landed_base,
            } => {
                assert_eq!(cleared, EventKind::Alert);
                assert_eq!(landed_base, BaseSession::Media);
                assert_eq!(landed_phase, IslandPhase::Expanded);
            }
            other => panic!("unexpected outcome {other:?}"),
        }
        assert_eq!(
            model.current.as_ref().map(|e| e.kind),
            Some(EventKind::Media)
        );
    }

    #[test]
    fn right_click_clear_glow_holds_600ms() {
        use crate::island::expression::EXPRESSION_RIGHT_CLICK_GLOW_MS;
        let mut model = IslandModel::default();
        model.enqueue(event(EventKind::Alert, "alert"), 100);
        model.update(150, 0.016, 380.0, false);
        model.dismiss_current(1000);
        assert!(model.current.is_none());
        assert!(model.trigger_expression_overlay(
            EyeExpression::Done,
            1000,
            EXPRESSION_RIGHT_CLICK_GLOW_MS,
            EyeExpression::Done.priority()
        ));
        assert_eq!(model.expression_overlay(1500), Some(EyeExpression::Done));
        assert_eq!(model.expression_overlay(1600), None);
    }

    #[test]
    fn three_rapid_clicks_only_renew_happy_and_never_trip_dizzy() {
        let mut model = IslandModel::default();
        model.set_easter_eggs_enabled(true);
        for t in [1000, 1300, 1600] {
            model.trigger_idle_click(t);
            model.update(t, 0.016, 380.0, false);
            assert_eq!(model.expression_overlay(t), Some(EyeExpression::Happy));
        }
        // No Dizzy overlay and no input throttle from ordinary triple clicks.
        assert!(!model.input_throttled(1600));
        let overlay = model.expression.overlay.expect("held happy");
        assert_eq!(overlay.expression, EyeExpression::Happy);
        assert_eq!(overlay.started_at_ms, 1000);
        assert!(overlay.expires_at_ms >= 1600 + 1300);
    }

    #[test]
    fn collapse_arbitration_shares_one_guard_and_time_source() {
        let mut model = IslandModel::default();
        model.enqueue(IslandEvent::new(EventKind::Media, "Song", "Artist"), 1000);
        // Stage 1 expanded automatically.
        assert!(model.expanded);
        let stage1 = model.stage1_until_ms;
        assert!(stage1 > 1000);
        // Media action hold extends both stage 1 and the shared guard.
        assert!(model.defer_stage1_collapse(2000, 5000));
        assert_eq!(model.collapse_guard_until_ms, 7000);
        // Outside/focus/hover-leave timeouts inside the guard are ignored.
        assert!(!model.arbitrate_collapse(6500, CollapseReason::OutsideClick));
        assert!(!model.arbitrate_collapse(6500, CollapseReason::FocusLoss));
        assert!(model.expanded);
        // Manual collapse always wins, even inside the guard.
        assert!(model.arbitrate_collapse(6500, CollapseReason::Manual));
        assert!(!model.expanded);
        // Re-expand pinned: hover-leave may fold once the guard is clear;
        // stage 1 timeout only fires at its own deadline.
        model.expand(4000, true);
        let deadline = model.stage1_until_ms;
        assert!(!model.arbitrate_collapse(deadline - 1, CollapseReason::Stage1Timeout));
        assert!(model.arbitrate_collapse(deadline - 1, CollapseReason::HoverLeave));
        assert!(!model.expanded);
        // Re-expand: stage 1 timeout fires exactly at the deadline.
        model.expand(5000, true);
        let deadline = model.stage1_until_ms;
        assert!(!model.arbitrate_collapse(deadline - 1, CollapseReason::Stage1Timeout));
        // HoverLeave never closes an auto (unpinned) card.
        model.expanded_pinned = false;
        assert!(!model.arbitrate_collapse(deadline - 1, CollapseReason::HoverLeave));
        // Dragging freezes every non-manual collapse.
        model.begin_drag(deadline - 2);
        assert!(!model.arbitrate_collapse(deadline + 1000, CollapseReason::Stage1Timeout));
        model.end_drag(deadline + 1000);
        assert!(model.arbitrate_collapse(model.stage1_until_ms, CollapseReason::Stage1Timeout));
    }

    #[test]
    fn needs_high_rate_covers_overlay_springs_gaze_and_echo() {
        let mut model = IslandModel::default();
        assert!(!model.needs_high_rate(1000));
        // Active overlay keeps the 16 ms cadence until its expiry.
        assert!(model.trigger_expression_overlay(
            EyeExpression::Happy,
            1000,
            1300,
            EyeExpression::Happy.priority()
        ));
        assert!(model.needs_high_rate(1000));
        assert!(model.needs_high_rate(2299));
        model.expression.overlay = None;
        assert!(!model.needs_high_rate(2300));
        // Hover spring motion requests high rate until it converges.
        model.set_idle_hover(true);
        model.update(3000, 0.016, 380.0, false);
        assert!(model.needs_high_rate(3000));
        for step in 1..=240 {
            model.update(3000 + step * 16, 0.016, 380.0, false);
        }
        assert!(!model.needs_high_rate(3000 + 240 * 16));
        // Gaze follow motion requests high rate.
        model
            .gaze
            .update_cursor(8000, Some((96, 0)), Some((0, 0)), 1.0);
        assert!(model.needs_high_rate(8000));
        // Trigger echo requests high rate for its 560 ms lifetime.
        let mut echo_model = IslandModel::default();
        echo_model.trigger_echo(9000);
        assert!(echo_model.needs_high_rate(9000));
        assert!(echo_model.needs_high_rate(9200));
        assert!(!echo_model.needs_high_rate(9561));
    }

    #[test]
    fn non_idle_expression_clears_gaze_follow_target() {
        let mut model = IslandModel::default();
        model
            .gaze
            .update_cursor(1000, Some((120, 14)), Some((0, 0)), 1.0);
        assert!(model.gaze.x.target.abs() > 0.1);
        assert!(model.trigger_expression_overlay(
            EyeExpression::Surprised,
            1000,
            1100,
            EyeExpression::Surprised.priority()
        ));
        model.update(1016, 0.016, 380.0, false);
        assert_eq!(model.expression.current, EyeExpression::Surprised);
        assert_eq!(model.gaze.x.target, 0.0);
        assert_eq!(model.gaze.y.target, 0.0);
    }

    #[test]
    fn expand_and_defer_in_same_window_do_not_rebuild_or_flap() {
        let mut model = IslandModel::default();
        let media = IslandEvent::new(EventKind::Media, "Song", "Artist");
        model.enqueue(media, 1000);
        assert!(model.expanded);
        let revision = model.revision;
        // Action holds during the same window extend the deadline without a
        // revision bump, and arbitration refuses premature collapse.
        assert!(model.defer_stage1_collapse(1100, 8000));
        assert!(!model.defer_stage1_collapse(1200, 7900));
        assert_eq!(model.revision, revision);
        for t in [1200u64, 1300, 1400, 2000] {
            model.update(t, 0.016, 380.0, false);
            assert!(model.expanded, "must not flap closed at {t}");
            assert_eq!(model.revision, revision);
        }
        // Manual collapse still works at once.
        assert!(model.arbitrate_collapse(2000, CollapseReason::Manual));
        assert!(!model.expanded);
    }

    #[test]
    fn shell_settled_ignores_idle_eye_breathing() {
        let mut model = IslandModel::default();
        assert!(model.springs.shell_is_settled());
        model
            .springs
            .eye_width
            .set_target(model.springs.eye_width.value + 0.2);
        assert!(!model.springs.is_settled());
        assert!(model.springs.shell_is_settled());
        assert!(!model.needs_high_rate(1000));
        // A real shell transition keeps the high-rate gate on.
        model.set_idle_hover(true);
        model.update(1000, 0.016, 380.0, false);
        assert!(model.needs_high_rate(1000));
    }

    #[test]
    fn top_to_side_dock_morphs_rect_and_orientation_together() {
        let mut model = IslandModel::default();
        model.update(100, 0.016, 380.0, false);
        assert!((model.springs.main_width.value - 88.0).abs() < 0.2);
        assert!((model.springs.height.value - 28.0).abs() < 0.2);
        assert!(model.springs.vertical_mix.value.abs() < 0.01);
        let total_before = model.springs.main_width.value + model.springs.height.value;
        // Dragging from top to a side edge flips dock_vertical mid-drag.
        model.set_dock_vertical(true);
        let mut saw_mid = false;
        for t in (116..800u64).step_by(16) {
            model.update(t, 0.016, 380.0, false);
            let v = model.springs.vertical_mix.value;
            let w = model.springs.main_width.value;
            let h = model.springs.height.value;
            if v > 0.15 && v < 0.85 {
                saw_mid = true;
                // Width/height and the eye-orientation spring move on one
                // curve: no instant vertical flag while the rect is still
                // horizontal (which caused the wedge/content glitch).
                assert!(
                    (w + h - total_before).abs() < 5.0,
                    "morph rect should stay on the same capsule morph: w={w} h={h} v={v}"
                );
                assert!((w - h).abs() > 15.0 || (v - 0.5).abs() < 0.15);
                assert!((model.springs.radius.value - 14.0).abs() < 0.75);
            }
        }
        assert!(saw_mid, "expected an intermediate morph frame");
        assert!(model.springs.vertical_mix.is_settled());
        assert_eq!(model.springs.vertical_mix.value, 1.0);
        assert!((model.springs.main_width.value - 28.0).abs() < 0.01);
        assert!((model.springs.height.value - 88.0).abs() < 0.01);
        // Same length as the top anchor, rotated 90°.
        assert!((model.springs.height.value - IDLE_WIDTH_DIP).abs() < 0.01);
        // And back to top smoothly.
        model.set_dock_vertical(false);
        for t in (816..1600u64).step_by(16) {
            model.update(t, 0.016, 380.0, false);
        }
        assert!(model.springs.vertical_mix.is_settled());
        assert_eq!(model.springs.vertical_mix.value, 0.0);
        assert!((model.springs.main_width.value - IDLE_WIDTH_DIP).abs() < 0.01);
        assert!((model.springs.height.value - IDLE_HEIGHT_DIP).abs() < 0.01);
    }
    #[test]
    fn auto_popup_off_keeps_non_immediate_resident_but_immediate_still_pops() {
        let mut model = IslandModel::default();
        model.set_auto_popup(false);
        let outcome = model.enqueue(event(EventKind::Clipboard, "已复制"), 1000);
        assert_eq!(outcome, EnqueueOutcome::Started);
        assert!(!model.expanded);
        assert_eq!(model.phase(), IslandPhase::Resident);
        assert_eq!(model.history().len(), 1);
        assert_eq!(model.unread_history_count(), 1);
        model.update(1100, 0.016, 380.0, false);
        assert!(!model.expanded, "quiet mode must not auto-expand");
        model.dismiss_current(1200);
        assert_eq!(model.phase(), IslandPhase::Idle);
        assert_eq!(model.history().len(), 1, "dismiss keeps history");
        assert_eq!(
            model.unread_history_count(),
            0,
            "dismiss marks history read"
        );

        // Immediate alerts bypass the auto-popup switch.
        let alert = IslandEvent::new(EventKind::Alert, "告警", "立即处理");
        model.enqueue(alert, 2000);
        assert!(model.expanded);
        assert_eq!(model.phase(), IslandPhase::Expanded);
    }

    #[test]
    fn history_is_bounded_and_roundtrips_json() {
        let mut model = IslandModel::default();
        for index in 0..(MAX_HISTORY_LEN + 6) {
            let mut item = IslandEvent::new(EventKind::Clipboard, "copy", format!("{index}"));
            item.source_key = format!("src-{index}");
            model.enqueue(item, 1000 + index as u64);
            model.dismiss_current(1000 + index as u64);
        }
        assert_eq!(model.history().len(), MAX_HISTORY_LEN);
        assert_eq!(model.history().last().unwrap().event.detail, "37");
        let snapshot = model.history().to_vec();
        let json = history_to_json(&snapshot);
        let parsed = history_from_json(&json);
        assert_eq!(parsed, snapshot);
        // Malformed entries are ignored instead of breaking the whole file.
        let mixed = serde_json::json!([{"kind": "Bogus", "title": "x"}, json[0]]);
        assert_eq!(history_from_json(&mixed).len(), 1);
    }

    #[test]
    fn reduced_motion_snaps_springs_and_disables_echo() {
        let mut model = IslandModel::default();
        model.trigger_echo(1000);
        assert!(model.echo_intensity(1050) > 0.0);
        model.set_idle_hover(true);
        model.update(1016, 0.016, 380.0, false);
        model.set_reduced_motion(true);
        assert_eq!(model.echo_intensity(1050), 0.0);
        model.update(1060, 0.016, 380.0, false);
        assert!(model.springs.hover_mix.is_settled());
        assert!((model.springs.hover_mix.value - model.springs.hover_mix.target).abs() < 0.001);
        assert!(!model.needs_high_rate(1060));
        assert_eq!(model.echo_intensity(1060), 0.0);
    }
}
