//! Port of the legacy `src/quick_navigation_animation_rules.h`.

pub const OPEN_DURATION_MS: u64 = 140;
pub const CLOSE_DURATION_MS: u64 = 110;
pub const MINIMUM_SCALE: f32 = 0.08;

pub fn clamp_unit(value: f32) -> f32 {
    value.clamp(0.0, 1.0)
}

pub fn ease_in_out_smooth(progress: f32) -> f32 {
    let value = clamp_unit(progress);
    value * value * (3.0 - 2.0 * value)
}

pub fn scale_coordinate(value: f32, anchor: f32, scale: f32) -> f32 {
    anchor + (value - anchor) * scale
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Visual {
    pub progress: f32,
    pub opacity: f32,
    pub scale: f32,
    pub visible: bool,
}

impl Default for Visual {
    fn default() -> Self {
        Self {
            progress: 0.0,
            opacity: 0.0,
            scale: MINIMUM_SCALE,
            visible: false,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct State {
    progress: f32,
    target_visible: bool,
    animating: bool,
    last_tick: u64,
}

impl State {
    pub fn open(&mut self, now: u64) {
        self.advance(now);
        self.target_visible = true;
        self.animating = self.progress < 1.0;
        self.last_tick = now;
    }

    pub fn close(&mut self, now: u64) {
        self.advance(now);
        self.target_visible = false;
        self.animating = self.progress > 0.0;
        self.last_tick = now;
    }

    pub fn advance(&mut self, now: u64) -> bool {
        if !self.animating {
            self.last_tick = now;
            return false;
        }

        let elapsed = now.saturating_sub(self.last_tick);
        self.last_tick = now;
        if elapsed == 0 {
            return false;
        }

        let duration = if self.target_visible {
            OPEN_DURATION_MS
        } else {
            CLOSE_DURATION_MS
        } as f32;
        let delta = elapsed as f32 / duration;
        let previous = self.progress;
        self.progress = clamp_unit(self.progress + if self.target_visible { delta } else { -delta });
        if (self.target_visible && self.progress >= 1.0)
            || (!self.target_visible && self.progress <= 0.0)
        {
            self.animating = false;
        }
        self.progress != previous
    }

    pub fn reset_hidden(&mut self) {
        self.progress = 0.0;
        self.target_visible = false;
        self.animating = false;
        self.last_tick = 0;
    }

    pub fn show_immediately(&mut self) {
        self.progress = 1.0;
        self.target_visible = true;
        self.animating = false;
        self.last_tick = 0;
    }

    #[must_use]
    pub fn get_visual(&self) -> Visual {
        let eased = ease_in_out_smooth(self.progress);
        Visual {
            progress: self.progress,
            opacity: eased,
            scale: MINIMUM_SCALE + (1.0 - MINIMUM_SCALE) * eased,
            visible: self.target_visible || self.progress > 0.0,
        }
    }

    #[must_use]
    pub fn is_animating(&self) -> bool {
        self.animating
    }

    #[must_use]
    pub fn is_interactive(&self) -> bool {
        self.target_visible
    }

    #[must_use]
    pub fn is_closing(&self) -> bool {
        !self.target_visible && self.progress > 0.0
    }

    #[must_use]
    pub fn is_opening(&self) -> bool {
        self.target_visible && self.animating
    }

    #[must_use]
    pub fn is_hidden(&self) -> bool {
        self.progress <= 0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hidden_visual() -> Visual {
        Visual::default()
    }

    #[test]
    fn easing_and_scale_coordinates() {
        assert_eq!(ease_in_out_smooth(0.0), 0.0);
        assert_eq!(ease_in_out_smooth(1.0), 1.0);
        assert_eq!(ease_in_out_smooth(0.5), 0.5);
        assert_eq!(scale_coordinate(10.0, 100.0, 0.5), 55.0);
        assert_eq!(clamp_unit(-1.0), 0.0);
        assert_eq!(clamp_unit(2.0), 1.0);
    }

    #[test]
    fn opens_and_closes_with_distinct_durations() {
        let mut state = State::default();
        assert!(state.is_hidden());
        assert_eq!(state.get_visual(), hidden_visual());

        state.open(1000);
        assert!(state.is_opening());
        assert!(state.advance(1070));
        assert!((state.get_visual().progress - 0.5).abs() < 1e-4);
        assert!(state.advance(1140));
        assert!(!state.is_animating());
        assert!(state.is_interactive());
        assert_eq!(state.get_visual().progress, 1.0);

        state.close(2000);
        assert!(state.is_closing());
        assert!(state.advance(2055));
        assert!((state.get_visual().progress - 0.5).abs() < 1e-4);
        assert!(state.advance(2110));
        assert!(state.is_hidden());
        assert!(!state.get_visual().visible);
    }

    #[test]
    fn show_immediately_and_reset() {
        let mut state = State::default();
        state.show_immediately();
        assert!(state.is_interactive());
        assert!(!state.is_animating());
        assert_eq!(state.get_visual().progress, 1.0);
        state.reset_hidden();
        assert!(state.is_hidden());
        assert!(!state.is_interactive());
    }
}
