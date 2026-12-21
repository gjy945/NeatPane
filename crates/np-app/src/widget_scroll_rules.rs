//! Port of the legacy `src/widget_scroll_rules.h`.

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WheelResult {
    pub offset: i32,
    pub moved: bool,
}

/// Applies a mouse-wheel delta to a clamped scroll offset.
#[must_use]
pub fn apply_wheel_delta(offset: i32, maximum: i32, delta: i32, step: i32) -> WheelResult {
    const WHEEL_DELTA: i32 = 120;
    let maximum = maximum.max(0);
    let mut normalized_step = if delta == 0 {
        0
    } else {
        delta * step / WHEEL_DELTA
    };
    if delta != 0 && normalized_step == 0 {
        normalized_step = if delta > 0 { 1 } else { -1 };
    }
    let next = (offset - normalized_step).clamp(0, maximum);
    WheelResult {
        offset: next,
        moved: next != offset,
    }
}

#[cfg(test)]
mod tests {
    use super::apply_wheel_delta;

    #[test]
    fn wheel_delta_moves_and_clamps() {
        assert_eq!(
            apply_wheel_delta(100, 200, -120, 48),
            super::WheelResult {
                offset: 148,
                moved: true
            }
        );
        assert_eq!(
            apply_wheel_delta(0, 200, 120, 48),
            super::WheelResult {
                offset: 0,
                moved: false
            }
        );
        assert_eq!(
            apply_wheel_delta(10, -5, -120, 48),
            super::WheelResult {
                offset: 0,
                moved: true
            }
        );
    }

    #[test]
    fn tiny_deltas_still_move_one_unit() {
        assert_eq!(apply_wheel_delta(5, 10, 1, 48).offset, 4);
        assert_eq!(apply_wheel_delta(5, 10, -1, 48).offset, 6);
        assert_eq!(apply_wheel_delta(5, 10, 0, 48).offset, 5);
    }
}
