//! Start-menu application discovery.

use std::path::{Path, PathBuf};

/// One launchable application found in the Start menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppEntry {
    /// Display name without the shortcut extension.
    pub name: String,
    /// Path passed to the shell when launching.
    pub target: PathBuf,
    /// Shortcut file the entry came from.
    pub source: PathBuf,
}

/// Returns the per-user and all-users Start menu program folders.
#[must_use]
pub fn start_menu_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(appdata) = std::env::var_os("APPDATA") {
        roots.push(
            Path::new(&appdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    if let Some(programdata) = std::env::var_os("PROGRAMDATA") {
        roots.push(
            Path::new(&programdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    roots
}

/// Scans the Start menu shortcuts under `roots`.
///
/// The per-user folder comes first, so a user shortcut wins over an all-users
/// shortcut with the same name. Shortcuts nested in submenus are included.
#[must_use]
pub fn scan_start_menu(roots: &[PathBuf]) -> Vec<AppEntry> {
    let mut apps = Vec::new();
    for root in roots {
        collect(root, 0, &mut apps);
    }

    let mut seen = std::collections::HashSet::new();
    apps.retain(|app| seen.insert(app.name.to_lowercase()));
    apps.sort_by(|left, right| {
        left.name
            .to_lowercase()
            .cmp(&right.name.to_lowercase())
            .then_with(|| left.target.cmp(&right.target))
    });
    apps
}

fn collect(root: &Path, depth: usize, apps: &mut Vec<AppEntry>) {
    if depth > 6 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, depth + 1, apps);
            continue;
        }
        if !is_shortcut(&path) {
            continue;
        }
        let Some(name) = path.file_stem().and_then(|name| name.to_str()) else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        apps.push(AppEntry {
            name: name.to_owned(),
            target: path.clone(),
            source: path,
        });
    }
}

fn is_shortcut(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ["lnk", "url", "appref-ms"]
                .iter()
                .any(|candidate| extension.eq_ignore_ascii_case(candidate))
        })
}

#[cfg(test)]
mod tests {
    use super::scan_start_menu;

    #[test]
    fn scans_nested_shortcuts_and_prefers_the_first_root() {
        let root = std::env::temp_dir().join(format!("neatpane-startmenu-{}", std::process::id()));
        let other = root.join("other");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Tools")).expect("root");
        std::fs::create_dir_all(&other).expect("other");

        std::fs::write(root.join("Browser.lnk"), b"").expect("shortcut");
        std::fs::write(root.join("Tools").join("Editor.lnk"), b"").expect("nested");
        std::fs::write(root.join("Readme.txt"), b"").expect("non-shortcut");
        std::fs::write(other.join("Browser.lnk"), b"").expect("duplicate");

        let apps = scan_start_menu(&[root.clone(), other]);
        let names: Vec<&str> = apps.iter().map(|app| app.name.as_str()).collect();
        assert_eq!(names, ["Browser", "Editor"]);
        assert_eq!(apps[0].target, root.join("Browser.lnk"));

        std::fs::remove_dir_all(&root).expect("cleanup");
    }
}
