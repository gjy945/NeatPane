//! Width-threshold adaptive slot plan for the Dynamic Island.
//!
//! The island can be constrained by a narrow work area or the user's
//! `maxWidthDip` setting. Instead of squeezing every slot into a clipped row,
//! lower-priority slots drop out at explicit DIP thresholds: title and eyes
//! are protected longest, then actions/complement, then the optional detail
//! line. This module is pure data so the thresholds are shared verbatim by
//! renderer and hit-testing and can be tested independently of DPI.

use crate::island::model::EventKind;

/// Title needs enough room for the eye pair + a short caption.
pub const TITLE_MIN_WIDTH_DIP: f32 = 120.0;
/// Action segment row still fits two comfortable 62 DIP buttons.
pub const ACTIONS_MIN_WIDTH_DIP: f32 = 220.0;
/// Right complement column (spectrum/progress/value) stays legible.
pub const COMPLEMENT_MIN_WIDTH_DIP: f32 = 200.0;
/// Optional detail line is the first slot to drop under width pressure.
pub const DETAIL_MIN_WIDTH_DIP: f32 = 280.0;
/// During the expand morph the capsule already has room for its detail line a
/// little earlier than the settled single card.
pub const COMPACT_DETAIL_MIN_WIDTH_DIP: f32 = 220.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IslandSlotPlan {
    pub eyes: bool,
    pub title: bool,
    pub detail: bool,
    pub actions: bool,
    pub complement: bool,
}

impl IslandSlotPlan {
    pub const ALL: Self = Self {
        eyes: true,
        title: true,
        detail: true,
        actions: true,
        complement: true,
    };
}

/// Resolves which slots remain visible for the current event footprint.
/// `width_dip` is the main capsule width in DIP; `expanded` selects the
/// expanded card thresholds, while the compact capsule uses the same priority
/// order with a tighter title threshold.
pub fn slot_plan(kind: EventKind, expanded: bool, width_dip: f32) -> IslandSlotPlan {
    let width = width_dip.max(0.0);
    // Every event kind keeps the eye pair; it is the island's identity.
    let title = width >= TITLE_MIN_WIDTH_DIP;
    let complement = expanded
        && kind.uses_expanded_dual()
        && width >= COMPLEMENT_MIN_WIDTH_DIP;
    let actions = expanded && width >= ACTIONS_MIN_WIDTH_DIP;
    // Detail is only meaningful where the renderer actually shows it:
    // expanded single cards and the compact morph capsule (dual cards have
    // no detail row).
    let detail_capable = !kind.uses_expanded_dual();
    let detail_threshold = if expanded {
        DETAIL_MIN_WIDTH_DIP
    } else {
        COMPACT_DETAIL_MIN_WIDTH_DIP
    };
    let detail = expanded == false && width >= COMPACT_DETAIL_MIN_WIDTH_DIP
        || expanded && detail_capable && width >= detail_threshold;
    let detail = detail_capable && title && detail;
    IslandSlotPlan {
        eyes: true,
        title,
        detail,
        actions,
        complement,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_width_keeps_every_slot_for_expanded_single() {
        let single = slot_plan(EventKind::Status, true, 376.0);
        assert_eq!(
            single,
            IslandSlotPlan {
                complement: false,
                ..IslandSlotPlan::ALL
            }
        );
        let dual = slot_plan(EventKind::Media, true, 380.0);
        assert_eq!(
            dual,
            IslandSlotPlan {
                detail: false,
                ..IslandSlotPlan::ALL
            }
        );
    }

    #[test]
    fn detail_drops_before_actions_and_title_under_width_pressure() {
        let full = slot_plan(EventKind::Status, true, 376.0);
        let medium = slot_plan(EventKind::Status, true, 240.0);
        let narrow = slot_plan(EventKind::Status, true, 190.0);
        let tiny = slot_plan(EventKind::Status, true, 100.0);

        assert!(full.detail && full.actions && full.title);
        // 240 DIP: detail is sacrificed, actions/title remain.
        assert!(!medium.detail);
        assert!(medium.actions);
        assert!(medium.title);
        // 190 DIP: action row drops next, title still protected.
        assert!(!narrow.actions);
        assert!(narrow.title);
        // Below title threshold only the eyes remain.
        assert!(!tiny.title);
        assert!(!tiny.detail && !tiny.actions);
        assert!(tiny.eyes);
        // Monotonic: widening never re-disables a visible slot.
        for width in [100.0, 120.0, 190.0, 220.0, 240.0, 280.0, 376.0] {
            let plan = slot_plan(EventKind::Status, true, width);
            assert!(plan.eyes);
        }
    }

    #[test]
    fn dual_cards_keep_complement_and_never_show_detail() {
        let wide = slot_plan(EventKind::Media, true, 380.0);
        assert!(wide.complement);
        assert!(!wide.detail);
        assert!(wide.actions && wide.title);
        let constrained = slot_plan(EventKind::Media, true, 230.0);
        assert!(constrained.complement);
        assert!(!constrained.detail);
        assert!(constrained.actions);
    }

    #[test]
    fn compact_and_narrow_work_area_plan_stays_well_formed() {
        for kind in [
            EventKind::Media,
            EventKind::Progress,
            EventKind::Alert,
            EventKind::TaskComplete,
            EventKind::Hotkey,
            EventKind::Clipboard,
        ] {
            for width in [0.0, 64.0, 160.0, 240.0, 380.0] {
                let compact = slot_plan(kind, false, width);
                assert!(compact.eyes);
                assert!(!compact.actions);
                assert!(!compact.complement);
                assert_eq!(
                    compact.detail,
                    !kind.uses_expanded_dual() && width >= COMPACT_DETAIL_MIN_WIDTH_DIP
                );
                assert_eq!(compact.title, width >= TITLE_MIN_WIDTH_DIP);
            }
        }
    }
}
