//! Port of the legacy `src/item_layout_rules.h`.

/// Whether a widget is re-placed when the desktop grid size changes.
///
/// Grouped widgets are laid out by their host and dock-exclusive widgets use
/// the dock pseudo page, so neither belongs to the desktop grid.
#[must_use]
pub const fn should_relayout_desktop_widget(grouped: bool, dock_exclusive: bool) -> bool {
    !grouped && !dock_exclusive
}

/// Rounds a positive float, returning zero for non-positive input.
#[must_use]
pub const fn round_positive(value: f32) -> i32 {
    if value <= 0.0 {
        0
    } else {
        (value + 0.5) as i32
    }
}

/// Gap between the icon and the title at `layout_scale`.
#[must_use]
pub const fn title_gap(layout_scale: f32) -> i32 {
    let scaled = round_positive(4.0 * layout_scale);
    if scaled < 1 {
        1
    } else {
        scaled
    }
}

/// Height reserved for two title lines plus one antialiasing pixel.
#[must_use]
pub const fn collapsed_text_height(line_height: f32) -> i32 {
    if line_height <= 0.0 {
        return 1;
    }
    let two_lines = line_height * 2.0;
    let truncated = two_lines as i32;
    let rounded_up = truncated + if two_lines > truncated as f32 { 1 } else { 0 };
    let with_margin = rounded_up + 1;
    if with_margin < 1 {
        1
    } else {
        with_margin
    }
}

/// One laid-out text line, as returned by DirectWrite.
pub trait LineMetric {
    /// Length in UTF-16 units.
    fn length(&self) -> usize;
    /// Length of the trailing newline, if any.
    fn newline_length(&self) -> usize;
}

/// Truncates the visible text to `max_lines` visual lines.
#[must_use]
pub fn visible_text_length_for_line_limit<L: LineMetric>(
    lines: &[L],
    max_lines: usize,
    text_length: usize,
) -> usize {
    if max_lines == 0 {
        return 0;
    }
    if lines.len() <= max_lines {
        return text_length;
    }
    let visible_lines = lines.len().min(max_lines);
    let visible_length: usize = lines[..visible_lines].iter().map(LineMetric::length).sum();
    let trailing_newline = lines[visible_lines - 1].newline_length();
    visible_length
        .saturating_sub(trailing_newline)
        .min(text_length)
}

const fn non_negative(value: i32) -> i32 {
    if value < 0 {
        0
    } else {
        value
    }
}

/// Height available for the icon after reserving insets and the title.
#[must_use]
pub const fn available_icon_height(
    cell_height: i32,
    top_inset: i32,
    title_gap: i32,
    text_height: i32,
) -> i32 {
    let value = cell_height - non_negative(top_inset) - non_negative(title_gap)
        - non_negative(text_height);
    if value < 1 {
        1
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::{available_icon_height, collapsed_text_height, title_gap};

    #[test]
    fn title_metrics_match_the_legacy_math() {
        assert_eq!(title_gap(0.0), 1);
        assert_eq!(title_gap(1.0), 4);
        assert_eq!(collapsed_text_height(17.5), 36);
        assert_eq!(available_icon_height(116, 2, 4, 28), 82);
    }
}
