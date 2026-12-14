//! Dock and floating-dock layout math.
//!
//! The renderer and settings UI share this model; it contains no platform code.
//! Items are laid out in a single centred row or column along a screen edge.

use serde::{Deserialize, Serialize};

use crate::geometry::{Point, Rect};

/// Screen edge a dock is attached to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockEdge {
    /// Left edge, items stacked vertically.
    Left,
    /// Right edge, items stacked vertically.
    Right,
    /// Top edge, items placed horizontally.
    Top,
    /// Bottom edge, items placed horizontally.
    Bottom,
}

impl DockEdge {
    /// Whether the dock runs vertically.
    #[must_use]
    pub const fn is_vertical(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}

/// One dock entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DockItem {
    /// Stable item identity.
    pub id: String,
    /// Display title.
    pub title: String,
    /// Whether the user pinned the item.
    pub pinned: bool,
    /// Whether the represented window/application is running.
    pub running: bool,
}

/// Icon geometry for a dock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DockMetrics {
    /// Icon edge length in pixels.
    pub icon_size: u32,
    /// Gap between icons.
    pub gap: u32,
    /// Padding from the screen edge.
    pub padding: u32,
    /// Attachment edge.
    pub edge: DockEdge,
}

impl Default for DockMetrics {
    fn default() -> Self {
        Self {
            icon_size: 48,
            gap: 8,
            padding: 12,
            edge: DockEdge::Bottom,
        }
    }
}

/// A placed dock entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockPlacement {
    /// Item identity.
    pub id: String,
    /// Icon rectangle in virtual-desktop pixels.
    pub bounds: Rect,
}

/// Items plus the metrics used to place them.
#[derive(Debug, Clone, Default)]
pub struct DockLayout {
    /// Dock entries in display order.
    pub items: Vec<DockItem>,
    /// Layout metrics.
    pub metrics: DockMetrics,
}

impl DockLayout {
    /// Creates a dock with the given items and metrics.
    #[must_use]
    pub fn new(items: Vec<DockItem>, metrics: DockMetrics) -> Self {
        Self { items, metrics }
    }

    /// Places every item centred along `area`'s chosen edge.
    ///
    /// Items that would overflow the area are still placed; callers can clip
    /// them or enable a scroll offset.
    #[must_use]
    pub fn placements(&self, area: Rect) -> Vec<DockPlacement> {
        let size = self.metrics.icon_size as i32;
        let gap = self.metrics.gap as i32;
        let padding = self.metrics.padding as i32;
        let count = self.items.len() as i32;
        let span = count * size + (count - 1).max(0) * gap;

        self.items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let offset = index as i32 * (size + gap);
                let (left, top) = if self.metrics.edge.is_vertical() {
                    let x = if self.metrics.edge == DockEdge::Left {
                        area.left + padding
                    } else {
                        area.left + area.width() as i32 - padding - size
                    };
                    let y = area.top + ((area.height() as i32 - span) / 2).max(0) + offset;
                    (x, y)
                } else {
                    let y = if self.metrics.edge == DockEdge::Bottom {
                        area.top + area.height() as i32 - padding - size
                    } else {
                        area.top + padding
                    };
                    let x = area.left + ((area.width() as i32 - span) / 2).max(0) + offset;
                    (x, y)
                };
                DockPlacement {
                    id: item.id.clone(),
                    bounds: Rect::from_xywh(
                        left,
                        top,
                        self.metrics.icon_size,
                        self.metrics.icon_size,
                    ),
                }
            })
            .collect()
    }

    /// Returns the item under `point`, if any.
    #[must_use]
    pub fn hit_test(&self, area: Rect, point: Point) -> Option<&DockItem> {
        let point = Point::new(point.x - area.left, point.y - area.top);
        self.placements(Rect::from_xywh(0, 0, area.width(), area.height()))
            .into_iter()
            .find(|placement| placement.bounds.contains(point))
            .and_then(|placement| self.items.iter().find(|item| item.id == placement.id))
    }

    /// Returns the icon rectangle enlarged by `scale` around its centre.
    #[must_use]
    pub fn magnified(placement: &DockPlacement, scale: f32) -> Rect {
        let scale = scale.clamp(1.0, 2.0);
        let width = (placement.bounds.width() as f32 * scale).round() as u32;
        let height = (placement.bounds.height() as f32 * scale).round() as u32;
        Rect::from_xywh(
            placement.bounds.left - (width as i32 - placement.bounds.width() as i32) / 2,
            placement.bounds.top - (height as i32 - placement.bounds.height() as i32) / 2,
            width,
            height,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{DockEdge, DockItem, DockLayout, DockMetrics};
    use crate::geometry::{Point, Rect};

    fn item(id: &str) -> DockItem {
        DockItem {
            id: id.into(),
            title: id.into(),
            pinned: true,
            running: false,
        }
    }

    fn layout(edge: DockEdge) -> DockLayout {
        DockLayout::new(
            vec![item("a"), item("b"), item("c")],
            DockMetrics {
                edge,
                ..DockMetrics::default()
            },
        )
    }

    #[test]
    fn bottom_dock_is_centred_and_hit_testable() {
        let dock = layout(DockEdge::Bottom);
        let area = Rect::from_xywh(0, 0, 800, 600);
        let placements = dock.placements(area);
        let width = 3 * 48 + 2 * 8;
        assert_eq!(placements[0].bounds.left, (800 - width) / 2);
        assert_eq!(placements[0].bounds.top, 600 - 12 - 48);

        let point = Point::new(placements[1].bounds.left + 4, placements[1].bounds.top + 4);
        assert_eq!(
            dock.hit_test(area, point).map(|item| item.id.as_str()),
            Some("b")
        );
    }

    #[test]
    fn right_dock_stacks_vertically() {
        let dock = layout(DockEdge::Right);
        let placements = dock.placements(Rect::from_xywh(0, 0, 400, 300));
        assert_eq!(placements[0].bounds.left, 400 - 12 - 48);
        assert_eq!(placements[1].bounds.top - placements[0].bounds.top, 56);
        assert_eq!(placements[0].bounds.top, (300 - 160) / 2);
    }

    #[test]
    fn magnification_stays_within_bounds() {
        let dock = layout(DockEdge::Bottom);
        let placement = dock.placements(Rect::from_xywh(0, 0, 400, 300)).remove(0);
        let enlarged = DockLayout::magnified(&placement, 9.0);
        assert_eq!(enlarged.width(), 96);
        assert_eq!(enlarged.height(), 96);
        assert_eq!(
            enlarged.left + enlarged.width() as i32 / 2,
            placement.bounds.left + placement.bounds.width() as i32 / 2
        );
    }
}
