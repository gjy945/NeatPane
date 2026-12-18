//! Pure calendar math and popup layout for the Shell Bar clock flyout.

use windows::Win32::Foundation::RECT;
use windows::Win32::System::WindowsProgramming::MulDiv;

pub const CALENDAR_WIDTH_DIP: i32 = 304;
pub const CALENDAR_HEIGHT_DIP: i32 = 296;

pub fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// Day-of-week (0 = Sunday .. 6 = Saturday) using Sakamoto's algorithm.
fn day_of_week(year: i32, month: u32, day: u32) -> u32 {
    const T: [u32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if month < 3 { year - 1 } else { year };
    let m = month as usize;
    ((y + y / 4 - y / 100 + y / 400 + T[(m - 1).min(11)] as i32 + day as i32) % 7) as u32
}

/// Monday-first weekday column (0 = Monday .. 6 = Sunday).
pub fn first_weekday_monday(year: i32, month: u32) -> u32 {
    (day_of_week(year, month, 1) + 6) % 7
}

pub fn prev_month(year: i32, month: u32) -> (i32, u32) {
    if month <= 1 {
        (year - 1, 12)
    } else {
        (year, month - 1)
    }
}

pub fn next_month(year: i32, month: u32) -> (i32, u32) {
    if month >= 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    }
}

/// Six weeks of cells (Monday first); `None` pads the leading/trailing days.
pub fn month_cells(year: i32, month: u32) -> [Option<u32>; 42] {
    let mut cells = [None; 42];
    let lead = first_weekday_monday(year, month) as usize;
    let days = days_in_month(year, month);
    for day in 1..=days {
        let index = lead + (day - 1) as usize;
        if index < 42 {
            cells[index] = Some(day);
        }
    }
    cells
}

pub fn month_title(year: i32, month: u32) -> String {
    let suffix = match month {
        1 => "January",
        2 => "February",
        3 => "March",
        4 => "April",
        5 => "May",
        6 => "June",
        7 => "July",
        8 => "August",
        9 => "September",
        10 => "October",
        11 => "November",
        _ => "December",
    };
    format!("{suffix} {year}")
}

pub const WEEKDAY_LABELS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

fn px(value: i32, dpi: u32) -> i32 {
    // SAFETY: MulDiv has no pointer arguments.
    unsafe { MulDiv(value, dpi.max(96) as i32, 96) }.max(1)
}

#[derive(Clone, Debug)]
pub struct CalendarLayout {
    pub header_rect: RECT,
    pub title_rect: RECT,
    pub prev_rect: RECT,
    pub next_rect: RECT,
    pub weekday_rects: [RECT; 7],
    pub cells: [RECT; 42],
}

/// Computes physical-pixel rects for a popup of `width` x `height`.
pub fn layout_calendar(width: i32, height: i32, dpi: u32) -> CalendarLayout {
    let pad = px(14, dpi);
    let header_h = px(30, dpi);
    let weekday_h = px(20, dpi);
    let gap = px(4, dpi);
    let arrow = px(26, dpi);
    let header_rect = RECT {
        left: pad,
        top: pad,
        right: (width - pad).max(pad),
        bottom: pad + header_h,
    };
    let prev_rect = RECT {
        left: header_rect.left,
        top: header_rect.top,
        right: header_rect.left + arrow,
        bottom: header_rect.bottom,
    };
    let next_rect = RECT {
        left: header_rect.right - arrow,
        top: header_rect.top,
        right: header_rect.right,
        bottom: header_rect.bottom,
    };
    let title_rect = RECT {
        left: prev_rect.right + px(4, dpi),
        top: header_rect.top,
        right: next_rect.left - px(4, dpi),
        bottom: header_rect.bottom,
    };
    let grid_left = pad;
    let grid_right = width - pad;
    let inner_w = (grid_right - grid_left).max(7);
    let weekday_top = header_rect.bottom + gap;
    let mut weekday_rects = [RECT::default(); 7];
    for (i, rect) in weekday_rects.iter_mut().enumerate() {
        let left = grid_left + i as i32 * inner_w / 7;
        let right = grid_left + (i as i32 + 1) * inner_w / 7;
        *rect = RECT {
            left,
            top: weekday_top,
            right,
            bottom: weekday_top + weekday_h,
        };
    }
    let grid_top = weekday_top + weekday_h + gap;
    let grid_bottom = height - pad;
    let inner_h = (grid_bottom - grid_top).max(6);
    let mut cells = [RECT::default(); 42];
    for row in 0..6 {
        for col in 0..7 {
            let left = grid_left + col as i32 * inner_w / 7;
            let right = grid_left + (col as i32 + 1) * inner_w / 7;
            let top = grid_top + row as i32 * inner_h / 6;
            let bottom = grid_top + (row as i32 + 1) * inner_h / 6;
            cells[row * 7 + col] = RECT {
                left,
                top,
                right,
                bottom,
            };
        }
    }
    CalendarLayout {
        header_rect,
        title_rect,
        prev_rect,
        next_rect,
        weekday_rects,
        cells,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_math_handles_leap_years() {
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(2026, 12), 31);
        assert_eq!(prev_month(2026, 1), (2025, 12));
        assert_eq!(next_month(2026, 12), (2027, 1));
    }

    #[test]
    fn december_2026_starts_on_tuesday_monday_first() {
        assert_eq!(first_weekday_monday(2026, 12), 1);
        let cells = month_cells(2026, 12);
        assert_eq!(cells[0], None);
        assert_eq!(cells[1], Some(1));
        assert_eq!(cells[2], Some(2));
        let last_index = 1 + 30;
        assert_eq!(cells[last_index], Some(31));
    }

    #[test]
    fn popup_layout_stays_inside_bounds() {
        let width = px(CALENDAR_WIDTH_DIP, 120);
        let height = px(CALENDAR_HEIGHT_DIP, 120);
        let layout = layout_calendar(width, height, 120);
        assert!(layout.header_rect.left > 0 && layout.header_rect.right < width);
        assert!(layout.prev_rect.right <= layout.title_rect.left);
        assert!(layout.title_rect.right <= layout.next_rect.left);
        for rect in &layout.cells {
            assert!(rect.left >= 0 && rect.right <= width);
            assert!(rect.top >= layout.weekday_rects[0].bottom && rect.bottom <= height);
        }
    }
}
