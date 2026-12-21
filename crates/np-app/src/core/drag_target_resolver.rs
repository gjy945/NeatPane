//! Port of legacy `src/core/drag_target_resolver.h/.cpp`.
//!
//! Picks the topmost container that accepts the drag and asks it for a hit
//! slot. Kept free of UI and COM policy so the slot contract alone decides.

use windows::Win32::Foundation::POINT;

use super::container::{Container, ContainerPtr};
use super::drop_model::DragSourceList;
use super::slot::{HitRegion, Slot};
use super::slot_contract::{
    accepts_slot_drop, classify_relation, DragPayloadKind, DragRelation, SlotSurfaceKind,
};

/// Filter deciding whether a container may be a drag candidate.
pub type CandidateFilter<'a> = &'a dyn Fn(&dyn Container) -> bool;

/// Result of resolving the topmost eligible drop target.
#[derive(Debug, Clone, Copy, Default)]
pub struct DragTargetResolution {
    /// Target container.
    pub container: Option<ContainerPtr>,
    /// Target slot, absent for container-level targets.
    pub slot: Option<*mut Slot>,
    /// Hit region.
    pub region: HitRegion,
}

impl DragTargetResolution {
    /// Whether a container and a non-empty region were resolved.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.container.is_some() && self.region != HitRegion::None
    }
}

/// Resolves the topmost eligible slot target without UI or COM policy.
pub struct DragTargetResolver;

impl DragTargetResolver {
    /// Whether an internal drag may target `target`.
    #[must_use]
    pub fn accepts_internal(target: &dyn Container, source: &DragSourceList) -> bool {
        let payload = source.slot_payload_kind();
        if payload == DragPayloadKind::Count {
            return false;
        }
        let source_surface = source.source_surface_kind();
        let target_surface = target.slot_surface_kind();
        let same_instance = source.origin.is_some_and(|origin| {
            std::ptr::addr_eq(
                origin as *const dyn Container,
                target as *const dyn Container,
            )
        });
        let relation = classify_relation(source_surface, target_surface, same_instance);
        accepts_slot_drop(source_surface, payload, target_surface, relation)
    }

    /// Whether an external drag may target `target`.
    #[must_use]
    pub fn accepts_external(target: &dyn Container) -> bool {
        accepts_slot_drop(
            SlotSurfaceKind::External,
            DragPayloadKind::ExternalFile,
            target.slot_surface_kind(),
            DragRelation::ExternalIngress,
        )
    }

    /// Resolves an internal drag target, scanning containers back to front.
    #[must_use]
    pub fn resolve_internal(
        containers: &[ContainerPtr],
        point: POINT,
        source: &DragSourceList,
        filter: Option<CandidateFilter<'_>>,
    ) -> DragTargetResolution {
        Self::resolve(containers, point, filter, &|candidate: &dyn Container| {
            Self::accepts_internal(candidate, source)
        })
    }

    /// Resolves an external drag target, scanning containers back to front.
    #[must_use]
    pub fn resolve_external(
        containers: &[ContainerPtr],
        point: POINT,
        filter: Option<CandidateFilter<'_>>,
    ) -> DragTargetResolution {
        Self::resolve(containers, point, filter, &|candidate: &dyn Container| {
            Self::accepts_external(candidate)
        })
    }

    fn resolve(
        containers: &[ContainerPtr],
        point: POINT,
        filter: Option<CandidateFilter<'_>>,
        accepts: &dyn Fn(&dyn Container) -> bool,
    ) -> DragTargetResolution {
        for &candidate in containers.iter().rev() {
            if candidate.is_null() {
                continue;
            }
            // SAFETY: containers are owned by the app and valid during the drag.
            let container = unsafe { &mut *candidate };
            if filter.is_some_and(|filter| !filter(container)) || !accepts(container) {
                continue;
            }
            let (slot, region) = container.hit_test_drag(point);
            if region != HitRegion::None {
                return DragTargetResolution {
                    container: Some(candidate),
                    slot: if slot.is_null() { None } else { Some(slot) },
                    region,
                };
            }
        }
        DragTargetResolution::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::slot_contract::evaluate_slot_drop;

    #[test]
    fn empty_resolution_is_invalid() {
        assert!(!DragTargetResolution::default().is_valid());
        assert_eq!(
            evaluate_slot_drop(
                SlotSurfaceKind::Desktop,
                DragPayloadKind::DesktopItem,
                SlotSurfaceKind::Desktop,
                DragRelation::SameInstance
            ),
            crate::core::slot_contract::DropRoute::ReorderWithinContainer
        );
    }
}
