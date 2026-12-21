//! Port of the legacy `src/wallpaper/wallpaper_engine_source.h/.cpp`.

use std::path::Path;

use windows::core::PCWSTR;

use super::wallpaper_engine_rules::parse_wallpaper_engine_project;
use super::wallpaper_source::{IWallpaperSource, WallpaperItem, WallpaperKind};

/// Wallpaper Engine workshop wallpaper source.
#[derive(Debug, Default, Clone, Copy)]
pub struct WallpaperEngineSource;

const STEAM_REGISTRY_KEY: &str = "Software\\Valve\\Steam";
const STEAM_REGISTRY_VALUE: &str = "SteamPath";

/// Windows 路径比较键：忽略大小写与斜杠方向差异。
///
/// 注册表返回的 Steam 路径可能是 `f:/steam`，而 libraryfolders.vdf 中是
/// `F:\steam`；字符串直接比较会当成两个库，导致同一个工坊目录被扫描两次、
/// 列表里每张壁纸重复出现。
fn normalize_path_key(path: &str) -> String {
    path.replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

fn trim_nul_units(mut value: Vec<u16>) -> String {
    while value.last() == Some(&0) {
        value.pop();
    }
    String::from_utf16_lossy(&value)
}

fn read_steam_path_from_registry() -> String {
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY_CURRENT_USER, KEY_READ, REG_EXPAND_SZ,
        REG_SZ,
    };
    let key_name: Vec<u16> = STEAM_REGISTRY_KEY.encode_utf16().chain(Some(0)).collect();
    let mut key = windows::Win32::System::Registry::HKEY::default();
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(key_name.as_ptr()),
            Some(0),
            KEY_READ,
            &mut key,
        )
    };
    if opened != windows::Win32::Foundation::ERROR_SUCCESS {
        return String::new();
    }
    let value_name: Vec<u16> = STEAM_REGISTRY_VALUE.encode_utf16().chain(Some(0)).collect();
    let mut reg_type = windows::Win32::System::Registry::REG_VALUE_TYPE::default();
    let mut bytes = 0u32;
    let mut result = String::new();
    let queried = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(value_name.as_ptr()),
            None,
            Some(&mut reg_type),
            None,
            Some(&mut bytes),
        )
    };
    if queried == windows::Win32::Foundation::ERROR_SUCCESS
        && (reg_type == REG_SZ || reg_type == REG_EXPAND_SZ)
        && bytes > 0
    {
        let mut value = vec![0u16; (bytes / 2) as usize];
        let read = unsafe {
            RegQueryValueExW(
                key,
                PCWSTR(value_name.as_ptr()),
                None,
                Some(&mut reg_type),
                Some(value.as_mut_ptr() as *mut u8),
                Some(&mut bytes),
            )
        };
        if read == windows::Win32::Foundation::ERROR_SUCCESS {
            // SteamPath often uses forward slashes; normalize to backslashes.
            for unit in &mut value {
                if *unit == b'/' as u16 {
                    *unit = b'\\' as u16;
                }
            }
            result = trim_nul_units(value);
        }
    }
    unsafe {
        let _ = RegCloseKey(key);
    }
    result
}

fn path_exists(path: &Path) -> bool {
    std::fs::metadata(path).is_ok()
}

impl WallpaperEngineSource {
    /// Returns the probed Wallpaper Engine install root; empty when not found.
    pub fn locate_install_root() -> String {
        let steam_path = read_steam_path_from_registry();
        if !steam_path.is_empty() {
            let candidate = Path::new(&steam_path)
                .join("steamapps")
                .join("common")
                .join("wallpaper_engine");
            if path_exists(&candidate) {
                return candidate.to_string_lossy().to_string();
            }
        }

        let mut program_files_x86 = [0u8; 260];
        let ok = unsafe {
            windows::Win32::UI::Shell::SHGetSpecialFolderPathA(
                None,
                &mut program_files_x86,
                windows::Win32::UI::Shell::CSIDL_PROGRAM_FILESX86 as i32,
                false,
            )
        };
        if ok.as_bool() {
            let len = program_files_x86
                .iter()
                .position(|&byte| byte == 0)
                .unwrap_or(program_files_x86.len());
            let root = String::from_utf8_lossy(&program_files_x86[..len]).to_string();
            let candidate = Path::new(&root)
                .join("Steam")
                .join("steamapps")
                .join("common")
                .join("wallpaper_engine");
            if path_exists(&candidate) {
                return candidate.to_string_lossy().to_string();
            }
        }
        String::new()
    }

    /// Collects every workshop project directory containing project.json.
    fn collect_project_directories() -> Vec<String> {
        let mut directories: Vec<String> = Vec::new();
        let mut directory_keys: Vec<String> = Vec::new();
        let mut libraries: Vec<String> = Vec::new();
        let steam_path = read_steam_path_from_registry();
        if !steam_path.is_empty() {
            libraries.push(steam_path);
        } else {
            libraries.push("C:\\Program Files (x86)\\Steam".to_string());
        }

        let initial_libraries = libraries.clone();
        for library in &initial_libraries {
            let vdf_path = Path::new(library)
                .join("steamapps")
                .join("libraryfolders.vdf");
            let Ok(bytes) = std::fs::read(&vdf_path) else {
                continue;
            };
            if bytes.is_empty() {
                continue;
            }
            let vdf = String::from_utf8_lossy(&bytes);
            for parsed in super::wallpaper_engine_rules::parse_steam_library_folders(&vdf) {
                if !libraries
                    .iter()
                    .any(|existing| normalize_path_key(existing) == normalize_path_key(&parsed))
                {
                    libraries.push(parsed);
                }
            }
        }

        let mut unique_libraries: Vec<String> = Vec::new();
        for library in &libraries {
            let key = normalize_path_key(library);
            if !unique_libraries
                .iter()
                .any(|existing| normalize_path_key(existing) == key)
            {
                unique_libraries.push(library.clone());
            }
        }
        for library in &unique_libraries {
            let content_root =
                super::wallpaper_engine_rules::wallpaper_engine_workshop_content_path(library);
            let content_path = Path::new(&content_root);
            if !content_path.exists() {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(content_path) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let text = path.to_string_lossy().to_string();
                let key = normalize_path_key(&text);
                if directory_keys.iter().any(|existing| existing == &key) {
                    continue;
                }
                directory_keys.push(key);
                directories.push(text);
            }
        }
        directories
    }
}

impl IWallpaperSource for WallpaperEngineSource {
    fn name(&self) -> &str {
        "Wallpaper Engine"
    }

    fn id(&self) -> &str {
        "wallpaper_engine"
    }

    fn scan(&mut self) -> Vec<WallpaperItem> {
        let mut items = Vec::new();
        let source_id = self.id().to_string();
        for dir in Self::collect_project_directories() {
            let result = parse_wallpaper_engine_project(&dir);
            if !result.ok {
                continue;
            }
            let mut item = WallpaperItem {
                path: Path::new(&dir)
                    .join(&result.project.file)
                    .to_string_lossy()
                    .to_string(),
                title: result.project.title.clone(),
                is_video: result.project.project_type == "video",
                source_id: source_id.clone(),
                ..Default::default()
            };
            let has_preview = !result.project.preview_path.is_empty();
            item.preview_path = if has_preview {
                result.project.preview_path.clone()
            } else {
                item.path.clone()
            };
            // Classify by WE project type: scene/web/application need the WE
            // renderer and cannot be played here, so they are hidden.
            let we_type = result.project.project_type.as_str();
            let is_scene_like = we_type == "scene" || we_type == "web" || we_type == "application";
            if is_scene_like {
                continue;
            }
            if we_type == "video" {
                item.kind = WallpaperKind::Video;
                item.is_video = true;
            } else {
                item.kind = WallpaperKind::Image;
                item.is_video = false;
            }
            // Only projects with a static image can be set as the system
            // desktop wallpaper.
            let main_file_is_image = {
                let lower = item.path.to_ascii_lowercase();
                let ext = match lower.rfind('.') {
                    Some(dot) => &lower[dot..],
                    None => "",
                };
                matches!(ext, ".jpg" | ".jpeg" | ".png" | ".bmp" | ".webp")
            };
            item.settable_as_wallpaper = !is_scene_like && (main_file_is_image || has_preview);
            items.push(item);
        }
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wallpaper_engine_source_metadata() {
        let source = WallpaperEngineSource;
        assert_eq!(source.name(), "Wallpaper Engine");
        assert_eq!(source.id(), "wallpaper_engine");
    }

    #[test]
    fn path_key_ignores_case_and_separators() {
        assert_eq!(
            normalize_path_key("f:/steam"),
            normalize_path_key("F:\\steam\\")
        );
        assert_ne!(
            normalize_path_key("f:\\steam"),
            normalize_path_key("f:\\steam2")
        );
    }
}
