//! Port of the legacy `src/folder_self_drop_rules.h`.

/// Normalises a folder path for self-containment comparison.
#[must_use]
pub fn normalize_folder_path(mut path: String) -> String {
    while path.ends_with('\\') || path.ends_with('/') {
        path.pop();
    }
    let mut normalized = String::with_capacity(path.len());
    for ch in path.chars() {
        if ch == '/' {
            normalized.push('\\');
        } else {
            normalized.push(ch.to_ascii_uppercase());
        }
    }
    normalized
}

/// Returns whether the target folder equals or lies inside a source folder.
#[must_use]
pub fn is_self_contained_folder_drop(source_paths: &[String], target_folder: &str) -> bool {
    let target = normalize_folder_path(target_folder.to_owned());
    if target.is_empty() {
        return false;
    }

    for source in source_paths {
        let normalized = normalize_folder_path(source.clone());
        if normalized.is_empty() {
            continue;
        }
        if normalized == target {
            return true;
        }
        if target.len() > normalized.len()
            && target.as_bytes()[..normalized.len()] == *normalized.as_bytes()
        {
            let separator = target.as_bytes()[normalized.len()];
            if separator == b'\\' || separator == b'/' {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::{is_self_contained_folder_drop, normalize_folder_path};

    #[test]
    fn normalization_strips_trailing_separators_and_uppercases() {
        assert_eq!(
            normalize_folder_path("c:/users/me/".to_owned()),
            "C:\\USERS\\ME"
        );
        assert_eq!(normalize_folder_path("C:\\".to_owned()), "C:");
        assert_eq!(normalize_folder_path(String::new()), "");
    }

    #[test]
    fn dropping_into_self_or_child_is_rejected() {
        let sources = vec!["C:\\Users\\me\\Docs".to_owned()];
        assert!(is_self_contained_folder_drop(
            &sources,
            "c:\\users\\me\\docs\\"
        ));
        assert!(is_self_contained_folder_drop(
            &sources,
            "C:\\Users\\me\\Docs\\Sub"
        ));
        assert!(!is_self_contained_folder_drop(
            &sources,
            "C:\\Users\\me\\Documents"
        ));
        assert!(!is_self_contained_folder_drop(&sources, ""));
    }
}
