//! Port of the legacy `src/dock_launch_animation.h`.

use std::ffi::c_void;
use std::sync::OnceLock;

use windows::core::BOOL;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, ANIMATIONINFO, SPI_GETANIMATION, SPI_GETCLIENTAREAANIMATION,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

// The shared scheduler follows the active display refresh rate. QPC-based
// progress makes skipped frames advance to the correct position.
pub const BOUNCE_PERIOD_MS: u64 = 340;
pub const MINIMUM_DURATION_MS: u64 = BOUNCE_PERIOD_MS * 2;
pub const MAXIMUM_DURATION_MS: u64 = BOUNCE_PERIOD_MS * 5;
pub const CYCLE_DAMPING: f64 = 0.68;

/// Returns whether system animations are enabled.
pub fn system_animations_enabled() -> bool {
    let mut animation_info = ANIMATIONINFO {
        cbSize: std::mem::size_of::<ANIMATIONINFO>() as u32,
        iMinAnimate: 0,
    };
    // SAFETY: the structure is writable and correctly sized.
    if unsafe {
        SystemParametersInfoW(
            SPI_GETANIMATION,
            std::mem::size_of::<ANIMATIONINFO>() as u32,
            Some((&mut animation_info as *mut ANIMATIONINFO).cast::<c_void>()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok()
        && animation_info.iMinAnimate == 0
    {
        return false;
    }

    let mut client_area_animation = BOOL::from(true);
    // SAFETY: the BOOL is writable and correctly sized.
    let client_animation_disabled = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&mut client_area_animation as *mut BOOL).cast::<c_void>()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok()
        && !client_area_animation.as_bool();
    !client_animation_disabled
}

/// Returns monotonic time in milliseconds via QPC, falling back to tick count.
pub fn monotonic_time_milliseconds() -> f64 {
    static TICKS_PER_MILLISECOND: OnceLock<f64> = OnceLock::new();
    let ticks_per_millisecond = *TICKS_PER_MILLISECOND.get_or_init(|| {
        let mut frequency = 0i64;
        // SAFETY: the out-pointer is writable.
        if unsafe { QueryPerformanceFrequency(&mut frequency) }.is_err() || frequency <= 0 {
            return 0.0;
        }
        frequency as f64 / 1000.0
    });
    let mut counter = 0i64;
    // SAFETY: the out-pointer is writable.
    if unsafe { QueryPerformanceCounter(&mut counter) }.is_err() || ticks_per_millisecond <= 0.0 {
        // SAFETY: no pointer arguments.
        return unsafe { GetTickCount64() } as f64;
    }
    counter as f64 / ticks_per_millisecond
}

/// Returns the damped bounce offset in `0..=1` for `elapsed_ms`.
#[must_use]
pub fn normalized_offset(elapsed_ms: f64) -> f64 {
    if elapsed_ms < 0.0 || elapsed_ms >= MAXIMUM_DURATION_MS as f64 {
        return 0.0;
    }
    let period = BOUNCE_PERIOD_MS as f64;
    let cycle = (elapsed_ms / period).floor();
    let phase = (elapsed_ms - cycle * period) / period;
    let pi = std::f64::consts::PI;
    let arc = (pi * phase).sin();
    // Squaring the arc gives every take-off and landing zero velocity. This
    // removes the visible direction snap at cycle boundaries while retaining
    // the familiar damped bounce silhouette.
    arc * arc * CYCLE_DAMPING.powf(cycle)
}

/// Returns the bounce offset in pixels for an icon of `icon_size`.
#[must_use]
pub fn offset_pixels(elapsed_ms: f64, icon_size: i32) -> f32 {
    let amplitude = 6.0f64.max(f64::from(icon_size) * 0.38);
    (0.0f64.max(amplitude * normalized_offset(elapsed_ms))) as f32
}

/// Returns whether the animation has settled at rest.
#[must_use]
pub fn is_resting_point(elapsed_ms: f64) -> bool {
    if elapsed_ms < MINIMUM_DURATION_MS as f64 {
        return false;
    }
    normalized_offset(elapsed_ms) <= 0.035
}

#[cfg(test)]
mod tests {
    use super::{
        is_resting_point, normalized_offset, offset_pixels, BOUNCE_PERIOD_MS, MAXIMUM_DURATION_MS,
        MINIMUM_DURATION_MS,
    };

    #[test]
    fn offsets_cover_the_configured_window() {
        assert_eq!(normalized_offset(-1.0), 0.0);
        assert_eq!(normalized_offset(MAXIMUM_DURATION_MS as f64), 0.0);
        assert!((normalized_offset(BOUNCE_PERIOD_MS as f64 / 2.0) - 1.0).abs() < 1e-9);
        let second_peak = normalized_offset(BOUNCE_PERIOD_MS as f64 * 1.5);
        assert!((second_peak - 0.68).abs() < 1e-9);
    }

    #[test]
    fn pixel_amplitude_has_a_floor() {
        assert_eq!(offset_pixels(BOUNCE_PERIOD_MS as f64 / 2.0, 16), 6.08);
        assert_eq!(offset_pixels(BOUNCE_PERIOD_MS as f64 / 2.0, 32), 12.16);
        assert_eq!(offset_pixels(-10.0, 32), 0.0);
    }

    #[test]
    fn resting_point_starts_after_two_periods() {
        assert!(!is_resting_point(MINIMUM_DURATION_MS as f64 - 1.0));
        assert!(!is_resting_point(MAXIMUM_DURATION_MS as f64 / 2.0 + 1.0));
        assert!(is_resting_point(BOUNCE_PERIOD_MS as f64 * 3.0));
    }
}
