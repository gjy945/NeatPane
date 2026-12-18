//! Pure layout math for the in-bar volume flyout (lightweight slider).

use windows::Win32::Foundation::RECT;
use windows::Win32::System::WindowsProgramming::MulDiv;

pub const VOLUME_WIDTH_DIP: i32 = 248;
pub const VOLUME_HEIGHT_DIP: i32 = 56;
pub const VOLUME_STEP: f32 = 0.02;

#[derive(Clone, Copy, Debug)]
pub struct VolumeLayout {
    pub mute_rect: RECT,
    pub track_rect: RECT,
    pub fill_rect: RECT,
    pub knob_rect: RECT,
    pub value_rect: RECT,
}

fn px(value: i32, dpi: u32) -> i32 {
    // SAFETY: pure arithmetic.
    unsafe { MulDiv(value, dpi.max(96) as i32, 96) }.max(1)
}

fn rect(start: i32, end: i32, top: i32, bottom: i32) -> RECT {
    RECT {
        left: start,
        top,
        right: end.max(start),
        bottom,
    }
}

pub fn layout_volume(width: i32, height: i32, dpi: u32, volume: f32, muted: bool) -> VolumeLayout {
    let cy = height / 2;
    let pad = px(14, dpi);
    let mute_size = px(24, dpi);
    let mute_rect = rect(pad, pad + mute_size, cy - mute_size / 2, cy - mute_size / 2 + mute_size);
    let value_w = px(40, dpi);
    let value_rect = rect(width - pad - value_w, width - pad, cy - px(12, dpi), cy + px(12, dpi));
    let track_left = mute_rect.right + px(10, dpi);
    let track_right = value_rect.left - px(10, dpi);
    let track_h = px(4, dpi);
    let track_rect = rect(track_left, track_right, cy - track_h / 2, cy - track_h / 2 + track_h);
    let effective = if muted { 0.0 } else { volume.clamp(0.0, 1.0) };
    let track_w = (track_rect.right - track_rect.left).max(1);
    let knob_center = track_rect.left + (track_w as f32 * effective).round() as i32;
    let knob_size = px(12, dpi);
    let knob_rect = rect(
        (knob_center - knob_size / 2).clamp(track_rect.left - knob_size / 2, track_rect.right - knob_size / 2),
        (knob_center - knob_size / 2).clamp(track_rect.left - knob_size / 2, track_rect.right - knob_size / 2) + knob_size,
        cy - knob_size / 2,
        cy - knob_size / 2 + knob_size,
    );
    let fill_rect = rect(track_rect.left, knob_center.max(track_rect.left), track_rect.top, track_rect.bottom);
    VolumeLayout {
        mute_rect,
        track_rect,
        fill_rect,
        knob_rect,
        value_rect,
    }
}

/// Converts a client x coordinate on the slider track into a 0..1 volume.
pub fn volume_from_track_x(track: RECT, x: i32) -> f32 {
    let width = (track.right - track.left).max(1) as f32;
    ((x - track.left) as f32 / width).clamp(0.0, 1.0)
}

/// Applies a wheel notch (+1 up, -1 down) to the current volume.
pub fn stepped_volume(volume: f32, wheel_delta: i32) -> f32 {
    let steps = (wheel_delta as f32 / 120.0).round();
    (volume + steps * VOLUME_STEP).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slider_geometry_is_centered_and_bounded() {
        let layout = layout_volume(310, 70, 120, 0.5, false);
        assert!(layout.mute_rect.left >= 14);
        assert!(layout.track_rect.left > layout.mute_rect.right);
        assert!(layout.track_rect.right < layout.value_rect.left);
        assert_eq!(layout.fill_rect.left, layout.track_rect.left);
        assert!(layout.knob_rect.left >= layout.track_rect.left - 8);
        assert!(layout.knob_rect.right <= layout.track_rect.right + 8);
    }

    #[test]
    fn track_x_maps_to_volume_range() {
        let track = RECT { left: 100, top: 0, right: 300, bottom: 4 };
        assert_eq!(volume_from_track_x(track, 50), 0.0);
        assert!((volume_from_track_x(track, 200) - 0.5).abs() < 1e-4);
        assert_eq!(volume_from_track_x(track, 500), 1.0);
    }

    #[test]
    fn wheel_steps_clamp() {
        assert!((stepped_volume(0.5, 120) - 0.52).abs() < 1e-4);
        assert!((stepped_volume(0.5, -120) - 0.48).abs() < 1e-4);
        assert_eq!(stepped_volume(0.99, 120), 1.0);
        assert_eq!(stepped_volume(0.01, -120), 0.0);
    }
}

/// Extra flyout rows below the master slider: an output-device list and a
/// footer link to the system sound settings.
pub const VOLUME_DEVICE_ROW_DIP: i32 = 28;
pub const VOLUME_FOOTER_DIP: i32 = 30;
pub const VOLUME_MAX_DEVICES: usize = 5;

#[derive(Clone, Debug)]
pub struct VolumePanelLayout {
    pub slider: VolumeLayout,
    pub divider_rect: RECT,
    pub device_rects: Vec<RECT>,
    pub footer_rect: RECT,
}

pub fn volume_device_rows(device_count: usize) -> usize {
    device_count.clamp(1, VOLUME_MAX_DEVICES)
}

pub fn volume_panel_height_dip(device_count: usize) -> i32 {
    let rows = volume_device_rows(device_count) as i32;
    VOLUME_HEIGHT_DIP + 7 + rows * VOLUME_DEVICE_ROW_DIP + VOLUME_FOOTER_DIP + 6
}

pub fn layout_volume_panel(
    width: i32,
    height: i32,
    dpi: u32,
    volume: f32,
    muted: bool,
    device_count: usize,
) -> VolumePanelLayout {
    let top_h = px(VOLUME_HEIGHT_DIP, dpi);
    let slider = layout_volume(width, top_h, dpi, volume, muted);
    let pad = px(14, dpi);
    let divider_y = top_h + px(1, dpi);
    let divider_rect = rect(pad, width - pad, divider_y, divider_y + 1);
    let rows = volume_device_rows(device_count);
    let row_h = px(VOLUME_DEVICE_ROW_DIP, dpi);
    let mut y = divider_rect.bottom + px(4, dpi);
    let mut device_rects = Vec::with_capacity(rows);
    for _ in 0..rows {
        device_rects.push(rect(pad, width - pad, y, y + row_h));
        y += row_h;
    }
    let footer_top = y + px(2, dpi);
    let footer_bottom = (height - px(4, dpi)).max(footer_top);
    let footer_rect = rect(pad, width - pad, footer_top, footer_bottom);
    VolumePanelLayout {
        slider,
        divider_rect,
        device_rects,
        footer_rect,
    }
}
