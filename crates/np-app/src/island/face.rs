//! Data-driven micro-expression primitives.
//!
//! Every expression is described by one `FaceSpec` row (eyes, brows, cheek,
//! accent, TTL, priority, drag/easter-egg gates). The renderer consumes the
//! spec through a single primitive drawing path instead of adding bespoke
//! drawing code for every expression. Layout/shell code stays untouched.

use super::expression::EyeExpression;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EyeKind {
    Dot,
    Pill,
    ArcUp,
    ArcDown,
    Slash,
    Ring,
    Spiral,
    WinkBar,
    StarSpark,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowKind {
    None,
    Flat,
    Arch,
    Furrow,
    SlantIn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheekKind {
    None,
    SoftGlow,
    DoubleDash,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccentKind {
    None,
    ScanDot,
    OrbitRing,
    PulseWave,
    CheckTick,
    WarnPip,
    PocketBadge,
    SleepZzz,
}

/// Stable expression identifiers from the micro-expression library. Existing
/// `EyeExpression` values map onto 13 of these; `SquintGrip`, `DaydreamDrift`
/// and `SparkCelebrate` are visual/contextual faces layered on top without
/// changing the core expression state machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FaceId {
    IdleScan,
    DrowsyNap,
    PeekEdge,
    SmugVibe,
    DaydreamDrift,
    SquintGrip,
    DizzyOverload,
    FocusLock,
    SurprisedPing,
    HappyChime,
    ListenCapture,
    LoadingWait,
    DoneTick,
    WarningAmber,
    PocketCatch,
    SparkCelebrate,
}

#[derive(Clone, Copy, Debug)]
pub struct FaceSpec {
    pub id: FaceId,
    pub key: &'static str,
    pub left_eye: EyeKind,
    pub right_eye: EyeKind,
    pub left_brow: BrowKind,
    pub right_brow: BrowKind,
    pub cheek: CheekKind,
    pub accent: AccentKind,
    pub ttl_ms: u64,
    pub priority: u8,
    /// Only `squint_grip` may stay visible while dragging; it outranks every
    /// other visual face (including dizzy) during a drag/press.
    pub allow_during_drag: bool,
    /// Gated by the single global "性格彩蛋" switch.
    pub easter_egg: bool,
}

/// The complete data-driven expression table.
pub const FACE_SPECS: &[FaceSpec] = &[
    FaceSpec {
        id: FaceId::IdleScan,
        key: "idle_scan",
        left_eye: EyeKind::Dot,
        right_eye: EyeKind::Dot,
        left_brow: BrowKind::None,
        right_brow: BrowKind::None,
        cheek: CheekKind::None,
        accent: AccentKind::ScanDot,
        ttl_ms: 0,
        priority: 0,
        allow_during_drag: false,
        easter_egg: false,
    },
    FaceSpec {
        id: FaceId::DrowsyNap,
        key: "drowsy_nap",
        left_eye: EyeKind::WinkBar,
        right_eye: EyeKind::WinkBar,
        left_brow: BrowKind::None,
        right_brow: BrowKind::None,
        cheek: CheekKind::SoftGlow,
        accent: AccentKind::SleepZzz,
        ttl_ms: 0,
        priority: 7,
        allow_during_drag: false,
        easter_egg: false,
    },
    FaceSpec {
        id: FaceId::PeekEdge,
        key: "peek_edge",
        left_eye: EyeKind::Pill,
        right_eye: EyeKind::Pill,
        left_brow: BrowKind::Arch,
        right_brow: BrowKind::None,
        cheek: CheekKind::None,
        accent: AccentKind::PulseWave,
        ttl_ms: 1100,
        priority: 1,
        allow_during_drag: false,
        easter_egg: true,
    },
    FaceSpec {
        id: FaceId::SmugVibe,
        key: "smug_vibe",
        left_eye: EyeKind::Dot,
        right_eye: EyeKind::ArcUp,
        left_brow: BrowKind::Arch,
        right_brow: BrowKind::Arch,
        cheek: CheekKind::SoftGlow,
        accent: AccentKind::None,
        ttl_ms: 1600,
        priority: 1,
        allow_during_drag: false,
        easter_egg: true,
    },
    FaceSpec {
        id: FaceId::DaydreamDrift,
        key: "daydream_drift",
        left_eye: EyeKind::Ring,
        right_eye: EyeKind::Ring,
        left_brow: BrowKind::None,
        right_brow: BrowKind::None,
        cheek: CheekKind::DoubleDash,
        accent: AccentKind::OrbitRing,
        ttl_ms: 0,
        priority: 0,
        allow_during_drag: false,
        easter_egg: false,
    },
    FaceSpec {
        id: FaceId::SquintGrip,
        key: "squint_grip",
        left_eye: EyeKind::Pill,
        right_eye: EyeKind::Pill,
        left_brow: BrowKind::Furrow,
        right_brow: BrowKind::Furrow,
        cheek: CheekKind::None,
        accent: AccentKind::None,
        ttl_ms: 0,
        priority: 8,
        allow_during_drag: true,
        easter_egg: false,
    },
    FaceSpec {
        id: FaceId::DizzyOverload,
        key: "dizzy_overload",
        left_eye: EyeKind::Spiral,
        right_eye: EyeKind::Spiral,
        left_brow: BrowKind::None,
        right_brow: BrowKind::None,
        cheek: CheekKind::DoubleDash,
        accent: AccentKind::OrbitRing,
        ttl_ms: 900,
        priority: 5,
        allow_during_drag: false,
        easter_egg: true,
    },
    FaceSpec {
        id: FaceId::FocusLock,
        key: "focus_lock",
        left_eye: EyeKind::Slash,
        right_eye: EyeKind::Slash,
        left_brow: BrowKind::SlantIn,
        right_brow: BrowKind::SlantIn,
        cheek: CheekKind::None,
        accent: AccentKind::ScanDot,
        ttl_ms: 0,
        priority: 4,
        allow_during_drag: false,
        easter_egg: false,
    },
    FaceSpec {
        id: FaceId::SurprisedPing,
        key: "surprised_ping",
        left_eye: EyeKind::Ring,
        right_eye: EyeKind::Ring,
        left_brow: BrowKind::Arch,
        right_brow: BrowKind::Arch,
        cheek: CheekKind::None,
        accent: AccentKind::WarnPip,
        ttl_ms: 1100,
        priority: 6,
        allow_during_drag: false,
        easter_egg: false,
    },
    FaceSpec {
        id: FaceId::HappyChime,
        key: "happy_chime",
        left_eye: EyeKind::ArcUp,
        right_eye: EyeKind::ArcUp,
        left_brow: BrowKind::None,
        right_brow: BrowKind::None,
        cheek: CheekKind::SoftGlow,
        accent: AccentKind::CheckTick,
        ttl_ms: 1500,
        priority: 2,
        allow_during_drag: false,
        easter_egg: false,
    },
    FaceSpec {
        id: FaceId::ListenCapture,
        key: "listen_capture",
        left_eye: EyeKind::Dot,
        right_eye: EyeKind::Ring,
        left_brow: BrowKind::SlantIn,
        right_brow: BrowKind::None,
        cheek: CheekKind::None,
        accent: AccentKind::PulseWave,
        ttl_ms: 2200,
        priority: 3,
        allow_during_drag: false,
        easter_egg: false,
    },
    FaceSpec {
        id: FaceId::LoadingWait,
        key: "loading_wait",
        left_eye: EyeKind::Dot,
        right_eye: EyeKind::Ring,
        left_brow: BrowKind::Flat,
        right_brow: BrowKind::None,
        cheek: CheekKind::None,
        accent: AccentKind::OrbitRing,
        ttl_ms: 0,
        priority: 3,
        allow_during_drag: false,
        easter_egg: false,
    },
    FaceSpec {
        id: FaceId::DoneTick,
        key: "done_tick",
        left_eye: EyeKind::ArcUp,
        right_eye: EyeKind::ArcUp,
        left_brow: BrowKind::None,
        right_brow: BrowKind::None,
        cheek: CheekKind::SoftGlow,
        accent: AccentKind::CheckTick,
        ttl_ms: 1300,
        priority: 3,
        allow_during_drag: false,
        easter_egg: false,
    },
    FaceSpec {
        id: FaceId::WarningAmber,
        key: "warning_amber",
        left_eye: EyeKind::Pill,
        right_eye: EyeKind::Slash,
        left_brow: BrowKind::Furrow,
        right_brow: BrowKind::None,
        cheek: CheekKind::None,
        accent: AccentKind::WarnPip,
        ttl_ms: 2400,
        priority: 4,
        allow_during_drag: false,
        easter_egg: false,
    },
    FaceSpec {
        id: FaceId::PocketCatch,
        key: "pocket_catch",
        left_eye: EyeKind::ArcUp,
        right_eye: EyeKind::Pill,
        left_brow: BrowKind::None,
        right_brow: BrowKind::None,
        cheek: CheekKind::SoftGlow,
        accent: AccentKind::PocketBadge,
        ttl_ms: 1200,
        priority: 2,
        allow_during_drag: false,
        easter_egg: true,
    },
    FaceSpec {
        id: FaceId::SparkCelebrate,
        key: "spark_celebrate",
        left_eye: EyeKind::StarSpark,
        right_eye: EyeKind::StarSpark,
        left_brow: BrowKind::Arch,
        right_brow: BrowKind::None,
        cheek: CheekKind::SoftGlow,
        accent: AccentKind::CheckTick,
        ttl_ms: 900,
        priority: 2,
        allow_during_drag: false,
        easter_egg: true,
    },
];

pub fn spec_for_id(id: FaceId) -> &'static FaceSpec {
    FACE_SPECS
        .iter()
        .find(|spec| spec.id == id)
        .unwrap_or(&FACE_SPECS[0])
}

pub fn id_for_expression(expression: EyeExpression) -> FaceId {
    match expression {
        EyeExpression::Idle => FaceId::IdleScan,
        EyeExpression::Happy => FaceId::HappyChime,
        EyeExpression::Focus => FaceId::FocusLock,
        EyeExpression::Surprised => FaceId::SurprisedPing,
        EyeExpression::Sleep => FaceId::DrowsyNap,
        EyeExpression::Listening => FaceId::ListenCapture,
        EyeExpression::Loading => FaceId::LoadingWait,
        EyeExpression::Done => FaceId::DoneTick,
        EyeExpression::Warning => FaceId::WarningAmber,
        EyeExpression::Peek => FaceId::PeekEdge,
        EyeExpression::Dizzy => FaceId::DizzyOverload,
        EyeExpression::Smug => FaceId::SmugVibe,
        EyeExpression::Pocket => FaceId::PocketCatch,
    }
}

/// Resolves the visual face for the current frame while keeping the core
/// expression state machine untouched:
/// - drag/press locks `squint_grip` with highest visual priority (shielding
///   dizzy/peek etc.);
/// - quiet resident media playback drifts into `daydream_drift`;
/// - personality eggs are suppressed when the global switch is off.
pub fn resolve_visual_face(
    expression: EyeExpression,
    dragging_or_pressed: bool,
    daydream_media: bool,
    easter_eggs_enabled: bool,
) -> FaceId {
    if dragging_or_pressed {
        return FaceId::SquintGrip;
    }
    let mut id = if daydream_media && expression == EyeExpression::Idle {
        FaceId::DaydreamDrift
    } else {
        id_for_expression(expression)
    };
    if !easter_eggs_enabled && spec_for_id(id).easter_egg {
        id = id_for_expression(expression);
        if spec_for_id(id).easter_egg {
            id = FaceId::IdleScan;
        }
    }
    id
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::island::expression::EyeExpression::*;

    #[test]
    fn face_table_contains_the_full_library_with_unique_keys() {
        assert_eq!(FACE_SPECS.len(), 16);
        let mut keys: Vec<&str> = FACE_SPECS.iter().map(|spec| spec.key).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), FACE_SPECS.len());
        for spec in FACE_SPECS {
            assert_eq!(spec_for_id(spec.id).key, spec.key);
        }
    }

    #[test]
    fn only_squint_grip_is_allowed_during_drag_and_outranks_everything() {
        for spec in FACE_SPECS {
            assert_eq!(
                spec.allow_during_drag,
                spec.id == FaceId::SquintGrip,
                "unexpected drag gate for {}",
                spec.key
            );
        }
        let squint = spec_for_id(FaceId::SquintGrip);
        for spec in FACE_SPECS {
            if spec.id != FaceId::SquintGrip {
                assert!(squint.priority > spec.priority, "{}", spec.key);
            }
        }
    }

    #[test]
    fn personality_eggs_share_one_switch() {
        let eggs: Vec<FaceId> = FACE_SPECS
            .iter()
            .filter(|spec| spec.easter_egg)
            .map(|spec| spec.id)
            .collect();
        assert_eq!(
            eggs,
            vec![
                FaceId::PeekEdge,
                FaceId::SmugVibe,
                FaceId::DizzyOverload,
                FaceId::PocketCatch,
                FaceId::SparkCelebrate,
            ]
        );
    }

    #[test]
    fn every_eye_expression_maps_to_a_spec_and_visual_overrides_work() {
        for expression in [
            Idle, Happy, Focus, Surprised, Sleep, Listening, Loading, Done, Warning, Peek, Dizzy,
            Smug, Pocket,
        ] {
            let id = id_for_expression(expression);
            assert_eq!(
                spec_for_id(id).key.is_empty(),
                false,
                "missing spec for {expression:?}"
            );
        }
        assert_eq!(
            resolve_visual_face(Dizzy, true, false, true),
            FaceId::SquintGrip,
            "drag squint shields dizzy"
        );
        assert_eq!(
            resolve_visual_face(Idle, false, true, true),
            FaceId::DaydreamDrift
        );
        assert_eq!(
            resolve_visual_face(Dizzy, false, false, false),
            FaceId::IdleScan,
            "disabled easter eggs fall back to idle base"
        );
        assert_eq!(
            resolve_visual_face(Dizzy, false, false, true),
            FaceId::DizzyOverload
        );
    }
}
