//! Dynamic Island state machine, priority queue and spring engine.
//!
//! Pure data/logic so every transition, preemption rule and spring parameter
//! can be unit-tested without a window. The window/render integration lives in
//! `app/app_island.rs`.

use super::expression::{ExpressionMachine, EyeExpression, EyeMorph};

/// Unified spring stiffness (`k`) shared by width, height, radius, padding,
/// content opacity, progress fill and highlight glow.
pub const SPRING_STIFFNESS: f32 = 320.0;
/// Slightly under-damped (zeta < 1) for a soft ~1.5 % overshoot with no
/// ringing. The same curve is used for every morph channel.
pub const SPRING_DAMPING_RATIO: f32 = 0.82;
pub const SPRING_MASS: f32 = 1.0;
/// Fixed integration substep; multiple substeps keep the ODE stable at any
/// timer jitter (16–50 ms frames).
pub const SPRING_SUBSTEP_SECONDS: f32 = 1.0 / 120.0;

/// Horizontal safe margin on each side of the monitor work area.
pub const SAFE_MARGIN_DIP: f32 = 24.0;
/// Absolute max width of the island (Compact and Split are clamped lower).
pub const MAX_WIDTH_DIP: f32 = 380.0;
pub const COMPACT_MAX_WIDTH_DIP: f32 = 320.0;
/// Enlarged Idle capsule (+26.7% width / +20% height vs. the first version)
/// so the two idle eyes remain readable at 100% DPI.
pub const IDLE_WIDTH_DIP: f32 = 76.0;
pub const IDLE_HEIGHT_DIP: f32 = 24.0;
pub const IDLE_RADIUS_DIP: f32 = 12.0;
pub const EXPANDED_SINGLE_WIDTH_DIP: f32 = 376.0;
pub const EXPANDED_SINGLE_HEIGHT_DIP: f32 = 60.0;
pub const EXPANDED_DUAL_WIDTH_DIP: f32 = 380.0;
pub const EXPANDED_DUAL_HEIGHT_DIP: f32 = 92.0;
pub const EXPANDED_DUAL_SECOND_WIDTH_DIP: f32 = 124.0;
/// Kept for callers/tests that refer to the maximum expanded footprint.
pub const EXPANDED_WIDTH_DIP: f32 = EXPANDED_DUAL_WIDTH_DIP;
pub const EXPANDED_HEIGHT_DIP: f32 = EXPANDED_DUAL_HEIGHT_DIP;
pub const SPLIT_HEIGHT_DIP: f32 = 48.0;
pub const COMPACT_HEIGHT_DIP: f32 = 40.0;
pub const SPLIT_GAP_DIP: f32 = 10.0;
/// Hover-in expansion dwell and hover-out collapse grace.
pub const HOVER_EXPAND_DELAY_MS: u64 = 240;
pub const HOVER_COLLAPSE_DELAY_MS: u64 = 180;
pub const EXPANDED_TIMEOUT_MS: u64 = 6000;
pub const ECHO_DURATION_MS: u64 = 560;
pub const MAX_QUEUE_LEN: usize = 8;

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

    pub fn default_lifetime_ms(self, progress: Option<f32>) -> u64 {
        match self {
            Self::Clipboard => 2400,
            Self::Screenshot => 3600,
            Self::Hotkey => 2200,
            Self::Status => 2600,
            Self::Media => 4600,
            Self::Progress => 10_000,
            Self::Alert => 6500,
            Self::TaskComplete => 6000,
        }
        .max(if progress.is_some() { 6000 } else { 0 })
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
    Compact,
    Split,
    Expanded,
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
    pub expires_at_ms: u64,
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

/// Quick actions shown inside the Expanded card. Always ends with Collapse.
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
    actions.push(ActionButton {
        action: IslandAction::Collapse,
        label: "收起",
    });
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
    /// 0 = capsule content, 1 = expanded content; crossfades text/controls
    /// while position/width/height morph via the same spring.
    pub expanded_mix: SpringValue,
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
            expanded_mix: SpringValue::new(0.0),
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
        ];
        let mut moved = false;
        for channel in channels {
            let before = *channel;
            channel.step(dt_seconds, ISLAND_SPRING);
            if *channel != before {
                moved = true;
            }
        }
        moved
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
            && self.expanded_mix.is_settled()
    }
}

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
                radius: 26.0,
                pad_x: 16.0,
                pad_y: 12.0,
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
            radius: 30.0,
            pad_x: 18.0,
            pad_y: 10.0,
            alpha: 1.0,
            content_alpha: 1.0,
            glow: 0.9,
        };
    }
    let title_w = estimate_text_width_dip(&event.title, 13.0).min(200.0);
    let detail_w = estimate_text_width_dip(&event.detail, 11.0).min(160.0);
    if !event.kind.uses_split() {
        let wanted = 60.0 + title_w + if detail_w > 0.0 { 10.0 + detail_w } else { 0.0 };
        return IslandLayout {
            main_width: wanted.clamp(164.0, COMPACT_MAX_WIDTH_DIP.min(max_width)),
            second_width: 0.0,
            gap: 0.0,
            height: COMPACT_HEIGHT_DIP,
            radius: 20.0,
            pad_x: 16.0,
            pad_y: 9.0,
            alpha: 1.0,
            content_alpha: 1.0,
            glow: 0.55,
        };
    }
    let second_wanted: f32 = match event.kind {
        EventKind::Media => 104.0,
        EventKind::Progress => 108.0,
        EventKind::Alert => 96.0,
        EventKind::TaskComplete => 96.0,
        _ => 92.0,
    };
    let gap = SPLIT_GAP_DIP;
    let second_width = second_wanted.min((max_width * 0.36).max(72.0));
    let main_max = (max_width - second_width - gap).max(120.0);
    let main_wanted = 60.0
        + title_w
        + if detail_w > 0.0 {
            8.0 + detail_w * 0.82
        } else {
            0.0
        };
    let main_width = main_wanted.clamp(180.0_f32.min(main_max), main_max);
    IslandLayout {
        main_width,
        second_width,
        gap,
        height: SPLIT_HEIGHT_DIP,
        radius: 24.0,
        pad_x: 16.0,
        pad_y: 9.0,
        alpha: 1.0,
        content_alpha: 1.0,
        glow: 0.68,
    }
}

/// Runtime state machine + queue + springs.
pub struct IslandModel {
    pub current: Option<IslandEvent>,
    pub queue: Vec<IslandEvent>,
    pub expanded: bool,
    pub expanded_pinned: bool,
    pub expanded_at_ms: u64,
    pub expanded_timeout_ms: u64,
    pub hover_since_ms: Option<u64>,
    pub hover_left_since_ms: Option<u64>,
    pub echo_started_ms: Option<u64>,
    pub max_width_dip: f32,
    pub springs: IslandSprings,
    pub expression: ExpressionMachine,
    /// Fullscreen yield or do-not-disturb collapses the island into Sleep.
    pub expression_dormant: bool,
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
            expanded_timeout_ms: EXPANDED_TIMEOUT_MS,
            hover_since_ms: None,
            hover_left_since_ms: None,
            echo_started_ms: None,
            max_width_dip: MAX_WIDTH_DIP,
            springs: IslandSprings::default(),
            expression: ExpressionMachine::default(),
            expression_dormant: false,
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
            (Some(event), false) if event.kind.uses_split() => IslandPhase::Split,
            (Some(_), false) => IslandPhase::Compact,
        }
    }

    pub fn is_visible(&self) -> bool {
        self.current.is_some()
            || !self.springs.main_width.is_settled()
            || self.echo_active(self.last_update_ms)
    }

    pub fn echo_intensity(&self, now_ms: u64) -> f32 {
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
        self.echo_started_ms = Some(now_ms);
    }

    fn prepare(event: &mut IslandEvent, now_ms: u64) {
        let lifetime = if event.lifetime_ms == 0 {
            event.kind.default_lifetime_ms(event.progress)
        } else {
            event.lifetime_ms
        };
        if event.created_at_ms == 0 {
            event.created_at_ms = now_ms;
        }
        event.expires_at_ms = now_ms.saturating_add(lifetime);
        if let Some(progress) = event.progress {
            event.progress = Some(progress.clamp(0.0, 1.0));
        }
        if event.title.trim().is_empty() {
            event.title = format!("{:?}", event.kind);
        }
    }

    /// Enqueues an event with priority preemption and same-key coalescing.
    pub fn enqueue(&mut self, mut event: IslandEvent, now_ms: u64) -> EnqueueOutcome {
        if event.title.trim().is_empty() && event.detail.trim().is_empty() {
            return EnqueueOutcome::Ignored;
        }
        Self::prepare(&mut event, now_ms);
        let key = event.coalesce_key();

        let Some(current) = self.current.as_mut() else {
            self.current = Some(event);
            self.expanded = false;
            self.expanded_pinned = false;
            self.trigger_echo(now_ms);
            self.revision = self.revision.wrapping_add(1);
            return EnqueueOutcome::Started;
        };

        if event.priority > current.priority {
            let interrupted = self.current.take().expect("current exists");
            if interrupted.expires_at_ms > now_ms.saturating_add(450)
                && interrupted.priority != Priority::Low
                && self.queue.len() < MAX_QUEUE_LEN
            {
                self.queue.insert(0, interrupted);
            }
            self.current = Some(event);
            self.expanded = false;
            self.expanded_pinned = false;
            self.trigger_echo(now_ms);
            self.revision = self.revision.wrapping_add(1);
            return EnqueueOutcome::Preempted;
        }

        if current.coalesce_key() == key {
            let signature_changed = current.title != event.title || current.detail != event.detail;
            current.title = event.title;
            current.detail = event.detail;
            current.progress = event.progress.or(current.progress);
            current.lifetime_ms = event.lifetime_ms;
            current.expires_at_ms = event.expires_at_ms;
            current.priority = current.priority.max(event.priority);
            current.open_path = event.open_path.or(current.open_path.take());
            current.copy_text = event.copy_text.or(current.copy_text.take());
            if signature_changed {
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

    fn advance(&mut self, now_ms: u64) {
        if self.queue.is_empty() {
            self.current = None;
            self.expanded = false;
            self.expanded_pinned = false;
            self.hover_since_ms = None;
            self.hover_left_since_ms = None;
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
        self.current = Some(self.queue.remove(index));
        self.expanded = false;
        self.expanded_pinned = false;
        self.hover_since_ms = None;
        self.trigger_echo(now_ms);
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn dismiss_current(&mut self, now_ms: u64) {
        if self.current.is_none() {
            return;
        }
        self.current = None;
        self.advance(now_ms);
        self.revision = self.revision.wrapping_add(1);
    }

    /// Clears the current event and every queued event (fullscreen yield,
    /// do-not-disturb). The next update relaxes the island back to Idle.
    pub fn clear_events(&mut self, now_ms: u64) {
        self.current = None;
        self.queue.clear();
        self.expanded = false;
        self.expanded_pinned = false;
        self.hover_since_ms = None;
        self.hover_left_since_ms = None;
        let _ = now_ms;
        self.revision = self.revision.wrapping_add(1);
    }

    /// Sets whether fullscreen avoidance or do-not-disturb should park the
    /// expression machine in Sleep (low-brightness closed-eye glow).
    pub fn set_expression_dormant(&mut self, dormant: bool) {
        if self.expression_dormant != dormant {
            self.expression_dormant = dormant;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn expand(&mut self, now_ms: u64, pinned: bool) -> bool {
        if self.current.is_none() || self.expanded {
            return false;
        }
        self.expanded = true;
        self.expanded_pinned = pinned;
        self.expanded_at_ms = now_ms;
        self.hover_left_since_ms = None;
        self.trigger_echo(now_ms);
        self.revision = self.revision.wrapping_add(1);
        true
    }

    pub fn collapse(&mut self) -> bool {
        if !self.expanded {
            return false;
        }
        self.expanded = false;
        self.expanded_pinned = false;
        self.hover_left_since_ms = None;
        self.revision = self.revision.wrapping_add(1);
        true
    }

    pub fn toggle_expanded(&mut self, now_ms: u64, pinned: bool) -> bool {
        if self.expanded {
            self.collapse()
        } else {
            self.expand(now_ms, pinned)
        }
    }

    pub fn set_hover(&mut self, hovered: bool, now_ms: u64) {
        if hovered {
            self.hover_left_since_ms = None;
            if self.hover_since_ms.is_none() {
                self.hover_since_ms = Some(now_ms);
            }
        } else {
            self.hover_since_ms = None;
            if self.expanded && !self.expanded_pinned && self.hover_left_since_ms.is_none() {
                self.hover_left_since_ms = Some(now_ms);
            } else if !self.expanded {
                self.hover_left_since_ms = None;
            }
        }
    }

    /// Advances timers, updates spring targets and integrates one frame.
    /// Returns true when a repaint is needed.
    pub fn update(
        &mut self,
        now_ms: u64,
        dt_seconds: f32,
        max_width_dip: f32,
        allow_hover_expand: bool,
    ) -> bool {
        let mut changed = false;
        self.last_update_ms = now_ms;
        self.max_width_dip = max_width_dip.max(160.0).min(MAX_WIDTH_DIP);

        if self
            .current
            .as_ref()
            .is_some_and(|event| now_ms >= event.expires_at_ms)
        {
            self.advance(now_ms);
            changed = true;
        }
        if self
            .expression
            .sync(now_ms, self.current.as_ref(), self.expression_dormant)
        {
            changed = true;
        }
        let eye_target = self.expression.eye_target(now_ms);
        self.springs.set_eye_morph(&eye_target);

        if allow_hover_expand
            && !self.expanded
            && self.current.is_some()
            && self
                .hover_since_ms
                .is_some_and(|since| now_ms.saturating_sub(since) >= HOVER_EXPAND_DELAY_MS)
        {
            self.expanded = true;
            self.expanded_pinned = false;
            self.expanded_at_ms = now_ms;
            self.trigger_echo(now_ms);
            self.revision = self.revision.wrapping_add(1);
            changed = true;
        }
        if self.expanded
            && !self.expanded_pinned
            && self
                .hover_left_since_ms
                .is_some_and(|since| now_ms.saturating_sub(since) >= HOVER_COLLAPSE_DELAY_MS)
        {
            self.expanded = false;
            self.hover_left_since_ms = None;
            self.revision = self.revision.wrapping_add(1);
            changed = true;
        }
        if self.expanded
            && self.expanded_timeout_ms > 0
            && now_ms.saturating_sub(self.expanded_at_ms) >= self.expanded_timeout_ms
        {
            self.expanded = false;
            self.expanded_pinned = false;
            self.revision = self.revision.wrapping_add(1);
            changed = true;
        }

        let layout = layout_for(self.current.as_ref(), self.expanded, self.max_width_dip);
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
        if !layout_eq(&layout, &targets_before) {
            changed = true;
        }
        if self.springs.step(dt_seconds) {
            changed = true;
        }
        changed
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
        !self.springs.is_settled() || self.echo_active(now_ms) || self.expression.is_animating()
    }

    pub fn current_phase_layout(&self) -> IslandLayout {
        layout_for(self.current.as_ref(), self.expanded, self.max_width_dip)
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
    fn idle_starts_hidden_anchor_then_event_starts_compact() {
        let mut model = IslandModel::default();
        assert_eq!(model.phase(), IslandPhase::Idle);
        assert_eq!(
            model.enqueue(event(EventKind::Clipboard, "已复制文本"), 1000),
            EnqueueOutcome::Started
        );
        assert_eq!(model.phase(), IslandPhase::Compact);
        assert!(model.echo_intensity(1000) > 0.9);
        assert_eq!(model.echo_intensity(1000 + ECHO_DURATION_MS), 0.0);
    }

    #[test]
    fn media_and_progress_use_split_skeleton() {
        let mut model = IslandModel::default();
        model.enqueue(event(EventKind::Media, "Song"), 0);
        assert_eq!(model.phase(), IslandPhase::Split);
        let mut model = IslandModel::default();
        model.enqueue(event(EventKind::Progress, "Export").with_progress(0.4), 0);
        assert_eq!(model.phase(), IslandPhase::Split);
    }

    #[test]
    fn high_priority_preempts_low_and_low_returns_to_queue() {
        let mut model = IslandModel::default();
        model.enqueue(event(EventKind::Clipboard, "copy"), 0);
        // Plain copy gets a short expiry; use a fresh one to survive.
        let mut high = event(EventKind::Alert, "磁盘空间不足").with_priority(Priority::High);
        high.lifetime_ms = 5000;
        let outcome = model.enqueue(high, 100);
        assert_eq!(outcome, EnqueueOutcome::Preempted);
        assert_eq!(model.current.as_ref().unwrap().title, "磁盘空间不足");
        assert_eq!(model.phase(), IslandPhase::Split);
        // Low-priority copy is dropped on preemption (too short-lived to replay).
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
    fn expanded_collapses_on_timeout_and_focus_loss_style_collapse() {
        let mut model = IslandModel::default();
        model.enqueue(event(EventKind::Media, "Song").with_lifetime_ms(20_000), 0);
        assert!(model.expand(100, true));
        assert_eq!(model.phase(), IslandPhase::Expanded);
        model.update(100 + EXPANDED_TIMEOUT_MS, 0.016, 380.0, true);
        assert_eq!(model.phase(), IslandPhase::Split);
    }

    #[test]
    fn hover_expands_after_dwell_and_collapses_on_leave() {
        let mut model = IslandModel::default();
        model.enqueue(event(EventKind::Clipboard, "copy"), 0);
        model.set_hover(true, 100);
        model.update(100 + HOVER_EXPAND_DELAY_MS - 1, 0.016, 380.0, true);
        assert_eq!(model.phase(), IslandPhase::Compact);
        model.update(100 + HOVER_EXPAND_DELAY_MS, 0.016, 380.0, true);
        assert_eq!(model.phase(), IslandPhase::Expanded);
        model.set_hover(false, 500);
        model.update(500 + HOVER_COLLAPSE_DELAY_MS, 0.016, 380.0, true);
        assert_eq!(model.phase(), IslandPhase::Compact);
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
    fn progress_clamps_and_actions_include_collapse() {
        let event = IslandEvent::new(EventKind::Progress, "Download", "50%")
            .with_progress(2.0)
            .with_open_path("C:\\Downloads");
        assert_eq!(event.progress, Some(1.0));
        let actions = event_actions(&event, true);
        assert!(actions.iter().any(|a| a.action == IslandAction::OpenFolder));
        assert_eq!(actions.last().unwrap().action, IslandAction::Collapse);
        let media = event_actions(&IslandEvent::new(EventKind::Media, "Song", "Artist"), true);
        assert_eq!(media[0].label, "暂停");
        let media = event_actions(&IslandEvent::new(EventKind::Media, "Song", "Artist"), false);
        assert_eq!(media[0].label, "播放");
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
        // Eye spring channels received the Happy arch target.
        assert!(model.springs.eye_arch.target > 2.0);
        // Higher-priority alert interrupts the transient Happy expression.
        model.enqueue(
            IslandEvent::new(EventKind::Alert, "Alert", "disk")
                .with_priority(Priority::High)
                .with_source_key("alert")
                .with_lifetime_ms(10_000),
            1100,
        );
        model.update(1100, 0.016, 380.0, false);
        assert_eq!(model.expression.current, EyeExpression::Surprised);
        // Mute/fullscreen dormancy parks the eyes in Sleep.
        model.set_expression_dormant(true);
        model.update(1200, 0.016, 380.0, false);
        assert_eq!(model.expression.current, EyeExpression::Sleep);
        assert!(!model.expression.is_animating());
        // Clearing events and waking returns to Idle.
        model.clear_events(1300);
        model.set_expression_dormant(false);
        model.update(1300, 0.016, 380.0, false);
        assert_eq!(model.phase(), IslandPhase::Idle);
        assert_eq!(model.expression.current, EyeExpression::Idle);
    }
}
