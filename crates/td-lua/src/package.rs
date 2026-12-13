//! Widget package discovery, validation and installation.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// A permission a widget may request from the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WidgetPermission {
    /// Widget-scoped key/value storage.
    Storage,
    /// Outbound network access.
    Network,
    /// Desktop notifications.
    Notifications,
}

/// Parsed `manifest.json` of a widget package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WidgetManifest {
    /// Stable widget id, also the install directory name.
    pub id: String,
    /// Human-readable name.
    pub name: String,
    /// Package version string.
    pub version: String,
    /// Entry script, relative to the package root.
    #[serde(default = "default_entry")]
    pub entry: String,
    /// Requested host permissions.
    #[serde(default)]
    pub permissions: Vec<WidgetPermission>,
}

fn default_entry() -> String {
    "main.lua".to_string()
}

/// Widget package errors.
#[derive(Debug, Error)]
pub enum PackageError {
    /// Filesystem failure.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// Manifest JSON failure.
    #[error("manifest JSON error: {0}")]
    Json(#[from] serde_json::Error),
    /// The id is not a safe directory name.
    #[error("invalid widget id: {0}")]
    InvalidId(String),
    /// The manifest is incomplete or inconsistent.
    #[error("invalid widget manifest: {0}")]
    InvalidManifest(String),
    /// The entry path escapes the package root.
    #[error("the widget entry is outside the package: {0}")]
    UnsafePath(String),
    /// The entry script is missing.
    #[error("the widget entry was not found: {0}")]
    EntryNotFound(String),
    /// A widget with this id is already installed.
    #[error("the widget is already installed: {0}")]
    AlreadyInstalled(String),
    /// No widget with this id is installed.
    #[error("the widget is not installed: {0}")]
    NotInstalled(String),
}

/// A validated widget package.
#[derive(Debug, Clone)]
pub struct WidgetPackage {
    root: PathBuf,
    entry: PathBuf,
    manifest: WidgetManifest,
}

impl WidgetPackage {
    /// Opens and validates a package directory.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self, PackageError> {
        let root = root.into();
        let manifest_path = root.join("manifest.json");
        let data = std::fs::read_to_string(&manifest_path)?;
        let manifest: WidgetManifest = serde_json::from_str(&data)?;
        validate_id(&manifest.id)?;
        if manifest.name.trim().is_empty() {
            return Err(PackageError::InvalidManifest("name is empty".into()));
        }
        if manifest.version.trim().is_empty() {
            return Err(PackageError::InvalidManifest("version is empty".into()));
        }
        if manifest.entry.trim().is_empty() {
            return Err(PackageError::InvalidManifest("entry is empty".into()));
        }

        let relative_entry = Path::new(&manifest.entry);
        if relative_entry.is_absolute()
            || relative_entry.components().any(|component| {
                matches!(
                    component,
                    Component::ParentDir | Component::RootDir | Component::Prefix(_)
                )
            })
        {
            return Err(PackageError::UnsafePath(manifest.entry));
        }

        let canonical_root = root.canonicalize()?;
        let entry = canonical_root.join(relative_entry);
        let canonical_entry = entry
            .canonicalize()
            .map_err(|_| PackageError::EntryNotFound(manifest.entry.clone()))?;
        if !canonical_entry.starts_with(&canonical_root) {
            return Err(PackageError::UnsafePath(manifest.entry));
        }
        if !canonical_entry.is_file() {
            return Err(PackageError::EntryNotFound(manifest.entry));
        }

        Ok(Self {
            root: canonical_root,
            entry: canonical_entry,
            manifest,
        })
    }

    /// Returns the parsed manifest.
    #[must_use]
    pub fn manifest(&self) -> &WidgetManifest {
        &self.manifest
    }

    /// Returns the canonical package root.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Returns the canonical entry script path.
    #[must_use]
    pub fn entry(&self) -> &Path {
        &self.entry
    }

    /// Reads the entry script, rejecting files larger than 1 MiB.
    pub fn script(&self) -> Result<String, PackageError> {
        let metadata = std::fs::metadata(&self.entry)?;
        if metadata.len() > 1024 * 1024 {
            return Err(PackageError::InvalidManifest(
                "entry script is larger than 1 MiB".into(),
            ));
        }
        Ok(std::fs::read_to_string(&self.entry)?)
    }
}

/// Installs and lists widget packages under one root directory.
#[derive(Debug, Clone)]
pub struct WidgetPackageStore {
    root: PathBuf,
}

impl WidgetPackageStore {
    /// Creates a store rooted at `root`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Returns the store root.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Copies a validated package into the store.
    pub fn install(&self, source: &Path) -> Result<WidgetPackage, PackageError> {
        let package = WidgetPackage::open(source)?;
        let id = package.manifest().id.clone();
        std::fs::create_dir_all(&self.root)?;

        let destination = self.root.join(&id);
        if destination.exists() {
            return Err(PackageError::AlreadyInstalled(id));
        }

        let temporary = self.root.join(format!(".tmp-{id}-{}", now_nanos()));
        copy_dir(package.root(), &temporary)?;
        if let Err(error) = std::fs::rename(&temporary, &destination) {
            let _ = std::fs::remove_dir_all(&temporary);
            return Err(error.into());
        }

        WidgetPackage::open(destination)
    }

    /// Lists installed manifests, sorted by id.
    pub fn list(&self) -> Result<Vec<WidgetManifest>, PackageError> {
        let mut manifests = Vec::new();
        let entries = match std::fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(manifests),
            Err(error) => return Err(error.into()),
        };

        for entry in entries {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let name = entry.file_name();
            if name.to_string_lossy().starts_with(".tmp-") {
                continue;
            }
            if let Ok(package) = WidgetPackage::open(entry.path()) {
                manifests.push(package.manifest().clone());
            }
        }

        manifests.sort_by(|left, right| left.id.cmp(&right.id));
        Ok(manifests)
    }

    /// Removes an installed widget.
    pub fn remove(&self, id: &str) -> Result<(), PackageError> {
        validate_id(id)?;
        match std::fs::remove_dir_all(self.root.join(id)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Err(PackageError::NotInstalled(id.to_string()))
            }
            Err(error) => Err(error.into()),
        }
    }
}

fn validate_id(id: &str) -> Result<(), PackageError> {
    let valid = !id.is_empty()
        && id.len() <= 64
        && id != "."
        && id != ".."
        && id.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')
        });
    if valid {
        Ok(())
    } else {
        Err(PackageError::InvalidId(id.to_string()))
    }
}

fn copy_dir(source: &Path, destination: &Path) -> Result<(), PackageError> {
    std::fs::create_dir_all(destination)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            return Err(PackageError::UnsafePath(entry.path().display().to_string()));
        }
        let target = destination.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else if file_type.is_file() {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn now_nanos() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn write_package(root: &Path, manifest: &str, script: &str) {
        std::fs::create_dir_all(root.join("assets")).expect("assets dir");
        std::fs::write(root.join("manifest.json"), manifest).expect("manifest");
        std::fs::write(root.join("main.lua"), script).expect("script");
    }

    #[test]
    fn opens_a_valid_package() {
        let directory = tempdir().expect("tempdir");
        let root = directory.path().join("hello");
        write_package(
            &root,
            r#"{"id":"hello","name":"Hello","version":"1.0.0","entry":"main.lua"}"#,
            "return 1",
        );
        let package = WidgetPackage::open(&root).expect("open");
        assert_eq!(package.manifest().id, "hello");
        assert_eq!(package.manifest().entry, "main.lua");
        assert_eq!(package.script().expect("script"), "return 1");
    }

    #[test]
    fn rejects_parent_directory_entries() {
        let directory = tempdir().expect("tempdir");
        let root = directory.path().join("evil");
        std::fs::create_dir_all(&root).expect("package dir");
        std::fs::write(
            root.join("manifest.json"),
            r#"{"id":"evil","name":"Evil","version":"1.0.0","entry":"../outside.lua"}"#,
        )
        .expect("manifest");
        assert!(matches!(
            WidgetPackage::open(&root),
            Err(PackageError::UnsafePath(_))
        ));
    }

    #[test]
    fn rejects_invalid_ids() {
        let directory = tempdir().expect("tempdir");
        let root = directory.path().join("bad");
        std::fs::create_dir_all(&root).expect("package dir");
        std::fs::write(
            root.join("manifest.json"),
            r#"{"id":"../bad","name":"Bad","version":"1.0.0","entry":"main.lua"}"#,
        )
        .expect("manifest");
        std::fs::write(root.join("main.lua"), "").expect("script");
        assert!(matches!(
            WidgetPackage::open(&root),
            Err(PackageError::InvalidId(_))
        ));
    }

    #[test]
    fn store_installs_lists_and_removes() {
        let directory = tempdir().expect("tempdir");
        let source = directory.path().join("source");
        write_package(
            &source,
            r#"{"id":"hello","name":"Hello","version":"1.0.0","entry":"main.lua"}"#,
            "return 1",
        );
        let store = WidgetPackageStore::new(directory.path().join("store"));

        store.install(&source).expect("install");
        assert_eq!(store.list().expect("list")[0].id, "hello");
        assert!(matches!(
            store.install(&source),
            Err(PackageError::AlreadyInstalled(_))
        ));

        store.remove("hello").expect("remove");
        assert!(store.list().expect("list").is_empty());
        assert!(matches!(
            store.remove("hello"),
            Err(PackageError::NotInstalled(_))
        ));
    }
}
