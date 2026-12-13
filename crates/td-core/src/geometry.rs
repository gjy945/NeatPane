//! Shared geometry primitives.

use serde::{Deserialize, Serialize};

/// A point in virtual-desktop coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    /// Creates a point.
    #[must_use]
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

/// A width/height pair in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

impl Size {
    /// Creates a size.
    #[must_use]
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }
}

/// Clamps a `u32` to the `i32` range in a const context.
const fn clamp_to_i32(value: u32) -> i32 {
    if value > i32::MAX as u32 {
        i32::MAX
    } else {
        value as i32
    }
}

/// A half-open rectangle in virtual-desktop coordinates.
///
/// `right` and `bottom` are exclusive, matching Win32 hit-testing convention.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    /// Creates a rectangle from edges.
    #[must_use]
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    /// Creates a rectangle from an origin and a size.
    #[must_use]
    pub const fn from_xywh(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self {
            left: x,
            top: y,
            right: x.saturating_add(clamp_to_i32(width)),
            bottom: y.saturating_add(clamp_to_i32(height)),
        }
    }

    /// Returns the width, saturating at zero.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.right.saturating_sub(self.left).max(0) as u32
    }

    /// Returns the height, saturating at zero.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.bottom.saturating_sub(self.top).max(0) as u32
    }

    /// Returns whether the rectangle has no area.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }

    /// Returns whether a point lies inside the half-open rectangle.
    #[must_use]
    pub fn contains(&self, point: Point) -> bool {
        point.x >= self.left && point.x < self.right && point.y >= self.top && point.y < self.bottom
    }

    /// Returns the center point.
    #[must_use]
    pub fn center(&self) -> Point {
        Point::new(
            self.left + (self.width() / 2) as i32,
            self.top + (self.height() / 2) as i32,
        )
    }

    /// Shrinks the rectangle by the given amounts on each axis.
    #[must_use]
    pub fn inset(&self, dx: i32, dy: i32) -> Self {
        Self {
            left: self.left.saturating_add(dx),
            top: self.top.saturating_add(dy),
            right: self.right.saturating_sub(dx),
            bottom: self.bottom.saturating_sub(dy),
        }
    }

    /// Returns the intersection of two rectangles, if any.
    #[must_use]
    pub fn intersect(&self, other: &Self) -> Option<Self> {
        let left = self.left.max(other.left);
        let top = self.top.max(other.top);
        let right = self.right.min(other.right);
        let bottom = self.bottom.min(other.bottom);
        (right > left && bottom > top).then_some(Self {
            left,
            top,
            right,
            bottom,
        })
    }
}

/// Effective dots per inch for a display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dpi {
    pub x: u32,
    pub y: u32,
}

impl Dpi {
    /// Creates a DPI pair.
    #[must_use]
    pub const fn new(x: u32, y: u32) -> Self {
        Self { x, y }
    }

    /// Horizontal scale relative to 96 DPI.
    #[must_use]
    pub fn scale_x(&self) -> f32 {
        self.x.max(1) as f32 / 96.0
    }

    /// Vertical scale relative to 96 DPI.
    #[must_use]
    pub fn scale_y(&self) -> f32 {
        self.y.max(1) as f32 / 96.0
    }

    /// Returns whether both axes are non-zero.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.x > 0 && self.y > 0
    }
}

impl Default for Dpi {
    fn default() -> Self {
        Self { x: 96, y: 96 }
    }
}

#[cfg(test)]
mod tests {
    use super::{Dpi, Point, Rect};

    #[test]
    fn rectangle_uses_half_open_edges() {
        let rect = Rect::from_xywh(10, 20, 100, 50);
        assert_eq!(rect, Rect::new(10, 20, 110, 70));
        assert!(rect.contains(Point::new(10, 20)));
        assert!(rect.contains(Point::new(109, 69)));
        assert!(!rect.contains(Point::new(110, 70)));
        assert_eq!(rect.width(), 100);
        assert_eq!(rect.height(), 50);
    }

    #[test]
    fn rectangle_intersection_and_inset() {
        let a = Rect::new(0, 0, 100, 100);
        let b = Rect::new(50, 50, 150, 150);
        assert_eq!(a.intersect(&b), Some(Rect::new(50, 50, 100, 100)));
        assert_eq!(a.inset(10, 20), Rect::new(10, 20, 90, 80));
        assert_eq!(a.center(), Point::new(50, 50));
    }

    #[test]
    fn dpi_scale_is_relative_to_96() {
        assert!((Dpi::new(144, 120).scale_x() - 1.5).abs() < f32::EPSILON);
        assert!((Dpi::new(144, 120).scale_y() - 1.25).abs() < f32::EPSILON);
        assert!(!Dpi::new(0, 96).is_valid());
    }
}
