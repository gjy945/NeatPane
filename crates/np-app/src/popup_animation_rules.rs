//! Port of the legacy `src/popup_animation_rules.h`.

pub const OPEN_DURATION_MS: u64 = 170;
pub const CLOSE_DURATION_MS: u64 = 130;
pub const MINIMUM_SCALE: f32 = 0.18;

pub fn clamp_unit(value: f32) -> f32 {
    value.clamp(0.0, 1.0)
}

pub fn ease_in_out_smooth(progress: f32) -> f32 {
    let value = clamp_unit(progress);
    value * value * (3.0 - 2.0 * value)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Visual {
    pub progress: f32,
    pub scale: f32,
    pub visible: bool,
}

impl Default for Visual {
    fn default() -> Self {
        Self {
            progress: 0.0,
            scale: MINIMUM_SCALE,
            visible: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExistingSourceAction {
    OpenAtRequestedAnchor,
    CloseExisting,
    KeepClosing,
    ReopenExisting,
}

pub const fn resolve_existing_source_action(
    same_source: bool,
    interactive: bool,
    closing_started_by_current_press: bool,
) -> ExistingSourceAction {
    if !same_source {
        return ExistingSourceAction::OpenAtRequestedAnchor;
    }
    if interactive {
        return ExistingSourceAction::CloseExisting;
    }
    if closing_started_by_current_press {
        ExistingSourceAction::KeepClosing
    } else {
        ExistingSourceAction::ReopenExisting
    }
}

/// Whether a collection button double-click should replay as a plain press.
pub const fn should_dispatch_collection_double_click_press(
    collection_open_button_hit: bool,
    pointer_inside_interactive_popup: bool,
) -> bool {
    collection_open_button_hit && !pointer_inside_interactive_popup
}

pub fn should_use_popup_item_bounds(popup_source_exists: bool, popup_interactive: bool) -> bool {
    popup_source_exists && popup_interactive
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
        self.progress =
            clamp_unit(self.progress + if self.target_visible { delta } else { -delta });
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
        let eased_scale = ease_in_out_smooth(self.progress);
        Visual {
            progress: self.progress,
            scale: MINIMUM_SCALE + (1.0 - MINIMUM_SCALE) * eased_scale,
            visible: self.progress > 0.0,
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
    pub fn is_hidden(&self) -> bool {
        self.progress <= 0.0
    }
}

/// A popup occludes the surface when open or still visibly animating.
#[must_use]
pub fn occludes_surface(state: &State) -> bool {
    state.is_interactive() || !state.is_hidden()
}

#[must_use]
pub fn should_consume_pointer_inside_popup(popup_visible: bool, point_inside_popup: bool) -> bool {
    popup_visible && point_inside_popup
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_source_actions() {
        use ExistingSourceAction::*;
        assert_eq!(
            resolve_existing_source_action(false, true, true),
            OpenAtRequestedAnchor
        );
        assert_eq!(
            resolve_existing_source_action(true, true, true),
            CloseExisting
        );
        assert_eq!(
            resolve_existing_source_action(true, false, true),
            KeepClosing
        );
        assert_eq!(
            resolve_existing_source_action(true, false, false),
            ReopenExisting
        );
    }

    #[test]
    fn animation_state_progresses() {
        let mut state = State::default();
        assert!(!occludes_surface(&state));
        state.open(100);
        assert!(occludes_surface(&state));
        assert!(state.advance(100 + OPEN_DURATION_MS / 2));
        assert!((state.get_visual().progress - 0.5).abs() < 1e-4);
        assert!(state.advance(100 + OPEN_DURATION_MS));
        assert!(!state.is_animating());
        assert_eq!(state.get_visual().progress, 1.0);
        state.close(300);
        assert!(occludes_surface(&state));
        assert!(state.advance(300 + CLOSE_DURATION_MS / 2));
        assert!((state.get_visual().progress - 0.5).abs() < 1e-4);
        assert!(state.advance(300 + CLOSE_DURATION_MS));
        assert!(state.is_hidden());
        assert!(!occludes_surface(&state));
    }

    #[test]
    fn pointer_and_bounds_helpers() {
        assert!(should_dispatch_collection_double_click_press(true, false));
        assert!(!should_dispatch_collection_double_click_press(true, true));
        assert!(should_use_popup_item_bounds(true, true));
        assert!(!should_use_popup_item_bounds(true, false));
        assert!(should_consume_pointer_inside_popup(true, true));
        assert!(!should_consume_pointer_inside_popup(true, false));
    }
}
