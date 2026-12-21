//! Port of the legacy `src/widget_spacing_rules.h`.

pub const MINIMUM_SCALE: f32 = 0.50;
pub const MAXIMUM_SCALE: f32 = 2.00;
pub const MAXIMUM_COMPONENT_SCALE: f32 = 8.00;

fn positive_cell_scale(cell_scale: f32) -> f32 {
    cell_scale.max(0.1)
}

/// Maximum component spacing scale that fits inside a frame.
#[must_use]
pub fn maximum_component_scale_for_frame(
    frame_width: i32,
    frame_height: i32,
    cell_scale: f32,
) -> f32 {
    let scale = positive_cell_scale(cell_scale);
    let max_inset = ((frame_width.max(1) - 1) / 4)
        .min((frame_height.max(1) - 1) / 4)
        .max(1);
    (max_inset as f32 / (4.0 * scale)).clamp(MINIMUM_SCALE, MAXIMUM_COMPONENT_SCALE)
}

/// Maximum component spacing scale derived from one page cell.
#[must_use]
pub fn maximum_component_scale_for_page(
    cell_width: i32,
    cell_height: i32,
    grid_gap_x: i32,
    grid_gap_y: i32,
    cell_scale: f32,
) -> f32 {
    let scale = positive_cell_scale(cell_scale);
    let margin_x = (2.0 * scale).round() as i32;
    let margin_y = (2.0 * scale).round() as i32;
    let x_padding = margin_x.max(1).max(grid_gap_x / 2) * 2;
    let y_padding = margin_y.max(1).max(grid_gap_y / 2) * 2;
    maximum_component_scale_for_frame(
        cell_width.max(1) + x_padding,
        cell_height.max(1) + y_padding,
        cell_scale,
    )
}

/// Clamps a component spacing scale to the allowed range.
#[must_use]
pub fn clamp_component_scale(component_spacing_scale: f32, maximum_scale: f32) -> f32 {
    component_spacing_scale.clamp(
        MINIMUM_SCALE,
        maximum_scale.clamp(MINIMUM_SCALE, MAXIMUM_COMPONENT_SCALE),
    )
}

/// Returns the rounded inset for the component spacing scale.
#[must_use]
pub fn scaled_component_inset(cell_scale: f32, component_spacing_scale: f32) -> i32 {
    ((4.0 * positive_cell_scale(cell_scale))
        * component_spacing_scale.clamp(MINIMUM_SCALE, MAXIMUM_COMPONENT_SCALE))
    .round()
    .max(1.0) as i32
}

/// Distributes the component inset delta across collection row gaps.
#[must_use]
pub fn collection_row_offset_for_component_spacing(
    row_index: i32,
    row_count: i32,
    grid_gap_y: i32,
    cell_scale: f32,
    component_spacing_scale: f32,
) -> i32 {
    let rows = row_count.max(1);
    let row = row_index.clamp(0, rows - 1);
    if row == 0 || rows == 1 {
        return 0;
    }

    let baseline_inset = scaled_component_inset(cell_scale, 1.0);
    let current_inset = scaled_component_inset(cell_scale, component_spacing_scale);
    let gap_count = rows - 1;
    let minimum_total_offset = -grid_gap_y.max(0) * gap_count;
    let total_offset = minimum_total_offset.max(2 * (baseline_inset - current_inset));
    (row as f32 * total_offset as f32 / gap_count as f32).round() as i32
}

/// Maximum component spacing scale for a collection with `row_count` rows.
#[must_use]
pub fn maximum_component_scale_for_collection_rows(
    row_count: i32,
    grid_gap_y: i32,
    cell_scale: f32,
) -> f32 {
    let scale = positive_cell_scale(cell_scale);
    let gap_count = (row_count - 1).max(0);
    let baseline_inset = scaled_component_inset(scale, 1.0);
    let max_inset = baseline_inset + grid_gap_y.max(0) * gap_count / 2;
    (max_inset as f32 / (4.0 * scale))
        .max(1.0)
        .clamp(MINIMUM_SCALE, MAXIMUM_COMPONENT_SCALE)
}

/// Returns the effective component edge gap for a page margin.
#[must_use]
pub fn effective_component_edge_gap(
    page_margin: i32,
    grid_gap: i32,
    cell_scale: f32,
    component_spacing_scale: f32,
) -> i32 {
    let minimum_half_gap = ((2.0 * positive_cell_scale(cell_scale)).round() as i32).max(1);
    let absorbed_half_gap = minimum_half_gap.max(grid_gap / 2);
    (page_margin - absorbed_half_gap + scaled_component_inset(cell_scale, component_spacing_scale))
        .max(0)
}

#[cfg(test)]
mod tests {
    use super::{
        clamp_component_scale, collection_row_offset_for_component_spacing,
        effective_component_edge_gap, maximum_component_scale_for_collection_rows,
        maximum_component_scale_for_frame, maximum_component_scale_for_page,
        scaled_component_inset,
    };

    #[test]
    fn frame_scale_shrinks_with_the_cell_scale() {
        assert_eq!(maximum_component_scale_for_frame(100, 100, 1.0), 6.0);
        assert_eq!(maximum_component_scale_for_frame(100, 100, 2.0), 3.0);
        assert_eq!(maximum_component_scale_for_frame(4, 4, 1.0), 0.5);
        assert_eq!(maximum_component_scale_for_frame(1000, 1000, 0.1), 8.0);
    }

    #[test]
    fn page_scale_adds_grid_gap_padding() {
        let page = maximum_component_scale_for_page(100, 100, 20, 20, 1.0);
        // padding = max(max(1, 2), 10) * 2 = 20 -> frame 120 -> inset 29 -> 7.25
        assert!((page - 29.0 / 4.0).abs() < 1e-6);
    }

    #[test]
    fn clamp_and_inset_match_legacy_math() {
        assert_eq!(clamp_component_scale(3.0, 2.0), 2.0);
        assert_eq!(clamp_component_scale(0.1, 8.0), 0.5);
        assert_eq!(clamp_component_scale(4.0, 20.0), 4.0);
        assert_eq!(scaled_component_inset(1.0, 1.0), 4);
        assert_eq!(scaled_component_inset(0.0, 8.0), 3);
    }

    #[test]
    fn collection_row_offsets_spread_symmetrically() {
        assert_eq!(
            collection_row_offset_for_component_spacing(0, 4, 8, 1.0, 2.0),
            0
        );
        // baseline 4, current 8 -> total -8 -> rows 1,2,3 -> -3, -5, -8
        assert_eq!(
            collection_row_offset_for_component_spacing(3, 4, 8, 1.0, 2.0),
            -8
        );
        assert_eq!(
            collection_row_offset_for_component_spacing(1, 4, 8, 1.0, 2.0),
            -3
        );
        assert_eq!(
            collection_row_offset_for_component_spacing(2, 1, 8, 1.0, 2.0),
            0
        );
    }

    #[test]
    fn collection_row_scale_and_edge_gap() {
        assert_eq!(
            maximum_component_scale_for_collection_rows(4, 8, 1.0),
            16.0f32 / 4.0
        );
        assert_eq!(maximum_component_scale_for_collection_rows(1, 8, 1.0), 1.0);
        assert_eq!(effective_component_edge_gap(20, 10, 1.0, 1.0), 19);
        assert_eq!(effective_component_edge_gap(0, 10, 1.0, 1.0), 0);
    }
}
