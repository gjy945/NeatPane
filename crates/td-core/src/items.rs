//! Desktop items and their placement on grid pages.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::geometry::{Point, Rect};
use crate::layout::{GridCell, GridOccupancy, GridSpan, Layout, PageId};

/// Stable identifier for a desktop item.
pub type ItemId = String;

/// The visual category of a desktop item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    /// A regular file.
    File,
    /// A directory.
    Folder,
    /// A `.lnk` or `.url` shortcut.
    Shortcut,
    /// A virtual shell item such as This PC or the Recycle Bin.
    Other,
}

/// One item shown on the desktop.
///
/// `source` is an opaque locator chosen by the shell layer: a filesystem path
/// for real files and folders, or a shell namespace identifier for virtual
/// items. The domain model never interprets it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopItem {
    /// Stable identity, unique within one enumeration.
    pub id: ItemId,
    /// Display label shown under the icon.
    pub name: String,
    /// Opaque shell locator.
    pub source: String,
    /// Visual category.
    pub kind: ItemKind,
}

impl DesktopItem {
    /// Creates an item.
    #[must_use]
    pub fn new(
        id: impl Into<ItemId>,
        name: impl Into<String>,
        source: impl Into<String>,
        kind: ItemKind,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            source: source.into(),
            kind,
        }
    }
}

/// An item assigned to a grid cell on a page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlacedItem {
    /// The item.
    pub item: DesktopItem,
    /// Page that holds the item.
    pub page_id: PageId,
    /// Top-left cell of the item.
    pub cell: GridCell,
}

impl PlacedItem {
    /// Returns the pixel rectangle of the item on its page.
    #[must_use]
    pub fn rect(&self, layout: &Layout) -> Option<Rect> {
        layout.span_rect(&self.page_id, self.cell, GridSpan::default())
    }
}

/// The result of assigning items to page grids.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemPlacement {
    /// Items that found a free cell, in input order.
    pub placements: Vec<PlacedItem>,
    /// Items that did not fit on any supplied page.
    pub unplaced: Vec<DesktopItem>,
}

impl ItemPlacement {
    /// Assigns items to the first free cell, filling pages in the given order.
    ///
    /// The scan starts at the current page and never returns to a full page, so
    /// placement is a single pass over the item list.
    #[must_use]
    pub fn auto_place(items: &[DesktopItem], layout: &Layout, pages: &[PageId]) -> Self {
        let span = GridSpan::default();
        let mut occupancy: BTreeMap<PageId, GridOccupancy> = BTreeMap::new();
        let mut placements = Vec::with_capacity(items.len());
        let mut unplaced = Vec::new();
        let mut page_index = 0;

        for item in items {
            let mut placed = None;
            while page_index < pages.len() {
                let page_id = &pages[page_index];
                if !layout.pages.contains_key(page_id) {
                    page_index += 1;
                    continue;
                }

                let occupied = occupancy.entry(page_id.clone()).or_default();
                if let Some(cell) = layout.find_free_cell(page_id, span, occupied, None) {
                    occupied.mark(cell, span);
                    placed = Some((page_id.clone(), cell));
                    break;
                }
                page_index += 1;
            }

            match placed {
                Some((page_id, cell)) => placements.push(PlacedItem {
                    item: item.clone(),
                    page_id,
                    cell,
                }),
                None => unplaced.push(item.clone()),
            }
        }

        Self {
            placements,
            unplaced,
        }
    }

    /// Returns the item whose cell contains `point`.
    #[must_use]
    pub fn hit_test<'a>(&'a self, layout: &Layout, point: Point) -> Option<&'a PlacedItem> {
        self.placements
            .iter()
            .find(|placed| placed.rect(layout).is_some_and(|rect| rect.contains(point)))
    }

    /// Number of placed items.
    #[must_use]
    pub fn len(&self) -> usize {
        self.placements.len()
    }

    /// Returns whether no item was placed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.placements.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::{DesktopItem, ItemKind, ItemPlacement};
    use crate::geometry::{Dpi, Point, Rect};
    use crate::layout::{GridCell, GridMetrics, Layout, Monitor, PageId};

    fn metrics() -> GridMetrics {
        GridMetrics {
            columns: 4,
            rows: 3,
            cell_width: 100,
            cell_height: 100,
            gap_x: 10,
            gap_y: 10,
            margin_x: 10,
            margin_y: 10,
        }
    }

    fn layout_with_pages() -> (Layout, Vec<PageId>) {
        let mut layout = Layout::new();
        layout.sync_monitors(&[
            Monitor {
                id: "m1".into(),
                bounds: Rect::from_xywh(0, 0, 1920, 1080),
                work_area: Rect::from_xywh(0, 0, 1920, 1040),
                dpi: Dpi::default(),
                is_primary: true,
            },
            Monitor {
                id: "m2".into(),
                bounds: Rect::from_xywh(1920, 0, 1920, 1080),
                work_area: Rect::from_xywh(1920, 0, 1920, 1040),
                dpi: Dpi::default(),
                is_primary: false,
            },
        ]);
        layout
            .ensure_page_for_monitor("m1", "p1", metrics())
            .expect("p1");
        layout
            .ensure_page_for_monitor("m2", "p2", metrics())
            .expect("p2");
        (layout, vec!["p1".into(), "p2".into()])
    }

    fn items(count: usize) -> Vec<DesktopItem> {
        (0..count)
            .map(|index| {
                DesktopItem::new(
                    format!("item-{index}"),
                    format!("Item {index}"),
                    format!("C:/Desktop/item-{index}.txt"),
                    ItemKind::File,
                )
            })
            .collect()
    }

    #[test]
    fn auto_place_fills_a_page_then_overflows() {
        let (layout, pages) = layout_with_pages();
        let placement = ItemPlacement::auto_place(&items(13), &layout, &pages);

        assert_eq!(placement.len(), 13);
        assert!(placement.unplaced.is_empty());
        assert_eq!(placement.placements[11].page_id, "p1");
        assert_eq!(placement.placements[11].cell, GridCell::new(3, 2));
        assert_eq!(placement.placements[12].page_id, "p2");
        assert_eq!(placement.placements[12].cell, GridCell::new(0, 0));
    }

    #[test]
    fn auto_place_preserves_input_order() {
        let (layout, pages) = layout_with_pages();
        let placement = ItemPlacement::auto_place(&items(5), &layout, &pages);
        let ids: Vec<&str> = placement
            .placements
            .iter()
            .map(|placed| placed.item.id.as_str())
            .collect();
        assert_eq!(ids, ["item-0", "item-1", "item-2", "item-3", "item-4"]);
    }

    #[test]
    fn unplaced_items_are_reported_when_pages_run_out() {
        let (layout, _) = layout_with_pages();
        let placement = ItemPlacement::auto_place(&items(2), &layout, &[]);
        assert!(placement.is_empty());
        assert_eq!(placement.unplaced.len(), 2);
    }

    #[test]
    fn unknown_pages_are_skipped() {
        let (layout, _) = layout_with_pages();
        let pages = vec!["missing".into(), "p1".into()];
        let placement = ItemPlacement::auto_place(&items(1), &layout, &pages);
        assert_eq!(placement.placements[0].page_id, "p1");
    }

    #[test]
    fn hit_test_uses_cell_rectangles() {
        let (layout, pages) = layout_with_pages();
        let placement = ItemPlacement::auto_place(&items(2), &layout, &pages);

        assert_eq!(
            placement
                .hit_test(&layout, Point::new(30, 30))
                .map(|placed| placed.item.id.as_str()),
            Some("item-0")
        );
        assert_eq!(
            placement
                .hit_test(&layout, Point::new(140, 30))
                .map(|placed| placed.item.id.as_str()),
            Some("item-1")
        );
        // The gap between the two cells.
        assert!(placement.hit_test(&layout, Point::new(115, 30)).is_none());
        // Outside the grid margins.
        assert!(placement.hit_test(&layout, Point::new(5, 5)).is_none());
    }
}
