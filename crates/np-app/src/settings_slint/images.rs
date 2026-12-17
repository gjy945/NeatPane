//! 远程缩略图缓存（在线商店）。
//!
//! 下载结果保存在数据目录 `thumb-cache/store/`，文件名由 URL 哈希决定。
//! 下载在后台线程执行，完成后通过 UI 事件把本地路径送回界面线程。

use std::collections::HashSet;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use windows::core::PCWSTR;
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpCrackUrl, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_INTERNET_SCHEME_HTTPS, WINHTTP_OPEN_REQUEST_FLAGS, URL_COMPONENTS,
};

use crate::data_paths::get_data_directory_path;
use crate::wallpaper::thumbnail_cache_service::build_thumbnail_png;

const MAX_THUMB_BYTES: usize = 8 * 1024 * 1024;

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn cache_root() -> PathBuf {
    get_data_directory_path().join("thumb-cache").join("store")
}

fn url_hash(url: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in url.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
    }
    hash
}

fn url_extension(url: &str) -> &'static str {
    let path = url.split('?').next().unwrap_or(url);
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".png") {
        "png"
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "jpg"
    } else if lower.ends_with(".webp") {
        "webp"
    } else if lower.ends_with(".gif") {
        "gif"
    } else {
        "img"
    }
}

/// 预缩放缩略图（320px PNG）的缓存路径。
fn small_thumb_path(url: &str) -> PathBuf {
    cache_root().join(format!("{:016x}.320.png", url_hash(url)))
}

/// 已缓存的 320px 缩略图路径。
///
/// 只返回预缩放的小图：原始的商店封面是 1920×1080 JPEG，在 UI 线程解码
/// 会卡住切换页签。旧版本缓存只有大图时返回 `None`，由后台线程补生成小图。
pub(super) fn cached_remote_thumb(url: &str) -> Option<String> {
    if url.is_empty() {
        return None;
    }
    let small = small_thumb_path(url);
    small.is_file().then(|| small.to_string_lossy().into_owned())
}

static IN_FLIGHT: Mutex<Option<HashSet<String>>> = Mutex::new(None);
static THUMB_QUEUE: Mutex<Vec<String>> = Mutex::new(Vec::new());
static THUMB_WORKERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
const MAX_THUMB_WORKERS: usize = 4;

/// 后台下载远程缩略图；同一 URL 只会下载一次。最多 4 个并发，
/// 避免一次打开商店时几十个下载同时完成、把 UI 线程淹没。
pub(super) fn fetch_remote_thumb(url: String) {
    if url.is_empty() {
        return;
    }
    {
        let mut guard = IN_FLIGHT.lock().unwrap();
        let set = guard.get_or_insert_with(HashSet::new);
        if !set.insert(url.clone()) {
            return;
        }
    }
    THUMB_QUEUE.lock().unwrap().push(url);
    spawn_thumb_workers();
}

fn spawn_thumb_workers() {
    use std::sync::atomic::Ordering;
    loop {
        if THUMB_QUEUE.lock().unwrap().is_empty() {
            return;
        }
        let workers = THUMB_WORKERS.load(Ordering::SeqCst);
        if workers >= MAX_THUMB_WORKERS {
            return;
        }
        if THUMB_WORKERS
            .compare_exchange(workers, workers + 1, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            continue;
        }
        std::thread::spawn(|| {
            // WIC decoding/encoding needs COM initialized on this worker.
            let com = unsafe {
                windows::Win32::System::Com::CoInitializeEx(
                    None,
                    windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
                )
            };
            loop {
                // FIFO：首屏卡片优先。
                let next = {
                    let mut queue = THUMB_QUEUE.lock().unwrap();
                    if queue.is_empty() {
                        None
                    } else {
                        Some(queue.remove(0))
                    }
                };
                let Some(url) = next else { break };
                let result = download(&url);
                if let Some(path) = result {
                    super::notify_image_ready(url.clone(), path.to_string_lossy().into_owned());
                }
                let mut guard = IN_FLIGHT.lock().unwrap();
                if let Some(set) = guard.as_mut() {
                    set.remove(&url);
                }
            }
            if com.is_ok() {
                unsafe { windows::Win32::System::Com::CoUninitialize() };
            }
            THUMB_WORKERS.fetch_sub(1, Ordering::SeqCst);
            // 队列可能在本线程退出瞬间被重新填充。
            spawn_thumb_workers();
        });
    }
}

fn download(url: &str) -> Option<PathBuf> {
    let dest = cache_root().join(format!("{:016x}.{}", url_hash(url), url_extension(url)));
    let small = small_thumb_path(url);
    if small.is_file() {
        return Some(small);
    }
    if !dest.is_file() {
        let bytes = http_get(url)?;
        if bytes.is_empty() || bytes.len() > MAX_THUMB_BYTES {
            return None;
        }
        let _ = std::fs::create_dir_all(cache_root());
        let temp = dest.with_extension(format!("{}.tmp", url_extension(url)));
        std::fs::write(&temp, &bytes).ok()?;
        std::fs::rename(&temp, &dest).ok()?;
    }
    // 在后台线程把 1920×1080 封面缩成 320px PNG，UI 线程只解码小图。
    let source = dest.to_string_lossy();
    if let Some(png) = build_thumbnail_png(&source, 320) {
        let temp = cache_root().join(format!("{:016x}.320.png.tmp", url_hash(url)));
        if std::fs::write(&temp, &png).is_ok() && std::fs::rename(&temp, &small).is_ok() {
            return Some(small);
        }
    }
    Some(dest)
}

fn http_get(url: &str) -> Option<Vec<u8>> {
    let agent = wide("NeatPane/1.0");
    let session = unsafe {
        WinHttpOpen(
            PCWSTR(agent.as_ptr()),
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    };
    if session.is_null() {
        return None;
    }
    let result = http_get_with_session(session, url);
    unsafe {
        let _ = WinHttpCloseHandle(session);
    }
    result
}

fn http_get_with_session(
    session: *mut c_void,
    url: &str,
) -> Option<Vec<u8>> {
    let url_wide = wide(url);
    let mut host = [0u16; 256];
    let mut path = [0u16; 2048];
    let mut extra = [0u16; 2048];
    let mut components = URL_COMPONENTS {
        dwStructSize: std::mem::size_of::<URL_COMPONENTS>() as u32,
        lpszHostName: windows::core::PWSTR(host.as_mut_ptr()),
        dwHostNameLength: host.len() as u32,
        lpszUrlPath: windows::core::PWSTR(path.as_mut_ptr()),
        dwUrlPathLength: path.len() as u32,
        lpszExtraInfo: windows::core::PWSTR(extra.as_mut_ptr()),
        dwExtraInfoLength: extra.len() as u32,
        ..Default::default()
    };
    unsafe {
        WinHttpCrackUrl(&url_wide, 0, &mut components).ok()?;
    }
    let host_text = String::from_utf16_lossy(
        &host[..(components.dwHostNameLength as usize).min(host.len())],
    );
    let host_wide = wide(&host_text);
    let connection = unsafe {
        WinHttpConnect(session, PCWSTR(host_wide.as_ptr()), components.nPort, 0)
    };
    if connection.is_null() {
        return None;
    }
    let path_len = (components.dwUrlPathLength as usize).min(path.len());
    let extra_len = (components.dwExtraInfoLength as usize).min(extra.len());
    let mut request_path = String::from_utf16_lossy(&path[..path_len]);
    request_path.push_str(&String::from_utf16_lossy(&extra[..extra_len]));
    if request_path.is_empty() {
        request_path.push('/');
    }
    let request_path_wide = wide(&request_path);
    let method = wide("GET");
    let flags = if components.nScheme == WINHTTP_INTERNET_SCHEME_HTTPS {
        WINHTTP_FLAG_SECURE
    } else {
        WINHTTP_OPEN_REQUEST_FLAGS(0)
    };
    let request = unsafe {
        WinHttpOpenRequest(
            connection,
            PCWSTR(method.as_ptr()),
            PCWSTR(request_path_wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        )
    };
    if request.is_null() {
        unsafe {
            let _ = WinHttpCloseHandle(connection);
        }
        return None;
    }
    let ok = unsafe {
        WinHttpSendRequest(request, None, None, 0, 0, 0).is_ok()
            && WinHttpReceiveResponse(request, std::ptr::null_mut()).is_ok()
    };
    if !ok {
        unsafe {
            let _ = WinHttpCloseHandle(request);
            let _ = WinHttpCloseHandle(connection);
        }
        return None;
    }
    let mut body = Vec::new();
    loop {
        let mut available: u32 = 0;
        let empty = unsafe { WinHttpQueryDataAvailable(request, &mut available) }.is_err()
            || available == 0;
        if empty {
            break;
        }
        let remaining = MAX_THUMB_BYTES.saturating_sub(body.len());
        if remaining == 0 {
            break;
        }
        let want = available.min(remaining as u32);
        let mut chunk = vec![0u8; want as usize];
        let mut read: u32 = 0;
        let failed = unsafe {
            WinHttpReadData(
                request,
                chunk.as_mut_ptr() as *mut c_void,
                want,
                &mut read,
            )
        }
        .is_err();
        if failed {
            break;
        }
        let read_len = (read as usize).min(chunk.len());
        if read_len == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read_len]);
    }
    unsafe {
        let _ = WinHttpCloseHandle(request);
        let _ = WinHttpCloseHandle(connection);
    }
    Some(body)
}

#[allow(dead_code)]
fn _assert_path(_: &Path) {}
