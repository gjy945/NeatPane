//! Port of the legacy `src/desktop_window_discovery_rules.h`.

/// Whether a candidate window process belongs to Explorer's shell process.
#[must_use]
pub const fn is_explorer_desktop_view_process(
    candidate_process_id: u32,
    shell_process_id: u32,
) -> bool {
    candidate_process_id != 0 && shell_process_id != 0 && candidate_process_id == shell_process_id
}

#[cfg(test)]
mod tests {
    use super::is_explorer_desktop_view_process;

    #[test]
    fn only_nonzero_matching_processes_qualify() {
        assert!(is_explorer_desktop_view_process(42, 42));
        assert!(!is_explorer_desktop_view_process(42, 43));
        assert!(!is_explorer_desktop_view_process(0, 0));
        assert!(!is_explorer_desktop_view_process(42, 0));
    }
}
