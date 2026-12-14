//! Port of the legacy `src/ui_animation_scheduler_rules.h`.

pub const MINIMUM_REFRESH_HZ: f64 = 30.0;
pub const MAXIMUM_REFRESH_HZ: f64 = 240.0;
pub const FALLBACK_REFRESH_HZ: f64 = 60.0;
pub const RECOVERY_WINDOW_MILLISECONDS: f64 = 2000.0;

#[must_use]
pub fn clamp_target_refresh(mut refresh_hz: f64, software_or_remote: bool) -> f64 {
    if refresh_hz < MINIMUM_REFRESH_HZ {
        refresh_hz = FALLBACK_REFRESH_HZ;
    }
    if software_or_remote {
        refresh_hz = refresh_hz.min(FALLBACK_REFRESH_HZ);
    }
    refresh_hz.clamp(MINIMUM_REFRESH_HZ, MAXIMUM_REFRESH_HZ)
}

#[must_use]
pub fn advance_repeating_deadline(
    mut deadline_milliseconds: f64,
    interval_milliseconds: f64,
    now_milliseconds: f64,
) -> f64 {
    let interval_milliseconds = interval_milliseconds.max(1.0);
    while deadline_milliseconds <= now_milliseconds {
        deadline_milliseconds += interval_milliseconds;
    }
    deadline_milliseconds
}

#[must_use]
pub fn next_frame_deadline(
    now_milliseconds: f64,
    last_presentation_milliseconds: f64,
    interval_milliseconds: f64,
) -> f64 {
    let interval_milliseconds = interval_milliseconds.max(1.0);
    if last_presentation_milliseconds <= 0.0
        || now_milliseconds >= last_presentation_milliseconds + interval_milliseconds
    {
        return now_milliseconds;
    }
    last_presentation_milliseconds + interval_milliseconds
}

#[must_use]
pub fn missed_frame_count(
    scheduled_milliseconds: f64,
    now_milliseconds: f64,
    interval_milliseconds: f64,
) -> u64 {
    if scheduled_milliseconds <= 0.0 || now_milliseconds <= scheduled_milliseconds {
        return 0;
    }
    ((now_milliseconds - scheduled_milliseconds) / interval_milliseconds.max(1.0)).floor() as u64
}

#[must_use]
pub fn reduce_adaptive_divisor(target_refresh_hz: f64, current_divisor: u32) -> u32 {
    let current_divisor = current_divisor.max(1);
    let current_refresh = target_refresh_hz / f64::from(current_divisor);
    if current_refresh > MINIMUM_REFRESH_HZ + 0.5 {
        current_divisor * 2
    } else {
        current_divisor
    }
}

#[must_use]
pub fn recovery_window_satisfied(
    elapsed_milliseconds: f64,
    frame_work_milliseconds: f64,
    frame_budget_milliseconds: f64,
) -> bool {
    elapsed_milliseconds >= RECOVERY_WINDOW_MILLISECONDS
        && frame_work_milliseconds < frame_budget_milliseconds * 0.70
}

#[cfg(test)]
mod tests {
    use super::{
        advance_repeating_deadline, clamp_target_refresh, missed_frame_count, next_frame_deadline,
        recovery_window_satisfied, reduce_adaptive_divisor,
    };

    #[test]
    fn refresh_rate_has_fallback_and_limits() {
        assert_eq!(clamp_target_refresh(24.0, false), 60.0);
        assert_eq!(clamp_target_refresh(144.0, false), 144.0);
        assert_eq!(clamp_target_refresh(144.0, true), 60.0);
        assert_eq!(clamp_target_refresh(300.0, false), 240.0);
        assert_eq!(clamp_target_refresh(0.0, false), 60.0);
    }

    #[test]
    fn repeating_deadline_skips_past_now() {
        assert_eq!(advance_repeating_deadline(0.0, 16.0, 33.0), 48.0);
        assert_eq!(advance_repeating_deadline(0.0, 0.0, 0.0), 1.0);
        assert_eq!(advance_repeating_deadline(10.0, 16.0, 9.0), 10.0);
    }

    #[test]
    fn next_frame_deadline_aligns_to_presentation() {
        assert_eq!(next_frame_deadline(20.0, 0.0, 16.0), 20.0);
        assert_eq!(next_frame_deadline(20.0, 10.0, 16.0), 26.0);
        assert_eq!(next_frame_deadline(30.0, 10.0, 16.0), 30.0);
    }

    #[test]
    fn missed_frames_are_counted_from_the_deadline() {
        assert_eq!(missed_frame_count(0.0, 100.0, 16.0), 0);
        assert_eq!(missed_frame_count(100.0, 90.0, 16.0), 0);
        assert_eq!(missed_frame_count(100.0, 148.0, 16.0), 3);
    }

    #[test]
    fn divisor_doubles_until_the_floor_is_hit() {
        assert_eq!(reduce_adaptive_divisor(144.0, 1), 2);
        assert_eq!(reduce_adaptive_divisor(144.0, 4), 8);
        assert_eq!(reduce_adaptive_divisor(144.0, 5), 5);
        assert_eq!(reduce_adaptive_divisor(60.0, 0), 2);
        assert_eq!(reduce_adaptive_divisor(30.0, 1), 1);
    }

    #[test]
    fn recovery_needs_time_and_headroom() {
        assert!(!recovery_window_satisfied(1999.0, 1.0, 16.0));
        assert!(recovery_window_satisfied(2000.0, 11.0, 16.0));
        assert!(!recovery_window_satisfied(2000.0, 12.0, 16.0));
    }
}
