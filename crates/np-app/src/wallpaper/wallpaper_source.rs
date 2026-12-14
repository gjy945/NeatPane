//! Port of the legacy `src/wallpaper/wallpaper_source.h`.

/// Wallpaper item kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WallpaperKind {
    #[default]
    Unknown,
    /// Static image (jpg/png/bmp/webp) that can be set as the system wallpaper.
    Image,
    /// Video (mp4/webm/mkv/avi) that can be played dynamically.
    Video,
    /// Wallpaper Engine scene (`scene.json`); cannot be played here.
    Scene,
    /// Wallpaper Engine web page (`index.html`); cannot be played here.
    Web,
    /// Wallpaper Engine application/program; cannot be played here.
    Application,
}

/// One wallpaper item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WallpaperItem {
    /// Full image/video path or workshop project main file.
    pub path: String,
    /// Display name (defaults to file name).
    pub title: String,
    /// Item kind.
    pub kind: WallpaperKind,
    /// Video shorthand equivalent to `kind == Video`.
    pub is_video: bool,
    /// Whether it can be set as the system desktop wallpaper.
    pub settable_as_wallpaper: bool,
    /// Source id: `"local_folder"` / `"wallpaper_engine"`.
    pub source_id: String,
    /// Preview image path; empty falls back to `path`.
    pub preview_path: String,
}

impl Default for WallpaperItem {
    fn default() -> Self {
        Self {
            path: String::new(),
            title: String::new(),
            kind: WallpaperKind::Unknown,
            is_video: false,
            settable_as_wallpaper: true,
            source_id: String::new(),
            preview_path: String::new(),
        }
    }
}

impl WallpaperItem {
    /// Static image path actually used when setting the system wallpaper.
    pub fn wallpaper_file_for_system(&self) -> String {
        if !self.preview_path.is_empty() && !self.preview_path.contains(".json") {
            self.preview_path.clone()
        } else {
            self.path.clone()
        }
    }

    /// Whether this item requires the Wallpaper Engine renderer.
    pub fn requires_engine(&self) -> bool {
        matches!(
            self.kind,
            WallpaperKind::Scene | WallpaperKind::Web | WallpaperKind::Application
        )
    }
}

/// Wallpaper source interface. Implementations must be thread-safe because
/// scanning may run on a background thread.
pub trait IWallpaperSource {
    /// Display name of the source.
    fn name(&self) -> &str;
    /// Source identifier.
    fn id(&self) -> &str;
    /// Scans the source and returns all wallpaper items.
    fn scan(&mut self) -> Vec<WallpaperItem>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wallpaper_file_prefers_non_json_preview() {
        let mut item = WallpaperItem {
            path: "C:\\a\\pkg.json".into(),
            preview_path: "C:\\a\\preview.jpg".into(),
            ..Default::default()
        };
        assert_eq!(item.wallpaper_file_for_system(), "C:\\a\\preview.jpg");
        item.preview_path = "C:\\a\\scene.json".into();
        assert_eq!(item.wallpaper_file_for_system(), "C:\\a\\pkg.json");
        item.preview_path.clear();
        assert_eq!(item.wallpaper_file_for_system(), "C:\\a\\pkg.json");
    }

    #[test]
    fn requires_engine_kinds() {
        assert!(WallpaperItem {
            kind: WallpaperKind::Scene,
            ..Default::default()
        }
        .requires_engine());
        assert!(WallpaperItem {
            kind: WallpaperKind::Web,
            ..Default::default()
        }
        .requires_engine());
        assert!(WallpaperItem {
            kind: WallpaperKind::Application,
            ..Default::default()
        }
        .requires_engine());
        assert!(!WallpaperItem {
            kind: WallpaperKind::Image,
            ..Default::default()
        }
        .requires_engine());
        assert!(!WallpaperItem::default().requires_engine());
    }
}
