//! Port of legacy `src/core/drag_session.h`.
//!
//! Holds the live state of one drag operation: source container and items,
//! mouse points, visual snapshot bounds, effective action, resolved target and
//! the static-scene revision used to invalidate cached previews.

use windows::Win32::Foundation::{POINT, RECT};

use super::container::{Container, ContainerPtr};
use super::drop_model::{drop_action_from_mods, DragSourceList, DropAction};
use super::item::ItemPtr;
use super::slot::{HitRegion, Slot};

/// State of one drag operation.
#[derive(Debug, Default)]
pub struct DragSession {
    active: bool,
    has_context: bool,
    source: Option<ContainerPtr>,
    items: Vec<ItemPtr>,
    source_list: DragSourceList,
    mouse_down_point: POINT,
    visual_mouse_down_point: POINT,
    current_point: POINT,
    visual_item_bounds: Vec<RECT>,
    action: DropAction,
    target_container: Option<ContainerPtr>,
    target_slot: Option<*mut Slot>,
    target_slot_generation: u64,
    target_region: HitRegion,
    static_scene_revision: u64,
}

impl DragSession {
    /// Creates an idle session at revision 1.
    #[must_use]
    pub fn new() -> Self {
        Self {
            action: DropAction::Move,
            static_scene_revision: 1,
            ..Default::default()
        }
    }

    /// Whether a drag is currently active.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Whether the drop-commit coordinate context is still retained.
    #[must_use]
    pub fn has_context(&self) -> bool {
        self.has_context
    }

    /// Source container.
    #[must_use]
    pub fn source(&self) -> Option<ContainerPtr> {
        self.source
    }

    /// Dragged items.
    #[must_use]
    pub fn items(&self) -> &[ItemPtr] {
        &self.items
    }

    /// Dragged items, mutable.
    pub fn items_mut(&mut self) -> &mut Vec<ItemPtr> {
        &mut self.items
    }

    /// Drag source metadata.
    #[must_use]
    pub fn source_list(&self) -> &DragSourceList {
        &self.source_list
    }

    /// Drag source metadata, mutable.
    pub fn source_list_mut(&mut self) -> &mut DragSourceList {
        &mut self.source_list
    }

    /// Mouse-down screen point.
    #[must_use]
    pub fn mouse_down_point(&self) -> POINT {
        self.mouse_down_point
    }

    /// Current mouse screen point.
    #[must_use]
    pub fn current_point(&self) -> POINT {
        self.current_point
    }

    /// Effective drop action.
    #[must_use]
    pub fn action(&self) -> DropAction {
        self.action
    }

    /// Whether the effective action is `Move`.
    #[must_use]
    pub fn is_move_action(&self) -> bool {
        self.action == DropAction::Move
    }

    /// Target container.
    #[must_use]
    pub fn target_container(&self) -> Option<ContainerPtr> {
        self.target_container
    }

    /// Target slot, absent once its slot generation went stale.
    #[must_use]
    pub fn target_slot(&self) -> Option<*mut Slot> {
        if self.target_slot_generation_is_current() {
            self.target_slot
        } else {
            None
        }
    }

    /// Target hit region, `None` once the slot generation went stale.
    #[must_use]
    pub fn target_region(&self) -> HitRegion {
        if self.target_slot_generation_is_current() {
            self.target_region
        } else {
            HitRegion::None
        }
    }

    /// Static scene revision used for cache consistency checks.
    #[must_use]
    pub fn static_scene_revision(&self) -> u64 {
        self.static_scene_revision
    }

    /// Starts a new drag session.
    pub fn begin(
        &mut self,
        source: Option<ContainerPtr>,
        items: Vec<ItemPtr>,
        source_list: DragSourceList,
        mouse_down: POINT,
        current: POINT,
    ) {
        self.active = true;
        self.has_context = true;
        self.source = source;
        self.items = items;
        self.source_list = source_list;
        self.mouse_down_point = mouse_down;
        self.visual_mouse_down_point = mouse_down;
        self.current_point = current;
        self.visual_item_bounds.clear();
        self.action = DropAction::Move;
        self.target_container = None;
        self.target_slot = None;
        self.target_slot_generation = 0;
        self.target_region = HitRegion::None;
        self.invalidate_static_scene();
    }

    /// Updates the current mouse point.
    pub fn update_point(&mut self, current: POINT) {
        self.current_point = current;
    }

    /// Stores the drag ghost bounds captured from the real rendered items.
    pub fn set_visual_item_bounds(&mut self, bounds: Vec<RECT>) {
        self.visual_item_bounds = bounds;
    }

    /// Shifts the mouse-down anchor, used to keep visuals continuous across pages.
    pub fn adjust_mouse_down_point(&mut self, delta: POINT) {
        self.mouse_down_point.x += delta.x;
        self.mouse_down_point.y += delta.y;
    }

    /// Re-anchors the mouse-down point after a cross-display page migration.
    ///
    /// Hit coordinates are anchored on the drag-group origin, so the shift must
    /// come from the origin change rather than any single item's bounds: the
    /// two differ when monitors have different grid sizes or cell padding.
    pub fn adjust_for_group_origin_change(&mut self, previous_origin: POINT, next_origin: POINT) {
        self.adjust_mouse_down_point(POINT {
            x: next_origin.x - previous_origin.x,
            y: next_origin.y - previous_origin.y,
        });
    }

    /// Maps the drag-group origin to the pointer using the session anchor.
    ///
    /// Cross-display page turns correct the session anchor through
    /// [`Self::adjust_for_group_origin_change`]; every visual position and grid
    /// hit test reuses this one coordinate state.
    #[must_use]
    pub fn resolve_target_point(&self, group_origin: POINT, current: POINT) -> POINT {
        POINT {
            x: group_origin.x + current.x - self.mouse_down_point.x,
            y: group_origin.y + current.y - self.mouse_down_point.y,
        }
    }

    /// Computes the ghost rectangle from the drag-start visual snapshot.
    ///
    /// Page turns migrate the model bounds; the ghost must not use the migrated
    /// bounds or a cross-display drag would add the screen shift twice and stay
    /// on the wrong monitor.
    #[must_use]
    pub fn resolve_dragged_bounds(
        &self,
        item_index: usize,
        fallback_bounds: RECT,
        current: POINT,
    ) -> RECT {
        let mut base = fallback_bounds;
        if let Some(snapshot) = self.visual_item_bounds.get(item_index) {
            if snapshot.right > snapshot.left && snapshot.bottom > snapshot.top {
                base = *snapshot;
            }
        }
        let dx = current.x - self.visual_mouse_down_point.x;
        let dy = current.y - self.visual_mouse_down_point.y;
        RECT {
            left: base.left + dx,
            top: base.top + dy,
            right: base.right + dx,
            bottom: base.bottom + dy,
        }
    }

    /// Recomputes the action from modifier keys; returns whether it changed.
    pub fn update_action_from_mods(&mut self, mods: i32, default_action: DropAction) -> bool {
        let next = drop_action_from_mods(mods, default_action);
        if next == self.action {
            return false;
        }
        self.action = next;
        self.invalidate_static_scene();
        true
    }

    /// Updates the resolved target and hit region.
    pub fn update_target(
        &mut self,
        target_container: Option<ContainerPtr>,
        target_slot: Option<*mut Slot>,
        target_region: HitRegion,
    ) {
        self.target_container = target_container;
        self.target_slot = target_slot;
        self.target_slot_generation = match (target_container, target_slot) {
            // SAFETY: the target container outlives the session while dragging.
            (Some(container), Some(_)) => unsafe { (*container).slot_generation_ref() },
            _ => 0,
        };
        self.target_region = target_region;
    }

    /// Rebinds the drag source, resetting the target and scene revision.
    pub fn rebind_source(
        &mut self,
        source: Option<ContainerPtr>,
        mut items: Vec<ItemPtr>,
        source_list: DragSourceList,
    ) {
        // A widget on the page being replaced can only recreate its logical
        // member wrappers after the turn; their new layout bounds are empty
        // because the source page is no longer visible. Keep the drag-start
        // bounds on those transient wrappers so the visual snapshot and hit
        // coordinates stay usable until the drop completes.
        let retained_bounds = items.len().min(self.visual_item_bounds.len());
        for index in 0..retained_bounds {
            let item = items[index];
            if item.is_null() {
                continue;
            }
            // SAFETY: item pointers are owned by the model for the drag's life.
            let current_bounds = unsafe { (*item).bounds() };
            let retained = self.visual_item_bounds[index];
            let current_has_area = current_bounds.right > current_bounds.left
                && current_bounds.bottom > current_bounds.top;
            let retained_has_area =
                retained.right > retained.left && retained.bottom > retained.top;
            if current_has_area || !retained_has_area {
                continue;
            }
            // SAFETY: as above.
            unsafe { (*item).set_bounds(retained) };
        }
        self.source = source;
        self.items = std::mem::take(&mut items);
        self.source_list = source_list;
        self.target_container = None;
        self.target_slot = None;
        self.target_slot_generation = 0;
        self.target_region = HitRegion::None;
        self.invalidate_static_scene();
    }

    /// Detaches every runtime pointer before the object tree is rebuilt.
    ///
    /// The action, coordinates and the stable metadata in the source list are
    /// kept so the source can be rebuilt; container/item/slot pointers are not.
    pub fn detach_runtime_bindings(&mut self) {
        if !self.active {
            return;
        }
        self.source = None;
        self.items.clear();
        self.source_list.origin = None;
        for entry in &mut self.source_list.entries {
            entry.item = None;
        }
        self.target_container = None;
        self.target_slot = None;
        self.target_slot_generation = 0;
        self.target_region = HitRegion::None;
        self.invalidate_static_scene();
    }

    /// Ends the interactive state while keeping the drop context until `end`.
    ///
    /// Shell file operations may show a progress window and enter a nested
    /// message loop before returning; the drag interaction must already be
    /// over or the UI keeps drawing the drag preview. Items, source, target and
    /// current point stay available for the in-flight drop call.
    pub fn deactivate_for_drop(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        self.invalidate_static_scene();
    }

    /// Bumps the static scene revision, wrapping to 1 instead of 0.
    pub fn invalidate_static_scene(&mut self) {
        self.static_scene_revision = self.static_scene_revision.wrapping_add(1);
        if self.static_scene_revision == 0 {
            self.static_scene_revision = 1;
        }
    }

    /// Ends the session and resets every field.
    pub fn end(&mut self) {
        self.active = false;
        self.has_context = false;
        self.source = None;
        self.items.clear();
        self.visual_item_bounds.clear();
        self.source_list = DragSourceList::default();
        self.target_container = None;
        self.target_slot = None;
        self.target_slot_generation = 0;
        self.target_region = HitRegion::None;
        self.action = DropAction::Move;
        self.mouse_down_point = POINT::default();
        self.visual_mouse_down_point = POINT::default();
        self.current_point = POINT::default();
        self.invalidate_static_scene();
    }

    fn target_slot_generation_is_current(&self) -> bool {
        let Some(_slot) = self.target_slot else {
            return true;
        };
        let Some(container) = self.target_container else {
            return false;
        };
        // SAFETY: the target container outlives the session while dragging.
        unsafe { (*container).slot_generation_ref() == self.target_slot_generation }
    }
}

/// Keeps the [`Container`] trait import used by the slot-generation lookup.
const _: Option<fn(&dyn Container)> = None;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::container::SlotCache;
    use crate::core::slot_contract::SlotSurfaceKind;

    struct TestContainer {
        cache: SlotCache,
    }

    impl Container for TestContainer {
        fn title(&self) -> String {
            "test".to_owned()
        }
        fn slot_surface_kind(&self) -> SlotSurfaceKind {
            SlotSurfaceKind::Collection
        }
        fn slot_cache(&mut self) -> &mut SlotCache {
            &mut self.cache
        }
        fn slot_cache_ref(&self) -> &SlotCache {
            &self.cache
        }
        fn build_slots(&mut self) -> Vec<Slot> {
            Vec::new()
        }
        fn on_items_dropped(
            &mut self,
            _source_items: &[*mut dyn crate::core::item::Item],
            _origin: ContainerPtr,
            _target_slot: *mut Slot,
            _region: HitRegion,
            _mods: i32,
        ) {
        }
        fn bounds(&self) -> RECT {
            RECT::default()
        }
    }

    fn point(x: i32, y: i32) -> POINT {
        POINT { x, y }
    }

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn begin_resets_state_and_bumps_revision() {
        let mut session = DragSession::new();
        assert!(!session.is_active());
        session.begin(
            None,
            Vec::new(),
            DragSourceList::default(),
            point(10, 10),
            point(20, 20),
        );
        assert!(session.is_active());
        assert!(session.has_context());
        assert_eq!(session.mouse_down_point(), point(10, 10));
        assert_eq!(session.current_point(), point(20, 20));
        assert_eq!(session.action(), DropAction::Move);
        assert_eq!(session.static_scene_revision(), 2);
    }

    #[test]
    fn action_follows_modifiers_and_invalidates_scene() {
        let mut session = DragSession::new();
        session.begin(
            None,
            Vec::new(),
            DragSourceList::default(),
            point(0, 0),
            point(0, 0),
        );
        let before = session.static_scene_revision();
        assert!(!session.update_action_from_mods(0, DropAction::Move));
        assert_eq!(session.static_scene_revision(), before);
        assert!(
            session.update_action_from_mods(super::super::drop_model::MK_CONTROL, DropAction::Move)
        );
        assert_eq!(session.action(), DropAction::Copy);
        assert!(!session.is_move_action());
        assert!(session.static_scene_revision() > before);
    }

    #[test]
    fn target_point_uses_adjusted_anchor() {
        let mut session = DragSession::new();
        session.begin(
            None,
            Vec::new(),
            DragSourceList::default(),
            point(100, 100),
            point(100, 100),
        );
        session.adjust_for_group_origin_change(point(0, 0), point(50, -20));
        assert_eq!(session.mouse_down_point(), point(150, 80));
        assert_eq!(
            session.resolve_target_point(point(400, 300), point(160, 90)),
            point(410, 310)
        );
    }

    #[test]
    fn dragged_bounds_prefers_visual_snapshot() {
        let mut session = DragSession::new();
        session.begin(
            None,
            Vec::new(),
            DragSourceList::default(),
            point(10, 10),
            point(10, 10),
        );
        session.set_visual_item_bounds(vec![rect(0, 0, 50, 50)]);
        assert_eq!(
            session.resolve_dragged_bounds(0, rect(100, 100, 150, 150), point(30, 40)),
            rect(20, 30, 70, 80)
        );
        // An empty snapshot falls back to the model bounds.
        session.set_visual_item_bounds(vec![rect(0, 0, 0, 0)]);
        assert_eq!(
            session.resolve_dragged_bounds(0, rect(100, 100, 150, 150), point(30, 40)),
            rect(120, 130, 170, 180)
        );
        // A missing snapshot entry also falls back, shifted by the drag delta.
        assert_eq!(
            session.resolve_dragged_bounds(3, rect(0, 0, 10, 10), point(30, 40)),
            rect(20, 30, 30, 40)
        );
    }

    #[test]
    fn target_slot_goes_stale_after_invalidation() {
        let mut container = TestContainer {
            cache: SlotCache::new(),
        };
        let container_ptr = &mut container as *mut TestContainer as ContainerPtr;
        let mut slot = Slot::new(Some(container_ptr), rect(0, 0, 10, 10), 0);
        let slot_ptr = &mut slot as *mut Slot;
        let mut session = DragSession::new();
        session.begin(
            None,
            Vec::new(),
            DragSourceList::default(),
            point(0, 0),
            point(0, 0),
        );
        session.update_target(Some(container_ptr), Some(slot_ptr), HitRegion::Empty);
        assert_eq!(session.target_region(), HitRegion::Empty);
        assert_eq!(session.target_slot(), Some(slot_ptr));
        container.cache.invalidate();
        assert_eq!(session.target_region(), HitRegion::None);
        assert!(session.target_slot().is_none());
    }

    #[test]
    fn deactivate_keeps_context_until_end() {
        let mut session = DragSession::new();
        session.begin(
            None,
            Vec::new(),
            DragSourceList::default(),
            point(0, 0),
            point(0, 0),
        );
        session.deactivate_for_drop();
        assert!(!session.is_active());
        assert!(session.has_context());
        session.end();
        assert!(!session.has_context());
        assert_eq!(session.current_point(), point(0, 0));
        assert_eq!(session.action(), DropAction::Move);
    }

    #[test]
    fn detach_clears_runtime_pointers_only_when_active() {
        let mut container = TestContainer {
            cache: SlotCache::new(),
        };
        let container_ptr = &mut container as *mut TestContainer as ContainerPtr;
        let mut session = DragSession::new();
        session.begin(
            Some(container_ptr),
            Vec::new(),
            DragSourceList::default(),
            point(0, 0),
            point(1, 1),
        );
        session.detach_runtime_bindings();
        assert!(session.source().is_none());
        assert!(session.source_list().origin.is_none());
        assert_eq!(session.current_point(), point(1, 1));

        let mut idle = DragSession::new();
        idle.detach_runtime_bindings();
        assert!(!idle.is_active());
    }
}
