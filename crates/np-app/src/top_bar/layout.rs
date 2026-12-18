//! Pure capsule layout. All widths are fixed DIP slots so changing values
//! never shifts neighboring cells or the capsule itself.

use windows::Win32::Foundation::RECT;

use crate::top_bar::geometry::dip_to_px;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopBarCellKind {
    Cpu,
    Memory,
    Clock,
}

impl TopBarCellKind {
    pub fn from_item(name: &str) -> Option<Self> {
        match name {
            "cpu" => Some(Self::Cpu),
            "memory" => Some(Self::Memory),
            "clock" => Some(Self::Clock),
            _ => None,
        }
    }
}

/// One hoverable cell inside the capsule (physical client pixels).
#[derive(Clone, Copy, Debug)]
pub struct CellLayout {
    pub kind: TopBarCellKind,
    pub rect: RECT,
    pub label_rect: RECT,
    pub value_rect: RECT,
    /// Secondary value slot (date text for the clock cell).
    pub sub_rect: RECT,
}

#[derive(Clone, Debug)]
pub struct TopBarLayout {
    pub brand_mark_rect: RECT,
    pub brand_text_rect: RECT,
    pub cells: Vec<CellLayout>,
}

// Fixed DIP metrics.
const PADDING_X_DIP: i32 = 14;
const RIGHT_PAD_DIP: i32 = 10;
const MARK_SIZE_DIP: i32 = 16;
const MARK_GAP_DIP: i32 = 5;
const BRAND_TEXT_WIDTH_DIP: i32 = 60;
const CELL_PAD_X_DIP: i32 = 8;
const CELL_GAP_DIP: i32 = 4;
const LABEL_GAP_DIP: i32 = 4;
const CPU_CELL_W_DIP: i32 = 82;
const CPU_LABEL_W_DIP: i32 = 26;
const CPU_VALUE_W_DIP: i32 = 36;
const MEMORY_CELL_W_DIP: i32 = 104;
const MEMORY_LABEL_W_DIP: i32 = 28;
const MEMORY_VALUE_W_DIP: i32 = 56;
const CLOCK_CELL_W_DIP: i32 = 90;
const CLOCK_TIME_W_DIP: i32 = 36;
const CLOCK_DATE_W_DIP: i32 = 34;

fn px_range(start: i32, len: i32) -> (i32, i32) {
    (start, start + len)
}

pub fn layout_top_bar(capsule: RECT, dpi: u32, item_order: &[String]) -> TopBarLayout {
    let scale = |value: i32| {
        // SAFETY: `MulDiv` has no pointer arguments.
        let px = unsafe {
            windows::Win32::System::WindowsProgramming::MulDiv(value, dpi.max(96) as i32, 96)
        };
        px.max(0)
    };
    let height = capsule.bottom - capsule.top;
    let vertical_mid = capsule.top + height / 2;

    let mark_size = dip_to_px(MARK_SIZE_DIP, dpi);
    let mark_left = capsule.left + dip_to_px(PADDING_X_DIP, dpi);
    let brand_mark_rect = RECT {
        left: mark_left,
        top: vertical_mid - mark_size / 2,
        right: mark_left + mark_size,
        bottom: vertical_mid - mark_size / 2 + mark_size,
    };
    let brand_text_left = brand_mark_rect.right + dip_to_px(MARK_GAP_DIP, dpi);
    let brand_text_width = dip_to_px(BRAND_TEXT_WIDTH_DIP, dpi);
    let brand_text_rect = RECT {
        left: brand_text_left,
        top: capsule.top,
        right: brand_text_left + brand_text_width,
        bottom: capsule.bottom,
    };

    let kinds: Vec<TopBarCellKind> = item_order
        .iter()
        .filter_map(|item| TopBarCellKind::from_item(item))
        .collect();
    let cell_width = |kind: TopBarCellKind| -> i32 {
        match kind {
            TopBarCellKind::Cpu => CPU_CELL_W_DIP,
            TopBarCellKind::Memory => MEMORY_CELL_W_DIP,
            TopBarCellKind::Clock => CLOCK_CELL_W_DIP,
        }
    };
    let total_width_dip: i32 = kinds.iter().map(|kind| cell_width(*kind)).sum::<i32>()
        + CELL_GAP_DIP * (kinds.len() as i32 - 1).max(0);
    let mut cursor_x = capsule.right
        - dip_to_px(RIGHT_PAD_DIP, dpi)
        - dip_to_px(total_width_dip, dpi);
    let cell_pad = dip_to_px(CELL_PAD_X_DIP, dpi);
    let label_gap = dip_to_px(LABEL_GAP_DIP, dpi);
    let mut cells = Vec::with_capacity(kinds.len());
    for kind in kinds {
        let width = dip_to_px(cell_width(kind), dpi);
        let (left, right) = px_range(cursor_x, width);
        let rect = RECT {
            left,
            top: capsule.top + scale(3),
            right,
            bottom: capsule.bottom - scale(3),
        };
        let content_top = rect.top;
        let content_bottom = rect.bottom;
        let inner_left = left + cell_pad;
        let inner_right = right - cell_pad;
        let cell = match kind {
            TopBarCellKind::Cpu => {
                let label_right = inner_left + dip_to_px(CPU_LABEL_W_DIP, dpi);
                let value_left = inner_right - dip_to_px(CPU_VALUE_W_DIP, dpi);
                CellLayout {
                    kind,
                    rect,
                    label_rect: RECT {
                        left: inner_left,
                        top: content_top,
                        right: label_right,
                        bottom: content_bottom,
                    },
                    value_rect: RECT {
                        left: value_left.max(label_right + label_gap),
                        top: content_top,
                        right: inner_right,
                        bottom: content_bottom,
                    },
                    sub_rect: RECT::default(),
                }
            }
            TopBarCellKind::Memory => {
                let label_right = inner_left + dip_to_px(MEMORY_LABEL_W_DIP, dpi);
                let value_left = inner_right - dip_to_px(MEMORY_VALUE_W_DIP, dpi);
                CellLayout {
                    kind,
                    rect,
                    label_rect: RECT {
                        left: inner_left,
                        top: content_top,
                        right: label_right,
                        bottom: content_bottom,
                    },
                    value_rect: RECT {
                        left: value_left.max(label_right + label_gap),
                        top: content_top,
                        right: inner_right,
                        bottom: content_bottom,
                    },
                    sub_rect: RECT::default(),
                }
            }
            TopBarCellKind::Clock => {
                let date_left = inner_right - dip_to_px(CLOCK_DATE_W_DIP, dpi);
                let time_left = inner_left;
                let time_right = (date_left - label_gap).max(time_left);
                CellLayout {
                    kind,
                    rect,
                    label_rect: RECT::default(),
                    value_rect: RECT {
                        left: time_left,
                        top: content_top,
                        right: time_right,
                        bottom: content_bottom,
                    },
                    sub_rect: RECT {
                        left: date_left,
                        top: content_top,
                        right: inner_right,
                        bottom: content_bottom,
                    },
                }
            }
        };
        cells.push(cell);
        cursor_x = right + dip_to_px(CELL_GAP_DIP, dpi);
    }

    TopBarLayout {
        brand_mark_rect,
        brand_text_rect,
        cells,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn cells_do_not_overlap_brand_or_each_other() {
        let capsule = RECT {
            left: 60,
            top: 10,
            right: 520,
            bottom: 53,
        };
        let layout = layout_top_bar(capsule, 96, &order(&["cpu", "memory", "clock"]));
        assert_eq!(layout.cells.len(), 3);
        assert!(layout.brand_text_rect.right <= layout.cells[0].rect.left);
        for pair in layout.cells.windows(2) {
            assert!(pair[0].rect.right <= pair[1].rect.left);
        }
        assert!(layout.cells.last().unwrap().rect.right <= capsule.right);
        for cell in &layout.cells {
            assert!(cell.value_rect.left < cell.value_rect.right);
            assert!(cell.value_rect.right <= cell.rect.right);
        }
    }

    #[test]
    fn value_slots_are_fixed_width_across_dpi() {
        let capsule = RECT {
            left: 0,
            top: 0,
            right: 500,
            bottom: 43,
        };
        let at96 = layout_top_bar(capsule, 96, &order(&["cpu", "memory", "clock"]));
        let cpu_width = at96.cells[0].value_rect.right - at96.cells[0].value_rect.left;
        assert_eq!(cpu_width, 36);
        let mem_width = at96.cells[1].value_rect.right - at96.cells[1].value_rect.left;
        assert_eq!(mem_width, 56);
        let at144 = layout_top_bar(capsule, 144, &order(&["cpu", "memory", "clock"]));
        let cpu144 = at144.cells[0].value_rect.right - at144.cells[0].value_rect.left;
        assert_eq!(cpu144, 54);
    }

    #[test]
    fn item_order_changes_cell_order() {
        let capsule = RECT {
            left: 0,
            top: 0,
            right: 500,
            bottom: 43,
        };
        let layout = layout_top_bar(capsule, 96, &order(&["clock", "cpu"]));
        assert_eq!(layout.cells[0].kind, TopBarCellKind::Clock);
        assert_eq!(layout.cells[1].kind, TopBarCellKind::Cpu);
    }
}
