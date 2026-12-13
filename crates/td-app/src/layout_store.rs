//! Persists desktop item positions under `%APPDATA%\NeatPane`.

use std::path::{Path, PathBuf};

use td_core::{load_item_layout, save_json_atomic, ItemLayoutDocument, SavedPlacement};

const FILE_NAME: &str = "item-layout.json";

/// Loads saved item positions, or an empty list when none is readable.
#[must_use]
pub fn load() -> Vec<SavedPlacement> {
    let Some(path) = store_path_from_env() else {
        return Vec::new();
    };
    load_item_layout(&path)
        .map(|document| document.placements)
        .unwrap_or_default()
}

/// Saves item positions, ignoring filesystem errors.
pub fn save(placements: &[SavedPlacement]) {
    let Some(path) = store_path_from_env() else {
        return;
    };
    let document = ItemLayoutDocument::new(placements.to_vec());
    let _ = save_json_atomic(&path, &document);
}

fn store_path_from_env() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(store_path(Path::new(&appdata)))
}

fn store_path(appdata: &Path) -> PathBuf {
    appdata.join("NeatPane").join(FILE_NAME)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::store_path;

    #[test]
    fn store_path_lives_under_the_appdata_directory() {
        let path = store_path(Path::new(r"C:\Users\test\AppData\Roaming"));
        assert!(path.ends_with(r"NeatPane\item-layout.json"));
    }
}
