//! Port of legacy `src/core/container.h/.cpp`.
//!
//! `Container` owns a lazily built slot list; derived containers only define
//! `build_slots()`. `GridContainer` is the two-dimensional desktop grid,
//! `ListContainer` the one-dimensional widget list with its three render modes.

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;

use super::item::Item;
use super::slot::{HitRegion, Slot};
use super::slot_contract::SlotSurfaceKind;

/// Non-owning pointer to a container with a `'static` object lifetime.
pub type ContainerPtr = *mut (dyn Container + 'static);

/// Insertion indicator style.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarStyle {
    /// Vertical bar, used by the two-dimensional grid.
    VBar,
    /// Horizontal bar, used by the one-dimensional list.
    HBar,
}

/// Cached slot list and its generation counter.
#[derive(Default)]
pub struct SlotCache {
    slots: Vec<Slot>,
    valid: bool,
    generation: u64,
}

impl SlotCache {
    /// Fresh cache at generation 1, mirroring the legacy member defaults.
    #[must_use]
    pub fn new() -> Self {
        Self {
            slots: Vec::new(),
            valid: false,
            generation: 1,
        }
    }

    /// Marks the cache stale and bumps the generation.
    pub fn invalidate(&mut self) {
        self.valid = false;
        self.generation = self.generation.wrapping_add(1);
        if self.generation == 0 {
            self.generation = 1;
        }
    }

    /// Current generation; old slot pointers are invalid after it changes.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Whether the cache holds a built slot list.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.valid
    }

    /// Built slot list, without building it.
    #[must_use]
    pub fn slots(&self) -> &[Slot] {
        &self.slots
    }
}

/// Abstract base for every container.
pub trait Container {
    /// Container title, used for identification and diagnostics.
    fn title(&self) -> String;

    /// Slot surface kind from the centralized contract.
    fn slot_surface_kind(&self) -> SlotSurfaceKind;

    /// Embedded slot cache; every implementor owns one.
    fn slot_cache(&mut self) -> &mut SlotCache;

    /// Read-only view of the slot cache.
    fn slot_cache_ref(&self) -> &SlotCache;

    /// Builds the slot list; called when the cache is stale.
    fn build_slots(&mut self) -> Vec<Slot>;

    /// Handles items dropped into this container.
    fn on_items_dropped(
        &mut self,
        source_items: &[*mut dyn Item],
        origin: ContainerPtr,
        target_slot: *mut Slot,
        region: HitRegion,
        mods: i32,
    );

    /// Draws the container chrome layer.
    fn draw_chrome(&mut self, _context: &ID2D1DeviceContext, _mouse_pt: POINT) {}

    /// Draws every mounted item.
    fn draw_contents(&mut self, context: &ID2D1DeviceContext) {
        for slot in self.slots() {
            let Some(item) = slot.item() else {
                continue;
            };
            // SAFETY: items are owned by the desktop model and outlive slots.
            let selected = unsafe { (*item).is_selected() };
            // SAFETY: item pointers are non-owning but valid while the slot exists.
            unsafe { (*item).draw(context, slot.bounds(), if selected { 2 } else { 0 }) };
        }
    }

    /// Container bounds in screen pixels.
    fn bounds(&self) -> RECT;

    /// Insertion indicator style; grids override with [`BarStyle::VBar`].
    fn insertion_style(&self) -> BarStyle {
        BarStyle::HBar
    }

    /// Currently selected items; pointers stay valid until the next call.
    fn selected_items(&self) -> Vec<*mut dyn Item> {
        Vec::new()
    }

    /// Classifies a drag point, returning the hit slot and region.
    fn hit_test_drag(&mut self, pt: POINT) -> (*mut Slot, HitRegion) {
        let _ = self.slots();
        let cache = self.slot_cache();
        let base = cache.slots.as_mut_ptr();
        let len = cache.slots.len();
        for index in 0..len {
            // SAFETY: `index` is within the built slot list.
            let slot = unsafe { &*base.add(index) };
            let region = slot.hit_test(pt);
            if region != HitRegion::None {
                return (unsafe { base.add(index) }, region);
            }
        }
        let bounds = self.bounds();
        let inside = pt.x >= bounds.left
            && pt.x < bounds.right
            && pt.y >= bounds.top
            && pt.y < bounds.bottom;
        (
            std::ptr::null_mut(),
            if inside {
                HitRegion::Blocked
            } else {
                HitRegion::None
            },
        )
    }

    /// Localized drag hint for a target slot.
    fn drag_hint(
        &self,
        _slot: *mut Slot,
        _region: HitRegion,
        _source_items: &[*mut dyn Item],
        _origin: Option<ContainerPtr>,
        _mods: i32,
    ) -> String {
        String::new()
    }

    /// Draws the drop preview at the target slot.
    fn draw_drop_preview(
        &self,
        _context: &ID2D1DeviceContext,
        _slot: *mut Slot,
        _region: HitRegion,
    ) {
    }

    /// Whether the app must reload shell items after a drop.
    fn needs_shell_reload_after_drop(&self) -> bool {
        false
    }

    /// Builds the cache on first use and returns the stable slot slice.
    fn slots(&mut self) -> &[Slot] {
        if !self.slot_cache().is_valid() {
            let built = self.build_slots();
            let cache = self.slot_cache();
            cache.slots = built;
            cache.valid = true;
        }
        &self.slot_cache().slots
    }

    /// Invalidates the slot cache and bumps its generation.
    fn invalidate_slots(&mut self) {
        self.slot_cache().invalidate();
    }

    /// Current slot cache generation.
    fn slot_generation(&mut self) -> u64 {
        self.slot_cache().generation()
    }

    /// Current slot cache generation without building the cache.
    fn slot_generation_ref(&self) -> u64 {
        self.slot_cache_ref().generation()
    }
}

/// Two-dimensional grid container, used only by the desktop grid.
///
/// Implementors return [`BarStyle::VBar`] from [`Container::insertion_style`].
pub trait GridContainer: Container {}

/// Runtime rendering mode of a list container.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RenderMode {
    /// Fixed-size tiling.
    #[default]
    Fixed,
    /// Scrollable icon mode.
    ScrollingIcon,
    /// Scrollable row mode.
    ScrollingRow,
}

/// One-dimensional list container used by widgets.
pub trait ListContainer: Container + Sized + 'static {
    /// Current render mode.
    fn render_mode(&self) -> RenderMode {
        RenderMode::Fixed
    }

    /// Total number of slots.
    fn slot_count(&self) -> usize;

    /// Item height in pixels.
    fn item_height(&self) -> i32 {
        32
    }

    /// Item width in pixels.
    fn item_width(&self) -> i32 {
        92
    }

    /// Whether the list is a single column.
    fn single_column(&self) -> bool {
        false
    }

    /// Whether a trailing empty slot is appended for drops.
    fn include_trailing_empty_slot(&self) -> bool {
        false
    }

    /// Item mounted at `idx`, or null.
    fn slot_item(&self, _idx: usize) -> Option<*mut dyn Item> {
        None
    }

    /// Builds the row-major list layout; implementors return it from `build_slots`.
    fn build_list_slots(&mut self) -> Vec<Slot> {
        let mut slots = Vec::new();
        let count = self.slot_count();
        let trailing = self.include_trailing_empty_slot();
        if count == 0 && !trailing {
            return slots;
        }

        let bounds = self.bounds();
        let body_left = bounds.left + 4;
        let body_top = bounds.top + 4;
        let body_right = bounds.right - 4;
        let body_bottom = (bounds.top + 28).max(bounds.bottom - 26);
        let _ = body_bottom;
        let body_w = (body_right - body_left).max(1);

        let item_w = self.item_width();
        let item_h = self.item_height();
        let cols = if self.single_column() {
            1
        } else {
            (body_w / item_w).max(1)
        };

        let total = if trailing { count + 1 } else { count };
        for idx in 0..total {
            let col = (idx % cols as usize) as i32;
            let row = (idx / cols as usize) as i32;
            let cell = RECT {
                left: body_left + col * item_w,
                top: body_top + row * item_h,
                right: body_left + (col * item_w + item_w).min(body_right),
                bottom: body_top + row * item_h + item_h,
            };
            let parent: ContainerPtr = self;
            let mut slot = Slot::new(Some(parent), cell, idx);
            let item = self.slot_item(idx);
            if let Some(item) = item {
                // SAFETY: slot items are non-owning and owned by the widget model.
                unsafe { (*item).set_bounds(cell) };
            }
            slot.set_item(item);
            slots.push(slot);
        }
        slots
    }
}

#[cfg(test)]
mod tests {
    use super::{BarStyle, Container, ContainerPtr, ListContainer, RenderMode, SlotCache};
    use crate::core::slot::HitRegion;
    use crate::core::slot_contract::SlotSurfaceKind;
    use windows::Win32::Foundation::{POINT, RECT};

    struct TestList {
        cache: SlotCache,
        count: usize,
    }

    impl Container for TestList {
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
        fn build_slots(&mut self) -> Vec<crate::core::slot::Slot> {
            self.build_list_slots()
        }
        fn on_items_dropped(
            &mut self,
            _source_items: &[*mut dyn crate::core::item::Item],
            _origin: ContainerPtr,
            _target_slot: *mut crate::core::slot::Slot,
            _region: HitRegion,
            _mods: i32,
        ) {
        }
        fn bounds(&self) -> RECT {
            RECT {
                left: 0,
                top: 0,
                right: 300,
                bottom: 120,
            }
        }
    }

    impl ListContainer for TestList {
        fn slot_count(&self) -> usize {
            self.count
        }
        fn item_width(&self) -> i32 {
            100
        }
        fn item_height(&self) -> i32 {
            32
        }
    }

    #[test]
    fn cache_builds_lazily_and_reuses() {
        let mut list = TestList {
            cache: SlotCache::new(),
            count: 3,
        };
        assert!(!list.cache.is_valid());
        assert_eq!(list.slots().len(), 3);
        assert!(list.cache.is_valid());
        let generation = list.slot_generation();
        assert_eq!(generation, 1);
        list.invalidate_slots();
        assert_eq!(list.slot_generation(), 2);
        assert!(!list.cache.is_valid());
        assert_eq!(list.slots().len(), 3);
    }

    #[test]
    fn empty_list_without_trailing_slot_builds_nothing() {
        let mut list = TestList {
            cache: SlotCache::new(),
            count: 0,
        };
        assert!(list.slots().is_empty());
    }

    #[test]
    fn list_layout_is_row_major_and_clipped() {
        let mut list = TestList {
            cache: SlotCache::new(),
            count: 4,
        };
        let slots = list.slots();
        // Body is 4..296 wide, so two 100px columns fit.
        assert_eq!(slots.len(), 4);
        assert_eq!(slots[0].bounds().left, 4);
        assert_eq!(slots[0].bounds().top, 4);
        assert_eq!(slots[1].bounds().left, 104);
        assert_eq!(slots[2].bounds().top, 36);
        assert_eq!(slots[3].bounds().left, 104);
    }

    #[test]
    fn insertion_style_defaults_to_horizontal_bar() {
        let list = TestList {
            cache: SlotCache::new(),
            count: 1,
        };
        assert_eq!(list.insertion_style(), BarStyle::HBar);
        assert_eq!(list.render_mode(), RenderMode::Fixed);
    }

    #[test]
    fn hit_test_outside_bounds_returns_none() {
        let mut list = TestList {
            cache: SlotCache::new(),
            count: 1,
        };
        let (slot, region) = list.hit_test_drag(POINT { x: 500, y: 500 });
        assert!(slot.is_null());
        assert_eq!(region, HitRegion::None);
        let (slot, region) = list.hit_test_drag(POINT { x: 50, y: 10 });
        assert!(!slot.is_null());
        assert_eq!(region, HitRegion::Empty);
    }
}
