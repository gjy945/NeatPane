//! Port of the legacy `src/app/shell_item_action_rules.h`.

use crate::shortcut_application_rules::equals_ignore_case;

pub fn is_administrator_runnable_extension(extension: &str) -> bool {
    let extension: Vec<u16> = extension.encode_utf16().collect();
    [
        ".exe", ".com", ".bat", ".cmd", ".msi", ".msc", ".cpl", ".scr", ".lnk",
    ]
    .iter()
    .any(|candidate| {
        let candidate: Vec<u16> = candidate.encode_utf16().collect();
        equals_ignore_case(&extension, &candidate)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn administrator_extensions() {
        assert!(is_administrator_runnable_extension(".exe"));
        assert!(is_administrator_runnable_extension(".LNK"));
        assert!(is_administrator_runnable_extension(".msc"));
        assert!(!is_administrator_runnable_extension(".txt"));
        assert!(!is_administrator_runnable_extension("exe"));
    }
}
