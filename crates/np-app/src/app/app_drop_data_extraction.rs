//! Port of legacy `src/app/app_drop_data_extraction.cpp`.
//!
//! OLE file, URL, image and text payload extraction. `FileNameFromPath` and
//! `MatchPendingName` already live in `app_drop_execution.rs` and
//! `app_drop_render.rs`; this module ports the remaining extraction helpers.

use std::path::Path;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{GENERIC_WRITE, HGLOBAL};
use windows::Win32::Graphics::Gdi::{
    CreateDIBitmap, DeleteObject, GetDC, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER, BI_BITFIELDS,
    BI_RGB, CBM_INIT, DIB_RGB_COLORS, HBITMAP, HGDIOBJ, HPALETTE,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, IWICImagingFactory, IWICStream,
    WICBitmapEncoderNoCache, WICBitmapUseAlpha,
};
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, GetTempPathW, INVALID_FILE_ATTRIBUTES,
};
use windows::Win32::System::Com::Urlmon::URLDownloadToFileW;
use windows::Win32::System::Com::{
    CoCreateInstance, IDataObject, IPersistFile, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL,
    CLSCTX_INPROC_SERVER,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::{
    ReleaseStgMedium, CF_DIB, CF_HDROP, CF_UNICODETEXT,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Shell::{DragQueryFileW, IShellLinkW, HDROP};

use crate::app::desktop_app::{wide_z, DesktopApp};

/// `CLSID_ShellLink`.
const CLSID_SHELL_LINK: windows::core::GUID =
    windows::core::GUID::from_u128(0x00021401_0000_0000_c000_000000000046);

/// Whether a path exists on disk.
fn path_exists(path: &str) -> bool {
    let wide = wide_z(path);
    // SAFETY: NUL-terminated path buffer.
    unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) != INVALID_FILE_ATTRIBUTES }
}

/// Combines a folder and a name like `PathCombineW`.
fn combine_path(folder: &str, name: &str) -> String {
    Path::new(folder)
        .join(name)
        .to_string_lossy()
        .into_owned()
}

/// Current temporary directory, or the empty string on failure.
fn temp_directory() -> String {
    let mut buffer = [0u16; 260];
    // SAFETY: fixed buffer filled by the API.
    let length = unsafe { GetTempPathW(Some(&mut buffer)) } as usize;
    if length == 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..length.min(buffer.len())])
}

/// Case-insensitive prefix test, matching `_wcsnicmp` against a literal.
fn starts_with_ignore_case(text: &str, prefix: &str) -> bool {
    text.get(..prefix.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
}

/// Whether a URL uses a scheme the legacy code treats as a web link.
fn is_web_url(url: &str) -> bool {
    starts_with_ignore_case(url, "http://")
        || starts_with_ignore_case(url, "https://")
        || starts_with_ignore_case(url, "ftp://")
}

/// Reads a NUL-terminated wide string out of a global block.
fn global_wide_string(block: HGLOBAL) -> String {
    if block.is_invalid() {
        return String::new();
    }
    // SAFETY: the medium owns a NUL-terminated wide string in the block.
    let pointer = unsafe { GlobalLock(block) } as *const u16;
    if pointer.is_null() {
        return String::new();
    }
    let mut length = 0usize;
    // SAFETY: bounded by the NUL terminator inside the locked block.
    while unsafe { *pointer.add(length) } != 0 {
        length += 1;
    }
    // SAFETY: the slice stays inside the locked block.
    let value = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(pointer, length) });
    // SAFETY: matching `GlobalLock`.
    let _ = unsafe { GlobalUnlock(block) };
    value
}

/// Truncates a string to at most `max_units` UTF-16 code units.
fn truncate_utf16_units(text: &str, max_units: usize) -> String {
    let mut consumed = 0usize;
    let mut result = String::new();
    for character in text.chars() {
        let units = character.len_utf16();
        if consumed + units > max_units {
            break;
        }
        consumed += units;
        result.push(character);
    }
    result
}

impl DesktopApp {
    /// Legacy `GetDropPaths`.
    #[must_use]
    pub(crate) fn get_drop_paths(data_object: Option<&IDataObject>) -> Vec<String> {
        let mut paths = Vec::new();
        let Some(data_object) = data_object else {
            return paths;
        };
        let format = FORMATETC {
            cfFormat: CF_HDROP.0,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        };
        // SAFETY: plain medium handling; the medium is released below.
        unsafe {
            let Ok(medium) = data_object.GetData(&format) else {
                return paths;
            };
            let drop = HDROP(medium.u.hGlobal.0);
            let count = DragQueryFileW(drop, u32::MAX, None);
            for index in 0..count {
                let mut buffer = [0u16; 260];
                if DragQueryFileW(drop, index, Some(&mut buffer)) > 0 {
                    let length = buffer
                        .iter()
                        .position(|unit| *unit == 0)
                        .unwrap_or(buffer.len());
                    paths.push(String::from_utf16_lossy(&buffer[..length]));
                }
            }
            let mut medium = medium;
            ReleaseStgMedium(&mut medium);
        }
        paths
    }

    /// Legacy `IsFileDownloadUrl`.
    pub(crate) fn is_file_download_url(url: &str, file_name: &mut String) -> bool {
        let Some(colon) = url.find(':') else {
            return false;
        };
        let bytes = url.as_bytes();
        if bytes.get(colon + 1) != Some(&b'/') || bytes.get(colon + 2) != Some(&b'/') {
            return false;
        }
        let host_start = colon + 3;
        let Some(path_offset) = url[host_start..].find('/') else {
            return false;
        };
        let path_start = host_start + path_offset;
        let tail = &url[path_start..];
        let tail = match tail.find(['?', '#']) {
            Some(end) => &tail[..end],
            None => tail,
        };
        let Some(slash) = tail.rfind('/') else {
            return false;
        };
        if slash + 1 >= tail.len() {
            return false;
        }
        let candidate = &tail[slash + 1..];
        if candidate.is_empty() {
            return false;
        }
        *file_name = candidate.to_owned();

        let Some(dot) = candidate.rfind('.') else {
            return false;
        };
        if dot == 0 {
            return false;
        }
        let extension = candidate[dot..].to_lowercase();
        const WEB_EXTENSIONS: [&str; 9] = [
            ".html", ".htm", ".php", ".asp", ".aspx", ".jsp", ".cfm", ".shtml", ".xhtml",
        ];
        !WEB_EXTENSIONS.contains(&extension.as_str())
    }

    /// Legacy `HandleUrlContent`: download a file link or create a `.lnk`.
    #[must_use]
    pub(crate) fn handle_url_content(url: &str) -> String {
        let mut file_name = String::new();
        if Self::is_file_download_url(url, &mut file_name) {
            let temp_path = temp_directory();
            let mut destination = combine_path(&temp_path, &file_name);
            for index in 0..100 {
                if index > 0 {
                    let name = match file_name.rfind('.') {
                        Some(dot) => format!(
                            "{} ({index}){}",
                            &file_name[..dot],
                            &file_name[dot..]
                        ),
                        None => format!("{file_name} ({index})"),
                    };
                    destination = combine_path(&temp_path, &name);
                }
                if !path_exists(&destination) {
                    break;
                }
            }
            let url_wide = wide_z(url);
            let destination_wide = wide_z(&destination);
            // SAFETY: plain URLMon download into the chosen temp path.
            let downloaded = unsafe {
                URLDownloadToFileW(
                    None,
                    PCWSTR(url_wide.as_ptr()),
                    PCWSTR(destination_wide.as_ptr()),
                    0,
                    None,
                )
            };
            if downloaded.is_ok() {
                return destination;
            }
        }

        let mut host_name = String::new();
        if let Some(colon) = url.find(':') {
            let bytes = url.as_bytes();
            if bytes.get(colon + 1) == Some(&b'/') && bytes.get(colon + 2) == Some(&b'/') {
                let host_start = colon + 3;
                let rest = &url[host_start..];
                let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
                host_name = rest[..end].to_owned();
            }
        }
        if host_name.len() > 4 && host_name[..4].eq_ignore_ascii_case("www.") {
            host_name = host_name[4..].to_owned();
        }
        if host_name.is_empty() {
            host_name = crate::l10n::tr("app.interact.link");
        }

        let temp_path = temp_directory();
        let mut link_path = String::new();
        for index in 0..100 {
            let name = if index == 0 {
                format!("{host_name}.lnk")
            } else {
                format!("{host_name} ({index}).lnk")
            };
            link_path = combine_path(&temp_path, &name);
            if !path_exists(&link_path) {
                break;
            }
        }

        // SAFETY: standard COM activation of the in-proc ShellLink coclass.
        let shell_link: windows::core::Result<IShellLinkW> = unsafe {
            CoCreateInstance(&CLSID_SHELL_LINK, None, CLSCTX_INPROC_SERVER)
        };
        let Ok(shell_link) = shell_link else {
            return String::new();
        };
        let url_wide = wide_z(url);
        let link_wide = wide_z(&link_path);
        // SAFETY: COM calls on the live shell link.
        let saved = unsafe {
            shell_link.SetPath(PCWSTR(url_wide.as_ptr())).is_ok()
                && shell_link
                    .SetDescription(PCWSTR(url_wide.as_ptr()))
                    .is_ok()
                && windows::core::Interface::cast::<IPersistFile>(&shell_link).is_ok_and(
                    |persist| persist.Save(PCWSTR(link_wide.as_ptr()), true).is_ok(),
                )
        };
        if saved {
            link_path
        } else {
            String::new()
        }
    }

    /// Legacy `TryExtractUrlFromDataObject`.
    #[must_use]
    pub(crate) fn try_extract_url_from_data_object(
        data_object: Option<&IDataObject>,
    ) -> Vec<String> {
        let mut paths = Vec::new();
        let Some(data_object) = data_object else {
            return paths;
        };

        let mut url = String::new();
        // SAFETY: plain clipboard format registration.
        let url_format = unsafe { RegisterClipboardFormatW(windows::core::w!("UniformResourceLocator")) };
        let format = FORMATETC {
            cfFormat: url_format as u16,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        };
        // SAFETY: plain medium handling; the medium is released below.
        unsafe {
            if let Ok(medium) = data_object.GetData(&format) {
                url = global_wide_string(medium.u.hGlobal);
                let mut medium = medium;
                ReleaseStgMedium(&mut medium);
            }
        }

        if url.is_empty() {
            let text_format = FORMATETC {
                cfFormat: CF_UNICODETEXT.0,
                ptd: std::ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT.0,
                lindex: -1,
                tymed: TYMED_HGLOBAL.0 as u32,
            };
            // SAFETY: plain medium handling; the medium is released below.
            unsafe {
                if let Ok(medium) = data_object.GetData(&text_format) {
                    url = global_wide_string(medium.u.hGlobal);
                    let mut medium = medium;
                    ReleaseStgMedium(&mut medium);
                }
            }
        }

        if url.is_empty() || !is_web_url(&url) {
            return paths;
        }

        let result_path = Self::handle_url_content(&url);
        if !result_path.is_empty() {
            paths.push(result_path);
        }
        paths
    }

    /// Legacy `TryExtractImageFromDataObject`.
    #[must_use]
    pub(crate) fn try_extract_image_from_data_object(
        data_object: Option<&IDataObject>,
    ) -> Vec<String> {
        let mut paths = Vec::new();
        let Some(data_object) = data_object else {
            return paths;
        };

        let format = FORMATETC {
            cfFormat: CF_DIB.0,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        };
        // SAFETY: plain medium handling; the medium is released on every path.
        unsafe {
            let Ok(medium) = data_object.GetData(&format) else {
                return paths;
            };
            if medium.u.hGlobal.is_invalid() {
                return paths;
            }
            let header = GlobalLock(medium.u.hGlobal) as *const BITMAPINFOHEADER;
            if header.is_null() {
                let mut medium = medium;
                ReleaseStgMedium(&mut medium);
                return paths;
            }

            let header_ref = &*header;
            let mut colors_used = header_ref.biClrUsed as i64;
            if colors_used == 0 && header_ref.biBitCount <= 8 {
                colors_used = 1i64 << header_ref.biBitCount;
            }
            let mut color_table_size = colors_used * 4;
            if header_ref.biCompression == BI_BITFIELDS.0 {
                color_table_size = 3 * 4;
            }
            let pixel_data = (header as *const u8).add(
                header_ref.biSize as usize + usize::try_from(color_table_size).unwrap_or(0),
            );

            let screen_dc = GetDC(None);
            let mut bitmap = HBITMAP::default();
            if header_ref.biCompression == BI_RGB.0
                || header_ref.biCompression == BI_BITFIELDS.0
            {
                bitmap = CreateDIBitmap(
                    screen_dc,
                    Some(header),
                    CBM_INIT as u32,
                    Some(pixel_data.cast()),
                    Some(header.cast::<BITMAPINFO>()),
                    DIB_RGB_COLORS,
                );
            }

            if bitmap.is_invalid() {
                let _ = GlobalUnlock(medium.u.hGlobal);
                let mut medium = medium;
                ReleaseStgMedium(&mut medium);
                let _ = ReleaseDC(None, screen_dc);
                return paths;
            }

            // SAFETY: standard in-proc WIC factory activation.
            let wic_factory: windows::core::Result<IWICImagingFactory> = CoCreateInstance(
                &CLSID_WICImagingFactory,
                None,
                CLSCTX_INPROC_SERVER,
            );
            if let Ok(wic_factory) = wic_factory {
                if let Ok(wic_bitmap) = wic_factory.CreateBitmapFromHBITMAP(
                    bitmap,
                    HPALETTE::default(),
                    WICBitmapUseAlpha,
                ) {
                    let temp_path = temp_directory();
                    let time = GetLocalTime();
                    let name = format!(
                        "snow_image_{:04}{:02}{:02}_{:02}{:02}{:02}.png",
                        time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond
                    );
                    let png_path = combine_path(&temp_path, &name);

                    let stream: windows::core::Result<IWICStream> =
                        wic_factory.CreateStream();
                    if let Ok(stream) = stream {
                        let png_wide = wide_z(&png_path);
                        if stream
                            .InitializeFromFilename(PCWSTR(png_wide.as_ptr()), GENERIC_WRITE.0)
                            .is_ok()
                        {
                            let encoder = wic_factory
                                .CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null());
                            if let Ok(encoder) = encoder {
                                if encoder
                                    .Initialize(&stream, WICBitmapEncoderNoCache)
                                    .is_ok()
                                {
                                    let mut frame_encode = None;
                                    let mut properties = None;
                                    if encoder
                                        .CreateNewFrame(&mut frame_encode, &mut properties)
                                        .is_ok()
                                    {
                                        if let Some(frame_encode) = frame_encode {
                                            if frame_encode
                                                .Initialize(properties.as_ref())
                                                .is_ok()
                                                && frame_encode
                                                    .WriteSource(&wic_bitmap, std::ptr::null())
                                                    .is_ok()
                                                && frame_encode.Commit().is_ok()
                                                && encoder.Commit().is_ok()
                                            {
                                                paths.push(png_path);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = GlobalUnlock(medium.u.hGlobal);
            let mut medium = medium;
            ReleaseStgMedium(&mut medium);
            let _ = ReleaseDC(None, screen_dc);
        }
        paths
    }

    /// Legacy `TryExtractTextFromDataObject`.
    #[must_use]
    pub(crate) fn try_extract_text_from_data_object(
        data_object: Option<&IDataObject>,
    ) -> Vec<String> {
        let mut paths = Vec::new();
        let Some(data_object) = data_object else {
            return paths;
        };

        let format = FORMATETC {
            cfFormat: CF_UNICODETEXT.0,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        };
        // SAFETY: plain medium handling; the medium is released below.
        let text = unsafe {
            let Ok(medium) = data_object.GetData(&format) else {
                return paths;
            };
            let text = global_wide_string(medium.u.hGlobal);
            let mut medium = medium;
            ReleaseStgMedium(&mut medium);
            text
        };

        let trimmed = text.trim_matches([' ', '\t', '\r', '\n']);
        if trimmed.is_empty() {
            return paths;
        }

        if is_web_url(trimmed) {
            let result_path = Self::handle_url_content(trimmed);
            if !result_path.is_empty() {
                paths.push(result_path);
            }
            return paths;
        }

        let first_line = trimmed
            .find(['\r', '\n'])
            .map_or(trimmed, |end| &trimmed[..end]);
        let first_line = truncate_utf16_units(first_line, 30);
        let mut base_name = String::with_capacity(first_line.len());
        for character in first_line.chars() {
            if matches!(
                character,
                '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
            ) {
                base_name.push('_');
            } else {
                base_name.push(character);
            }
        }
        if base_name.is_empty() {
            base_name.push_str("snow_text");
        }

        let temp_path = temp_directory();
        // SAFETY: plain local-time query.
        let time = unsafe { GetLocalTime() };
        let time_part = format!(
            "_{:04}{:02}{:02}_{:02}{:02}{:02}",
            time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond
        );
        let name = format!("{base_name}{time_part}.txt");
        let txt_path = combine_path(&temp_path, &name);

        let mut bytes = Vec::with_capacity(trimmed.len() + 3);
        bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
        bytes.extend_from_slice(trimmed.as_bytes());
        if std::fs::write(&txt_path, bytes).is_ok() {
            paths.push(txt_path);
        }
        paths
    }

    /// Legacy `TryGetNonFileDropPaths`: image, then URL, then text.
    #[must_use]
    pub(crate) fn try_get_non_file_drop_paths(
        data_object: Option<&IDataObject>,
    ) -> Vec<String> {
        let paths = Self::try_extract_image_from_data_object(data_object);
        if !paths.is_empty() {
            return paths;
        }
        let paths = Self::try_extract_url_from_data_object(data_object);
        if !paths.is_empty() {
            return paths;
        }
        Self::try_extract_text_from_data_object(data_object)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_download_urls_extract_the_trailing_name() {
        let mut name = String::new();
        assert!(DesktopApp::is_file_download_url(
            "https://example.com/files/report.pdf",
            &mut name
        ));
        assert_eq!(name, "report.pdf");
    }

    #[test]
    fn query_and_fragment_are_ignored() {
        let mut name = String::new();
        assert!(DesktopApp::is_file_download_url(
            "https://example.com/a/b.zip?token=1#part",
            &mut name
        ));
        assert_eq!(name, "b.zip");
    }

    #[test]
    fn web_pages_are_not_downloads() {
        let mut name = String::new();
        assert!(!DesktopApp::is_file_download_url(
            "https://example.com/index.html",
            &mut name
        ));
        assert!(!DesktopApp::is_file_download_url(
            "https://example.com/",
            &mut name
        ));
        assert!(!DesktopApp::is_file_download_url(
            "https://example.com",
            &mut name
        ));
        assert!(!DesktopApp::is_file_download_url(
            "mailto:someone@example.com",
            &mut name
        ));
    }

    #[test]
    fn names_without_extension_are_not_downloads() {
        let mut name = String::new();
        assert!(!DesktopApp::is_file_download_url(
            "https://example.com/download",
            &mut name
        ));
    }

    #[test]
    fn utf16_truncation_counts_code_units() {
        assert_eq!(truncate_utf16_units("abcdef", 3), "abc");
        assert_eq!(truncate_utf16_units("汉字", 1), "汉");
        assert_eq!(truncate_utf16_units("😀😀", 3), "😀");
    }
}
