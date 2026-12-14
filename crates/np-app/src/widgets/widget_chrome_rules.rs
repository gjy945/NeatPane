//! Port of the legacy `src/widgets/widget_chrome_rules.h`.

/// Returns the horizontal inset that keeps bottom-bar glyphs inside the
/// rounded widget outline.
#[must_use]
pub fn bottom_bar_side_inset(
    corner_radius: i32,
    bar_height: i32,
    minimum_inset: i32,
    bottom_gap: i32,
) -> i32 {
    let radius = corner_radius.max(0);
    let height = bar_height.max(1);
    let base_inset = minimum_inset.max(0);
    let gap = bottom_gap.max(0);

    // The lowest point of a glyph whose height is 2/3 of the bar height is
    // bottomGap + barHeight/6 above the bottom edge.
    let clearance = f64::from(gap) + f64::from(height) / 6.0;
    let corner_offset = (f64::from(radius) - clearance).max(0.0);
    if corner_offset <= 0.0 || radius == 0 {
        return base_inset;
    }

    let squared_inside =
        (f64::from(radius) * f64::from(radius) - corner_offset * corner_offset).max(0.0);
    let rounded_inset = (f64::from(radius) - squared_inside.sqrt()).ceil() as i32;
    base_inset.max(rounded_inset)
}

#[cfg(test)]
mod tests {
    use super::bottom_bar_side_inset;

    #[test]
    fn small_radius_uses_the_minimum_inset() {
        assert_eq!(bottom_bar_side_inset(12, 24, 6, 4), 6);
        assert_eq!(bottom_bar_side_inset(0, 24, 6, 4), 6);
    }

    #[test]
    fn large_radius_pushes_content_inward() {
        // clearance = 4 + 4 = 8, offset = 24 - 8 = 16, sqrt(576 - 256) = 17.888
        // inset = ceil(24 - 17.888) = 7
        assert_eq!(bottom_bar_side_inset(24, 24, 4, 4), 7);
        assert_eq!(bottom_bar_side_inset(48, 24, 4, 4), 22);
    }

    #[test]
    fn negative_inputs_are_clamped() {
        assert_eq!(bottom_bar_side_inset(-5, 0, -3, -2), 0);
    }
}
