//! Port of the legacy `src/shell_item_visibility.h`.

/// Returns the file-name part of `path_or_name`.
#[must_use]
pub fn file_name_of(path_or_name: &str) -> &str {
    let trimmed = path_or_name.trim_end_matches(['\\', '/']);
    match trimmed.rfind(['\\', '/']) {
        Some(separator) => &trimmed[separator + 1..],
        None => trimmed,
    }
}

/// Returns whether the item is always hidden (`desktop.ini`).
#[must_use]
pub fn is_always_hidden(path_or_name: &str) -> bool {
    let name = file_name_of(path_or_name);
    name.eq_ignore_ascii_case("desktop.ini")
}

#[cfg(test)]
mod tests {
    use super::{file_name_of, is_always_hidden};

    #[test]
    fn file_name_ignores_trailing_separators() {
        assert_eq!(file_name_of("C:\\Users\\me\\file.txt"), "file.txt");
        assert_eq!(file_name_of("file.txt/"), "file.txt");
        assert_eq!(file_name_of(""), "");
    }

    #[test]
    fn desktop_ini_is_always_hidden() {
        assert!(is_always_hidden("C:\\Desktop\\DESKTOP.INI"));
        assert!(is_always_hidden("desktop.ini"));
        assert!(!is_always_hidden("desktop.ini.bak"));
        assert!(!is_always_hidden("file.txt"));
    }
}
