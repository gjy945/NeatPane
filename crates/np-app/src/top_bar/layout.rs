//! Pixel-accurate layout for the docked full-width Shell Bar.
//!
//! Every value is a logical DIP scaled by monitor DPI through `MulDiv`.
//! Three-zone geometry:
//! - Left: launcher 24x24, 1x14 divider (8 DIP gaps), pinned apps 24x24
//!   (6 DIP gap), max 6 icons plus a 22x22 overflow `⋯` button.
//! - Center: blank by default; optional single-line active window title
//!   (max 280 DIP) or centered date/time (which hides the right clock).
//! - Right: hardware telemetry (CPU/MEM/NET by default, 12 DIP gap),
//!   1x14 divider (10 DIP gaps), system status (tray/volume/network 20x24,
//!   IME 22x24, 8 DIP gap), 1x14 divider (10 DIP gaps), time 12 DIP + 6 DIP +
//!   date 11 DIP.

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::System::WindowsProgramming::MulDiv;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopBarCellKind {
    Cpu,
    Memory,
    Gpu,
    Network,
    Battery,
}

impl TopBarCellKind {
    pub fn from_item(name: &str) -> Option<Self> {
        match name {
            "cpu" => Some(Self::Cpu),
            "memory" => Some(Self::Memory),
            "gpu" => Some(Self::Gpu),
            "network" => Some(Self::Network),
            "battery" => Some(Self::Battery),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopBarCenterKind {
    /// Default: the center zone is clean empty space.
    None,
    /// Single-line active window title (max 280 DIP, middle-ellipsized).
    ActiveWindow,
    /// Centered date + time; the right-hand clock is hidden automatically.
    Clock,
}

impl TopBarCenterKind {
    pub fn from_setting(value: &str) -> Self {
        match value {
            "activeWindow" | "active_window" | "title" => Self::ActiveWindow,
            "clock" | "time" => Self::Clock,
            _ => Self::None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemIconKind {
    Tray,
    Volume,
    Network,
    Ime,
}

#[derive(Clone, Copy, Debug)]
pub struct HardwareCellLayout {
    pub kind: TopBarCellKind,
    /// Hover / click area of the metric.
    pub rect: RECT,
    pub label_rect: RECT,
    /// Primary value slot (for NET: upload part).
    pub value_rect: RECT,
    /// Secondary value slot (NET: download part); default rect for others.
    pub value_rect2: RECT,
}

#[derive(Clone, Copy, Debug)]
pub struct SystemIconLayout {
    pub kind: SystemIconKind,
    pub rect: RECT,
}

#[derive(Clone, Debug)]
pub struct TopBarLayout {
    pub launcher_rect: RECT,
    pub launcher_icon_rect: RECT,
    pub left_divider_rect: RECT,
    pub app_rects: Vec<RECT>,
    pub overflow_rect: Option<RECT>,
    pub center_text_rect: Option<RECT>,
    pub cells: Vec<HardwareCellLayout>,
    pub divider_after_telemetry: Option<RECT>,
    pub system_icons: Vec<SystemIconLayout>,
    pub divider_after_status: Option<RECT>,
    pub clock_rect: Option<RECT>,
    pub clock_time_rect: RECT,
    pub clock_date_rect: RECT,
    /// Every clickable/hoverable control, in stable order.
    pub interactive_rects: Vec<RECT>,
}

const EDGE_PAD_DIP: i32 = 12;
const LAUNCHER_SIZE_DIP: i32 = 24;
const LAUNCHER_ICON_DIP: i32 = 16;
const DIVIDER_W_DIP: i32 = 1;
const DIVIDER_H_DIP: i32 = 14;
const LEFT_DIVIDER_GAP_DIP: i32 = 8;
const RIGHT_DIVIDER_GAP_DIP: i32 = 10;
const PINNED_GAP_DIP: i32 = 6;
const PINNED_SIZE_DIP: i32 = 24;
const PINNED_ICON_DIP: i32 = 16;
const PINNED_MAX_ICONS: usize = 6;
const OVERFLOW_SIZE_DIP: i32 = 22;
const CENTER_BREATHING_DIP: i32 = 48;
const CENTER_MIN_W_DIP: i32 = 120;
const CENTER_TITLE_MAX_W_DIP: i32 = 280;
const CENTER_CLOCK_MAX_W_DIP: i32 = 240;
const TELEMETRY_GAP_DIP: i32 = 12;
const METRIC_LABEL_VALUE_GAP_DIP: i32 = 4;
const METRIC_HOVER_H_DIP: i32 = 24;
const CPU_LABEL_W_DIP: i32 = 22;
const CPU_VALUE_W_DIP: i32 = 30;
const MEMORY_LABEL_W_DIP: i32 = 26;
const MEMORY_VALUE_W_DIP: i32 = 46;
const GPU_LABEL_W_DIP: i32 = 24;
const GPU_VALUE_W_DIP: i32 = 32;
const BATTERY_LABEL_W_DIP: i32 = 24;
const BATTERY_VALUE_W_DIP: i32 = 34;
const NETWORK_LABEL_W_DIP: i32 = 24;
const NETWORK_VALUE_W_DIP: i32 = 42;
const NETWORK_VALUE_GAP_DIP: i32 = 6;
const SYS_ICON_SIZE_DIP: i32 = 20;
const SYS_IME_W_DIP: i32 = 22;
const SYS_ICON_GAP_DIP: i32 = 8;
const SYS_ICON_H_DIP: i32 = 24;
const CLOCK_TIME_W_DIP: i32 = 36;
const CLOCK_TIME_SECONDS_W_DIP: i32 = 60;
const CLOCK_DATE_W_DIP: i32 = 32;
const CLOCK_GAP_DIP: i32 = 6;
const CLOCK_HIT_H_DIP: i32 = 24;

fn px(value: i32, dpi: u32) -> i32 {
    // SAFETY: pure arithmetic, no pointers.
    unsafe { MulDiv(value, dpi.max(96) as i32, 96) }.max(1)
}

fn px0(value: i32, dpi: u32) -> i32 {
    // SAFETY: pure arithmetic, no pointers.
    (unsafe { MulDiv(value, dpi.max(96) as i32, 96) }).max(0)
}

fn rect(start: i32, end: i32, top: i32, bottom: i32) -> RECT {
    RECT {
        left: start,
        top,
        right: end.max(start),
        bottom,
    }
}

fn slot(x: i32, cy: i32, width: i32, height: i32) -> RECT {
    rect(x, x + width, cy - height / 2, cy - height / 2 + height)
}

fn metric_width_dip(kind: TopBarCellKind) -> i32 {
    match kind {
        TopBarCellKind::Cpu => CPU_LABEL_W_DIP + METRIC_LABEL_VALUE_GAP_DIP + CPU_VALUE_W_DIP,
        TopBarCellKind::Memory => {
            MEMORY_LABEL_W_DIP + METRIC_LABEL_VALUE_GAP_DIP + MEMORY_VALUE_W_DIP
        }
        TopBarCellKind::Gpu => GPU_LABEL_W_DIP + METRIC_LABEL_VALUE_GAP_DIP + GPU_VALUE_W_DIP,
        TopBarCellKind::Battery => {
            BATTERY_LABEL_W_DIP + METRIC_LABEL_VALUE_GAP_DIP + BATTERY_VALUE_W_DIP
        }
        TopBarCellKind::Network => {
            NETWORK_LABEL_W_DIP
                + METRIC_LABEL_VALUE_GAP_DIP
                + NETWORK_VALUE_W_DIP
                + NETWORK_VALUE_GAP_DIP
                + NETWORK_VALUE_W_DIP
        }
    }
}

fn metric_parts_dip(kind: TopBarCellKind) -> (i32, i32) {
    match kind {
        TopBarCellKind::Cpu => (CPU_LABEL_W_DIP, CPU_VALUE_W_DIP),
        TopBarCellKind::Memory => (MEMORY_LABEL_W_DIP, MEMORY_VALUE_W_DIP),
        TopBarCellKind::Gpu => (GPU_LABEL_W_DIP, GPU_VALUE_W_DIP),
        TopBarCellKind::Battery => (BATTERY_LABEL_W_DIP, BATTERY_VALUE_W_DIP),
        TopBarCellKind::Network => (NETWORK_LABEL_W_DIP, NETWORK_VALUE_W_DIP),
    }
}

/// Build the full pixel-spec layout for `bar` at `dpi`.
///
/// `app_count` is the number of app-strip slots (running groups + pinned
/// apps); when `show_apps` is false the strip is omitted.
pub fn layout_top_bar(
    bar: RECT,
    dpi: u32,
    item_order: &[String],
    show_apps: bool,
    app_count: usize,
    center_mode: TopBarCenterKind,
    clock_show_seconds: bool,
) -> TopBarLayout {
    let cy = bar.top + (bar.bottom - bar.top) / 2;
    let visible = |name: &str| item_order.iter().any(|item| item == name);
    let edge_pad = px(EDGE_PAD_DIP, dpi);
    let div_w = px(DIVIDER_W_DIP, dpi);
    let div_h = px(DIVIDER_H_DIP, dpi);
    let right_div_gap = px(RIGHT_DIVIDER_GAP_DIP, dpi);
    let divider_at = |x: i32| rect(x, x + div_w, cy - div_h / 2, cy - div_h / 2 + div_h);

    // ── Right zone ─────────────────────────────────────────────────────
    let mut cursor_right = bar.right - edge_pad;

    let clock_visible = visible("clock") && center_mode != TopBarCenterKind::Clock;
    let mut clock_time_rect = RECT::default();
    let mut clock_date_rect = RECT::default();
    let mut clock_rect = None;
    if clock_visible {
        let clock_h = px(CLOCK_HIT_H_DIP, dpi);
        let date_w = px0(CLOCK_DATE_W_DIP, dpi);
        clock_date_rect = slot(cursor_right - date_w, cy, date_w, clock_h);
        let time_w = px0(
            if clock_show_seconds {
                CLOCK_TIME_SECONDS_W_DIP
            } else {
                CLOCK_TIME_W_DIP
            },
            dpi,
        );
        let time_right = clock_date_rect.left - px(CLOCK_GAP_DIP, dpi);
        clock_time_rect = slot(time_right - time_w, cy, time_w, clock_h);
        clock_rect = Some(rect(
            clock_time_rect.left,
            clock_date_rect.right,
            cy - clock_h / 2,
            cy - clock_h / 2 + clock_h,
        ));
        cursor_right = clock_time_rect.left;
    }

    let mut divider_after_status = None;
    if clock_visible {
        let x = cursor_right - right_div_gap - div_w;
        divider_after_status = Some(divider_at(x));
        cursor_right = x - right_div_gap;
    }

    // System status icons: tray, [volume], network, [IME].
    let mut status_specs = vec![SystemIconKind::Tray];
    if visible("volume") {
        status_specs.push(SystemIconKind::Volume);
    }
    status_specs.push(SystemIconKind::Network);
    if visible("ime") {
        status_specs.push(SystemIconKind::Ime);
    }
    let status_gap = px(SYS_ICON_GAP_DIP, dpi);
    let icon_h = px(SYS_ICON_H_DIP, dpi);
    let mut system_icons = Vec::with_capacity(status_specs.len());
    for kind in status_specs.iter().rev() {
        let width = if *kind == SystemIconKind::Ime {
            px(SYS_IME_W_DIP, dpi)
        } else {
            px(SYS_ICON_SIZE_DIP, dpi)
        };
        let item = slot(cursor_right - width, cy, width, icon_h);
        system_icons.push(SystemIconLayout { kind: *kind, rect: item });
        cursor_right = item.left - status_gap;
    }
    system_icons.reverse();
    let status_left = system_icons
        .first()
        .map(|icon| icon.rect.left)
        .unwrap_or(cursor_right + status_gap);

    // Hardware telemetry cells.
    let kinds: Vec<TopBarCellKind> = item_order
        .iter()
        .filter_map(|item| TopBarCellKind::from_item(item))
        .collect();
    let mut divider_after_telemetry = None;
    let mut cells = Vec::new();
    let mut telemetry_left = status_left;
    if !kinds.is_empty() {
        let x = status_left - right_div_gap - div_w;
        divider_after_telemetry = Some(divider_at(x));
        let telemetry_right = x - right_div_gap;
        let total_w: i32 = kinds.iter().map(|kind| px0(metric_width_dip(*kind), dpi)).sum::<i32>()
            + px(TELEMETRY_GAP_DIP, dpi) * (kinds.len().saturating_sub(1) as i32);
        telemetry_left = telemetry_right - total_w;
        let label_gap = px(METRIC_LABEL_VALUE_GAP_DIP, dpi);
        let cell_h = px(METRIC_HOVER_H_DIP, dpi);
        let mut cursor = telemetry_left;
        for kind in &kinds {
            let w = px0(metric_width_dip(*kind), dpi);
            let cell = rect(cursor, cursor + w, cy - cell_h / 2, cy - cell_h / 2 + cell_h);
            let (label_w_dip, value_w_dip) = metric_parts_dip(*kind);
            let label_w = px0(label_w_dip, dpi);
            let value_w = px0(value_w_dip, dpi);
            let label_rect = rect(cell.left, cell.left + label_w, cell.top, cell.bottom);
            let value_left = label_rect.right + label_gap;
            let value_rect = rect(value_left, value_left + value_w, cell.top, cell.bottom);
            let value_rect2 = if *kind == TopBarCellKind::Network {
                let second_left = value_rect.right + px(NETWORK_VALUE_GAP_DIP, dpi);
                rect(second_left, second_left + value_w, cell.top, cell.bottom)
            } else {
                RECT::default()
            };
            cells.push(HardwareCellLayout {
                kind: *kind,
                rect: cell,
                label_rect,
                value_rect,
                value_rect2,
            });
            cursor = cell.right + px(TELEMETRY_GAP_DIP, dpi);
        }
    }
    let right_zone_left = if !cells.is_empty() {
        telemetry_left
    } else {
        status_left
    };

    // ── Left zone ──────────────────────────────────────────────────────
    let launcher_size = px(LAUNCHER_SIZE_DIP, dpi);
    let launcher_rect = slot(bar.left + edge_pad, cy, launcher_size, launcher_size);
    let icon_size = px(LAUNCHER_ICON_DIP, dpi);
    let launcher_icon_rect = slot(
        launcher_rect.left + (launcher_size - icon_size) / 2,
        cy,
        icon_size,
        icon_size,
    );
    let left_divider_rect = divider_at(launcher_rect.right + px(LEFT_DIVIDER_GAP_DIP, dpi));
    let mut cursor = left_divider_rect.right + px(LEFT_DIVIDER_GAP_DIP, dpi);
    let app_size = px(PINNED_SIZE_DIP, dpi);
    let app_gap = px(PINNED_GAP_DIP, dpi);
    let left_limit = right_zone_left - edge_pad;
    let mut app_rects = Vec::new();
    let mut overflow_rect = None;
    if show_apps && app_count > 0 {
        let icons_to_show = app_count.min(PINNED_MAX_ICONS);
        for _ in 0..icons_to_show {
            if cursor + app_size > left_limit {
                break;
            }
            app_rects.push(slot(cursor, cy, app_size, app_size));
            cursor += app_size + app_gap;
        }
        let overflow_size = px(OVERFLOW_SIZE_DIP, dpi);
        if app_count > PINNED_MAX_ICONS && cursor + overflow_size <= left_limit {
            overflow_rect = Some(slot(cursor, cy, overflow_size, overflow_size));
        }
    }
    let left_zone_right = overflow_rect
        .map(|rect| rect.right)
        .or_else(|| app_rects.last().map(|rect| rect.right))
        .unwrap_or(left_divider_rect.right);

    // ── Center zone ────────────────────────────────────────────────────
    let center_left = left_zone_right + px(CENTER_BREATHING_DIP, dpi);
    let center_right = right_zone_left - px(CENTER_BREATHING_DIP, dpi);
    let center_available = center_right - center_left;
    let center_text_rect = if center_mode == TopBarCenterKind::None
        || center_available < px(CENTER_MIN_W_DIP, dpi)
    {
        None
    } else {
        let max_w = px(
            match center_mode {
                TopBarCenterKind::Clock => CENTER_CLOCK_MAX_W_DIP,
                _ => CENTER_TITLE_MAX_W_DIP,
            },
            dpi,
        );
        let w = center_available.min(max_w);
        let mid = center_left + center_available / 2;
        Some(rect(mid - w / 2, mid - w / 2 + w, bar.top, bar.bottom))
    };

    let mut interactive_rects = Vec::new();
    interactive_rects.push(launcher_rect);
    interactive_rects.extend(app_rects.iter().copied());
    if let Some(rect) = overflow_rect {
        interactive_rects.push(rect);
    }
    interactive_rects.extend(cells.iter().map(|cell| cell.rect));
    interactive_rects.extend(system_icons.iter().map(|icon| icon.rect));
    if let Some(rect) = clock_rect {
        interactive_rects.push(rect);
    }

    TopBarLayout {
        launcher_rect,
        launcher_icon_rect,
        left_divider_rect,
        app_rects,
        overflow_rect,
        center_text_rect,
        cells,
        divider_after_telemetry,
        system_icons,
        divider_after_status,
        clock_rect,
        clock_time_rect,
        clock_date_rect,
        interactive_rects,
    }
}

/// Icon size for pinned app bitmaps (16 DIP, DPI-scaled).
pub fn pinned_icon_size_px(dpi: u32) -> i32 {
    px(PINNED_ICON_DIP, dpi)
}

pub fn is_interactive_point(layout: &TopBarLayout, point: POINT) -> bool {
    let contains = |rect: &RECT| {
        point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom
    };
    layout.interactive_rects.iter().any(contains)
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

    fn default_order() -> Vec<String> {
        order(&["cpu", "memory", "network", "volume", "ime", "clock"])
    }

    #[test]
    fn geometry_matches_pixel_spec_at_100_percent() {
        let layout = layout_top_bar(bar(1920, 96), 96, &default_order(), true, 2, TopBarCenterKind::None, false);
        assert_eq!(layout.launcher_rect.left, 12);
        assert_eq!(layout.launcher_rect.right - layout.launcher_rect.left, 24);
        assert_eq!(layout.launcher_rect.top, 6);
        assert_eq!(layout.launcher_rect.bottom, 30);
        assert_eq!(layout.launcher_icon_rect.right - layout.launcher_icon_rect.left, 16);
        assert_eq!(layout.left_divider_rect.left - layout.launcher_rect.right, 8);
        assert_eq!(layout.left_divider_rect.right - layout.left_divider_rect.left, 1);
        assert_eq!(layout.left_divider_rect.bottom - layout.left_divider_rect.top, 14);
        assert_eq!(layout.app_rects.len(), 2);
        assert_eq!(layout.app_rects[0].left - layout.left_divider_rect.right, 8);
        assert_eq!(layout.app_rects[0].right - layout.app_rects[0].left, 24);
        assert_eq!(layout.app_rects[1].left - layout.app_rects[0].right, 6);
        assert_eq!(layout.cells.len(), 3);
        for pair in layout.cells.windows(2) {
            assert_eq!(pair[1].rect.left - pair[0].rect.right, 12);
        }
        assert_eq!(layout.system_icons.len(), 4);
        for pair in layout.system_icons.windows(2) {
            assert_eq!(pair[1].rect.left - pair[0].rect.right, 8);
        }
        assert_eq!(layout.system_icons[0].rect.right - layout.system_icons[0].rect.left, 20);
        assert_eq!(layout.system_icons[0].rect.bottom - layout.system_icons[0].rect.top, 24);
        assert_eq!(layout.system_icons[3].rect.right - layout.system_icons[3].rect.left, 22);
        assert_eq!(layout.system_icons[3].rect.bottom - layout.system_icons[3].rect.top, 24);
        let clock = layout.clock_rect.unwrap();
        assert_eq!(clock.right, 1920 - 12);
        assert_eq!(clock.bottom - clock.top, 24);
        assert_eq!(layout.clock_date_rect.right - layout.clock_date_rect.left, 32);
        assert_eq!(layout.clock_time_rect.right - layout.clock_time_rect.left, 36);
        assert_eq!(layout.clock_date_rect.left - layout.clock_time_rect.right, 6);
        // Default center zone is completely blank.
        assert!(layout.center_text_rect.is_none());
    }

    #[test]
    fn segments_never_overlap_at_100_and_125_percent() {
        for dpi in [96, 120] {
            let layout = layout_top_bar(bar(1920, dpi), dpi, &default_order(), true, 9, TopBarCenterKind::ActiveWindow, false);
            let center = layout.center_text_rect.unwrap();
            let center_pad = px(CENTER_BREATHING_DIP, dpi);
            let left_right = layout
                .overflow_rect
                .map(|r| r.right)
                .or_else(|| layout.app_rects.last().map(|r| r.right))
                .unwrap();
            assert!(center.left >= left_right + center_pad);
            let first_right = layout
                .cells
                .first()
                .map(|c| c.rect.left)
                .unwrap_or_else(|| layout.system_icons[0].rect.left);
            assert!(center.right <= first_right - center_pad);
            let mut prev = layout.left_divider_rect.right;
            for rect in &layout.app_rects {
                assert!(rect.left >= prev);
                prev = rect.right;
            }
            if let Some(overflow) = layout.overflow_rect {
                assert!(overflow.left >= prev);
            }
            for pair in layout.cells.windows(2) {
                assert!(pair[0].rect.right <= pair[1].rect.left);
            }
            for pair in layout.system_icons.windows(2) {
                assert!(pair[0].rect.right <= pair[1].rect.left);
            }
            assert!(layout.system_icons.last().unwrap().rect.right <= layout.clock_time_rect.left);
        }
    }

    #[test]
    fn overflow_replaces_seventh_icon_and_never_overlaps() {
        let layout = layout_top_bar(bar(1920, 96), 96, &default_order(), true, 8, TopBarCenterKind::ActiveWindow, false);
        assert_eq!(layout.app_rects.len(), 6);
        let overflow = layout.overflow_rect.unwrap();
        assert_eq!(overflow.right - overflow.left, 22);
        assert!(overflow.left > layout.app_rects.last().unwrap().right);
        let no_overflow = layout_top_bar(bar(1920, 96), 96, &default_order(), true, 6, TopBarCenterKind::None, false);
        assert_eq!(no_overflow.app_rects.len(), 6);
        assert!(no_overflow.overflow_rect.is_none());
    }

    #[test]
    fn center_clock_hides_right_clock_and_seconds_widen_time() {
        let clock_center = layout_top_bar(bar(1920, 96), 96, &default_order(), true, 2, TopBarCenterKind::Clock, false);
        assert!(clock_center.center_text_rect.is_some());
        assert!(clock_center.clock_rect.is_none());
        assert!(clock_center.divider_after_status.is_none());
        let with_seconds = layout_top_bar(bar(1920, 96), 96, &default_order(), true, 2, TopBarCenterKind::None, true);
        assert_eq!(with_seconds.clock_time_rect.right - with_seconds.clock_time_rect.left, 60);
        let title = layout_top_bar(bar(1920, 96), 96, &default_order(), true, 2, TopBarCenterKind::ActiveWindow, false);
        let title_rect = title.center_text_rect.unwrap();
        assert!(title_rect.right - title_rect.left <= 280);
    }

    #[test]
    fn dividers_sit_between_groups() {
        let layout = layout_top_bar(bar(1920, 96), 96, &default_order(), true, 2, TopBarCenterKind::None, false);
        let div1 = layout.divider_after_telemetry.unwrap();
        assert_eq!(div1.right - div1.left, 1);
        assert_eq!(div1.bottom - div1.top, 14);
        assert_eq!(layout.cells.last().unwrap().rect.right + 10, div1.left);
        assert_eq!(div1.right + 10, layout.system_icons[0].rect.left);
        let div2 = layout.divider_after_status.unwrap();
        assert_eq!(layout.system_icons.last().unwrap().rect.right + 10, div2.left);
        assert_eq!(div2.right + 10, layout.clock_time_rect.left);
    }

    #[test]
    fn hardware_group_defaults_to_cpu_mem_net_and_allows_gpu_battery() {
        let default_layout = layout_top_bar(bar(1920, 96), 96, &default_order(), false, 0, TopBarCenterKind::None, false);
        assert_eq!(default_layout.cells.len(), 3);
        assert!(default_layout.cells.iter().all(|cell| matches!(
            cell.kind,
            TopBarCellKind::Cpu | TopBarCellKind::Memory | TopBarCellKind::Network
        )));
        let all = order(&[
            "cpu", "memory", "gpu", "network", "battery", "volume", "ime", "clock",
        ]);
        let all_layout = layout_top_bar(bar(1920, 96), 96, &all, false, 0, TopBarCenterKind::None, false);
        assert_eq!(all_layout.cells.len(), 5);
    }

    #[test]
    fn narrow_bar_drops_center_and_keeps_right_groups() {
        let layout = layout_top_bar(bar(560, 96), 96, &default_order(), true, 2, TopBarCenterKind::ActiveWindow, false);
        assert!(layout.center_text_rect.is_none());
        assert!(layout.app_rects.len() <= PINNED_MAX_ICONS);
        assert_eq!(layout.cells.len(), 3);
        assert_eq!(layout.system_icons.len(), 4);
    }

    #[test]
    fn interactive_rects_cover_all_controls() {
        let layout = layout_top_bar(bar(1920, 96), 96, &default_order(), true, 7, TopBarCenterKind::None, false);
        assert!(is_interactive_point(&layout, POINT { x: 12, y: 18 }));
        assert!(is_interactive_point(&layout, POINT { x: 60, y: 18 }));
        // The left divider and the center breathing space are click-through.
        assert!(!is_interactive_point(&layout, POINT { x: 44, y: 18 }));
        assert!(!is_interactive_point(
            &layout,
            POINT { x: 900, y: 18 }
        ));
        let clock = layout.clock_rect.unwrap();
        assert!(is_interactive_point(
            &layout,
            POINT { x: clock.left + 1, y: 18 }
        ));
    }
}
