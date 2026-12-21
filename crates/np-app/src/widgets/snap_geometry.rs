//! Edge snapping for floating widgets / panels.
//!
//! Eight alignment relations (four per axis) are evaluated against nearby
//! widgets: same-edge alignment plus gap-aware adjacency (moving right edge
//! before target left edge, moving left edge after target right edge, and
//! their vertical counterparts). Adjacent widgets keep an 8 DIP spacing, and
//! once snapped a relation stays sticky until the pointer pulls more than
//! 12 px beyond the snap radius (hysteresis), so edges do not chatter.

use windows::Win32::Foundation::RECT;

/// Spacing between two adjacent snapped widgets in DIP.
pub const SNAP_GAP_DIP: f32 = 8.0;
/// Distance within which a fresh snap engages, in DIP.
pub const SNAP_RADIUS_DIP: f32 = 8.0;
/// Extra travel needed to release an existing snap, in DIP scaled later.
pub const SNAP_HYSTERESIS_DIP: f32 = 12.0;

/// The eight snap relations: four horizontal and four vertical.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SnapEdge {
    LeftToLeft,
    RightToRight,
    LeftAfterRight,
    RightBeforeLeft,
    TopToTop,
    BottomToBottom,
    TopBelowBottom,
    BottomAboveTop,
}

impl SnapEdge {
    pub fn is_horizontal(self) -> bool {
        matches!(
            self,
            Self::LeftToLeft | Self::RightToRight | Self::LeftAfterRight | Self::RightBeforeLeft
        )
    }

    fn label(self) -> &'static str {
        match self {
            Self::LeftToLeft => "left→left",
            Self::RightToRight => "right→right",
            Self::LeftAfterRight => "left→right+gap",
            Self::RightBeforeLeft => "right→left-gap",
            Self::TopToTop => "top→top",
            Self::BottomToBottom => "bottom→bottom",
            Self::TopBelowBottom => "top→bottom+gap",
            Self::BottomAboveTop => "bottom→top-gap",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StickySnap {
    edge: SnapEdge,
    /// Target edge coordinate in physical px (left/right for X, top/bottom Y).
    anchor: i32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Candidate {
    edge: SnapEdge,
    anchor: i32,
    delta: i32,
}

impl Candidate {
    fn distance(self) -> f32 {
        (self.delta as f32).abs()
    }
}

/// Stateful resolver that remembers the last snapped relation per axis.
#[derive(Clone, Debug, Default)]
pub struct SnapResolver {
    sticky_x: Option<StickySnap>,
    sticky_y: Option<StickySnap>,
}

/// Result of one snap pass: adjusted rect plus which relation (if any) held.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SnapResult {
    pub rect: RECT,
    pub snapped_x: Option<SnapEdge>,
    pub snapped_y: Option<SnapEdge>,
}

fn rect_w(rect: &RECT) -> i32 {
    (rect.right - rect.left).max(0)
}

fn rect_h(rect: &RECT) -> i32 {
    (rect.bottom - rect.top).max(0)
}

fn shift_rect(rect: RECT, dx: i32, dy: i32) -> RECT {
    RECT {
        left: rect.left + dx,
        top: rect.top + dy,
        right: rect.right + dx,
        bottom: rect.bottom + dy,
    }
}

fn x_candidate(edge: SnapEdge, anchor: i32, moving: &RECT, gap: i32) -> Option<Candidate> {
    let width = rect_w(moving);
    let desired_left = match edge {
        SnapEdge::LeftToLeft => anchor,
        SnapEdge::RightToRight => anchor - width,
        SnapEdge::LeftAfterRight => anchor + gap,
        SnapEdge::RightBeforeLeft => anchor - gap - width,
        _ => return None,
    };
    Some(Candidate {
        edge,
        anchor,
        delta: desired_left - moving.left,
    })
}

fn y_candidate(edge: SnapEdge, anchor: i32, moving: &RECT, gap: i32) -> Option<Candidate> {
    let height = rect_h(moving);
    let desired_top = match edge {
        SnapEdge::TopToTop => anchor,
        SnapEdge::BottomToBottom => anchor - height,
        SnapEdge::TopBelowBottom => anchor + gap,
        SnapEdge::BottomAboveTop => anchor - gap - height,
        _ => return None,
    };
    Some(Candidate {
        edge,
        anchor,
        delta: desired_top - moving.top,
    })
}

fn sticky_candidate(sticky: StickySnap, moving: &RECT, gap: i32) -> Option<Candidate> {
    if sticky.edge.is_horizontal() {
        x_candidate(sticky.edge, sticky.anchor, moving, gap)
    } else {
        y_candidate(sticky.edge, sticky.anchor, moving, gap)
    }
}

fn choose(
    fresh: Option<Candidate>,
    sticky: Option<Candidate>,
    radius_px: f32,
    hysteresis_px: f32,
) -> Option<Candidate> {
    let sticky = sticky.filter(|candidate| candidate.distance() <= radius_px + hysteresis_px);
    match (fresh, sticky) {
        (Some(fresh), Some(sticky))
            if fresh.edge == sticky.edge && fresh.anchor == sticky.anchor =>
        {
            Some(fresh)
        }
        // A clearly better fresh target overrides the sticky one; otherwise
        // keep the existing snap until the hysteresis band is exceeded.
        (Some(fresh), Some(sticky))
            if fresh.distance() + hysteresis_px * 0.5 < sticky.distance() =>
        {
            Some(fresh)
        }
        (Some(_), Some(sticky)) => Some(sticky),
        (Some(fresh), None) => Some(fresh),
        (None, Some(sticky)) => Some(sticky),
        (None, None) => None,
    }
}

impl SnapResolver {
    pub fn new() -> Self {
        Self::default()
    }

    /// Clears sticky snap state (e.g. when the dragged item is released).
    pub fn reset(&mut self) {
        self.sticky_x = None;
        self.sticky_y = None;
    }

    /// Resolves the snapped position for `moving` against `targets`, keeping
    /// the result inside `viewport`. `scale` converts DIP constants to px.
    pub fn resolve(
        &mut self,
        moving: RECT,
        targets: &[RECT],
        viewport: RECT,
        scale: f32,
    ) -> SnapResult {
        let scale = scale.max(0.25);
        let gap = (SNAP_GAP_DIP * scale).round().max(1.0) as i32;
        let radius_px = (SNAP_RADIUS_DIP * scale).max(1.0);
        let hysteresis_px = (SNAP_HYSTERESIS_DIP * scale).max(0.0);

        let mut best_x: Option<Candidate> = None;
        let mut best_y: Option<Candidate> = None;
        for target in targets {
            let x_edges = [
                (SnapEdge::LeftToLeft, target.left),
                (SnapEdge::RightToRight, target.right),
                (SnapEdge::LeftAfterRight, target.right),
                (SnapEdge::RightBeforeLeft, target.left),
            ];
            for (edge, anchor) in x_edges {
                if let Some(candidate) = x_candidate(edge, anchor, &moving, gap) {
                    if candidate.distance() <= radius_px
                        && best_x.is_none_or(|best| candidate.distance() < best.distance())
                    {
                        best_x = Some(candidate);
                    }
                }
            }
            let y_edges = [
                (SnapEdge::TopToTop, target.top),
                (SnapEdge::BottomToBottom, target.bottom),
                (SnapEdge::TopBelowBottom, target.bottom),
                (SnapEdge::BottomAboveTop, target.top),
            ];
            for (edge, anchor) in y_edges {
                if let Some(candidate) = y_candidate(edge, anchor, &moving, gap) {
                    if candidate.distance() <= radius_px
                        && best_y.is_none_or(|best| candidate.distance() < best.distance())
                    {
                        best_y = Some(candidate);
                    }
                }
            }
        }
        let sticky_x = self
            .sticky_x
            .and_then(|sticky| sticky_candidate(sticky, &moving, gap));
        let sticky_y = self
            .sticky_y
            .and_then(|sticky| sticky_candidate(sticky, &moving, gap));
        let chosen_x = choose(best_x, sticky_x, radius_px, hysteresis_px);
        let chosen_y = choose(best_y, sticky_y, radius_px, hysteresis_px);

        let dx = chosen_x.map_or(0, |candidate| candidate.delta);
        let dy = chosen_y.map_or(0, |candidate| candidate.delta);
        let mut snapped = shift_rect(moving, dx, dy);

        // Keep the resulting rect inside the viewport when it fits.
        let width = rect_w(&snapped);
        let height = rect_h(&snapped);
        let mut clamp_shifted_x = false;
        if width <= rect_w(&viewport).max(0) {
            let clamped_left = snapped
                .left
                .clamp(viewport.left, (viewport.right - width).max(viewport.left));
            if clamped_left != snapped.left {
                clamp_shifted_x = true;
                snapped = shift_rect(snapped, clamped_left - snapped.left, 0);
            }
        }
        let mut clamp_shifted_y = false;
        if height <= rect_h(&viewport).max(0) {
            let clamped_top = snapped
                .top
                .clamp(viewport.top, (viewport.bottom - height).max(viewport.top));
            if clamped_top != snapped.top {
                clamp_shifted_y = true;
                snapped = shift_rect(snapped, 0, clamped_top - snapped.top);
            }
        }

        let snapped_x = chosen_x
            .filter(|_| dx != 0 && !clamp_shifted_x)
            .map(|c| c.edge);
        let snapped_y = chosen_y
            .filter(|_| dy != 0 && !clamp_shifted_y)
            .map(|c| c.edge);
        // Zero-delta fresh snaps still count as snapped for stickiness.
        let snapped_x = snapped_x.or(chosen_x.map(|c| c.edge).filter(|_| !clamp_shifted_x));
        let snapped_y = snapped_y.or(chosen_y.map(|c| c.edge).filter(|_| !clamp_shifted_y));
        self.sticky_x = chosen_x
            .filter(|_| !clamp_shifted_x)
            .map(|candidate| StickySnap {
                edge: candidate.edge,
                anchor: candidate.anchor,
            });
        self.sticky_y = chosen_y
            .filter(|_| !clamp_shifted_y)
            .map(|candidate| StickySnap {
                edge: candidate.edge,
                anchor: candidate.anchor,
            });
        SnapResult {
            rect: snapped,
            snapped_x,
            snapped_y,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, width: i32, height: i32) -> RECT {
        RECT {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }

    #[test]
    fn all_eight_relations_are_reachable_with_eight_dip_gap() {
        let target = rect(200, 200, 100, 100);
        let viewport = rect(-1000, -1000, 3000, 3000);
        let cases: [(RECT, SnapEdge, Option<i32>, Option<i32>); 8] = [
            (
                rect(203, 500, 40, 40),
                SnapEdge::LeftToLeft,
                Some(200),
                None,
            ),
            (
                rect(258, 500, 40, 40),
                SnapEdge::RightToRight,
                Some(260),
                None,
            ),
            (
                rect(312, 500, 40, 40),
                SnapEdge::LeftAfterRight,
                Some(308),
                None,
            ),
            (
                rect(154, 500, 40, 40),
                SnapEdge::RightBeforeLeft,
                Some(152),
                None,
            ),
            (rect(500, 202, 40, 40), SnapEdge::TopToTop, None, Some(200)),
            (
                rect(500, 258, 40, 40),
                SnapEdge::BottomToBottom,
                None,
                Some(260),
            ),
            (
                rect(500, 312, 40, 40),
                SnapEdge::TopBelowBottom,
                None,
                Some(308),
            ),
            (
                rect(500, 154, 40, 40),
                SnapEdge::BottomAboveTop,
                None,
                Some(152),
            ),
        ];
        for (moving, expected_edge, expected_x, expected_y) in cases {
            let mut resolver = SnapResolver::new();
            let result = resolver.resolve(moving, &[target], viewport, 1.0);
            if let Some(x) = expected_x {
                assert_eq!(result.snapped_x, Some(expected_edge), "{expected_edge:?}");
                assert_eq!(result.rect.left, x, "{expected_edge:?}");
            } else {
                assert_eq!(result.snapped_y, Some(expected_edge), "{expected_edge:?}");
                assert_eq!(result.rect.top, expected_y.unwrap(), "{expected_edge:?}");
            }
        }
    }

    #[test]
    fn scale_controls_gap_and_snap_radius() {
        let target = rect(200, 200, 100, 100);
        let viewport = rect(0, 0, 2000, 2000);
        // At 2x, 8 DIP gap is 16 px; moving left edge 143 snaps by 1 px to
        // 200-16-40 = 144 within the 16 px radius.
        let mut resolver = SnapResolver::new();
        let moving = rect(143, 500, 40, 40);
        let result = resolver.resolve(moving, &[target], viewport, 2.0);
        assert_eq!(result.snapped_x, Some(SnapEdge::RightBeforeLeft));
        assert_eq!(result.rect.left, 144);
        // At 1x the target is 152 and 143 is 9 px away, outside the 8 px radius.
        let mut resolver = SnapResolver::new();
        let result = resolver.resolve(moving, &[target], viewport, 1.0);
        assert_eq!(result.snapped_x, None);
    }

    #[test]
    fn hysteresis_holds_then_releases_past_twelve_px() {
        let target = rect(200, 200, 100, 100);
        let viewport = rect(0, 0, 2000, 2000);
        let mut resolver = SnapResolver::new();
        // Engage at 5 px offset.
        let first = resolver.resolve(rect(205, 500, 40, 40), &[target], viewport, 1.0);
        assert_eq!(first.snapped_x, Some(SnapEdge::LeftToLeft));
        assert_eq!(first.rect.left, 200);
        // Pull 15 px away: beyond the 8 px snap radius but inside the
        // 8 + 12 px hysteresis band, so the snap holds.
        let held = resolver.resolve(rect(215, 500, 40, 40), &[target], viewport, 1.0);
        assert_eq!(held.snapped_x, Some(SnapEdge::LeftToLeft));
        assert_eq!(held.rect.left, 200);
        // Pull 21 px away: outside radius + hysteresis, snap releases.
        let released = resolver.resolve(rect(221, 500, 40, 40), &[target], viewport, 1.0);
        assert_eq!(released.snapped_x, None);
        assert_eq!(released.rect.left, 221);
    }

    #[test]
    fn fresh_clear_target_overrides_sticky_relation() {
        let target_a = rect(200, 200, 100, 100);
        let target_b = rect(400, 200, 100, 100);
        let viewport = rect(0, 0, 2000, 2000);
        let mut resolver = SnapResolver::new();
        let first = resolver.resolve(rect(204, 500, 40, 40), &[target_a], viewport, 1.0);
        assert_eq!(first.rect.left, 200);
        // Moving near target B's left edge is much closer than sticky A.
        let moved = resolver.resolve(rect(400, 500, 40, 40), &[target_a, target_b], viewport, 1.0);
        assert_eq!(moved.rect.left, 400);
        assert_eq!(moved.snapped_x, Some(SnapEdge::LeftToLeft));
    }

    #[test]
    fn result_is_clamped_inside_viewport() {
        let target = rect(-100, 200, 100, 100);
        let viewport = rect(0, 0, 800, 600);
        let mut resolver = SnapResolver::new();
        let result = resolver.resolve(rect(-95, 205, 80, 60), &[target], viewport, 1.0);
        assert!(result.rect.left >= viewport.left);
        assert!(result.rect.top >= viewport.top);
        assert!(result.rect.right <= viewport.right);
        assert!(result.rect.bottom <= viewport.bottom);
    }

    #[test]
    fn relation_labels_cover_all_variants() {
        for edge in [
            SnapEdge::LeftToLeft,
            SnapEdge::RightToRight,
            SnapEdge::LeftAfterRight,
            SnapEdge::RightBeforeLeft,
            SnapEdge::TopToTop,
            SnapEdge::BottomToBottom,
            SnapEdge::TopBelowBottom,
            SnapEdge::BottomAboveTop,
        ] {
            assert!(!edge.label().is_empty());
        }
    }
}
