//! Port of the legacy `src/wallpaper/local_folder_wallpaper_source.h/.cpp`.

use std::path::Path;

use super::wallpaper_folder_settings::WallpaperFolderSettings;
use super::wallpaper_source::{IWallpaperSource, WallpaperItem, WallpaperKind};

/// Local folder wallpaper source: scans enabled folders from settings.
#[derive(Debug, Clone)]
pub struct LocalFolderWallpaperSource {
    settings: WallpaperFolderSettings,
}

impl LocalFolderWallpaperSource {
    pub fn new(settings: &WallpaperFolderSettings) -> Self {
        Self {
            settings: settings.clone(),
        }
    }
}

fn collect_video_entries(directory: &Path, items: &mut Vec<WallpaperItem>, source_id: &str) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        // skip_permission_denied: unreadable directories are silently skipped.
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = std::fs::metadata(&path) else {
            continue;
        };
        if metadata.is_dir() {
            collect_video_entries(&path, items, source_id);
            continue;
        }
        if !metadata.is_file() {
            continue;
        }
        let extension = path
            .extension()
            .map(|value| format!(".{}", value.to_string_lossy()))
            .unwrap_or_default();
        if !super::wallpaper_playback_settings::is_supported_video_extension(&extension) {
            continue;
        }
        let title = path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        items.push(WallpaperItem {
            path: path.to_string_lossy().to_string(),
            title,
            kind: WallpaperKind::Video,
            is_video: true,
            settable_as_wallpaper: false, // videos use "apply as dynamic wallpaper"
            source_id: source_id.to_string(),
            preview_path: String::new(),
        });
    }
}

fn explicit_file_item(path: &Path, source_id: &str) -> Option<WallpaperItem> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    let extension = path
        .extension()
        .map(|value| format!(".{}", value.to_string_lossy()))
        .unwrap_or_default();
    let title = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    let path_string = path.to_string_lossy().to_string();
    if super::wallpaper_playback_settings::is_supported_video_extension(&extension) {
        Some(WallpaperItem {
            path: path_string,
            title,
            kind: WallpaperKind::Video,
            is_video: true,
            settable_as_wallpaper: false,
            source_id: source_id.to_string(),
            preview_path: String::new(),
        })
    } else if super::folder_scan_rules::is_supported_image_extension(&extension) {
        Some(WallpaperItem {
            path: path_string,
            title,
            kind: WallpaperKind::Image,
            is_video: false,
            settable_as_wallpaper: true,
            source_id: source_id.to_string(),
            preview_path: String::new(),
        })
    } else {
        None
    }
}

impl IWallpaperSource for LocalFolderWallpaperSource {
    fn name(&self) -> &str {
        "Local folders"
    }

    fn id(&self) -> &str {
        "local_folder"
    }

    fn scan(&mut self) -> Vec<WallpaperItem> {
        let mut items = Vec::new();
        let source_id = self.id().to_string();
        for folder in &self.settings.folders {
            if !folder.enabled || folder.path.is_empty() {
                continue;
            }
            // Recursively scan images; directory-level errors skip the folder.
            for image in super::folder_scan_rules::scan_folder_for_images(&folder.path, true, None)
            {
                let title = match image.path.rfind(['\\', '/']) {
                    Some(slash) => image.path[slash + 1..].to_string(),
                    None => image.path.clone(),
                };
                items.push(WallpaperItem {
                    path: image.path,
                    title,
                    kind: WallpaperKind::Image,
                    is_video: false,
                    settable_as_wallpaper: true,
                    source_id: source_id.clone(),
                    preview_path: String::new(),
                });
            }
            // Recursively scan videos (dynamic wallpaper material).
            collect_video_entries(Path::new(&folder.path), &mut items, &source_id);
        }
        // 单独选择/添加的壁纸文件（与目录扫描结果去重）。
        for file in &self.settings.files {
            if file.is_empty() {
                continue;
            }
            let Some(item) = explicit_file_item(Path::new(file), &source_id) else {
                continue;
            };
            let duplicate = items
                .iter()
                .any(|existing| existing.path.eq_ignore_ascii_case(&item.path));
            if !duplicate {
                items.push(item);
            }
        }
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_folder_source_lists_images_and_videos() {
        let dir =
            std::env::temp_dir().join(format!("neatpane_local_wp_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sub = dir.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(dir.join("a.png"), b"x").unwrap();
        std::fs::write(sub.join("b.MP4"), b"x").unwrap();
        std::fs::write(sub.join("c.txt"), b"x").unwrap();

        let mut settings = WallpaperFolderSettings::default();
        settings.folders.push(
            super::super::wallpaper_folder_settings::WallpaperFolderConfig {
                id: "1".to_string(),
                path: dir.to_string_lossy().to_string(),
                enabled: true,
            },
        );
        let mut source = LocalFolderWallpaperSource::new(&settings);
        assert_eq!(source.name(), "Local folders");
        assert_eq!(source.id(), "local_folder");
        let items = source.scan();
        assert_eq!(items.len(), 2);
        let image = items
            .iter()
            .find(|item| item.kind == WallpaperKind::Image)
            .unwrap();
        assert_eq!(image.title, "a.png");
        assert_eq!(image.source_id, "local_folder");
        assert!(image.settable_as_wallpaper);
        let video = items
            .iter()
            .find(|item| item.kind == WallpaperKind::Video)
            .unwrap();
        assert_eq!(video.title, "b.MP4");
        assert!(video.is_video);
        assert!(!video.settable_as_wallpaper);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn local_source_includes_explicit_files_without_duplicates() {
        let dir =
            std::env::temp_dir().join(format!("neatpane_local_wp_files_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let folder_image = dir.join("inside.png");
        let extra_video = dir.join("solo.mp4");
        let extra_image = dir.join("solo.jpg");
        let ignored = dir.join("note.txt");
        for path in [&folder_image, &extra_video, &extra_image, &ignored] {
            std::fs::write(path, b"x").unwrap();
        }

        let mut settings = WallpaperFolderSettings::default();
        settings.folders.push(
            super::super::wallpaper_folder_settings::WallpaperFolderConfig {
                id: "1".to_string(),
                path: dir.to_string_lossy().to_string(),
                enabled: true,
            },
        );
        settings
            .files
            .push(folder_image.to_string_lossy().to_string());
        settings
            .files
            .push(extra_video.to_string_lossy().to_string());
        settings
            .files
            .push(extra_image.to_string_lossy().to_string());
        settings.files.push(ignored.to_string_lossy().to_string());

        let mut source = LocalFolderWallpaperSource::new(&settings);
        let items = source.scan();
        assert_eq!(items.len(), 3);
        assert_eq!(items.iter().filter(|item| item.is_video).count(), 1);
        assert!(items.iter().any(|item| item.title == "solo.jpg"));
        assert!(items.iter().any(|item| item.title == "solo.mp4"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
