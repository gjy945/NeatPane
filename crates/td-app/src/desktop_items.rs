//! Enumeration of the files and folders shown on the Explorer desktop.

use std::path::{Path, PathBuf};

use td_core::{DesktopItem, ItemKind};

#[cfg(windows)]
use windows::core::GUID;
#[cfg(windows)]
use windows::Win32::System::Com::CoTaskMemFree;
#[cfg(windows)]
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_PublicDesktop, IShellItem, SHCreateItemFromParsingName,
    SHGetKnownFolderPath, KF_FLAG_DEFAULT, SIGDN_NORMALDISPLAY,
};

/// Shell namespace items shown on the desktop even though they are not files.
pub const VIRTUAL_ITEMS: [&str; 2] = [
    "{20D04FE0-3AEA-1069-A2D8-08002B30309D}",
    "{645FF040-5081-101B-9F08-00AA002F954E}",
];

/// Reads the user and public desktop folders.
///
/// Hidden and system entries are skipped, matching the default Explorer view.
/// Enumeration is best effort: an unreadable folder contributes no items.
#[must_use]
pub fn enumerate_desktop_items() -> Vec<DesktopItem> {
    let mut items = Vec::new();
    for root in desktop_roots() {
        collect(&root, &mut items);
    }
    for virtual_id in VIRTUAL_ITEMS {
        let source = format!("::{virtual_id}");
        let name = shell_display_name(&source).unwrap_or_else(|| {
            if virtual_id.starts_with("{645F") {
                "回收站".into()
            } else {
                "此电脑".into()
            }
        });
        items.push(DesktopItem::new(
            virtual_id.to_owned(),
            name,
            source,
            ItemKind::Other,
        ));
    }
    items.sort_by(|left, right| {
        left.name
            .to_lowercase()
            .cmp(&right.name.to_lowercase())
            .then_with(|| left.id.cmp(&right.id))
    });
    items
}

/// Reads the localized display name of a shell namespace item.
#[cfg(windows)]
fn shell_display_name(parsing_name: &str) -> Option<String> {
    let wide: Vec<u16> = parsing_name
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: the parsing name is NUL-terminated and COM is initialized by
    // the desktop session; the returned string is freed below.
    unsafe {
        let item: IShellItem =
            SHCreateItemFromParsingName(windows::core::PCWSTR(wide.as_ptr()), None).ok()?;
        let name = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?;
        let text = name.to_string().ok();
        CoTaskMemFree(Some(name.0.cast()));
        text
    }
}

/// Asks the shell for the user and public desktop folders.
///
/// Environment paths are not reliable: OneDrive or policy redirection can move
/// the user's desktop elsewhere, and the public folder may be localized.
#[cfg(windows)]
fn desktop_roots() -> Vec<PathBuf> {
    [&FOLDERID_Desktop, &FOLDERID_PublicDesktop]
        .into_iter()
        .filter_map(known_folder)
        .collect()
}

#[cfg(windows)]
fn known_folder(folder: &GUID) -> Option<PathBuf> {
    // SAFETY: the returned string is owned by COM and freed below.
    let wide = unsafe { SHGetKnownFolderPath(folder, KF_FLAG_DEFAULT, None) }.ok()?;
    let path = unsafe { wide.to_string() }.ok();
    // SAFETY: `SHGetKnownFolderPath` transfers ownership to the caller.
    unsafe { CoTaskMemFree(Some(wide.0.cast())) };
    path.map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

#[cfg(not(windows))]
fn desktop_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        roots.push(Path::new(&profile).join("Desktop"));
    }
    if let Some(public) = std::env::var_os("PUBLIC") {
        roots.push(Path::new(&public).join("Desktop"));
    }
    roots
}

/// The user's desktop folder as resolved by the shell.
#[cfg(windows)]
pub fn user_desktop() -> Option<PathBuf> {
    known_folder(&FOLDERID_Desktop)
}

/// The user's desktop folder as resolved from the environment.
#[cfg(not(windows))]
pub fn user_desktop() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(|profile| Path::new(&profile).join("Desktop"))
}

/// Creates a uniquely named folder on the user's desktop.
pub fn create_desktop_folder() -> std::io::Result<PathBuf> {
    let root = user_desktop().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "desktop folder is not available",
        )
    })?;
    create_unique_folder(&root, "新建文件夹")
}

/// Creates a uniquely named text file on the user's desktop.
pub fn create_desktop_text_file() -> std::io::Result<PathBuf> {
    let root = user_desktop().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "desktop folder is not available",
        )
    })?;
    create_unique_file(&root, "新建文本文档", "txt")
}

/// Creates `base.ext`, then `base (2).ext`, ... under `root`.
pub fn create_unique_file(root: &Path, base: &str, extension: &str) -> std::io::Result<PathBuf> {
    for index in 0..1000u32 {
        let name = if index == 0 {
            format!("{base}.{extension}")
        } else {
            format!("{base} ({}).{extension}", index + 1)
        };
        let path = root.join(name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(_) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "no free file name",
    ))
}

/// Creates `base`, then `base (2)`, `base (3)`, ... under `root`.
pub fn create_unique_folder(root: &Path, base: &str) -> std::io::Result<PathBuf> {
    for index in 0..1000u32 {
        let name = if index == 0 {
            base.to_owned()
        } else {
            format!("{base} ({})", index + 1)
        };
        let path = root.join(name);
        match std::fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "no free folder name",
    ))
}

fn collect(root: &Path, items: &mut Vec<DesktopItem>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if is_hidden_or_system(&metadata) {
            continue;
        }
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if file_name.eq_ignore_ascii_case("desktop.ini") {
            continue;
        }

        let kind = classify(
            path.extension().and_then(|extension| extension.to_str()),
            metadata.is_dir(),
        );
        let source = path.to_string_lossy().into_owned();
        items.push(DesktopItem::new(
            source.clone(),
            display_name(file_name, kind),
            source,
            kind,
        ));
    }
}

fn classify(extension: Option<&str>, is_dir: bool) -> ItemKind {
    if is_dir {
        return ItemKind::Folder;
    }
    match extension.map(str::to_ascii_lowercase).as_deref() {
        Some("lnk" | "url") => ItemKind::Shortcut,
        _ => ItemKind::File,
    }
}

fn display_name(file_name: &str, kind: ItemKind) -> String {
    if kind == ItemKind::Shortcut {
        for extension in [".lnk", ".url"] {
            if file_name.len() > extension.len()
                && file_name[file_name.len() - extension.len()..].eq_ignore_ascii_case(extension)
            {
                return file_name[..file_name.len() - extension.len()].to_owned();
            }
        }
    }
    file_name.to_owned()
}

#[cfg(windows)]
fn is_hidden_or_system(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;

    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;

    metadata.file_attributes() & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0
}

#[cfg(not(windows))]
fn is_hidden_or_system(_metadata: &std::fs::Metadata) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::{classify, display_name};
    use td_core::ItemKind;

    #[test]
    fn classify_recognises_folders_and_shortcuts() {
        assert_eq!(classify(Some("txt"), false), ItemKind::File);
        assert_eq!(classify(Some("LNK"), false), ItemKind::Shortcut);
        assert_eq!(classify(Some("url"), false), ItemKind::Shortcut);
        assert_eq!(classify(None, true), ItemKind::Folder);
    }

    #[cfg(windows)]
    #[test]
    fn desktop_roots_come_from_the_shell() {
        let roots = super::desktop_roots();
        assert!(!roots.is_empty());
        assert!(roots.iter().all(|root| root.is_dir()));
    }

    #[test]
    fn unique_folders_do_not_collide() {
        let root = std::env::temp_dir().join(format!("neatpane-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("temp root");

        let first = super::create_unique_folder(&root, "Folder").expect("first");
        let second = super::create_unique_folder(&root, "Folder").expect("second");
        assert_eq!(
            first.file_name().and_then(|name| name.to_str()),
            Some("Folder")
        );
        assert_eq!(
            second.file_name().and_then(|name| name.to_str()),
            Some("Folder (2)")
        );

        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn display_name_hides_shortcut_extensions() {
        assert_eq!(display_name("Chrome.lnk", ItemKind::Shortcut), "Chrome");
        assert_eq!(display_name("Site.URL", ItemKind::Shortcut), "Site");
        assert_eq!(display_name("notes.txt", ItemKind::File), "notes.txt");
        assert_eq!(display_name("Folder", ItemKind::Folder), "Folder");
        assert_eq!(display_name(".lnk", ItemKind::Shortcut), ".lnk");
    }
}
