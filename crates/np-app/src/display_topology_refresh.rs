//! Port of the legacy `src/display_topology_refresh.h`.

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Action {
    #[default]
    None,
    ApplyTopology,
    ResynchronizeWindow,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Bounds {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// Returns whether the new virtual desktop exposes pixels outside the native
/// window's original allocation.
#[must_use]
pub const fn extends_beyond(previous: &Bounds, current: &Bounds) -> bool {
    current.left < previous.left
        || current.top < previous.top
        || current.right > previous.right
        || current.bottom > previous.bottom
}

/// Decides whether a display notification needs layout work or only a second
/// native-window synchronization pass.
#[must_use]
pub const fn resolve_action(
    topology_changed: bool,
    window_synchronization_pending: bool,
    window_bounds_out_of_sync: bool,
) -> Action {
    if topology_changed {
        Action::ApplyTopology
    } else if window_synchronization_pending || window_bounds_out_of_sync {
        Action::ResynchronizeWindow
    } else {
        Action::None
    }
}

#[cfg(test)]
mod tests {
    use super::{extends_beyond, resolve_action, Action, Bounds};

    #[test]
    fn shrinking_inside_bounds_does_not_extend() {
        let previous = Bounds {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let inside = Bounds {
            left: 100,
            top: 100,
            right: 800,
            bottom: 600,
        };
        assert!(!extends_beyond(&previous, &inside));
    }

    #[test]
    fn any_outward_edge_extends() {
        let previous = Bounds::default();
        assert!(extends_beyond(
            &previous,
            &Bounds {
                left: -1,
                ..Bounds::default()
            }
        ));
        assert!(extends_beyond(
            &previous,
            &Bounds {
                right: 1,
                ..Bounds::default()
            }
        ));
        assert!(extends_beyond(
            &previous,
            &Bounds {
                bottom: 1,
                ..Bounds::default()
            }
        ));
    }

    #[test]
    fn topology_change_wins_over_resync() {
        assert_eq!(resolve_action(true, true, true), Action::ApplyTopology);
        assert_eq!(
            resolve_action(false, true, false),
            Action::ResynchronizeWindow
        );
        assert_eq!(
            resolve_action(false, false, true),
            Action::ResynchronizeWindow
        );
        assert_eq!(resolve_action(false, false, false), Action::None);
    }
}
