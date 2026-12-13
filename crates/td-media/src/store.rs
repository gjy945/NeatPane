//! Asynchronous wallpaper import and storage.
//!
//! Each wallpaper lives in `<root>/<id>/` with a `manifest.json` and one
//! `source.<ext>` payload. Imports are written to a temporary directory and
//! renamed into place, so a crash never leaves a half-written package visible.

use std::hash::{Hash, Hasher};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Current on-disk wallpaper manifest version.
pub const WALLPAPER_STORE_SCHEMA_VERSION: u32 = 1;

/// Kind of wallpaper payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WallpaperKind {
    /// A video rendered by libmpv.
    Video,
    /// An HTML package rendered by WebView2.
    Html,
    /// A static image.
    Image,
}

impl WallpaperKind {
    const fn default_extension(self) -> &'static str {
        match self {
            Self::Video => "mp4",
            Self::Html => "html",
            Self::Image => "png",
        }
    }
}

/// Persisted metadata for one wallpaper.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WallpaperManifest {
    /// Manifest schema version.
    pub schema_version: u32,
    /// Stable wallpaper identifier, also used as the directory name.
    pub id: String,
    /// Payload kind.
    pub kind: WallpaperKind,
    /// Payload filename inside the wallpaper directory.
    pub source: String,
    /// Import time as a Unix timestamp.
    pub imported_at_unix: u64,
}

/// A loaded wallpaper entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WallpaperEntry {
    /// Stable wallpaper identifier.
    pub id: String,
    /// Payload kind.
    pub kind: WallpaperKind,
    /// Absolute path to the payload.
    pub source: PathBuf,
    /// Import time as a Unix timestamp.
    pub imported_at_unix: u64,
}

/// Bytes and a suggested extension returned by a downloader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadedFile {
    /// Downloaded payload.
    pub bytes: Vec<u8>,
    /// Suggested extension, without the leading dot.
    pub extension: String,
}

/// Error returned by a [`Downloader`].
#[derive(Debug, Error)]
#[error("download failed: {0}")]
pub struct DownloadError(pub String);

/// Fetches wallpaper bytes from a URL.
#[allow(async_fn_in_trait)] // The app owns the runtime; Send futures are a later refinement.
pub trait Downloader {
    /// Downloads one wallpaper payload.
    async fn download(&self, url: &str) -> Result<DownloadedFile, DownloadError>;
}

/// Wallpaper store errors.
#[derive(Debug, Error)]
pub enum StoreError {
    /// Filesystem failure.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// Manifest JSON failure.
    #[error("manifest JSON error: {0}")]
    Json(#[from] serde_json::Error),
    /// The id is not a safe directory name.
    #[error("invalid wallpaper id: {0}")]
    InvalidId(String),
    /// The manifest is inconsistent.
    #[error("invalid wallpaper manifest: {0}")]
    InvalidManifest(String),
    /// The manifest schema is newer than this build.
    #[error("unsupported wallpaper store schema: {0}")]
    UnsupportedSchema(u32),
    /// No wallpaper with this id exists.
    #[error("wallpaper not found: {0}")]
    NotFound(String),
    /// A wallpaper with this id already exists.
    #[error("wallpaper already exists: {0}")]
    AlreadyExists(String),
    /// The manifest points at a payload that is missing.
    #[error("the wallpaper source is missing: {0}")]
    MissingSource(String),
    /// An empty payload was rejected.
    #[error("the wallpaper payload is empty")]
    EmptyPayload,
    /// The downloader failed.
    #[error("download failed: {0}")]
    Download(String),
}

/// Filesystem-backed wallpaper store.
#[derive(Debug, Clone)]
pub struct WallpaperStore {
    root: PathBuf,
}

impl WallpaperStore {
    /// Creates a store rooted at `root`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Returns the store root.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Imports a local file.
    pub async fn import(
        &self,
        source: &Path,
        kind: WallpaperKind,
    ) -> Result<WallpaperEntry, StoreError> {
        let bytes = tokio::fs::read(source).await?;
        let extension = source
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_else(|| kind.default_extension());
        let id = new_id(&format!("{}:{}", source.display(), now_nanos()));
        self.import_bytes(&id, kind, &bytes, extension).await
    }

    /// Downloads and imports a wallpaper through `downloader`.
    pub async fn download<D: Downloader>(
        &self,
        downloader: &D,
        url: &str,
        kind: WallpaperKind,
    ) -> Result<WallpaperEntry, StoreError> {
        let file = downloader
            .download(url)
            .await
            .map_err(|error| StoreError::Download(error.to_string()))?;
        let id = new_id(url);
        self.import_bytes(&id, kind, &file.bytes, &file.extension)
            .await
    }

    /// Imports raw bytes under an explicit id.
    pub async fn import_bytes(
        &self,
        id: &str,
        kind: WallpaperKind,
        bytes: &[u8],
        extension: &str,
    ) -> Result<WallpaperEntry, StoreError> {
        validate_id(id)?;
        if bytes.is_empty() {
            return Err(StoreError::EmptyPayload);
        }

        let extension = normalize_extension(extension, kind);
        let source_name = format!("source.{extension}");
        let temporary = self.root.join(format!(".tmp-{id}-{}", now_nanos()));
        let destination = self.root.join(id);
        tokio::fs::create_dir_all(&temporary).await?;

        let result: Result<WallpaperEntry, StoreError> = async {
            tokio::fs::write(temporary.join(&source_name), bytes).await?;
            let imported_at_unix = now_unix();
            let manifest = WallpaperManifest {
                schema_version: WALLPAPER_STORE_SCHEMA_VERSION,
                id: id.to_string(),
                kind,
                source: source_name.clone(),
                imported_at_unix,
            };
            let json = serde_json::to_vec_pretty(&manifest)?;
            tokio::fs::write(temporary.join("manifest.json"), json).await?;
            if tokio::fs::try_exists(&destination).await? {
                return Err(StoreError::AlreadyExists(id.to_string()));
            }
            tokio::fs::rename(&temporary, &destination).await?;
            Ok(WallpaperEntry {
                id: id.to_string(),
                kind,
                source: destination.join(source_name),
                imported_at_unix,
            })
        }
        .await;

        if result.is_err() {
            let _ = tokio::fs::remove_dir_all(&temporary).await;
        }
        result
    }

    /// Lists wallpaper packages, newest first.
    pub async fn list(&self) -> Result<Vec<WallpaperEntry>, StoreError> {
        let mut entries = Vec::new();
        let mut directory = match tokio::fs::read_dir(&self.root).await {
            Ok(directory) => directory,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(entries),
            Err(error) => return Err(error.into()),
        };

        while let Some(entry) = directory.next_entry().await? {
            if !entry.file_type().await?.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(".tmp-") {
                continue;
            }
            if let Ok(wallpaper) = read_entry(&entry.path()).await {
                entries.push(wallpaper);
            }
        }

        entries.sort_by(|left, right| {
            right
                .imported_at_unix
                .cmp(&left.imported_at_unix)
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(entries)
    }

    /// Loads one wallpaper by id.
    pub async fn get(&self, id: &str) -> Result<WallpaperEntry, StoreError> {
        validate_id(id)?;
        let directory = self.root.join(id);
        match tokio::fs::metadata(&directory).await {
            Ok(metadata) if metadata.is_dir() => read_entry(&directory).await,
            Ok(_) => Err(StoreError::NotFound(id.to_string())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Err(StoreError::NotFound(id.to_string()))
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Removes a wallpaper and its payload.
    pub async fn remove(&self, id: &str) -> Result<(), StoreError> {
        validate_id(id)?;
        match tokio::fs::remove_dir_all(self.root.join(id)).await {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Err(StoreError::NotFound(id.to_string()))
            }
            Err(error) => Err(error.into()),
        }
    }
}

async fn read_entry(directory: &Path) -> Result<WallpaperEntry, StoreError> {
    let data = tokio::fs::read(directory.join("manifest.json")).await?;
    let manifest: WallpaperManifest = serde_json::from_slice(&data)?;
    if manifest.schema_version != WALLPAPER_STORE_SCHEMA_VERSION {
        return Err(StoreError::UnsupportedSchema(manifest.schema_version));
    }
    validate_id(&manifest.id)?;

    let directory_name = directory
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    if manifest.id != directory_name {
        return Err(StoreError::InvalidManifest(
            "manifest id does not match its directory".into(),
        ));
    }

    let source_relative = Path::new(&manifest.source);
    let mut components = source_relative.components();
    let is_single_file =
        matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none();
    if !is_single_file {
        return Err(StoreError::InvalidManifest(
            "manifest source must be a single file name".into(),
        ));
    }

    let source = directory.join(source_relative);
    match tokio::fs::metadata(&source).await {
        Ok(metadata) if metadata.is_file() => Ok(WallpaperEntry {
            id: manifest.id,
            kind: manifest.kind,
            source,
            imported_at_unix: manifest.imported_at_unix,
        }),
        _ => Err(StoreError::MissingSource(manifest.source)),
    }
}

fn validate_id(id: &str) -> Result<(), StoreError> {
    let valid = !id.is_empty()
        && id.len() <= 128
        && id != "."
        && id != ".."
        && id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'));
    if valid {
        Ok(())
    } else {
        Err(StoreError::InvalidId(id.to_string()))
    }
}

fn normalize_extension(extension: &str, kind: WallpaperKind) -> String {
    let cleaned: String = extension
        .trim_start_matches('.')
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(8)
        .collect::<String>()
        .to_ascii_lowercase();
    if cleaned.is_empty() {
        kind.default_extension().to_string()
    } else {
        cleaned
    }
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn now_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

fn new_id(seed: &str) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    seed.hash(&mut hasher);
    now_nanos().hash(&mut hasher);
    format!("wp-{:016x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    struct FakeDownloader;

    impl Downloader for FakeDownloader {
        async fn download(&self, url: &str) -> Result<DownloadedFile, DownloadError> {
            Ok(DownloadedFile {
                bytes: format!("payload from {url}").into_bytes(),
                extension: "webm".into(),
            })
        }
    }

    #[tokio::test]
    async fn import_list_get_and_remove() {
        let directory = tempdir().expect("tempdir");
        let store = WallpaperStore::new(directory.path().join("wallpapers"));

        let entry = store
            .import_bytes("wp-demo", WallpaperKind::Video, b"video-bytes", "mp4")
            .await
            .expect("import");
        assert_eq!(entry.id, "wp-demo");
        assert_eq!(entry.kind, WallpaperKind::Video);
        assert!(entry.source.exists());

        let listed = store.list().await.expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, "wp-demo");

        let loaded = store.get("wp-demo").await.expect("get");
        assert_eq!(loaded.source, entry.source);
        assert_eq!(
            tokio::fs::read(&loaded.source).await.expect("read"),
            b"video-bytes"
        );

        store.remove("wp-demo").await.expect("remove");
        assert!(store.list().await.expect("list").is_empty());
        assert!(matches!(
            store.get("wp-demo").await,
            Err(StoreError::NotFound(_))
        ));
    }

    #[tokio::test]
    async fn rejects_path_traversal_ids() {
        let directory = tempdir().expect("tempdir");
        let store = WallpaperStore::new(directory.path());

        assert!(matches!(
            store
                .import_bytes("../escape", WallpaperKind::Image, b"x", "png")
                .await,
            Err(StoreError::InvalidId(_))
        ));
        assert!(matches!(
            store.get("../escape").await,
            Err(StoreError::InvalidId(_))
        ));
        assert!(matches!(
            store.remove("..").await,
            Err(StoreError::InvalidId(_))
        ));
    }

    #[tokio::test]
    async fn downloads_through_the_downloader_trait() {
        let directory = tempdir().expect("tempdir");
        let store = WallpaperStore::new(directory.path());
        let entry = store
            .download(
                &FakeDownloader,
                "https://example.invalid/clip",
                WallpaperKind::Video,
            )
            .await
            .expect("download");
        assert_eq!(entry.kind, WallpaperKind::Video);
        assert_eq!(
            entry.source.extension().and_then(|ext| ext.to_str()),
            Some("webm")
        );
        assert_eq!(
            tokio::fs::read(&entry.source).await.expect("read"),
            b"payload from https://example.invalid/clip"
        );
    }

    #[tokio::test]
    async fn duplicate_ids_are_rejected() {
        let directory = tempdir().expect("tempdir");
        let store = WallpaperStore::new(directory.path());
        store
            .import_bytes("wp-same", WallpaperKind::Image, b"one", "png")
            .await
            .expect("first import");
        assert!(matches!(
            store
                .import_bytes("wp-same", WallpaperKind::Image, b"two", "png")
                .await,
            Err(StoreError::AlreadyExists(_))
        ));
    }
}
