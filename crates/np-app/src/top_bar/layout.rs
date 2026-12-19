//! Pixel-accurate layout for the docked full-width Shell Bar.
//!
//! Every value is a logical DIP scaled by monitor DPI through `MulDiv`.
//! Visual grouping follows the left-to-right reading order:
//! - Left anchor: launcher 24x24 (6 DIP micro-rounded button), 10 DIP gap,
//!   then one frosted capsule containing up to 6 pinned/running slots 24x24
//!   (4 DIP gaps, 4 DIP side padding / 2 DIP vertical padding, 28 DIP tall)
//!   followed by a vector MoreHorizontal overflow button in the same capsule.
//! - Center: blank by default; optional single-line active window title
//!   (max 280 DIP) or centered date/time (which hides the right clock).
//! - Right: hardware telemetry grouped into 1-2 micro-rounded capsules
//!   (CPU/MEM/GPU/BAT together, NET separately), 6 DIP gap, system status
//!   icons in one capsule (20x24 tray/volume/network, 24x24 IME badge),
//!   right-aligned clock with a fixed 12 DIP right margin.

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
    /// Frosted capsule wrapping the pinned/running app slots and overflow button.
    pub left_capsule_rect: Option<RECT>,
    pub app_rects: Vec<RECT>,
    pub overflow_rect: Option<RECT>,
    pub center_text_rect: Option<RECT>,
    /// Subtle pill behind the optional center title/clock.
    pub center_capsule_rect: Option<RECT>,
    pub cells: Vec<HardwareCellLayout>,
    /// 1-2 micro-rounded telemetry capsules (hardware metrics + network).
    pub telemetry_capsules: Vec<RECT>,
    /// Frosted capsule wrapping tray / volume / network / IME.
    pub system_capsule_rect: Option<RECT>,
    pub system_icons: Vec<SystemIconLayout>,
    pub clock_rect: Option<RECT>,
    pub clock_time_rect: RECT,
    pub clock_date_rect: RECT,
    /// Every clickable/hoverable control, in stable order.
    pub interactive_rects: Vec<RECT>,
}

const EDGE_PAD_DIP: i32 = 12;
const LAUNCHER_SIZE_DIP: i32 = 24;
const LAUNCHER_ICON_DIP: i32 = 16;
const LAUNCHER_GAP_DIP: i32 = 10;
const CAPSULE_PAD_X_DIP: i32 = 4;
const CAPSULE_PAD_Y_DIP: i32 = 2;
const PINNED_GAP_DIP: i32 = 4;
const PINNED_SIZE_DIP: i32 = 24;
const PINNED_ICON_DIP: i32 = 16;
const PINNED_MAX_ICONS: usize = 6;
const OVERFLOW_SIZE_DIP: i32 = 24;
const CENTER_BREATHING_DIP: i32 = 48;
const CENTER_MIN_W_DIP: i32 = 120;
const CENTER_TITLE_MAX_W_DIP: i32 = 280;
const CENTER_CLOCK_MAX_W_DIP: i32 = 240;
const CENTER_CAPSULE_PAD_X_DIP: i32 = 12;
const TELEMETRY_CAPSULE_PAD_X_DIP: i32 = 4;
const TELEMETRY_CELL_GAP_DIP: i32 = 8;
const TELEMETRY_CAPSULE_GAP_DIP: i32 = 4;
const TELEMETRY_STATUS_GAP_DIP: i32 = 6;
const METRIC_LABEL_VALUE_GAP_DIP: i32 = 4;
const METRIC_HOVER_H_DIP: i32 = 24;
const CAPSULE_H_DIP: i32 = 28;
const CPU_LABEL_W_DIP: i32 = 22;
const CPU_VALUE_W_DIP: i32 = 32;
const MEMORY_LABEL_W_DIP: i32 = 26;
const MEMORY_VALUE_W_DIP: i32 = 46;
const GPU_LABEL_W_DIP: i32 = 24;
const GPU_VALUE_W_DIP: i32 = 32;
const BATTERY_LABEL_W_DIP: i32 = 24;
const BATTERY_VALUE_W_DIP: i32 = 34;
const NETWORK_LABEL_W_DIP: i32 = 24;
const NETWORK_VALUE_W_DIP: i32 = 44;
const NETWORK_VALUE_GAP_DIP: i32 = 4;
const SYS_ICON_SIZE_DIP: i32 = 20;
const SYS_IME_W_DIP: i32 = 24;
const SYS_ICON_GAP_DIP: i32 = 4;
const SYS_ICON_H_DIP: i32 = 24;
const CLOCK_TIME_W_DIP: i32 = 36;
const CLOCK_TIME_SECONDS_W_DIP: i32 = 60;
const CLOCK_DATE_W_DIP: i32 = 34;
const CLOCK_GAP_DIP: i32 = 8;
const CLOCK_HIT_H_DIP: i32 = 24;
const STATUS_CLOCK_GAP_DIP: i32 = 10;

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

/// Splits telemetry kinds into at most two capsules: hardware metrics
/// (CPU/MEM/GPU/BAT) and NET, ordered by first appearance.
fn telemetry_groups(kinds: &[TopBarCellKind]) -> Vec<Vec<TopBarCellKind>> {
    let mut hardware = Vec::new();
    let mut network = Vec::new();
    let mut network_first = false;
    for (index, kind) in kinds.iter().copied().enumerate() {
        if kind == TopBarCellKind::Network {
            if network.is_empty() {
                network_first = index
                    < kinds
                        .iter()
                        .position(|other| *other != TopBarCellKind::Network)
                        .unwrap_or(usize::MAX);
            }
            network.push(kind);
        } else {
            hardware.push(kind);
        }
    }
    let mut groups = Vec::new();
    if network_first {
        if !network.is_empty() {
            groups.push(network);
        }
        if !hardware.is_empty() {
            groups.push(hardware);
        }
    } else {
        if !hardware.is_empty() {
            groups.push(hardware);
        }
        if !network.is_empty() {
            groups.push(network);
        }
    }
    groups
}

fn capsule_width_dip(kinds: &[TopBarCellKind]) -> i32 {
    let inner: i32 = kinds.iter().map(|kind| metric_width_dip(*kind)).sum::<i32>()
        + TELEMETRY_CELL_GAP_DIP * (kinds.len().saturating_sub(1) as i32);
    inner + TELEMETRY_CAPSULE_PAD_X_DIP * 2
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
    let capsule_h = px(CAPSULE_H_DIP, dpi);
    let capsule_half_h = capsule_h / 2;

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
        cursor_right = clock_time_rect.left - px(STATUS_CLOCK_GAP_DIP, dpi);
    }

    // System status icons in one capsule: tray, [volume], network, [IME].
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
    let status_pad = px(CAPSULE_PAD_X_DIP, dpi);
    let icon_width = |kind: SystemIconKind| {
        if kind == SystemIconKind::Ime {
            px(SYS_IME_W_DIP, dpi)
        } else {
            px(SYS_ICON_SIZE_DIP, dpi)
        }
    };
    let status_inner_w: i32 = status_specs.iter().map(|kind| icon_width(*kind)).sum::<i32>()
        + status_gap * (status_specs.len().saturating_sub(1) as i32);
    let status_capsule_w = status_inner_w + status_pad * 2;
    let status_capsule = rect(
        cursor_right - status_capsule_w,
        cursor_right,
        cy - capsule_half_h,
        cy - capsule_half_h + capsule_h,
    );
    let mut cursor = status_capsule.left + status_pad;
    let mut system_icons = Vec::with_capacity(status_specs.len());
    for kind in status_specs.iter().copied() {
        let width = icon_width(kind);
        let item = slot(cursor, cy, width, icon_h);
        system_icons.push(SystemIconLayout { kind, rect: item });
        cursor = item.right + status_gap;
    }
    let status_left = status_capsule.left;

    // Hardware telemetry cells in 1-2 micro-rounded capsules.
    let kinds: Vec<TopBarCellKind> = item_order
        .iter()
        .filter_map(|item| TopBarCellKind::from_item(item))
        .collect();
    let mut capsules = Vec::new();
    let mut cells = Vec::new();
    let mut telemetry_left = status_left;
    if !kinds.is_empty() {
        let groups = telemetry_groups(&kinds);
        let capsule_gap = px(TELEMETRY_CAPSULE_GAP_DIP, dpi);
        let total_w: i32 = groups
            .iter()
            .map(|group| px0(capsule_width_dip(group), dpi))
            .sum::<i32>()
            + capsule_gap * (groups.len().saturating_sub(1) as i32);
        let telemetry_right = status_left - px(TELEMETRY_STATUS_GAP_DIP, dpi);
        telemetry_left = telemetry_right - total_w;
        let label_gap = px(METRIC_LABEL_VALUE_GAP_DIP, dpi);
        let pad_x = px(TELEMETRY_CAPSULE_PAD_X_DIP, dpi);
        let cell_gap = px(TELEMETRY_CELL_GAP_DIP, dpi);
        let cell_h = px(METRIC_HOVER_H_DIP, dpi);
        let mut capsule_cursor = telemetry_left;
        for group in &groups {
            let capsule_w = px0(capsule_width_dip(group), dpi);
            let capsule = rect(
                capsule_cursor,
                capsule_cursor + capsule_w,
                cy - capsule_half_h,
                cy - capsule_half_h + capsule_h,
            );
            let mut cell_cursor = capsule.left + pad_x;
            for kind in group {
                let w = px0(metric_width_dip(*kind), dpi);
                let cell = rect(
                    cell_cursor,
                    cell_cursor + w,
                    cy - cell_h / 2,
                    cy - cell_h / 2 + cell_h,
                );
                let (label_w_dip, value_w_dip) = metric_parts_dip(*kind);
                let label_w = px0(label_w_dip, dpi);
                let value_w = px0(value_w_dip, dpi);
                let value_left = cell.left + label_w + label_gap;
                cells.push(HardwareCellLayout {
                    kind: *kind,
                    rect: cell,
                    label_rect: rect(cell.left, cell.left + label_w, cell.top, cell.bottom),
                    value_rect: rect(value_left, value_left + value_w, cell.top, cell.bottom),
                    value_rect2: if *kind == TopBarCellKind::Network {
                        let second_left = value_left + value_w + px(NETWORK_VALUE_GAP_DIP, dpi);
                        rect(second_left, second_left + value_w, cell.top, cell.bottom)
                    } else {
                        RECT::default()
                    },
                });
                cell_cursor = cell.right + cell_gap;
            }
            capsules.push(capsule);
            capsule_cursor += capsule_w + capsule_gap;
        }
    }
    let right_zone_left = telemetry_left;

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
    let capsule_left = launcher_rect.right + px(LAUNCHER_GAP_DIP, dpi);
    let app_size = px(PINNED_SIZE_DIP, dpi);
    let app_gap = px(PINNED_GAP_DIP, dpi);
    let overflow_size = px(OVERFLOW_SIZE_DIP, dpi);
    let capsule_pad_x = px(CAPSULE_PAD_X_DIP, dpi);
    let left_limit = right_zone_left - edge_pad;

    let mut left_capsule_rect = None;
    let mut app_rects = Vec::new();
    let mut overflow_rect = None;
    if show_apps && app_count > 0 {
        let has_overflow = app_count > PINNED_MAX_ICONS;
        let mut icons_to_show = app_count.min(PINNED_MAX_ICONS);
        let fits = |count: usize| -> i32 {
            let mut w = capsule_pad_x * 2;
            if count > 0 {
                w += app_size * count as i32 + app_gap * (count as i32 - 1);
            }
            if has_overflow {
                w += if count > 0 { app_gap } else { 0 } + overflow_size;
            }
            w
        };
        while icons_to_show > 0 && capsule_left + fits(icons_to_show) > left_limit {
            icons_to_show -= 1;
        }
        if icons_to_show > 0 {
            let width = fits(icons_to_show);
            let capsule = rect(
                capsule_left,
                capsule_left + width,
                cy - capsule_half_h,
                cy - capsule_half_h + capsule_h,
            );
            let mut app_cursor = capsule.left + capsule_pad_x;
            for _ in 0..icons_to_show {
                app_rects.push(slot(app_cursor, cy, app_size, app_size));
                app_cursor += app_size + app_gap;
            }
            if has_overflow {
                overflow_rect = Some(slot(app_cursor, cy, overflow_size, overflow_size));
            }
            left_capsule_rect = Some(capsule);
        }
    }
    let left_zone_right = left_capsule_rect
        .map(|capsule| capsule.right)
        .unwrap_or(launcher_rect.right);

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
    let center_capsule_rect = center_text_rect.map(|text_rect| {
        let pad = px(CENTER_CAPSULE_PAD_X_DIP, dpi);
        rect(
            text_rect.left + pad,
            text_rect.right - pad,
            cy - capsule_half_h,
            cy - capsule_half_h + capsule_h,
        )
    });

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
        left_capsule_rect,
        app_rects,
        overflow_rect,
        center_text_rect,
        center_capsule_rect,
        cells,
        telemetry_capsules: capsules,
        system_capsule_rect: Some(status_capsule),
        system_icons,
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
        items.iter().map(|item| (*item).to_string()).collect()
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
    fn geometry_matches_left_to_right_spec_at_100_percent() {
        let layout = layout_top_bar(
            bar(1920, 96),
            96,
            &default_order(),
            true,
            2,
            TopBarCenterKind::None,
            false,
        );
        // Left anchor is an independent 24x24 button with a 10 DIP gap.
        assert_eq!(layout.launcher_rect.left, 12);
        assert_eq!(layout.launcher_rect.right - layout.launcher_rect.left, 24);
        assert_eq!(layout.launcher_rect.top, 6);
        assert_eq!(layout.launcher_rect.bottom, 30);
        assert_eq!(layout.launcher_icon_rect.right - layout.launcher_icon_rect.left, 16);
        let capsule = layout.left_capsule_rect.unwrap();
        assert_eq!(capsule.left - layout.launcher_rect.right, 10);
        assert_eq!(capsule.bottom - capsule.top, 28);
        assert_eq!(layout.app_rects.len(), 2);
        assert_eq!(layout.app_rects[0].left - capsule.left, 4);
        assert_eq!(layout.app_rects[0].right - layout.app_rects[0].left, 24);
        assert_eq!(layout.app_rects[1].left - layout.app_rects[0].right, 4);
        assert_eq!(capsule.right - layout.app_rects[1].right, 4);
        // Telemetry is grouped into hardware + NET capsules.
        assert_eq!(layout.cells.len(), 3);
        assert_eq!(layout.telemetry_capsules.len(), 2);
        for pair in layout.cells.windows(2) {
            if layout.telemetry_capsules.iter().any(|cap| {
                cap.left <= pair[0].rect.left
                    && cap.right >= pair[1].rect.right
                    && !(cap.left == pair[0].rect.left)
            }) {
                assert_eq!(pair[1].rect.left - pair[0].rect.right, 8);
            }
        }
        let net_capsule = layout.telemetry_capsules[1];
        assert_eq!(net_capsule.right - net_capsule.left, 4 + 24 + 4 + 44 + 4 + 44 + 4);
        // Status icons live in one capsule with tight 4 DIP gaps.
        assert_eq!(layout.system_icons.len(), 4);
        let status_capsule = layout.system_capsule_rect.unwrap();
        assert_eq!(status_capsule.bottom - status_capsule.top, 28);
        assert_eq!(layout.system_icons[0].rect.left - status_capsule.left, 4);
        for pair in layout.system_icons.windows(2) {
            assert_eq!(pair[1].rect.left - pair[0].rect.right, 4);
        }
        assert_eq!(status_capsule.right - layout.system_icons[3].rect.right, 4);
        assert_eq!(layout.system_icons[0].rect.right - layout.system_icons[0].rect.left, 20);
        assert_eq!(layout.system_icons[3].rect.right - layout.system_icons[3].rect.left, 24);
        let clock = layout.clock_rect.unwrap();
        assert_eq!(clock.right, 1920 - 12);
        assert_eq!(layout.clock_date_rect.right - layout.clock_date_rect.left, 34);
        assert_eq!(layout.clock_time_rect.right - layout.clock_time_rect.left, 36);
        assert_eq!(layout.clock_date_rect.left - layout.clock_time_rect.right, 8);
        assert_eq!(layout.clock_time_rect.left - status_capsule.right, 10);
        assert!(layout.center_text_rect.is_none());
    }

    #[test]
    fn segments_never_overlap_at_100_and_125_percent() {
        for dpi in [96, 120] {
            let layout = layout_top_bar(
                bar(1920, dpi),
                dpi,
                &default_order(),
                true,
                9,
                TopBarCenterKind::ActiveWindow,
                false,
            );
            let center = layout.center_text_rect.unwrap();
            let center_pad = px(CENTER_BREATHING_DIP, dpi);
            let left_right = layout.left_capsule_rect.unwrap().right;
            assert!(center.left >= left_right + center_pad);
            let first_right = layout
                .cells
                .first()
                .map(|c| c.rect.left)
                .unwrap_or_else(|| layout.system_icons[0].rect.left);
            assert!(center.right <= first_right - center_pad);
            let capsule = layout.left_capsule_rect.unwrap();
            let mut prev = capsule.left;
            for rect in &layout.app_rects {
                assert!(rect.left >= prev);
                assert!(rect.right <= capsule.right);
                prev = rect.right;
            }
            if let Some(overflow) = layout.overflow_rect {
                assert!(overflow.left >= prev);
                assert!(overflow.right <= capsule.right);
            }
            for pair in layout.cells.windows(2) {
                assert!(pair[0].rect.right <= pair[1].rect.left);
            }
            for pair in layout.telemetry_capsules.windows(2) {
                assert!(pair[0].right <= pair[1].left);
            }
            for pair in layout.system_icons.windows(2) {
                assert!(pair[0].rect.right <= pair[1].rect.left);
            }
            let status_capsule = layout.system_capsule_rect.unwrap();
            assert!(status_capsule.right <= layout.clock_time_rect.left);
            assert!(layout.telemetry_capsules.last().unwrap().right < status_capsule.left);
        }
    }

    #[test]
    fn overflow_sits_inside_the_capsule_after_six_icons() {
        let layout = layout_top_bar(
            bar(1920, 96),
            96,
            &default_order(),
            true,
            8,
            TopBarCenterKind::ActiveWindow,
            false,
        );
        assert_eq!(layout.app_rects.len(), 6);
        let overflow = layout.overflow_rect.unwrap();
        let capsule = layout.left_capsule_rect.unwrap();
        assert_eq!(overflow.right - overflow.left, 24);
        assert_eq!(overflow.left - layout.app_rects.last().unwrap().right, 4);
        assert_eq!(capsule.right - overflow.right, 4);
        let no_overflow = layout_top_bar(
            bar(1920, 96),
            96,
            &default_order(),
            true,
            6,
            TopBarCenterKind::None,
            false,
        );
        assert_eq!(no_overflow.app_rects.len(), 6);
        assert!(no_overflow.overflow_rect.is_none());
    }

    #[test]
    fn center_clock_hides_right_clock_and_seconds_widen_time() {
        let clock_center = layout_top_bar(
            bar(1920, 96),
            96,
            &default_order(),
            true,
            2,
            TopBarCenterKind::Clock,
            false,
        );
        assert!(clock_center.center_text_rect.is_some());
        assert!(clock_center.center_capsule_rect.is_some());
        assert!(clock_center.clock_rect.is_none());
        let with_seconds = layout_top_bar(
            bar(1920, 96),
            96,
            &default_order(),
            true,
            2,
            TopBarCenterKind::None,
            true,
        );
        assert_eq!(
            with_seconds.clock_time_rect.right - with_seconds.clock_time_rect.left,
            60
        );
        let title = layout_top_bar(
            bar(1920, 96),
            96,
            &default_order(),
            true,
            2,
            TopBarCenterKind::ActiveWindow,
            false,
        );
        let title_rect = title.center_text_rect.unwrap();
        assert!(title_rect.right - title_rect.left <= 280);
    }

    #[test]
    fn hardware_group_defaults_to_cpu_mem_net_and_allows_gpu_battery() {
        let default_layout = layout_top_bar(
            bar(1920, 96),
            96,
            &default_order(),
            false,
            0,
            TopBarCenterKind::None,
            false,
        );
        assert_eq!(default_layout.cells.len(), 3);
        assert_eq!(default_layout.telemetry_capsules.len(), 2);
        assert!(default_layout.cells.iter().all(|cell| matches!(
            cell.kind,
            TopBarCellKind::Cpu | TopBarCellKind::Memory | TopBarCellKind::Network
        )));
        let all = order(&[
            "cpu", "memory", "gpu", "network", "battery", "volume", "ime", "clock",
        ]);
        let all_layout = layout_top_bar(
            bar(1920, 96),
            96,
            &all,
            false,
            0,
            TopBarCenterKind::None,
            false,
        );
        assert_eq!(all_layout.cells.len(), 5);
        assert_eq!(all_layout.telemetry_capsules.len(), 2);
    }

    #[test]
    fn narrow_bar_drops_center_and_keeps_right_groups() {
        let layout = layout_top_bar(
            bar(560, 96),
            96,
            &default_order(),
            true,
            2,
            TopBarCenterKind::ActiveWindow,
            false,
        );
        assert!(layout.center_text_rect.is_none());
        assert!(layout.app_rects.len() <= PINNED_MAX_ICONS);
        assert_eq!(layout.cells.len(), 3);
        assert_eq!(layout.system_icons.len(), 4);
    }

    #[test]
    fn interactive_rects_cover_all_controls() {
        let layout = layout_top_bar(
            bar(1920, 96),
            96,
            &default_order(),
            true,
            7,
            TopBarCenterKind::None,
            false,
        );
        assert!(is_interactive_point(&layout, POINT { x: 12, y: 18 }));
        assert!(is_interactive_point(&layout, POINT { x: 60, y: 18 }));
        // The central breathing space and capsule padding stay click-through.
        assert!(!is_interactive_point(&layout, POINT { x: 900, y: 18 }));
        let clock = layout.clock_rect.unwrap();
        assert!(is_interactive_point(
            &layout,
            POINT { x: clock.left + 1, y: 18 }
        ));
    }
}
