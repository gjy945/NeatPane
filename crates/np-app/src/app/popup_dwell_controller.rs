//! Port of the legacy `src/app/popup_dwell_controller.h`.

/// Owns hover-candidate timing for drag-opened collection popups.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PopupDwellController {
    candidate: usize,
    started_at: u32,
}

impl PopupDwellController {
    pub const NO_CANDIDATE: usize = usize::MAX;

    #[must_use]
    pub fn new() -> Self {
        Self {
            candidate: Self::NO_CANDIDATE,
            started_at: 0,
        }
    }

    pub fn track(&mut self, candidate: usize, now: u32) -> bool {
        if self.candidate == candidate {
            return false;
        }
        self.candidate = candidate;
        self.started_at = now;
        true
    }

    pub fn reset(&mut self) {
        self.candidate = Self::NO_CANDIDATE;
        self.started_at = 0;
    }

    /// Cancels a pending candidate when a foreground surface owns the pointer.
    pub fn cancel_if_occluded(&mut self, occluded: bool) -> bool {
        if !occluded {
            return false;
        }
        self.reset();
        true
    }

    #[must_use]
    pub fn is_ready(&self, now: u32, delay: u32) -> bool {
        self.candidate != Self::NO_CANDIDATE && now.wrapping_sub(self.started_at) >= delay
    }

    #[must_use]
    pub fn candidate(&self) -> usize {
        self.candidate
    }
}

impl Default for PopupDwellController {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_and_advances_candidate() {
        let mut controller = PopupDwellController::default();
        assert_eq!(controller.candidate(), PopupDwellController::NO_CANDIDATE);
        assert!(controller.track(2, 1000));
        assert!(!controller.track(2, 1500));
        assert!(!controller.is_ready(1499, 500));
        assert!(controller.is_ready(1500, 500));
        assert!(controller.track(3, 1600));
        assert!(!controller.is_ready(1700, 500));
        assert!(!controller.cancel_if_occluded(false));
        assert!(controller.cancel_if_occluded(true));
        assert_eq!(controller.candidate(), PopupDwellController::NO_CANDIDATE);
    }
}
