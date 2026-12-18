//! Pure layout for the docked full-width Shell Bar.
//!
//! Left: brand/launcher entry. Center: active window short title (optional).
//! Right: telemetry micro-group with fixed-width value slots so changing
//! numbers never shift neighbors. All metrics are physical pixels derived
//! from DIPs at the monitor DPI.

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::System::WindowsProgramming::MulDiv;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopBarCellKind {
    Cpu,
    Memory,
    Gpu,
    Network,
    Volume,
    Battery,
    Ime,
    Clock,
}

impl TopBarCellKind {
    pub fn from_item(name: &str) -> Option<Self> {
        match name {
            "cpu" => Some(Self::Cpu),
            "memory" => Some(Self::Memory),
            "gpu" => Some(Self::Gpu),
            "network" => Some(Self::Network),
            "volume" => Some(Self::Volume),
            "battery" => Some(Self::Battery),
            "ime" => Some(Self::Ime),
            "clock" => Some(Self::Clock),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CellLayout {
    pub kind: TopBarCellKind,
    /// Hover/click area of the cell (inside bar bounds).
    pub rect: RECT,
    pub label_rect: RECT,
    pub value_rect: RECT,
    /// Secondary value slot (date text for the clock cell).
    pub sub_rect: RECT,
}

#[derive(Clone, Debug)]
pub struct TopBarLayout {
    /// Interactive brand/launcher entry hit rect.
    pub brand_rect: RECT,
    pub brand_mark_rect: RECT,
    pub brand_text_rect: RECT,
    /// Pinned application icon hit rects after the brand entry.
    pub pinned_rects: Vec<RECT>,
    /// Center active-window title area; `None` when too narrow or disabled.
    pub title_rect: Option<RECT>,
    pub cells: Vec<CellLayout>,
}

// DIP metrics (physical pixels = DIP * dpi / 96).
const EDGE_PAD_DIP: i32 = 10;
const BRAND_PAD_X_DIP: i32 = 8;
const MARK_SIZE_DIP: i32 = 15;
const MARK_GAP_DIP: i32 = 5;
const BRAND_TEXT_WIDTH_DIP: i32 = 58;
const CELL_PAD_X_DIP: i32 = 8;
const CELL_GAP_DIP: i32 = 2;
const CELL_VERTICAL_INSET_DIP: i32 = 3;
const LABEL_GAP_DIP: i32 = 4;
const CPU_CELL_W_DIP: i32 = 80;
const CPU_LABEL_W_DIP: i32 = 26;
const CPU_VALUE_W_DIP: i32 = 34;
const MEMORY_CELL_W_DIP: i32 = 104;
const MEMORY_LABEL_W_DIP: i32 = 28;
const MEMORY_VALUE_W_DIP: i32 = 56;
const GPU_CELL_W_DIP: i32 = 82;
const GPU_LABEL_W_DIP: i32 = 26;
const GPU_VALUE_W_DIP: i32 = 34;
const NETWORK_CELL_W_DIP: i32 = 136;
const NETWORK_LABEL_W_DIP: i32 = 24;
const NETWORK_VALUE_W_DIP: i32 = 92;
const VOLUME_CELL_W_DIP: i32 = 86;
const VOLUME_LABEL_W_DIP: i32 = 24;
const VOLUME_VALUE_W_DIP: i32 = 40;
const BATTERY_CELL_W_DIP: i32 = 84;
const BATTERY_LABEL_W_DIP: i32 = 24;
const BATTERY_VALUE_W_DIP: i32 = 36;
const IME_CELL_W_DIP: i32 = 72;
const IME_LABEL_W_DIP: i32 = 22;
const IME_VALUE_W_DIP: i32 = 30;
const CLOCK_CELL_W_DIP: i32 = 90;
const CLOCK_TIME_W_DIP: i32 = 38;
const CLOCK_DATE_W_DIP: i32 = 32;
const TITLE_SIDE_MARGIN_DIP: i32 = 20;
const TITLE_MIN_WIDTH_DIP: i32 = 120;
const PINNED_SIDE_GAP_DIP: i32 = 6;
const PINNED_ITEM_W_DIP: i32 = 28;
const PINNED_MAX_ITEMS: usize = 12;

fn px(value: i32, dpi: u32) -> i32 {
    // SAFETY: `MulDiv` has no pointer arguments.
    unsafe { MulDiv(value, dpi.max(96) as i32, 96) }.max(0)
}

fn rect_from(start: i32, end: i32, top: i32, bottom: i32) -> RECT {
    RECT {
        left: start,
        top,
        right: end.max(start),
        bottom,
    }
}

pub fn layout_top_bar(
    bar: RECT,
    dpi: u32,
    item_order: &[String],
    show_active_window: bool,
) -> TopBarLayout {
    layout_top_bar_with_apps(bar, dpi, item_order, show_active_window, 0)
}

pub fn layout_top_bar_with_apps(
    bar: RECT,
    dpi: u32,
    item_order: &[String],
    show_active_window: bool,
    pinned_count: usize,
) -> TopBarLayout {
    let height = bar.bottom - bar.top;
    let inset = px(CELL_VERTICAL_INSET_DIP, dpi);
    let content_top = bar.top + inset;
    let content_bottom = bar.bottom - inset;

    // Left brand/launcher entry.
    let edge_pad = px(EDGE_PAD_DIP, dpi);
    let brand_pad = px(BRAND_PAD_X_DIP, dpi);
    let mark_size = px(MARK_SIZE_DIP, dpi).max(8);
    let mark_left = bar.left + edge_pad + brand_pad;
    let mark_top = bar.top + (height - mark_size) / 2;
    let brand_mark_rect = rect_from(mark_left, mark_left + mark_size, mark_top, mark_top + mark_size);
    let brand_text_left = brand_mark_rect.right + px(MARK_GAP_DIP, dpi);
    let brand_text_width = px(BRAND_TEXT_WIDTH_DIP, dpi);
    let brand_text_rect = rect_from(
        brand_text_left,
        brand_text_left + brand_text_width,
        bar.top,
        bar.bottom,
    );
    let brand_rect = rect_from(
        bar.left + edge_pad,
        brand_text_rect.right + brand_pad,
        content_top,
        content_bottom,
    );

    // Right telemetry group, anchored to the right edge.
    let kinds: Vec<TopBarCellKind> = item_order
        .iter()
        .filter_map(|item| TopBarCellKind::from_item(item))
        .collect();
    let cell_width_dip = |kind: TopBarCellKind| -> i32 {
        match kind {
            TopBarCellKind::Cpu => CPU_CELL_W_DIP,
            TopBarCellKind::Memory => MEMORY_CELL_W_DIP,
            TopBarCellKind::Gpu => GPU_CELL_W_DIP,
            TopBarCellKind::Network => NETWORK_CELL_W_DIP,
            TopBarCellKind::Volume => VOLUME_CELL_W_DIP,
            TopBarCellKind::Battery => BATTERY_CELL_W_DIP,
            TopBarCellKind::Ime => IME_CELL_W_DIP,
            TopBarCellKind::Clock => CLOCK_CELL_W_DIP,
        }
    };
    let gaps_dip = CELL_GAP_DIP * (kinds.len() as i32 - 1).max(0);
    let total_width_dip =
        kinds.iter().map(|kind| cell_width_dip(*kind)).sum::<i32>() + gaps_dip;
    let mut cursor_x = bar.right - edge_pad - px(total_width_dip, dpi);
    let cell_pad = px(CELL_PAD_X_DIP, dpi);
    let label_gap = px(LABEL_GAP_DIP, dpi);
    let mut cells = Vec::with_capacity(kinds.len());
    for kind in kinds {
        let width = px(cell_width_dip(kind), dpi);
        let cell_rect = rect_from(cursor_x, cursor_x + width, content_top, content_bottom);
        let inner_left = cell_rect.left + cell_pad;
        let inner_right = cell_rect.right - cell_pad;
        let cell = match kind {
            TopBarCellKind::Cpu => {
                let label_right = inner_left + px(CPU_LABEL_W_DIP, dpi);
                let value_left = (inner_right - px(CPU_VALUE_W_DIP, dpi)).max(label_right + label_gap);
                CellLayout {
                    kind,
                    rect: cell_rect,
                    label_rect: rect_from(inner_left, label_right, content_top, content_bottom),
                    value_rect: rect_from(value_left, inner_right, content_top, content_bottom),
                    sub_rect: RECT::default(),
                }
            }
            TopBarCellKind::Memory => {
                let label_right = inner_left + px(MEMORY_LABEL_W_DIP, dpi);
                let value_left =
                    (inner_right - px(MEMORY_VALUE_W_DIP, dpi)).max(label_right + label_gap);
                CellLayout {
                    kind,
                    rect: cell_rect,
                    label_rect: rect_from(inner_left, label_right, content_top, content_bottom),
                    value_rect: rect_from(value_left, inner_right, content_top, content_bottom),
                    sub_rect: RECT::default(),
                }
            }
            TopBarCellKind::Gpu => {
                let label_right = inner_left + px(GPU_LABEL_W_DIP, dpi);
                let value_left =
                    (inner_right - px(GPU_VALUE_W_DIP, dpi)).max(label_right + label_gap);
                CellLayout {
                    kind,
                    rect: cell_rect,
                    label_rect: rect_from(inner_left, label_right, content_top, content_bottom),
                    value_rect: rect_from(value_left, inner_right, content_top, content_bottom),
                    sub_rect: RECT::default(),
                }
            }
            TopBarCellKind::Network => {
                let label_right = inner_left + px(NETWORK_LABEL_W_DIP, dpi);
                let value_left =
                    (inner_right - px(NETWORK_VALUE_W_DIP, dpi)).max(label_right + label_gap);
                CellLayout {
                    kind,
                    rect: cell_rect,
                    label_rect: rect_from(inner_left, label_right, content_top, content_bottom),
                    value_rect: rect_from(value_left, inner_right, content_top, content_bottom),
                    sub_rect: RECT::default(),
                }
            }
            TopBarCellKind::Volume => {
                let label_right = inner_left + px(VOLUME_LABEL_W_DIP, dpi);
                let value_left =
                    (inner_right - px(VOLUME_VALUE_W_DIP, dpi)).max(label_right + label_gap);
                CellLayout {
                    kind,
                    rect: cell_rect,
                    label_rect: rect_from(inner_left, label_right, content_top, content_bottom),
                    value_rect: rect_from(value_left, inner_right, content_top, content_bottom),
                    sub_rect: RECT::default(),
                }
            }
            TopBarCellKind::Battery => {
                let label_right = inner_left + px(BATTERY_LABEL_W_DIP, dpi);
                let value_left =
                    (inner_right - px(BATTERY_VALUE_W_DIP, dpi)).max(label_right + label_gap);
                CellLayout {
                    kind,
                    rect: cell_rect,
                    label_rect: rect_from(inner_left, label_right, content_top, content_bottom),
                    value_rect: rect_from(value_left, inner_right, content_top, content_bottom),
                    sub_rect: RECT::default(),
                }
            }
            TopBarCellKind::Ime => {
                let label_right = inner_left + px(IME_LABEL_W_DIP, dpi);
                let value_left =
                    (inner_right - px(IME_VALUE_W_DIP, dpi)).max(label_right + label_gap);
                CellLayout {
                    kind,
                    rect: cell_rect,
                    label_rect: rect_from(inner_left, label_right, content_top, content_bottom),
                    value_rect: rect_from(value_left, inner_right, content_top, content_bottom),
                    sub_rect: RECT::default(),
                }
            }
            TopBarCellKind::Clock => {
                let date_left = inner_right - px(CLOCK_DATE_W_DIP, dpi);
                let time_right = (date_left - label_gap).max(inner_left);
                CellLayout {
                    kind,
                    rect: cell_rect,
                    label_rect: RECT::default(),
                    value_rect: rect_from(inner_left, time_right, content_top, content_bottom),
                    sub_rect: rect_from(date_left, inner_right, content_top, content_bottom),
                }
            }
        };
        cells.push(cell);
        cursor_x = cell_rect.right + px(CELL_GAP_DIP, dpi);
    }
    let right_group_left = cells
        .first()
        .map(|cell| cell.rect.left)
        .unwrap_or(bar.right - edge_pad);

    // Pinned app strip after the brand entry, leaving room for the center
    // title when it is enabled.
    let pinned_limit = right_group_left
        - px(TITLE_SIDE_MARGIN_DIP, dpi)
        - if show_active_window {
            px(TITLE_MIN_WIDTH_DIP, dpi)
        } else {
            0
        };
    let mut pinned_rects = Vec::new();
    let mut pinned_x = brand_rect.right + px(PINNED_SIDE_GAP_DIP, dpi);
    for _ in 0..pinned_count.min(PINNED_MAX_ITEMS) {
        let rect = rect_from(
            pinned_x,
            pinned_x + px(PINNED_ITEM_W_DIP, dpi),
            content_top,
            content_bottom,
        );
        if rect.right > pinned_limit {
            break;
        }
        pinned_rects.push(rect);
        pinned_x = rect.right;
    }

    let title_left = pinned_rects
        .last()
        .map(|rect| rect.right + px(TITLE_SIDE_MARGIN_DIP / 2, dpi))
        .unwrap_or(brand_rect.right + px(TITLE_SIDE_MARGIN_DIP, dpi));
    let title_rect = if show_active_window {
        let left = title_left;
        let right = right_group_left - px(TITLE_SIDE_MARGIN_DIP, dpi);
        if right - left >= px(TITLE_MIN_WIDTH_DIP, dpi) {
            Some(rect_from(left, right, bar.top, bar.bottom))
        } else {
            None
        }
    } else {
        None
    };

    TopBarLayout {
        brand_rect,
        brand_mark_rect,
        brand_text_rect,
        pinned_rects,
        title_rect,
        cells,
    }
}

/// Returns true when the point lies on an interactive element (brand entry
/// or a telemetry cell). Blank/title areas stay click-through.
pub fn is_interactive_point(layout: &TopBarLayout, point: POINT) -> bool {
    let contains = |rect: &RECT| {
        point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom
    };
    contains(&layout.brand_rect)
        || layout.pinned_rects.iter().any(contains)
        || layout.cells.iter().any(|cell| contains(&cell.rect))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    fn bar(width: i32, dpi: u32) -> RECT {
        RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: px(36, dpi),
        }
    }

    #[test]
    fn segments_do_not_overlap_on_full_width_bar() {
        let bar_rect = bar(1920, 96);
        let layout = layout_top_bar(bar_rect, 96, &order(&["cpu", "memory", "clock"]), true);
        assert!(layout.brand_rect.left >= 0);
        assert!(layout.brand_rect.right < layout.title_rect.unwrap().left);
        assert_eq!(layout.cells.len(), 3);
        let title = layout.title_rect.unwrap();
        assert!(title.right < layout.cells[0].rect.left);
        for pair in layout.cells.windows(2) {
            assert!(pair[0].rect.right <= pair[1].rect.left);
        }
        let last = layout.cells.last().unwrap();
        assert!(last.rect.right <= bar_rect.right - 10);
    }

    #[test]
    fn value_slots_are_fixed_width_across_dpi() {
        let at96 = layout_top_bar(bar(1280, 96), 96, &order(&["cpu", "memory", "clock"]), true);
        assert_eq!(at96.cells[0].value_rect.right - at96.cells[0].value_rect.left, 34);
        assert_eq!(at96.cells[1].value_rect.right - at96.cells[1].value_rect.left, 56);
        assert_eq!(at96.cells[2].value_rect.right - at96.cells[2].value_rect.left, 38);
        assert_eq!(at96.cells[2].sub_rect.right - at96.cells[2].sub_rect.left, 32);
        let at144 = layout_top_bar(bar(1920, 144), 144, &order(&["cpu", "memory", "clock"]), true);
        assert_eq!(at144.cells[0].value_rect.right - at144.cells[0].value_rect.left, 51);
        assert_eq!(at144.cells[1].value_rect.right - at144.cells[1].value_rect.left, 84);
        assert_eq!(at144.cells[2].sub_rect.right - at144.cells[2].sub_rect.left, 48);
    }

    #[test]
    fn narrow_bar_drops_title_and_negative_monitor_coords_work() {
        let narrow = RECT {
            left: -360,
            top: 0,
            right: 0,
            bottom: 36,
        };
        let layout = layout_top_bar(narrow, 96, &order(&["cpu", "clock"]), true);
        assert!(layout.title_rect.is_none());
        assert!(layout.brand_rect.left >= -360);
        assert!(layout.cells.last().unwrap().rect.right <= 0);
    }

    #[test]
    fn hit_testing_only_marks_controls_interactive() {
        let layout = layout_top_bar(bar(1920, 96), 96, &order(&["cpu", "memory", "clock"]), true);
        let brand_center = POINT {
            x: (layout.brand_rect.left + layout.brand_rect.right) / 2,
            y: (layout.brand_rect.top + layout.brand_rect.bottom) / 2,
        };
        assert!(is_interactive_point(&layout, brand_center));
        let title = layout.title_rect.unwrap();
        let title_center = POINT {
            x: (title.left + title.right) / 2,
            y: (title.top + title.bottom) / 2,
        };
        assert!(!is_interactive_point(&layout, title_center));
        let cell = layout.cells[1].rect;
        assert!(is_interactive_point(
            &layout,
            POINT {
                x: (cell.left + cell.right) / 2,
                y: (cell.top + cell.bottom) / 2,
            }
        ));
    }
    #[test]
    fn network_and_volume_cells_have_stable_slots() {
        let layout = layout_top_bar(
            bar(1920, 96),
            96,
            &order(&["cpu", "memory", "network", "volume", "clock"]),
            true,
        );
        assert_eq!(layout.cells.len(), 5);
        assert_eq!(layout.cells[2].kind, TopBarCellKind::Network);
        assert_eq!(layout.cells[3].kind, TopBarCellKind::Volume);
        assert_eq!(
            layout.cells[2].value_rect.right - layout.cells[2].value_rect.left,
            92
        );
        assert_eq!(
            layout.cells[3].value_rect.right - layout.cells[3].value_rect.left,
            40
        );
        for pair in layout.cells.windows(2) {
            assert!(pair[0].rect.right <= pair[1].rect.left);
        }
    }

    #[test]
    fn pinned_strip_leaves_room_for_title_and_cells() {
        let layout = layout_top_bar_with_apps(
            bar(1920, 96),
            96,
            &order(&["cpu", "memory", "network", "volume", "clock"]),
            true,
            12,
        );
        assert!(!layout.pinned_rects.is_empty());
        assert!(layout.pinned_rects.len() <= 12);
        let first = layout.pinned_rects[0];
        assert!(first.left >= layout.brand_rect.right);
        for pair in layout.pinned_rects.windows(2) {
            assert!(pair[0].right <= pair[1].left);
        }
        let title = layout.title_rect.unwrap();
        assert!(title.left >= layout.pinned_rects.last().unwrap().right);
        assert!(title.right < layout.cells[0].rect.left);
        // Narrow bars drop pinned icons instead of overlapping the title.
        let narrow = layout_top_bar_with_apps(
            bar(520, 96),
            96,
            &order(&["cpu", "memory", "network", "volume", "clock"]),
            true,
            12,
        );
        assert!(narrow.pinned_rects.is_empty());
    }

    #[test]
    fn battery_and_ime_cells_have_stable_slots() {
        let layout = layout_top_bar(
            bar(1920, 96),
            96,
            &order(&["cpu", "memory", "network", "volume", "battery", "ime", "clock"]),
            true,
        );
        assert_eq!(layout.cells.len(), 7);
        assert_eq!(layout.cells[4].kind, TopBarCellKind::Battery);
        assert_eq!(layout.cells[5].kind, TopBarCellKind::Ime);
        assert_eq!(
            layout.cells[4].value_rect.right - layout.cells[4].value_rect.left,
            36
        );
        assert_eq!(
            layout.cells[5].value_rect.right - layout.cells[5].value_rect.left,
            30
        );
    }

}
