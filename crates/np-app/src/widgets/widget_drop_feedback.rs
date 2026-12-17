//! Drop-to-settle and target-glow presentation state for list widgets.
//!
//! Hit testing stays in `core::drag_target_resolver` and the widget
//! `Container::hit_test_drag` implementations. This module owns only the
//! visual layer driven by the resolved target: candidate borders, hovered
//! target glow, smooth target crossfades and the short drop-settle overlay.

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::HBITMAP;

/// Candidate widget border width in device-independent pixels.
pub const CANDIDATE_STROKE_WIDTH: f32 = 1.5;
/// Hovered target border width in device-independent pixels.
pub const TARGET_STROKE_WIDTH: f32 = 2.0;
/// Candidate border alpha when no target is active.
pub const CANDIDATE_BORDER_ALPHA: f32 = 0.42;
/// Candidate border alpha while another widget owns the target glow.
pub const CANDIDATE_DIMMED_ALPHA: f32 = 0.28;
/// Hovered target border alpha.
pub const TARGET_BORDER_ALPHA: f32 = 0.86;
/// Hovered target tint alpha on the light theme.
pub const TARGET_TINT_ALPHA_LIGHT: f32 = 0.075;
/// Hovered target tint alpha on the dark theme.
pub const TARGET_TINT_ALPHA_DARK: f32 = 0.10;
/// Target enter transition in milliseconds.
pub const HOVER_IN_MS: u32 = 120;
/// Target leave / crossfade-out transition in milliseconds.
pub const HOVER_OUT_MS: u32 = 100;
/// Newly landed icon glide duration in milliseconds.
pub const SETTLE_GLIDE_MS: u32 = 140;
/// Confirmation glow collapse duration in milliseconds.
pub const SETTLE_GLOW_MS: u32 = 210;
/// Count-change badge feedback duration in milliseconds.
pub const SETTLE_BADGE_MS: u32 = 320;
/// Total settle overlay lifetime in milliseconds.
pub const SETTLE_TOTAL_MS: u32 = SETTLE_BADGE_MS;

/// Accent RGB for light content theme (slightly deeper for white surfaces).
pub const ACCENT_LIGHT: [f32; 3] = [0.20, 0.47, 0.96];
/// Accent RGB for dark content theme (slightly lifted for dark surfaces).
pub const ACCENT_DARK: [f32; 3] = [0.47, 0.68, 1.0];

/// Render-ready visual state for one widget chrome.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct WidgetDropVisual {
    /// Widget accepts the active drag payload.
    pub candidate: bool,
    /// Candidate should recede because another widget is the current target.
    pub candidate_dimmed: bool,
    /// Current target hover intensity, `0..=1`.
    pub target: f32,
    /// Post-drop confirmation glow intensity, `0..=1`.
    pub settle_glow: f32,
}

impl WidgetDropVisual {
    /// Whether any feedback layer needs to be painted.
    #[must_use]
    pub fn is_visible(self) -> bool {
        self.candidate || self.target > 0.001 || self.settle_glow > 0.001
    }

    /// Effective border alpha for the candidate/target layer.
    #[must_use]
    pub fn border_alpha(self) -> f32 {
        let candidate = if self.candidate {
            if self.candidate_dimmed {
                CANDIDATE_DIMMED_ALPHA
            } else {
                CANDIDATE_BORDER_ALPHA
            }
        } else {
            0.0
        };
        let target = self.target.clamp(0.0, 1.0);
        let settle = self.settle_glow.clamp(0.0, 1.0);
        candidate
            .max((1.0 - target) * candidate)
            .max(target * TARGET_BORDER_ALPHA)
            .max(settle * (TARGET_BORDER_ALPHA - 0.06))
            .clamp(0.0, 1.0)
    }

    /// Effective border width for the candidate/target layer.
    #[must_use]
    pub fn border_width(self) -> f32 {
        let target = self.target.clamp(0.0, 1.0);
        let settle = self.settle_glow.clamp(0.0, 1.0);
        let intensity = target.max(settle * 0.9);
        CANDIDATE_STROKE_WIDTH + (TARGET_STROKE_WIDTH - CANDIDATE_STROKE_WIDTH) * intensity
    }

    /// Effective inner tint alpha for the current content theme.
    #[must_use]
    pub fn tint_alpha(self, light_theme: bool) -> f32 {
        let target = self.target.clamp(0.0, 1.0);
        let settle = self.settle_glow.clamp(0.0, 1.0);
        let hover = if light_theme {
            TARGET_TINT_ALPHA_LIGHT
        } else {
            TARGET_TINT_ALPHA_DARK
        };
        let drop = if light_theme { 0.05 } else { 0.065 };
        (target * hover + settle * drop * (1.0 - target * 0.35)).clamp(0.0, 0.12)
    }
}

/// Seed captured at drop time; consumed once the drop reports success.
pub struct WidgetDropSettleSeed {
    /// Stable widget id; survives container rebuilds after the drop.
    pub widget_id: String,
    /// Pointer position at drop time in client coordinates.
    pub drop_point: POINT,
    /// Landing slot rectangle (or target body rectangle) at drop time.
    pub target_rect: RECT,
    /// Icon of the primary dropped item, when the source provided one.
    pub icon: Option<HBITMAP>,
    /// Pixel size used for the gliding icon.
    pub icon_size: i32,
    /// Number of newly landed entries; zero for pure reorder drops.
    pub added_count: u32,
}

/// One settled overlay frame ready for the dynamic pass.
#[derive(Debug, Clone, Copy)]
pub struct WidgetSettleFrame {
    /// Pointer position at drop time.
    pub drop_point: POINT,
    /// Landing slot / body rectangle captured at drop time.
    pub target_rect: RECT,
    /// Source icon handle, when available.
    pub icon: Option<HBITMAP>,
    /// Pixel size used for the gliding icon.
    pub icon_size: i32,
    /// Number of newly landed entries.
    pub added_count: u32,
    /// Eased glide progress `0..=1`.
    pub glide_progress: f32,
    /// Glide opacity.
    pub glide_alpha: f32,
    /// Count badge fade envelope `0..=1`.
    pub badge_alpha: f32,
    /// Count badge scale.
    pub badge_scale: f32,
}

/// Settle frame tagged with its stable widget id.
#[derive(Debug, Clone)]
pub struct WidgetSettleSnapshot {
    /// Target widget id.
    pub widget_id: String,
    /// Frame data.
    pub frame: WidgetSettleFrame,
}

#[derive(Debug, Clone)]
struct HoverTrack {
    widget_id: String,
    active: bool,
    from: f32,
    to: f32,
    started_ms: u64,
    duration_ms: u32,
}

impl HoverTrack {
    fn amount(&self, now: u64) -> f32 {
        let progress = if self.duration_ms == 0 {
            1.0
        } else {
            ((now.saturating_sub(self.started_ms) as f32) / self.duration_ms as f32).clamp(0.0, 1.0)
        };
        self.from + (self.to - self.from) * ease_out_cubic(progress)
    }

    fn settled(&self, now: u64) -> bool {
        now.saturating_sub(self.started_ms) >= u64::from(self.duration_ms)
    }
}

struct SettleAnimation {
    seed: WidgetDropSettleSeed,
    started_ms: u64,
}

/// Mutable presentation state owned by the app and read by widget chrome.
#[derive(Default)]
pub struct WidgetDropFeedbackState {
    target_id: String,
    tracks: Vec<HoverTrack>,
    settles: Vec<SettleAnimation>,
}

impl WidgetDropFeedbackState {
    /// Updates the resolved target widget and starts smooth crossfades.
    ///
    /// Returns whether the target identity changed.
    pub fn set_target(&mut self, target: Option<&str>, now: u64) -> bool {
        let desired = target.unwrap_or_default();
        if desired == self.target_id {
            return false;
        }
        self.target_id = desired.to_owned();
        for track in &mut self.tracks {
            let active = !desired.is_empty() && track.widget_id == desired;
            if track.active == active {
                continue;
            }
            track.from = track.amount(now);
            track.to = if active { 1.0 } else { 0.0 };
            track.active = active;
            track.started_ms = now;
            track.duration_ms = if active { HOVER_IN_MS } else { HOVER_OUT_MS };
        }
        if !desired.is_empty() && !self.tracks.iter().any(|track| track.widget_id == desired) {
            self.tracks.push(HoverTrack {
                widget_id: desired.to_owned(),
                active: true,
                from: 0.0,
                to: 1.0,
                started_ms: now,
                duration_ms: HOVER_IN_MS,
            });
        }
        true
    }

    /// Current target widget id, if any.
    #[must_use]
    pub fn target_id(&self) -> &str {
        &self.target_id
    }

    /// Target hover intensity for one widget.
    #[must_use]
    pub fn target_amount(&self, widget_id: &str, now: u64) -> f32 {
        self.tracks
            .iter()
            .find(|track| track.widget_id == widget_id)
            .map_or(0.0, |track| track.amount(now).clamp(0.0, 1.0))
    }

    /// Whether any target highlight or fade is visible.
    #[must_use]
    pub fn has_target_activity(&self, now: u64) -> bool {
        !self.target_id.is_empty() || self.tracks.iter().any(|track| track.amount(now) > 0.001)
    }

    /// Starts (or restarts) the settle feedback for one widget.
    pub fn start_settle(&mut self, seed: WidgetDropSettleSeed, now: u64) {
        self.prune(now);
        self.settles
            .retain(|settle| settle.seed.widget_id != seed.widget_id);
        self.settles.push(SettleAnimation {
            seed,
            started_ms: now,
        });
    }

    /// Confirmation glow amount for one widget, collapsing to zero.
    #[must_use]
    pub fn settle_glow(&self, widget_id: &str, now: u64) -> f32 {
        let mut glow = 0.0f32;
        for settle in &self.settles {
            if settle.seed.widget_id != widget_id {
                continue;
            }
            let elapsed = now.saturating_sub(settle.started_ms);
            if elapsed >= u64::from(SETTLE_GLOW_MS) {
                continue;
            }
            let progress = elapsed as f32 / SETTLE_GLOW_MS as f32;
            glow = glow.max(1.0 - smoothstep(progress));
        }
        glow
    }

    /// Snapshot of all active settle overlays for the dynamic pass.
    #[must_use]
    pub fn settle_snapshots(&self, now: u64) -> Vec<WidgetSettleSnapshot> {
        let mut snapshots = Vec::new();
        for settle in &self.settles {
            let elapsed = now.saturating_sub(settle.started_ms);
            if elapsed >= u64::from(SETTLE_TOTAL_MS) {
                continue;
            }
            let glide_linear = (elapsed as f32 / SETTLE_GLIDE_MS as f32).clamp(0.0, 1.0);
            let glide_progress = ease_out_cubic(glide_linear);
            let glide_alpha = if glide_linear >= 1.0 {
                0.0
            } else {
                0.94 * (1.0 - smoothstep(((glide_linear - 0.64) / 0.36).clamp(0.0, 1.0)))
            };
            let badge_linear = (elapsed as f32 / SETTLE_BADGE_MS as f32).clamp(0.0, 1.0);
            let badge_alpha = badge_envelope(badge_linear);
            let badge_scale = 0.92 + 0.08 * ease_out_cubic((badge_linear / 0.22).clamp(0.0, 1.0));
            snapshots.push(WidgetSettleSnapshot {
                widget_id: settle.seed.widget_id.clone(),
                frame: WidgetSettleFrame {
                    drop_point: settle.seed.drop_point,
                    target_rect: settle.seed.target_rect,
                    icon: settle.seed.icon,
                    icon_size: settle.seed.icon_size,
                    added_count: settle.seed.added_count,
                    glide_progress,
                    glide_alpha,
                    badge_alpha,
                    badge_scale,
                },
            });
        }
        snapshots
    }

    /// Widget ids that may have changed this frame and need a scoped redraw.
    #[must_use]
    pub fn widgets_needing_redraw(&self, _now: u64) -> Vec<String> {
        let mut ids: Vec<String> = Vec::new();
        for track in &self.tracks {
            if !ids.contains(&track.widget_id) {
                ids.push(track.widget_id.clone());
            }
        }
        for settle in &self.settles {
            if !ids.contains(&settle.seed.widget_id) {
                ids.push(settle.seed.widget_id.clone());
            }
        }
        ids
    }

    /// Bounding rectangles of every live settle overlay, including the final
    /// frame right before pruning so the last invalidation clears the pixels.
    #[must_use]
    pub fn settle_dirty_rects(&self) -> Vec<RECT> {
        self.settles
            .iter()
            .map(|settle| {
                let size = settle.seed.icon_size.max(16);
                let half = size / 2 + 2;
                let mut bounds = settle.seed.target_rect;
                let point_rect = RECT {
                    left: settle.seed.drop_point.x - half,
                    top: settle.seed.drop_point.y - half,
                    right: settle.seed.drop_point.x + half,
                    bottom: settle.seed.drop_point.y + half,
                };
                bounds.left = bounds.left.min(point_rect.left);
                bounds.top = bounds.top.min(point_rect.top);
                bounds.right = bounds.right.max(point_rect.right);
                bounds.bottom = bounds.bottom.max(point_rect.bottom);
                bounds.left -= 4;
                bounds.top -= 4;
                bounds.right += 4;
                bounds.bottom += 4;
                bounds
            })
            .collect()
    }

    /// Removes finished fades and expired settle animations.
    pub fn prune(&mut self, now: u64) {
        self.tracks
            .retain(|track| track.active || !track.settled(now));
        self.settles
            .retain(|settle| now.saturating_sub(settle.started_ms) < u64::from(SETTLE_TOTAL_MS));
    }

    /// Whether any hover transition or settle animation still needs frames.
    #[must_use]
    pub fn is_animating(&self, now: u64) -> bool {
        self.tracks.iter().any(|track| !track.settled(now))
            || self
                .settles
                .iter()
                .any(|settle| now.saturating_sub(settle.started_ms) < u64::from(SETTLE_TOTAL_MS))
    }
}

/// Ease-out cubic, used for hover enter and the landing glide.
#[must_use]
pub fn ease_out_cubic(progress: f32) -> f32 {
    let progress = progress.clamp(0.0, 1.0);
    1.0 - (1.0 - progress).powi(3)
}

/// Smoothstep `0..=1` with zero velocity at both ends.
#[must_use]
pub fn smoothstep(progress: f32) -> f32 {
    let progress = progress.clamp(0.0, 1.0);
    progress * progress * (3.0 - 2.0 * progress)
}

fn badge_envelope(progress: f32) -> f32 {
    if progress <= 0.0 || progress >= 1.0 {
        return 0.0;
    }
    if progress < 0.18 {
        smoothstep(progress / 0.18)
    } else if progress < 0.62 {
        1.0
    } else {
        1.0 - smoothstep((progress - 0.62) / 0.38)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed(widget_id: &str) -> WidgetDropSettleSeed {
        WidgetDropSettleSeed {
            widget_id: widget_id.to_owned(),
            drop_point: POINT { x: 10, y: 20 },
            target_rect: RECT {
                left: 100,
                top: 100,
                right: 140,
                bottom: 140,
            },
            icon: None,
            icon_size: 36,
            added_count: 1,
        }
    }

    #[test]
    fn ease_out_cubic_is_monotonic_and_hits_endpoints() {
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
        let mut previous = 0.0;
        for step in 1..=20 {
            let value = ease_out_cubic(step as f32 / 20.0);
            assert!(value >= previous);
            assert!((0.0..=1.0).contains(&value));
            previous = value;
        }
    }

    #[test]
    fn target_track_fades_in_and_out_across_fast_target_changes() {
        let mut state = WidgetDropFeedbackState::default();
        assert!(state.set_target(Some("a"), 0));
        assert_eq!(state.target_amount("a", HOVER_IN_MS as u64), 1.0);

        // Sweep quickly across A -> B -> C; every previous target must keep a
        // smooth fade-out track and eventually be pruned.
        let mid = u64::from(HOVER_IN_MS) / 2;
        assert!(state.set_target(Some("b"), mid));
        let a_mid = state.target_amount("a", mid);
        assert!(a_mid > 0.0 && a_mid < 1.0);
        assert!(state.set_target(Some("c"), mid + 16));
        let a_next = state.target_amount("a", mid + 16);
        assert!(a_next > 0.0 && a_next < a_mid);

        let end = mid + 16 + u64::from(HOVER_IN_MS.max(HOVER_OUT_MS)) + 1;
        assert_eq!(state.target_amount("a", end), 0.0);
        assert_eq!(state.target_amount("b", end), 0.0);
        assert_eq!(state.target_amount("c", end), 1.0);
        state.prune(end);
        assert!(!state.has_target_activity(end) || state.target_id() == "c");
        assert_eq!(state.target_id(), "c");
    }

    #[test]
    fn clearing_target_returns_candidate_state_without_stuck_tracks() {
        let mut state = WidgetDropFeedbackState::default();
        state.set_target(Some("a"), 0);
        let settled_at = u64::from(HOVER_IN_MS);
        assert_eq!(state.target_amount("a", settled_at), 1.0);
        assert!(state.set_target(None, settled_at));
        assert!(!state.has_target_activity(settled_at + u64::from(HOVER_OUT_MS) + 1));
        let end = settled_at + u64::from(HOVER_OUT_MS) + 1;
        state.prune(end);
        assert!(state.tracks.is_empty());
        assert!(!state.is_animating(end));
    }

    #[test]
    fn settle_glow_collapses_and_overlays_expire() {
        let mut state = WidgetDropFeedbackState::default();
        state.start_settle(seed("w"), 1000);
        assert!((state.settle_glow("w", 1000) - 1.0).abs() < f32::EPSILON);
        let mid = 1000 + u64::from(SETTLE_GLOW_MS / 2);
        let mid_glow = state.settle_glow("w", mid);
        assert!(mid_glow > 0.0 && mid_glow < 1.0);
        assert_eq!(
            state.settle_glow("w", 1000 + u64::from(SETTLE_GLOW_MS)),
            0.0
        );

        let snapshots = state.settle_snapshots(1000 + u64::from(SETTLE_GLIDE_MS / 2));
        assert_eq!(snapshots.len(), 1);
        let frame = snapshots[0].frame;
        assert!(frame.glide_progress > 0.0 && frame.glide_progress < 1.0);
        assert!(frame.glide_alpha > 0.0);
        assert!(frame.badge_alpha > 0.0);

        let expired = 1000 + u64::from(SETTLE_TOTAL_MS);
        assert!(state.settle_snapshots(expired).is_empty());
        state.prune(expired);
        assert!(!state.is_animating(expired));
        assert!(state.settles.is_empty());
    }

    #[test]
    fn repeated_drop_on_same_widget_replaces_settle() {
        let mut state = WidgetDropFeedbackState::default();
        state.start_settle(seed("w"), 1000);
        state.start_settle(seed("w"), 1200);
        assert_eq!(state.settles.len(), 1);
        let snapshots = state.settle_snapshots(1200);
        assert_eq!(snapshots.len(), 1);
        assert_eq!(snapshots[0].frame.glide_progress, 0.0);
    }

    #[test]
    fn badge_envelope_fades_in_and_out() {
        assert_eq!(badge_envelope(0.0), 0.0);
        assert_eq!(badge_envelope(1.0), 0.0);
        assert_eq!(badge_envelope(0.3), 1.0);
        assert!(badge_envelope(0.09) > 0.0 && badge_envelope(0.09) < 1.0);
        assert!(badge_envelope(0.8) > 0.0 && badge_envelope(0.8) < 1.0);
    }

    #[test]
    fn settle_dirty_rects_cover_drop_point_and_landing() {
        let mut state = WidgetDropFeedbackState::default();
        state.start_settle(seed("w"), 0);
        let rects = state.settle_dirty_rects();
        assert_eq!(rects.len(), 1);
        let rect = rects[0];
        assert!(rect.left <= 10 && rect.top <= 20);
        assert!(rect.right >= 140 && rect.bottom >= 140);
    }

    #[test]
    fn visual_border_and_tint_stay_restrained() {
        let candidate = WidgetDropVisual {
            candidate: true,
            ..Default::default()
        };
        assert!((candidate.border_alpha() - CANDIDATE_BORDER_ALPHA).abs() < f32::EPSILON);
        assert!((candidate.border_width() - CANDIDATE_STROKE_WIDTH).abs() < f32::EPSILON);

        let target = WidgetDropVisual {
            candidate: true,
            target: 1.0,
            ..Default::default()
        };
        assert!((target.border_alpha() - TARGET_BORDER_ALPHA).abs() < f32::EPSILON);
        assert!((target.border_width() - TARGET_STROKE_WIDTH).abs() < f32::EPSILON);
        assert!((target.tint_alpha(true) - TARGET_TINT_ALPHA_LIGHT).abs() < f32::EPSILON);
        assert!((target.tint_alpha(false) - TARGET_TINT_ALPHA_DARK).abs() < f32::EPSILON);
        assert!(target.tint_alpha(true) < 0.10);
        assert!(target.tint_alpha(false) < 0.12);
    }
}
