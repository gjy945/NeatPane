//! Port of legacy `src/core/slot.h/.cpp`.
//!
//! A slot is one cell of a container grid/list. It holds a non-owning pointer
//! to an [`Item`] and answers drag hit tests and drop indicators.

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;

use crate::constants;
use crate::l10n;

use super::container::{BarStyle, ContainerPtr};
use super::item::Item;

/// Logical area a drag point lands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HitRegion {
    /// Outside every valid area.
    #[default]
    None,
    /// Empty slot: move the dragged items here.
    Empty,
    /// Insert before the current slot (top/left half).
    SortBefore,
    /// Insert after the current slot (bottom/right half).
    SortAfter,
    /// Point is over the icon: hand the items to the slot owner.
    Handoff,
    /// Non-drop area inside the container; blocks pass-through.
    Blocked,
}

/// One position inside a container.
pub struct Slot {
    parent: Option<ContainerPtr>,
    bounds: RECT,
    index: usize,
    item: Option<*mut dyn Item>,
}

impl Slot {
    /// Creates an empty slot owned by `parent`.
    #[must_use]
    pub fn new(parent: Option<ContainerPtr>, bounds: RECT, index: usize) -> Self {
        debug_assert!(parent.is_some());
        Self {
            parent,
            bounds,
            index,
            item: None,
        }
    }

    /// Parent container, present for every slot a container built.
    #[must_use]
    pub fn parent(&self) -> Option<ContainerPtr> {
        self.parent
    }

    /// Slot rectangle in screen pixels.
    #[must_use]
    pub fn bounds(&self) -> RECT {
        self.bounds
    }

    /// Held item pointer, absent when the slot is empty.
    #[must_use]
    pub fn item(&self) -> Option<*mut dyn Item> {
        self.item
    }

    /// Replaces the held item pointer.
    pub fn set_item(&mut self, item: Option<*mut dyn Item>) {
        self.item = item;
    }

    /// Zero-based slot index in the parent container.
    #[must_use]
    pub fn index(&self) -> usize {
        self.index
    }

    /// Whether no item is mounted.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.item.is_none()
    }

    /// Icon rectangle used for hit testing and drop indicators.
    ///
    /// Compact slots (shorter than 50px) put a <=32px icon on the left;
    /// regular slots center the icon at the top and reserve text space.
    #[must_use]
    pub fn icon_rect(&self) -> RECT {
        let cell_w = self.bounds.right - self.bounds.left;
        let cell_h = self.bounds.bottom - self.bounds.top;
        if cell_h < 50 {
            let icon_sz = 32.min(cell_h - 4);
            return RECT {
                left: self.bounds.left + 4,
                top: self.bounds.top + (cell_h - icon_sz) / 2,
                right: self.bounds.left + 4 + icon_sz,
                bottom: self.bounds.top + (cell_h + icon_sz) / 2,
            };
        }
        let max_icon_w = 16.max(cell_w - 8);
        let max_icon_h = 16.max(cell_h - constants::TEXT_HEIGHT - 8);
        let icon_sz = max_icon_w.min(max_icon_h);
        let icon_x = self.bounds.left + (cell_w - icon_sz) / 2;
        let icon_y = self.bounds.top + 2;
        RECT {
            left: icon_x,
            top: icon_y,
            right: icon_x + icon_sz,
            bottom: icon_y + icon_sz,
        }
    }

    /// Classifies a drag point against this slot.
    #[must_use]
    pub fn hit_test(&self, pt: POINT) -> HitRegion {
        if !pt_in_rect(&self.bounds, pt) {
            return HitRegion::None;
        }
        if self.is_empty() {
            return HitRegion::Empty;
        }

        let icon = self.icon_rect();
        let handoff = RECT {
            left: icon.left - 4,
            top: icon.top - 2,
            right: icon.right + 4,
            bottom: icon.bottom + 4,
        };
        if pt_in_rect(&handoff, pt) {
            return HitRegion::Handoff;
        }

        let cell_w = self.bounds.right - self.bounds.left;
        let cell_h = self.bounds.bottom - self.bounds.top;
        let style = self.parent.map_or(BarStyle::HBar, |parent| {
            // SAFETY: the parent outlives every slot it built.
            unsafe { (*parent).insertion_style() }
        });
        if style == BarStyle::VBar {
            if pt.x < self.bounds.left + cell_w / 2 {
                HitRegion::SortBefore
            } else {
                HitRegion::SortAfter
            }
        } else if pt.y < self.bounds.top + cell_h / 2 {
            HitRegion::SortBefore
        } else {
            HitRegion::SortAfter
        }
    }

    /// Localized drag hint for a hit region.
    #[must_use]
    pub fn drop_hint(&self, region: HitRegion, _source_items: &[*mut dyn Item]) -> String {
        match region {
            HitRegion::Empty => l10n::tr("core.drag.move_to_slot"),
            HitRegion::SortBefore | HitRegion::SortAfter => l10n::tr("core.drag.reorder"),
            HitRegion::Handoff => match self.item {
                // SAFETY: item pointers are owned by the desktop model.
                Some(item) => l10n::tr_format("core.drag.handle", &[&unsafe { (*item).title() }]),
                None => l10n::tr("core.drag.handle_item"),
            },
            HitRegion::None | HitRegion::Blocked => String::new(),
        }
    }

    /// Delegates the drop to the parent container.
    pub fn execute_drop(
        &mut self,
        region: HitRegion,
        source_items: &[*mut dyn Item],
        origin: ContainerPtr,
        mods: i32,
    ) {
        if let Some(parent) = self.parent {
            // SAFETY: the parent outlives the slot and is not borrowed elsewhere.
            unsafe {
                (*parent).on_items_dropped(
                    source_items,
                    origin,
                    self as *mut Slot,
                    region,
                    mods,
                );
            }
        }
    }

    /// Draws the insertion indicator for the current hit region.
    pub fn draw_drop_indicator(
        &self,
        context: &ID2D1DeviceContext,
        region: HitRegion,
        item_pad: f32,
    ) {
        let Some(parent) = self.parent else {
            return;
        };
        if matches!(
            region,
            HitRegion::None | HitRegion::Handoff | HitRegion::Blocked
        ) {
            return;
        }

        // SAFETY: the parent outlives every slot it built.
        let style = unsafe { (*parent).insertion_style() };
        let line_width = 3.0_f32;
        let blue = D2D1_COLOR_F {
            r: 0.39,
            g: 0.66,
            b: 1.0,
            a: 0.92,
        };
        // SAFETY: plain D2D resource creation on the render target.
        // SAFETY: plain D2D resource creation on the render target.
        let Ok(brush) = (unsafe { context.CreateSolidColorBrush(&blue, None) }) else {
            return;
        };

        if region == HitRegion::Empty {
            let mut r = self.bounds;
            r.left += 4;
            r.top += 4;
            r.right -= 4;
            r.bottom -= 4;
            let rf = D2D_RECT_F {
                left: r.left as f32,
                top: r.top as f32,
                right: r.right as f32,
                bottom: r.bottom as f32,
            };
            let fill_color = D2D1_COLOR_F {
                r: 0.39,
                g: 0.66,
                b: 1.0,
                a: 0.10,
            };
            // SAFETY: plain D2D drawing on the render target.
            unsafe {
                if let Ok(fill_brush) = context.CreateSolidColorBrush(&fill_color, None) {
                    context.FillRectangle(&rf, &fill_brush);
                }
                context.DrawRectangle(&rf, &brush, 2.0, None);
            }
        } else if style == BarStyle::VBar {
            let x = if region == HitRegion::SortBefore {
                self.bounds.left as f32 - item_pad - line_width / 2.0
            } else {
                self.bounds.right as f32 + item_pad - line_width / 2.0
            };
            let rf = D2D_RECT_F {
                left: x,
                top: self.bounds.top as f32 + 2.0,
                right: x + line_width,
                bottom: self.bounds.bottom as f32 - 2.0,
            };
            // SAFETY: plain D2D drawing on the render target.
            unsafe {
                context.FillRectangle(&rf, &brush);
            };
        } else {
            let y = if region == HitRegion::SortBefore {
                self.bounds.top as f32 - item_pad - line_width / 2.0
            } else {
                self.bounds.bottom as f32 + item_pad - line_width / 2.0
            };
            let rf = D2D_RECT_F {
                left: self.bounds.left as f32 + 4.0,
                top: y,
                right: self.bounds.right as f32 - 4.0,
                bottom: y + line_width,
            };
            // SAFETY: plain D2D drawing on the render target.
            unsafe {
                context.FillRectangle(&rf, &brush);
            };
        }
    }
}

/// `PtInRect` semantics: left/top inclusive, right/bottom exclusive.
fn pt_in_rect(rect: &RECT, pt: POINT) -> bool {
    pt.x >= rect.left && pt.x < rect.right && pt.y >= rect.top && pt.y < rect.bottom
}

#[cfg(test)]
mod tests {
    use super::{pt_in_rect, HitRegion, Slot};
    use crate::core::container::{BarStyle, Container, ContainerPtr, SlotCache};
    use crate::core::item::Item;
    use crate::core::slot_contract::SlotSurfaceKind;
    use windows::Win32::Foundation::{POINT, RECT};

    struct TestParent {
        cache: SlotCache,
    }

    impl Container for TestParent {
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
            _source_items: &[*mut dyn Item],
            _origin: ContainerPtr,
            _target_slot: *mut Slot,
            _region: HitRegion,
            _mods: i32,
        ) {
        }
        fn bounds(&self) -> RECT {
            RECT::default()
        }
        fn insertion_style(&self) -> BarStyle {
            BarStyle::HBar
        }
    }

    fn test_parent() -> TestParent {
        TestParent {
            cache: SlotCache::new(),
        }
    }

    #[test]
    fn rect_edges_follow_win32() {
        let rect = RECT {
            left: 0,
            top: 0,
            right: 10,
            bottom: 10,
        };
        assert!(pt_in_rect(&rect, POINT { x: 0, y: 0 }));
        assert!(pt_in_rect(&rect, POINT { x: 9, y: 9 }));
        assert!(!pt_in_rect(&rect, POINT { x: 10, y: 5 }));
        assert!(!pt_in_rect(&rect, POINT { x: -1, y: 5 }));
    }

    #[test]
    fn compact_slot_icon_is_left_aligned() {
        let mut parent = test_parent();
        let slot = Slot::new(
            Some(&mut parent as *mut TestParent as ContainerPtr),
            RECT {
                left: 100,
                top: 100,
                right: 200,
                bottom: 140,
            },
            0,
        );
        let icon = slot.icon_rect();
        assert_eq!(icon.left, 104);
        assert_eq!(icon.right - icon.left, 32);
        assert_eq!(icon.top + (icon.bottom - icon.top) / 2, 120);
    }

    #[test]
    fn regular_slot_icon_reserves_text_height() {
        let mut parent = test_parent();
        let slot = Slot::new(
            Some(&mut parent as *mut TestParent as ContainerPtr),
            RECT {
                left: 0,
                top: 0,
                right: 92,
                bottom: 110,
            },
            0,
        );
        let icon = slot.icon_rect();
        assert_eq!(icon.top, 2);
        assert!(icon.right - icon.left <= 84);
        assert!(icon.bottom <= 110 - crate::constants::TEXT_HEIGHT - 4);
    }

    #[test]
    fn empty_slot_reports_empty_region() {
        let mut parent = test_parent();
        let slot = Slot::new(
            Some(&mut parent as *mut TestParent as ContainerPtr),
            RECT {
                left: 0,
                top: 0,
                right: 50,
                bottom: 50,
            },
            0,
        );
        assert_eq!(slot.hit_test(POINT { x: 10, y: 10 }), HitRegion::Empty);
        assert_eq!(slot.hit_test(POINT { x: 60, y: 10 }), HitRegion::None);
    }
}
