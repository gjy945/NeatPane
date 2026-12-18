//! Pinned taskbar shortcut discovery for the Shell Bar app strip.
//!
//! Reads the same shortcuts Explorer exposes on the taskbar
//! (`%APPDATA%\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar`)
//! so the bar mirrors the user's pinned apps without a separate store.

use std::path::Path;

use windows::Win32::Graphics::Direct2D::ID2D1Bitmap;

/// One pinned application with its cached D2D icon.
pub struct PinnedApp {
    pub name: String,
    pub path: String,
    pub icon: Option<ID2D1Bitmap>,
}

fn is_shortcut_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".lnk") && lower.len() > 4
}

fn display_name_from_file(name: &str) -> String {
    name.strip_suffix(".lnk")
        .or_else(|| name.strip_suffix(".LNK"))
        .unwrap_or(name)
        .to_owned()
}

/// Returns `(display_name, shortcut_path)` sorted by shortcut name.
pub fn load_pinned_shortcuts() -> Vec<(String, String)> {
    let Some(appdata) = std::env::var_os("APPDATA") else {
        return Vec::new();
    };
    let folder = Path::new(&appdata)
        .join("Microsoft")
        .join("Internet Explorer")
        .join("Quick Launch")
        .join("User Pinned")
        .join("TaskBar");
    let Ok(entries) = std::fs::read_dir(&folder) else {
        return Vec::new();
    };
    let mut shortcuts: Vec<(String, String)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !is_shortcut_name(&name) {
                return None;
            }
            let path = entry.path();
            if !path.is_file() {
                return None;
            }
            Some((display_name_from_file(&name), path.to_string_lossy().into_owned()))
        })
        .collect();
    shortcuts.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    shortcuts.truncate(12);
    shortcuts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_names_are_filtered_and_stripped() {
        assert!(is_shortcut_name("Notepad.lnk"));
        assert!(!is_shortcut_name(".lnk"));
        assert!(!is_shortcut_name("notes.txt"));
        assert_eq!(display_name_from_file("Notepad.lnk"), "Notepad");
        assert_eq!(display_name_from_file("Notes"), "Notes");
    }
}
