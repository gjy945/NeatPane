//! Port of the legacy `src/wallpaper/sucrose_store_wallpaper_source.h/.cpp`.
//!
//! Online wallpaper store source (Sucrose Store: Soferity backend with a
//! GitHub fallback). Data is fetched over WinHTTP and cached on disk.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use windows::core::PCWSTR;
use windows::Win32::Foundation::GetLastError;
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetTimeouts, INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
    WINHTTP_ACCESS_TYPE_NAMED_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_CONTENT_LENGTH,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

use super::wallpaper_source::{IWallpaperSource, WallpaperItem, WallpaperKind};
use crate::json_value::parse_json;
use crate::utils::{json_escape_utf8, write_diagnostic_log_entry, DiagnosticLogLevel};

const SOFERITY_BASE: &str = "https://sucrose.soferity.com";
const SOFERITY_INDEX_URL: &str = "https://sucrose.soferity.com/Store/src/Store.json";
const SOFERITY_FILE_BASE: &str = "https://sucrose.soferity.com/v8/Kernel/File/Store";
const SOFERITY_DL_BASE: &str = "https://sucrose.soferity.com/Store";
const STORE_INDEX_URL: &str =
    "https://api.github.com/repos/Taiizor/Store/git/trees/develop?recursive=1";
const RAW_BASE: &str = "https://cdn.jsdelivr.net/gh/Taiizor/Store@develop/";
const INDEX_CACHE_HOURS: u64 = 6;

/// Percent-encodes URL path segments (spaces and special characters).
fn url_encode_path(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(value.len() * 3);
    for unit in value.encode_utf16() {
        let allowed = (unit >= b'0' as u16 && unit <= b'9' as u16)
            || (unit >= b'a' as u16 && unit <= b'z' as u16)
            || (unit >= b'A' as u16 && unit <= b'Z' as u16)
            || unit == b'/' as u16
            || unit == b'-' as u16
            || unit == b'_' as u16
            || unit == b'.' as u16
            || unit == b'~' as u16;
        if allowed {
            out.push(char::from_u32(unit as u32).unwrap_or('\u{FFFD}'));
        } else if unit <= 0x7F {
            out.push('%');
            out.push(HEX[(unit >> 4) as usize & 0xF] as char);
            out.push(HEX[(unit & 0xF) as usize] as char);
        } else {
            // Non-ASCII: encode the UTF-8 bytes of this single UTF-16 unit
            // (matching WideCharToMultiByte on one wchar_t at a time).
            let mut buf = [0u8; 4];
            let bytes: &[u8] = if (0xD800..=0xDFFF).contains(&unit) {
                "\u{FFFD}".as_bytes()
            } else {
                char::from_u32(unit as u32)
                    .unwrap_or('\u{FFFD}')
                    .encode_utf8(&mut buf)
                    .as_bytes()
            };
            for &byte in bytes {
                out.push('%');
                out.push(HEX[(byte >> 4) as usize] as char);
                out.push(HEX[(byte & 0xF) as usize] as char);
            }
        }
    }
    out
}

fn close_handle(handle: *mut core::ffi::c_void) {
    if !handle.is_null() {
        let _ = unsafe { WinHttpCloseHandle(handle) };
    }
}

/// Reads the per-user WinINet proxy (Clash / v2rayN / system proxy) so
/// WinHTTP follows the same route as the user's browser.
fn system_proxy_server() -> Option<String> {
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
        REG_VALUE_TYPE,
    };
    unsafe {
        let mut key = HKEY::default();
        let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings\0"
            .encode_utf16()
            .collect();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            Some(0),
            KEY_READ,
            &mut key,
        )
        .is_err()
        {
            return None;
        }
        let mut value_type = REG_VALUE_TYPE::default();
        let mut enabled_data = [0u8; 4];
        let mut enabled_size = 4u32;
        let enable_name: Vec<u16> = "ProxyEnable\0".encode_utf16().collect();
        let enabled = RegQueryValueExW(
            key,
            PCWSTR(enable_name.as_ptr()),
            None,
            Some(&mut value_type),
            Some(enabled_data.as_mut_ptr()),
            Some(&mut enabled_size),
        )
        .is_ok()
            && u32::from_le_bytes(enabled_data) != 0;
        let mut result = None;
        if enabled {
            let proxy_name: Vec<u16> = "ProxyServer\0".encode_utf16().collect();
            let mut size = 0u32;
            if RegQueryValueExW(
                key,
                PCWSTR(proxy_name.as_ptr()),
                None,
                Some(&mut value_type),
                None,
                Some(&mut size),
            )
            .is_ok()
                && size > 2
            {
                let mut buffer = vec![0u16; (size as usize).div_ceil(2)];
                let mut bytes = size;
                if RegQueryValueExW(
                    key,
                    PCWSTR(proxy_name.as_ptr()),
                    None,
                    Some(&mut value_type),
                    Some(buffer.as_mut_ptr() as *mut u8),
                    Some(&mut bytes),
                )
                .is_ok()
                {
                    let len = (bytes as usize / 2).saturating_sub(1).min(buffer.len());
                    let text = String::from_utf16_lossy(&buffer[..len]);
                    let chosen = if text.contains('=') {
                        text.split(';')
                            .find_map(|part| {
                                let (scheme, addr) = part.split_once('=')?;
                                scheme
                                    .trim()
                                    .eq_ignore_ascii_case("https")
                                    .then(|| addr.trim().to_owned())
                            })
                            .or_else(|| {
                                text.split(';').next().and_then(|part| {
                                    part.split_once('=').map(|(_, addr)| addr.trim().to_owned())
                                })
                            })
                    } else {
                        Some(text.trim().to_owned())
                    };
                    if let Some(addr) = chosen {
                        let addr = addr
                            .trim()
                            .trim_start_matches("https://")
                            .trim_start_matches("http://")
                            .trim_end_matches('/')
                            .to_owned();
                        if !addr.is_empty() {
                            result = Some(addr);
                        }
                    }
                }
            }
        }
        let _ = RegCloseKey(key);
        result
    }
}

/// Opens a WinHTTP session configured with the system user proxy when present.
pub(crate) fn winhttp_open_session(agent_wide: &[u16]) -> *mut core::ffi::c_void {
    let proxy = system_proxy_server();
    let proxy_wide = proxy.as_ref().map(|value| wide_cstr_body(value));
    let (access, proxy_ptr) = match proxy_wide.as_ref() {
        Some(buffer) => (WINHTTP_ACCESS_TYPE_NAMED_PROXY, PCWSTR(buffer.as_ptr())),
        None => (WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, PCWSTR::null()),
    };
    unsafe {
        WinHttpOpen(
            PCWSTR(agent_wide.as_ptr()),
            access,
            proxy_ptr,
            PCWSTR::null(),
            0,
        )
    }
}

fn wide_cstr_body(value: &str) -> Vec<u16> {
    let mut buffer: Vec<u16> = value.encode_utf16().take_while(|&unit| unit != 0).collect();
    buffer.push(0);
    buffer
}

/// Lightweight WinHTTP GET into memory. Returns false with `error` set on
/// failure. `progress` is called for each read chunk as (received, total).
#[allow(clippy::too_many_arguments)]
fn http_download(
    url: &str,
    out: &mut Vec<u8>,
    error: Option<&mut String>,
    accept: Option<&str>,
    progress: Option<&dyn Fn(usize, usize)>,
) -> bool {
    match accept {
        Some(value) => http_get(url, &[("Accept", value)], out, error, progress),
        None => http_get(url, &[], out, error, progress),
    }
}

/// Shared WinHTTP GET helper for online wallpaper providers.
#[allow(clippy::too_many_arguments)]
pub(crate) fn http_get(
    url: &str,
    headers_in: &[(&str, &str)],
    out: &mut Vec<u8>,
    error: Option<&mut String>,
    progress: Option<&dyn Fn(usize, usize)>,
) -> bool {
    // Split host/path.
    let (host, path) = {
        let prefix = if url.starts_with("https://") {
            "https://"
        } else {
            "http://"
        };
        let rest = &url[prefix.len()..];
        match rest.find('/') {
            Some(slash) => (rest[..slash].to_string(), rest[slash..].to_string()),
            None => (rest.to_string(), "/".to_string()),
        }
    };
    let agent = wide_cstr_body("NeatPane/1.0 (https://github.com/gjy945/NeatPane)");
    let session = winhttp_open_session(&agent);
    if session.is_null() {
        if let Some(error) = error {
            *error = "WinHttpOpen failed".to_string();
        }
        return false;
    }
    unsafe {
        let _ = WinHttpSetTimeouts(session, 5000, 10000, 10000, 120000);
    }
    let host_wide = wide_cstr_body(&host);
    let connection = unsafe {
        WinHttpConnect(
            session,
            PCWSTR(host_wide.as_ptr()),
            INTERNET_DEFAULT_HTTPS_PORT,
            0,
        )
    };
    if connection.is_null() {
        close_handle(session);
        if let Some(error) = error {
            *error = "WinHttpConnect failed".to_string();
        }
        return false;
    }
    let path_wide = wide_cstr_body(&path);
    let verb_wide = wide_cstr_body("GET");
    let request = unsafe {
        WinHttpOpenRequest(
            connection,
            PCWSTR(verb_wide.as_ptr()),
            PCWSTR(path_wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        )
    };
    if request.is_null() {
        close_handle(connection);
        close_handle(session);
        if let Some(error) = error {
            *error = "WinHttpOpenRequest failed".to_string();
        }
        return false;
    }
    let mut headers = String::new();
    let has_user_agent = headers_in
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("user-agent"));
    if !has_user_agent {
        headers.push_str("User-Agent: NeatPane/1.0 (https://github.com/gjy945/NeatPane)\r\n");
    }
    for (name, value) in headers_in {
        headers.push_str(name);
        headers.push_str(": ");
        headers.push_str(value);
        headers.push_str("\r\n");
    }
    // 注意：WinHttpSendRequest 的 headers 是「带显式长度」的切片，
    // 不能在末尾附加 NUL（否则服务器会收到非法请求头）。
    let headers_wide: Vec<u16> = headers.encode_utf16().collect();
    if let Err(error_code) =
        unsafe { WinHttpSendRequest(request, Some(headers_wide.as_slice()), None, 0, 0, 0) }
    {
        let last = unsafe { GetLastError() }.0;
        close_handle(request);
        close_handle(connection);
        close_handle(session);
        if let Some(error) = error {
            *error = format!("WinHttpSendRequest failed: {error_code} (last error {last})");
        }
        return false;
    }
    if let Err(error_code) = unsafe { WinHttpReceiveResponse(request, std::ptr::null_mut()) } {
        close_handle(request);
        close_handle(connection);
        close_handle(session);
        if let Some(error) = error {
            *error = format!(
                "WinHttpReceiveResponse failed: {error_code} (last error {})",
                unsafe { GetLastError() }.0
            );
        }
        return false;
    }

    let mut status: u32 = 0;
    let mut status_size = std::mem::size_of::<u32>() as u32;
    let _ = unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut core::ffi::c_void),
            &mut status_size,
            std::ptr::null_mut(),
        )
    };
    if status != 200 {
        close_handle(request);
        close_handle(connection);
        close_handle(session);
        if let Some(error) = error {
            *error = format!("HTTP {}", status);
        }
        return false;
    }

    out.clear();
    // Content-Length: progress ring needs the total size.
    let mut total: usize = 0;
    {
        let mut length: u32 = 0;
        let mut length_size = std::mem::size_of::<u32>() as u32;
        if unsafe {
            WinHttpQueryHeaders(
                request,
                WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut length as *mut u32 as *mut core::ffi::c_void),
                &mut length_size,
                std::ptr::null_mut(),
            )
        }
        .is_ok()
        {
            total = length as usize;
        }
    }
    let mut received: usize = 0;
    loop {
        let mut available: u32 = 0;
        if unsafe { WinHttpQueryDataAvailable(request, &mut available) }.is_err() || available == 0
        {
            break;
        }
        let mut chunk = vec![0u8; available as usize];
        let mut read_bytes: u32 = 0;
        if unsafe {
            WinHttpReadData(
                request,
                chunk.as_mut_ptr() as *mut core::ffi::c_void,
                available,
                &mut read_bytes,
            )
        }
        .is_err()
        {
            break;
        }
        chunk.truncate(read_bytes as usize);
        out.extend_from_slice(&chunk);
        received += read_bytes as usize;
        if let Some(progress) = progress {
            progress(received, total);
        }
        if read_bytes == 0 {
            break;
        }
    }
    close_handle(request);
    close_handle(connection);
    close_handle(session);
    !out.is_empty()
}

/// Saves downloaded bytes to disk; empty data returns an empty path.
fn save_download(local: &str, data: &[u8]) -> String {
    if data.is_empty() {
        return String::new();
    }
    match std::fs::write(local, data) {
        Ok(()) => local.to_string(),
        Err(_) => String::new(),
    }
}

fn ascii_lower(value: &str) -> String {
    value.to_ascii_lowercase()
}

fn kind_from_media(media: &str) -> WallpaperKind {
    let ext = match media.rfind('.') {
        Some(dot) => ascii_lower(&media[dot + 1..]),
        None => String::new(),
    };
    if ext == "mp4" || ext == "webm" || ext == "mkv" || ext == "avi" {
        return WallpaperKind::Video;
    }
    if ext == "gif" {
        return WallpaperKind::Video; // mpv can play gif
    }
    if ext == "jpg" || ext == "jpeg" || ext == "png" || ext == "webp" || ext == "bmp" {
        return WallpaperKind::Image;
    }
    if ext == "html" {
        return WallpaperKind::Web;
    }
    if ext == "json" {
        return WallpaperKind::Scene;
    }
    WallpaperKind::Unknown
}

/// Thumbnail candidate priority: thumbnail.jpg > thumbnail.* > cover.png >
/// preview.jpg/png > preview.* > look.*.
fn thumb_rank(lower: &str) -> i32 {
    if lower == "thumbnail.jpg" {
        return 0;
    }
    if lower.contains("thumbnail") {
        return 1;
    }
    if lower == "cover.png" {
        return 1;
    }
    if lower == "preview.jpg" || lower == "preview.png" {
        return 2;
    }
    if lower.contains("preview") {
        return 3;
    }
    if lower.contains("look") {
        return 4;
    }
    99
}

/// Download directory name from the full storeId (category-name), sanitized
/// for the file system.
fn dir_name_for_store_id(store_id: &str) -> String {
    let mut s: String = store_id
        .chars()
        .map(|ch| match ch {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
            other => other,
        })
        .collect();
    if let Some(rest) = s.strip_prefix("src-") {
        s = rest.to_string();
    }
    if s.is_empty() {
        store_id.to_string()
    } else {
        s
    }
}

/// Main media priority: mp4 > webm > image > gif.
fn media_rank(lower: &str, kind: WallpaperKind) -> i32 {
    if kind != WallpaperKind::Video && kind != WallpaperKind::Image {
        return 4;
    }
    if lower.contains(".mp4") {
        return 0;
    }
    if lower.contains(".webm") {
        return 1;
    }
    if lower.contains(".jpg")
        || lower.contains(".jpeg")
        || lower.contains(".png")
        || lower.contains(".webp")
        || lower.contains(".bmp")
    {
        return 2;
    }
    if lower.contains(".gif") {
        return 3;
    }
    3
}

fn is_fresh_file(path: &str) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    let Ok(modified) = metadata.modified() else {
        return false;
    };
    match modified.elapsed() {
        Ok(age) => age.as_secs() < INDEX_CACHE_HOURS * 60 * 60,
        Err(_) => false,
    }
}

fn write_file_creating_parent(path: &str, data: &[u8]) {
    if let Some(parent) = Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let _ = std::fs::write(path, data);
}

/// Downloaded store item (independent folder: folder name/media/preview).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DownloadedItem {
    /// Absolute path of the dedicated folder.
    pub dir: String,
    /// Full repository path `"src/category/name"` (unique key).
    pub store_id: String,
    /// Wallpaper name (folder name).
    pub title: String,
    /// Absolute path of the main media file.
    pub media: String,
    /// Absolute preview image path (may be empty).
    pub preview: String,
    /// Fallback first image (internal use).
    pub preview_fallback: String,
    /// Main media byte size.
    pub size: u64,
    pub is_video: bool,
}

/// Additional info for one store entry (valid after Scan).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoreEntry {
    /// SucroseInfo.Title.
    pub title: String,
    /// Top-level category (Anime/Game/...).
    pub category: String,
    pub author: String,
    pub description: String,
    /// Repository directory, e.g. `"src/Anime/Nahida-1"`.
    pub store_dir: String,
    /// Main media file relative to storeDir.
    pub media_path: String,
    /// Media file sha (for Soferity/Blobs downloads).
    pub media_sha: String,
    /// Thumbnail relative to storeDir (preview/thumbnail).
    pub thumb_path: String,
    /// Exact byte size of the main media (Pattern.json, 0 = unknown).
    pub media_bytes: u64,
    pub kind: WallpaperKind,
    /// Web/Url/YouTube/app -> needs a browser engine.
    pub needs_browser: bool,
}

#[derive(Debug, Clone, Default)]
struct RemoteFile {
    name: String,
    path: String,
    file_type: String,
    download: String,
    size: u64,
    sha: String,
}

#[derive(Default)]
struct SourceData {
    entries: Vec<StoreEntry>,
    dir_files: BTreeMap<String, Vec<(String, String)>>,
}

/// Sucrose Store online wallpaper source (downloads to a local cache dir).
pub struct SucroseStoreWallpaperSource {
    index_json_path: String,
    download_dir: String,
    data: Mutex<SourceData>,
    index_loaded: AtomicBool,
    use_soferity: AtomicBool,
}

impl SucroseStoreWallpaperSource {
    pub fn new(index_json_path: String, download_dir: String) -> Self {
        Self {
            index_json_path,
            download_dir,
            data: Mutex::new(SourceData::default()),
            index_loaded: AtomicBool::new(false),
            use_soferity: AtomicBool::new(true),
        }
    }

    pub fn name(&self) -> &str {
        "在线壁纸商店"
    }

    pub fn id(&self) -> &str {
        "sucrose_store"
    }

    /// Ensures the index is loaded, refreshing from cache/network when needed.
    pub fn ensure_index_loaded(&self) -> bool {
        if self.index_loaded.load(Ordering::SeqCst) {
            return !self.data.lock().unwrap().entries.is_empty();
        }

        let backend_mark = if self.use_soferity.load(Ordering::SeqCst) {
            "soferity"
        } else {
            "github"
        };
        let mut index_text: Vec<u8> = Vec::new();
        if is_fresh_file(&self.index_json_path) {
            if let Ok(bytes) = std::fs::read(&self.index_json_path) {
                index_text = bytes;
            }
            // Backend marker mismatch (cache from the other backend) ->
            // discard and fetch again. The raw soferity Store.json has no
            // "backend" field, so accept its "Categories" object as well.
            let mark = format!("\"backend\":\"{}\"", backend_mark);
            let text = String::from_utf8_lossy(&index_text);
            let accepted = if backend_mark == "soferity" {
                text.contains(&mark) || text.contains("\"Categories\"")
            } else {
                text.contains(&mark)
            };
            if !accepted {
                index_text.clear();
            }
        }

        let mut ok = false;
        if !index_text.is_empty() {
            let text = String::from_utf8_lossy(&index_text);
            if let Ok(probe) = parse_json(&text) {
                if probe.is_object() && probe.find("Categories").is_some() {
                    ok = self.load_index_soferity();
                } else if probe.is_object() && probe.find("tree").is_some() {
                    ok = self.load_index_github();
                }
            }
        }
        if !ok {
            if self.use_soferity.load(Ordering::SeqCst) {
                ok = self.load_index_soferity();
                if !ok {
                    write_diagnostic_log_entry(
                        "[store] soferity index failed, fallback to github",
                        DiagnosticLogLevel::Warning,
                    );
                    self.use_soferity.store(false, Ordering::SeqCst);
                    ok = self.load_index_github();
                }
            } else {
                ok = self.load_index_github();
            }
        }
        ok
    }

    fn read_cached_index(&self, marker: &str, fallback_marker: Option<&str>) -> Vec<u8> {
        let mut index_text: Vec<u8> = Vec::new();
        if is_fresh_file(&self.index_json_path) {
            if let Ok(bytes) = std::fs::read(&self.index_json_path) {
                index_text = bytes;
                let text = String::from_utf8_lossy(&index_text);
                if !text.contains(marker) {
                    if let Some(fallback) = fallback_marker {
                        if !text.contains(fallback) {
                            index_text.clear();
                        }
                    } else {
                        index_text.clear();
                    }
                }
            }
        }
        index_text
    }

    /// Soferity index (`Store.json`).
    fn load_index_soferity(&self) -> bool {
        let mut index_text =
            self.read_cached_index("\"backend\":\"soferity\"", Some("\"Categories\""));
        if index_text.is_empty() {
            let mut downloaded = Vec::new();
            let mut err = String::new();
            if !http_download(
                SOFERITY_INDEX_URL,
                &mut downloaded,
                Some(&mut err),
                None,
                None,
            ) || downloaded.is_empty()
            {
                return false;
            }
            write_file_creating_parent(&self.index_json_path, &downloaded);
            index_text = downloaded;
        }

        let text = String::from_utf8_lossy(&index_text);
        let Ok(root) = parse_json(&text) else {
            return false;
        };
        if !root.is_object() {
            return false;
        }
        let Some(categories) = root.find("Categories") else {
            return false;
        };
        if !categories.is_object() {
            return false;
        }

        {
            let mut data = self.data.lock().unwrap();
            data.entries.clear();
        }
        let mut count = 0usize;
        for (cat_name, cat_value) in &categories.object {
            let Some(wallpapers) = cat_value.find("Wallpapers") else {
                continue;
            };
            if !wallpapers.is_object() {
                continue;
            }
            for (wp_name, wp_value) in &wallpapers.object {
                let category = cat_name.clone();
                let name = wp_name.clone();
                // storeDir = "<Source>/<name>" (Source like "src/Abstract").
                let mut source = format!("src/{}", category);
                if let Some(src) = wp_value.find("Source") {
                    if src.is_string() {
                        source = src.string.clone();
                    }
                }
                let store_dir = format!("{}/{}", source, name);
                let mut entry = StoreEntry {
                    category,
                    title: name,
                    store_dir,
                    kind: WallpaperKind::Unknown, // confirmed when enumerating at download
                    needs_browser: false,
                    ..Default::default()
                };
                if let Some(cover) = wp_value.find("Cover") {
                    if cover.is_string() {
                        entry.thumb_path = cover.string.clone();
                    }
                }
                self.data.lock().unwrap().entries.push(entry);
                count += 1;
            }
        }
        self.index_loaded.store(true, Ordering::SeqCst);
        write_diagnostic_log_entry(
            &format!("[store] soferity index loaded, entries={}", count),
            DiagnosticLogLevel::Info,
        );
        count > 0
    }

    /// GitHub trees index (fallback path).
    fn load_index_github(&self) -> bool {
        let mut index_text = self.read_cached_index("\"backend\":\"github\"", Some("\"tree\""));
        if index_text.is_empty() {
            let mut downloaded = Vec::new();
            let mut err = String::new();
            if !http_download(
                STORE_INDEX_URL,
                &mut downloaded,
                Some(&mut err),
                Some("application/vnd.github+json"),
                None,
            ) || downloaded.is_empty()
            {
                return false;
            }
            write_file_creating_parent(&self.index_json_path, &downloaded);
            index_text = downloaded;
        }

        #[derive(Default)]
        struct DirInfo {
            category: String,
            name: String,
            media: String,
            media_sha: String,
            thumb: String,
            is_store_dir: bool,
        }

        let text = String::from_utf8_lossy(&index_text);
        let Ok(root) = parse_json(&text) else {
            return false;
        };
        if !root.is_object() {
            return false;
        }
        let Some(tree) = root.find("tree") else {
            return false;
        };
        if !tree.is_array() {
            return false;
        }

        let mut dirs: BTreeMap<String, DirInfo> = BTreeMap::new();
        let mut dir_files: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
        for node in &tree.array {
            let Some(p) = node.find("path") else {
                continue;
            };
            if !p.is_string() {
                continue;
            }
            let blob_sha = node
                .find("sha")
                .filter(|value| value.is_string())
                .map(|value| value.string.clone())
                .unwrap_or_default();
            let _bytes = node
                .find("size")
                .filter(|value| value.is_number())
                .map(|value| value.number as u64)
                .unwrap_or(0);
            let path = p.string.clone();
            if !path.starts_with("src/") {
                continue;
            }
            let Some(first_rel) = path[4..].find('/') else {
                continue;
            };
            let first = first_rel + 4;
            let Some(last) = path.rfind('/') else {
                continue;
            };
            if last == first {
                // src/<Category> itself
                continue;
            }
            let dir = path[..last].to_string();
            let file = path[last + 1..].to_string();
            let lower = ascii_lower(&file);

            if !blob_sha.is_empty() {
                dir_files
                    .entry(dir.clone())
                    .or_default()
                    .push((file.clone(), blob_sha.clone()));
            }

            let info = dirs.entry(dir).or_default();
            if !info.is_store_dir {
                let second = path[first + 1..].find('/').map(|offset| first + 1 + offset);
                info.category = path[4..first].to_string();
                info.name = match second {
                    None => path[first + 1..].to_string(),
                    Some(second) => path[first + 1..second].to_string(),
                };
                info.is_store_dir = true;
            }
            if lower == "sucroseinfo.json" {
                continue;
            }
            if lower.contains("preview")
                || lower.contains("thumbnail")
                || lower.contains("look")
                || lower == "cover.png"
            {
                if info.thumb.is_empty() || thumb_rank(&lower) < thumb_rank(&info.thumb) {
                    info.thumb = file;
                }
                continue;
            }
            let kind = kind_from_media(&file);
            if kind == WallpaperKind::Unknown {
                continue;
            }
            if info.media.is_empty()
                || media_rank(&lower, kind)
                    < media_rank(&ascii_lower(&info.media), kind_from_media(&info.media))
            {
                info.media = file;
                info.media_sha = blob_sha;
            }
        }

        {
            let mut data = self.data.lock().unwrap();
            data.entries.clear();
            data.dir_files = dir_files;
        }
        let mut count = 0usize;
        for (dir, info) in dirs {
            if info.media.is_empty() {
                continue;
            }
            let kind = kind_from_media(&info.media);
            let entry = StoreEntry {
                category: info.category,
                title: info.name,
                store_dir: dir,
                media_path: info.media,
                media_sha: info.media_sha,
                thumb_path: info.thumb,
                kind,
                needs_browser: kind == WallpaperKind::Unknown || kind == WallpaperKind::Scene,
                ..Default::default()
            };
            self.data.lock().unwrap().entries.push(entry);
            count += 1;
        }
        self.index_loaded.store(true, Ordering::SeqCst);
        write_diagnostic_log_entry(
            &format!("[store] github index loaded, entries={}", count),
            DiagnosticLogLevel::Info,
        );
        count > 0
    }

    /// Thread-safe snapshot of entries.
    pub fn entries(&self) -> Vec<StoreEntry> {
        self.data.lock().unwrap().entries.clone()
    }

    /// Discards local cache and reloads the index ("refresh").
    pub fn force_refresh_index(&self) -> bool {
        self.index_loaded.store(false, Ordering::SeqCst);
        self.use_soferity.store(true, Ordering::SeqCst);
        {
            let mut data = self.data.lock().unwrap();
            data.entries.clear();
            data.dir_files.clear();
        }
        let _ = std::fs::remove_file(&self.index_json_path);
        self.ensure_index_loaded()
    }

    /// Scans store entries as wallpaper items.
    pub fn scan_items(&self) -> Vec<WallpaperItem> {
        let mut items = Vec::new();
        if !self.ensure_index_loaded() {
            return items;
        }
        for e in self.entries() {
            let mut item = WallpaperItem {
                title: e.title.clone(),
                kind: e.kind,
                is_video: e.kind == WallpaperKind::Video,
                source_id: "sucrose_store".to_string(),
                path: if e.media_path.is_empty() {
                    e.store_dir.clone()
                } else {
                    format!("{}|{}", e.store_dir, e.media_path)
                },
                preview_path: String::new(),
                settable_as_wallpaper: !e.needs_browser,
            };
            item.is_video = e.kind == WallpaperKind::Video;
            items.push(item);
        }
        items
    }

    /// Remote thumbnail URL (Soferity direct link preferred, jsdelivr
    /// fallback).
    pub fn thumb_url(&self, entry: &StoreEntry) -> String {
        if entry.thumb_path.is_empty() {
            return String::new();
        }
        let path = url_encode_path(&format!("{}/{}", entry.store_dir, entry.thumb_path));
        if self.use_soferity.load(Ordering::SeqCst) {
            format!("{}/{}", SOFERITY_DL_BASE, path)
        } else {
            format!("{}{}", RAW_BASE, path)
        }
    }

    /// Looks up the media sha for an entry (empty when not found).
    pub fn media_sha(&self, store_id: &str, media_relative_path: &str) -> String {
        let data = self.data.lock().unwrap();
        for e in &data.entries {
            if e.store_dir == store_id && e.media_path == media_relative_path {
                return e.media_sha.clone();
            }
        }
        String::new()
    }

    /// Enumerates a directory on Soferity (GitHub Contents style).
    fn soferity_list_dir(&self, store_dir: &str) -> Vec<RemoteFile> {
        let mut out = Vec::new();
        let url = format!("{}/{}", SOFERITY_FILE_BASE, url_encode_path(store_dir));
        let mut text = Vec::new();
        let mut err = String::new();
        if !http_download(
            &url,
            &mut text,
            Some(&mut err),
            Some("application/json"),
            None,
        ) {
            return out;
        }
        let text = String::from_utf8_lossy(&text);
        let Ok(root) = parse_json(&text) else {
            return out;
        };
        if !root.is_array() {
            return out;
        }
        for node in &root.array {
            let Some(name_node) = node.find("name") else {
                continue;
            };
            if !name_node.is_string() {
                continue;
            }
            let mut rf = RemoteFile {
                name: name_node.string.clone(),
                ..Default::default()
            };
            if let Some(p) = node.find("path") {
                if p.is_string() {
                    rf.path = p.string.clone();
                }
            }
            if let Some(t) = node.find("type") {
                if t.is_string() {
                    rf.file_type = t.string.clone();
                }
            }
            if let Some(d) = node.find("download_url") {
                if d.is_string() {
                    rf.download = d.string.clone();
                }
            }
            if let Some(s) = node.find("size") {
                if s.is_number() {
                    rf.size = s.number as u64;
                }
            }
            if let Some(h) = node.find("sha") {
                if h.is_string() {
                    rf.sha = h.string.clone();
                }
            }
            out.push(rf);
        }
        out
    }

    /// Soferity: enumerates the directory online to determine the main media
    /// and backfills the cached entry.
    fn discover_media_for(&self, store_id: &str) -> String {
        let files = self.soferity_list_dir(store_id);
        let mut best = String::new();
        let mut best_thumb = String::new();
        let mut best_rank = 99;
        let mut best_kind = WallpaperKind::Unknown;
        for rf in &files {
            if rf.file_type != "file" {
                continue;
            }
            let lower = ascii_lower(&rf.name);
            if lower == "sucroseinfo.json" || lower == "license.txt" || lower == "store.json" {
                continue;
            }
            // Thumbnail candidates (not the main media).
            if lower.contains("preview")
                || lower.contains("thumbnail")
                || lower.contains("look")
                || lower == "cover.png"
            {
                if best_thumb.is_empty() || thumb_rank(&lower) < thumb_rank(&best_thumb) {
                    best_thumb = rf.name.clone();
                }
                continue;
            }
            let kind = kind_from_media(&rf.name);
            if kind == WallpaperKind::Unknown || kind == WallpaperKind::Scene {
                continue;
            }
            let rank = media_rank(&lower, kind);
            if rank < best_rank {
                best_rank = rank;
                best = rf.name.clone();
                best_kind = kind;
            }
        }
        if !best.is_empty() {
            let mut data = self.data.lock().unwrap();
            for e in &mut data.entries {
                if e.store_dir == store_id {
                    if e.media_path.is_empty() {
                        e.media_path = best.clone();
                    }
                    if !best_thumb.is_empty() && e.thumb_path.is_empty() {
                        e.thumb_path = best_thumb.clone();
                    }
                    e.kind = best_kind;
                    e.needs_browser =
                        best_kind == WallpaperKind::Unknown || best_kind == WallpaperKind::Scene;
                    break;
                }
            }
        }
        best
    }

    /// Soferity direct-link download (with byte progress).
    fn soferity_download_file(
        &self,
        store_dir: &str,
        relative: &str,
        local_path: &str,
        progress: Option<&dyn Fn(usize, usize)>,
    ) -> bool {
        let url = format!(
            "{}/{}",
            SOFERITY_DL_BASE,
            url_encode_path(&format!("{}/{}", store_dir, relative))
        );
        let mut data = Vec::new();
        let mut err = String::new();
        if !http_download(&url, &mut data, Some(&mut err), None, progress) || data.is_empty() {
            return false;
        }
        if let Some(parent) = Path::new(local_path).parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        !save_download(local_path, &data).is_empty()
    }

    /// Enumerates downloaded wallpapers (one entry per folder).
    pub fn list_downloaded(&self) -> Vec<DownloadedItem> {
        let mut items = Vec::new();
        let download_path = Path::new(&self.download_dir);
        if !download_path.is_dir() {
            return items;
        }
        let Ok(entries) = std::fs::read_dir(download_path) else {
            return items;
        };
        for dir_entry in entries.flatten() {
            let path = dir_entry.path();
            if !path.is_dir() {
                continue;
            }
            let mut item = DownloadedItem {
                dir: path.to_string_lossy().to_string(),
                title: path
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_default(),
                ..Default::default()
            };
            // Unique key: store.json marker's storeId ("src/category/name").
            let mut recovered_store_id = String::new();
            let marker_path = format!("{}\\store.json", item.dir);
            if let Ok(bytes) = std::fs::read(&marker_path) {
                let text = String::from_utf8_lossy(&bytes);
                if let Ok(value) = parse_json(&text) {
                    if value.is_object() {
                        if let Some(id) = value.find("storeId") {
                            if id.is_string() {
                                recovered_store_id = id.string.clone();
                            }
                        }
                    }
                }
            }
            if recovered_store_id.is_empty() {
                let file_name = item.title.clone();
                if let Some(dash) = file_name.find('-') {
                    let mut replaced = file_name.clone();
                    replaced.replace_range(dash..dash + 1, "/");
                    recovered_store_id = format!("src/{}", replaced);
                }
            }
            item.store_id = recovered_store_id;

            let mut media_rank = 99;
            let mut any_image = false;
            process_downloaded_folder(&path, &mut item, &mut media_rank, &mut any_image);
            if item.preview.is_empty() && !item.preview_fallback.is_empty() {
                item.preview = item.preview_fallback.clone();
            }
            if !item.media.is_empty() {
                items.push(item);
            }
        }
        items
    }

    /// Downloads one wallpaper to the local downloadDir; empty path on error.
    pub fn download(
        &self,
        store_id: &str,
        media_relative_path: &str,
        progress: Option<&dyn Fn(usize, usize)>,
    ) -> String {
        let mut media = media_relative_path.to_string();
        if media.is_empty() && self.use_soferity.load(Ordering::SeqCst) {
            media = self.discover_media_for(store_id);
            if media.is_empty() {
                write_diagnostic_log_entry(
                    &format!("[store] media discover failed: {}", store_id),
                    DiagnosticLogLevel::Error,
                );
                return String::new();
            }
        }
        let dir_name = dir_name_for_store_id(store_id);
        let item_dir = format!("{}\\{}", self.download_dir, dir_name);
        let _ = std::fs::create_dir_all(&item_dir);
        let local = format!("{}\\{}", item_dir, media);
        if Path::new(&local).exists()
            && std::fs::metadata(&local)
                .map(|m| m.len() > 0)
                .unwrap_or(false)
        {
            self.ensure_preview_downloaded(store_id);
            self.write_store_marker(&item_dir, store_id);
            return local;
        }

        // Main path: Soferity direct link (with byte progress).
        if self.use_soferity.load(Ordering::SeqCst) {
            if self.soferity_download_file(store_id, &media, &local, progress) {
                self.ensure_preview_downloaded(store_id);
                self.write_store_marker(&item_dir, store_id);
                return local;
            }
            write_diagnostic_log_entry(
                &format!("[store] soferity dl failed: {}/{}", store_id, media),
                DiagnosticLogLevel::Warning,
            );
        }

        // GitHub fallback: Blobs API -> jsdelivr.
        let mut err = String::new();
        let sha = self.media_sha(store_id, &media);
        if !sha.is_empty() {
            let blob_url = format!(
                "https://api.github.com/repos/Taiizor/Store/git/blobs/{}?raw=true",
                sha
            );
            let mut data = Vec::new();
            if http_download(
                &blob_url,
                &mut data,
                Some(&mut err),
                Some("application/vnd.github.raw"),
                progress,
            ) && !save_download(&local, &data).is_empty()
            {
                self.ensure_preview_downloaded(store_id);
                self.write_store_marker(&item_dir, store_id);
                return local;
            }
        }
        let url = format!(
            "{}{}",
            RAW_BASE,
            url_encode_path(&format!("{}/{}", store_id, media))
        );
        let mut data = Vec::new();
        if http_download(&url, &mut data, Some(&mut err), None, progress)
            && !save_download(&local, &data).is_empty()
        {
            self.ensure_preview_downloaded(store_id);
            self.write_store_marker(&item_dir, store_id);
            return local;
        }
        write_diagnostic_log_entry(
            &format!(
                "[store] download failed: {}/{} err={}",
                store_id, media, err
            ),
            DiagnosticLogLevel::Error,
        );
        String::new()
    }

    /// Public entry: cache hit returns immediately, otherwise enumerates
    /// online.
    pub fn discover_media(&self, store_id: &str) -> String {
        {
            let data = self.data.lock().unwrap();
            for e in &data.entries {
                if e.store_dir == store_id && !e.media_path.is_empty() {
                    return e.media_path.clone();
                }
            }
        }
        self.discover_media_for(store_id)
    }

    /// Fills in the preview image in the same folder (silent on failure).
    pub fn ensure_preview_downloaded(&self, store_id: &str) {
        let thumb = {
            let data = self.data.lock().unwrap();
            let mut thumb = String::new();
            for e in &data.entries {
                if e.store_dir == store_id {
                    thumb = e.thumb_path.clone();
                    break;
                }
            }
            thumb
        };
        if thumb.is_empty() {
            return;
        }
        let dir_name = dir_name_for_store_id(store_id);
        let item_dir = format!("{}\\{}", self.download_dir, dir_name);
        let local = format!("{}\\{}", item_dir, thumb);
        if Path::new(&local).exists()
            && std::fs::metadata(&local)
                .map(|m| m.len() > 0)
                .unwrap_or(false)
        {
            return;
        }
        if self.use_soferity.load(Ordering::SeqCst)
            && self.soferity_download_file(store_id, &thumb, &local, None)
        {
            return;
        }
        let url = format!(
            "{}{}",
            RAW_BASE,
            url_encode_path(&format!("{}/{}", store_id, thumb))
        );
        let mut data = Vec::new();
        let mut err = String::new();
        if http_download(&url, &mut data, Some(&mut err), None, None) {
            let _ = save_download(&local, &data);
        }
    }

    /// Downloads a whole store directory (web html package) and returns the
    /// local html path.
    pub fn download_all(
        &self,
        store_id: &str,
        html_name: &str,
        progress: Option<&dyn Fn(usize, usize)>,
    ) -> String {
        let dir_name = dir_name_for_store_id(store_id);
        let item_dir = format!("{}\\{}", self.download_dir, dir_name);
        let local_html = format!("{}\\{}", item_dir, html_name);

        if Path::new(&local_html).exists()
            && std::fs::metadata(&local_html)
                .map(|m| m.len() > 0)
                .unwrap_or(false)
        {
            return local_html;
        }

        // Main path: Soferity recursive enumeration + direct downloads.
        if self.use_soferity.load(Ordering::SeqCst) {
            let mut package_files: Vec<(String, u64)> = Vec::new();
            collect_soferity_package_files(self, store_id, "", &mut package_files);
            if !package_files.is_empty() {
                let _ = std::fs::create_dir_all(&item_dir);
                let mut ok_count = 0i32;
                let file_total = package_files.len();
                for (file_index, (rel, _bytes)) in package_files.iter().enumerate() {
                    if let Some(progress) = progress {
                        progress(file_index, file_total);
                    }
                    let lower = ascii_lower(rel);
                    let file = match rel.rfind('/') {
                        Some(slash) => &rel[slash + 1..],
                        None => rel.as_str(),
                    };
                    let lower_file = ascii_lower(file);
                    let is_meta = lower_file == "sucroseinfo.json"
                        || lower_file == "license.txt"
                        || lower_file.contains("preview")
                        || lower_file.contains("thumbnail");
                    if is_meta {
                        continue;
                    }
                    let _ = &lower;
                    let target = format!("{}\\{}", item_dir, rel);
                    if let Some(parent) = Path::new(&target).parent() {
                        if !parent.as_os_str().is_empty() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                    }
                    if Path::new(&target).exists()
                        && std::fs::metadata(&target)
                            .map(|m| m.len() > 0)
                            .unwrap_or(false)
                    {
                        ok_count += 1;
                        continue;
                    }
                    if self.soferity_download_file(store_id, rel, &target, None) {
                        ok_count += 1;
                    }
                }
                write_diagnostic_log_entry(
                    &format!(
                        "[webui] webpkg download (soferity): {}, files={}",
                        store_id, ok_count
                    ),
                    DiagnosticLogLevel::Info,
                );
                if let Some(progress) = progress {
                    progress(file_total, file_total);
                }
                if Path::new(&local_html).exists()
                    && std::fs::metadata(&local_html)
                        .map(|m| m.len() > 0)
                        .unwrap_or(false)
                {
                    self.ensure_preview_downloaded(store_id);
                    self.write_store_marker(&item_dir, store_id);
                    return local_html;
                }
                return String::new();
            }
            write_diagnostic_log_entry(
                &format!(
                    "[webui] soferity pkg list failed, fallback github: {}",
                    store_id
                ),
                DiagnosticLogLevel::Warning,
            );
        }

        // GitHub fallback: dir_files_ manifest (filled while parsing trees).
        let mut package_files: Vec<(String, String)> = Vec::new();
        {
            let data = self.data.lock().unwrap();
            for (dir, files) in &data.dir_files {
                let rel = if dir == store_id {
                    String::new()
                } else if dir.starts_with(&format!("{}/", store_id)) {
                    dir[store_id.len() + 1..].to_string()
                } else {
                    continue;
                };
                for (file, sha) in files {
                    package_files.push((
                        if rel.is_empty() {
                            file.clone()
                        } else {
                            format!("{}/{}", rel, file)
                        },
                        sha.clone(),
                    ));
                }
            }
        }
        if package_files.is_empty() {
            return String::new();
        }
        let _ = std::fs::create_dir_all(&item_dir);
        let mut ok_count = 0i32;
        let file_total = package_files.len();
        for (file_index, (rel_path, sha)) in package_files.iter().enumerate() {
            if let Some(progress) = progress {
                progress(file_index, file_total);
            }
            let file = match rel_path.rfind('/') {
                Some(slash) => &rel_path[slash + 1..],
                None => rel_path.as_str(),
            };
            let lower = ascii_lower(file);
            let is_meta = lower == "sucroseinfo.json"
                || lower == "license.txt"
                || lower.contains("preview")
                || lower.contains("thumbnail");
            if is_meta {
                continue;
            }
            let target = format!("{}\\{}", item_dir, rel_path);
            if let Some(parent) = Path::new(&target).parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = std::fs::create_dir_all(parent);
                }
            }
            if Path::new(&target).exists()
                && std::fs::metadata(&target)
                    .map(|m| m.len() > 0)
                    .unwrap_or(false)
            {
                ok_count += 1;
                continue;
            }
            let mut data = Vec::new();
            let mut err = String::new();
            let url = format!(
                "{}{}",
                RAW_BASE,
                url_encode_path(&format!("{}/{}", store_id, rel_path))
            );
            if http_download(&url, &mut data, Some(&mut err), None, None) {
                if !save_download(&target, &data).is_empty() {
                    ok_count += 1;
                }
            } else if !sha.is_empty() {
                let blob_url = format!(
                    "https://api.github.com/repos/Taiizor/Store/git/blobs/{}?raw=true",
                    sha
                );
                let mut blob_data = Vec::new();
                let mut blob_err = String::new();
                if http_download(
                    &blob_url,
                    &mut blob_data,
                    Some(&mut blob_err),
                    Some("application/vnd.github.raw"),
                    None,
                ) && !save_download(&target, &blob_data).is_empty()
                {
                    ok_count += 1;
                }
            }
        }
        write_diagnostic_log_entry(
            &format!("[webui] webpkg download: {}, files={}", store_id, ok_count),
            DiagnosticLogLevel::Info,
        );
        if let Some(progress) = progress {
            progress(file_total, file_total);
        }
        if Path::new(&local_html).exists()
            && std::fs::metadata(&local_html)
                .map(|m| m.len() > 0)
                .unwrap_or(false)
        {
            self.ensure_preview_downloaded(store_id);
            self.write_store_marker(&item_dir, store_id);
            return local_html;
        }
        String::new()
    }

    /// Writes the unique marker `store.json: {"storeId": ...}`.
    pub fn write_store_marker(&self, item_dir: &str, store_id: &str) {
        let _ = std::fs::create_dir_all(item_dir);
        let path = format!("{}\\store.json", item_dir);
        let Ok(mut file) = std::fs::File::create(path) else {
            return;
        };
        use std::io::Write;
        let _ = write!(file, "{{\"storeId\":\"{}\"}}", json_escape_utf8(store_id));
    }
}

impl IWallpaperSource for SucroseStoreWallpaperSource {
    fn name(&self) -> &str {
        SucroseStoreWallpaperSource::name(self)
    }

    fn id(&self) -> &str {
        SucroseStoreWallpaperSource::id(self)
    }

    fn scan(&mut self) -> Vec<WallpaperItem> {
        self.scan_items()
    }
}

fn collect_soferity_package_files(
    source: &SucroseStoreWallpaperSource,
    dir_rel: &str,
    rel_prefix: &str,
    package_files: &mut Vec<(String, u64)>,
) {
    let files = source.soferity_list_dir(dir_rel);
    for rf in files {
        if rf.file_type == "file" {
            let rel = if rel_prefix.is_empty() {
                rf.name.clone()
            } else {
                format!("{}/{}", rel_prefix, rf.name)
            };
            package_files.push((rel, rf.size));
        } else if rf.file_type == "dir" {
            let child_prefix = if rel_prefix.is_empty() {
                rf.name.clone()
            } else {
                format!("{}/{}", rel_prefix, rf.name)
            };
            collect_soferity_package_files(
                source,
                &format!("{}/{}", dir_rel, rf.name),
                &child_prefix,
                package_files,
            );
        }
    }
}

fn process_downloaded_folder(
    dir: &Path,
    item: &mut DownloadedItem,
    media_rank: &mut i32,
    any_image: &mut bool,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = std::fs::metadata(&path) else {
            continue;
        };
        if metadata.is_dir() {
            process_downloaded_folder(&path, item, media_rank, any_image);
            continue;
        }
        if !metadata.is_file() {
            continue;
        }
        let name = path
            .file_name()
            .map(|value| value.to_string_lossy().to_string())
            .unwrap_or_default();
        let lower = ascii_lower(&name);
        let size = metadata.len();
        let ext = match lower.rfind('.') {
            Some(dot) => &lower[dot + 1..],
            None => lower.as_str(),
        };
        let is_video_ext = ext == "mp4" || ext == "webm" || ext == "mkv";
        let is_gif = ext == "gif";
        let is_preview_candidate =
            lower.contains("preview") || lower.contains("thumbnail") || lower == "cover.png";
        let is_image_ext =
            ext == "jpg" || ext == "jpeg" || ext == "png" || ext == "bmp" || ext == "webp";
        let path_string = path.to_string_lossy().to_string();
        if is_preview_candidate {
            let current_name = Path::new(&item.preview)
                .file_name()
                .map(|value| ascii_lower(&value.to_string_lossy()))
                .unwrap_or_default();
            if item.preview.is_empty() || thumb_rank(&lower) < thumb_rank(&current_name) {
                item.preview = path_string;
            }
            continue;
        }
        if ext == "html" {
            // An html entry becomes the main media (Web scenario) by
            // priority, regardless of size.
            item.media = path_string.clone();
            item.size = size;
            item.is_video = false;
            *media_rank = 0;
            continue;
        }
        if is_video_ext || is_gif || is_image_ext {
            // Type priority: video (1) > image (2) > gif (3).
            let rank = if is_video_ext {
                1
            } else if is_gif {
                3
            } else {
                2
            };
            if rank < *media_rank
                || (rank == *media_rank && (item.media.is_empty() || size > item.size))
            {
                item.media = path_string.clone();
                item.size = size;
                item.is_video = is_video_ext;
                *media_rank = rank;
            }
        }
        if is_image_ext && !*any_image {
            *any_image = true;
            if item.preview.is_empty() {
                item.preview_fallback = path_string;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_encode_path_rules() {
        assert_eq!(
            url_encode_path("src/Abstract/Firewatch Tower-1"),
            "src/Abstract/Firewatch%20Tower-1"
        );
        assert_eq!(url_encode_path("a+b~c_d.e-f"), "a%2Bb~c_d.e-f");
        assert_eq!(url_encode_path("中文"), "%E4%B8%AD%E6%96%87");
    }

    #[test]
    fn kind_rank_and_dir_name_rules() {
        assert_eq!(kind_from_media("clip.MP4"), WallpaperKind::Video);
        assert_eq!(kind_from_media("anim.gif"), WallpaperKind::Video);
        assert_eq!(kind_from_media("pic.webp"), WallpaperKind::Image);
        assert_eq!(kind_from_media("index.html"), WallpaperKind::Web);
        assert_eq!(kind_from_media("scene.json"), WallpaperKind::Scene);
        assert_eq!(kind_from_media("readme.txt"), WallpaperKind::Unknown);

        assert_eq!(thumb_rank("thumbnail.jpg"), 0);
        assert_eq!(thumb_rank("thumbnail.gif"), 1);
        assert_eq!(thumb_rank("cover.png"), 1);
        assert_eq!(thumb_rank("preview.png"), 2);
        assert_eq!(thumb_rank("preview.gif"), 3);
        assert_eq!(thumb_rank("look.jpg"), 4);
        assert_eq!(thumb_rank("other.jpg"), 99);

        assert_eq!(
            dir_name_for_store_id("src/Anime/Nahida-1"),
            "Anime-Nahida-1"
        );
        assert_eq!(dir_name_for_store_id("src"), "src");

        assert_eq!(media_rank("a.mp4", WallpaperKind::Video), 0);
        assert_eq!(media_rank("a.webm", WallpaperKind::Video), 1);
        assert_eq!(media_rank("a.jpg", WallpaperKind::Image), 2);
        assert_eq!(media_rank("a.gif", WallpaperKind::Video), 3);
        assert_eq!(media_rank("a.html", WallpaperKind::Web), 4);
    }

    #[test]
    fn cached_soferity_index_scans_without_network() {
        let dir =
            std::env::temp_dir().join(format!("neatpane_sucrose_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let index_path = dir.join("Store.json");
        std::fs::write(
            &index_path,
            r#"{"backend":"soferity","Categories":{"Anime":{"Wallpapers":{"Nahida":{"Source":"src/Anime","Cover":"thumbnail.jpg"}}}}}"#,
        )
        .unwrap();
        let source = SucroseStoreWallpaperSource::new(
            index_path.to_string_lossy().to_string(),
            dir.join("downloads").to_string_lossy().to_string(),
        );
        assert_eq!(source.name(), "在线壁纸商店");
        assert_eq!(source.id(), "sucrose_store");
        assert!(source.ensure_index_loaded());
        let entries = source.entries();
        assert_eq!(entries.len(), 1);
        let entry = &entries[0];
        assert_eq!(entry.title, "Nahida");
        assert_eq!(entry.category, "Anime");
        assert_eq!(entry.store_dir, "src/Anime/Nahida");
        assert_eq!(entry.thumb_path, "thumbnail.jpg");
        assert_eq!(entry.kind, WallpaperKind::Unknown);
        let items = source.scan_items();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].path, "src/Anime/Nahida");
        assert_eq!(items[0].source_id, "sucrose_store");
        assert!(items[0].settable_as_wallpaper);
        let url = source.thumb_url(entry);
        assert_eq!(
            url,
            "https://sucrose.soferity.com/Store/src/Anime/Nahida/thumbnail.jpg"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cached_github_index_parses_tree_and_downloaded_listing() {
        let dir =
            std::env::temp_dir().join(format!("neatpane_sucrose_gh_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let downloads = dir.join("downloads");
        let item_dir = downloads.join("Anime-Nahida");
        std::fs::create_dir_all(&item_dir).unwrap();
        std::fs::write(item_dir.join("clip.mp4"), b"12345678").unwrap();
        std::fs::write(item_dir.join("cover.png"), b"c").unwrap();
        let index_path = dir.join("Store.json");
        std::fs::write(
            &index_path,
            r#"{"backend":"github","tree":[
                {"path":"src/Anime/Nahida/clip.mp4","sha":"abc","size":8},
                {"path":"src/Anime/Nahida/thumbnail.jpg","sha":"def","size":1},
                {"path":"src/Anime/Nahida/sucroseinfo.json","sha":"ghi","size":1}
            ]}"#,
        )
        .unwrap();
        let source = SucroseStoreWallpaperSource::new(
            index_path.to_string_lossy().to_string(),
            downloads.to_string_lossy().to_string(),
        );
        // Force github backend for the cache check.
        source.use_soferity.store(false, Ordering::SeqCst);
        assert!(source.ensure_index_loaded());
        let entries = source.entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].store_dir, "src/Anime/Nahida");
        assert_eq!(entries[0].media_path, "clip.mp4");
        assert_eq!(entries[0].media_sha, "abc");
        assert_eq!(entries[0].thumb_path, "thumbnail.jpg");
        assert_eq!(entries[0].kind, WallpaperKind::Video);
        assert_eq!(source.media_sha("src/Anime/Nahida", "clip.mp4"), "abc");

        // Downloaded listing with folder-name recovery.
        let downloaded = source.list_downloaded();
        assert_eq!(downloaded.len(), 1);
        let item = &downloaded[0];
        assert_eq!(item.title, "Anime-Nahida");
        assert_eq!(item.store_id, "src/Anime/Nahida");
        assert_eq!(item.size, 8);
        assert!(item.is_video);
        assert!(item.media.ends_with("clip.mp4"));
        assert!(item.preview.ends_with("cover.png"));

        // Store marker round-trip drives storeId recovery.
        source.write_store_marker(&item.dir, "src/Anime/Nahida");
        let downloaded = source.list_downloaded();
        assert_eq!(downloaded[0].store_id, "src/Anime/Nahida");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
