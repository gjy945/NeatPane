//! Port of the legacy `src/everything_search.h/.cpp` and of the subset of
//! the Everything SDK IPC client used by it.
//!
//! The legacy build links the bundled Everything SDK C client. Here the same
//! `WM_COPYDATA` IPC protocol is spoken directly for the query/result APIs
//! that [`EverythingSearchClient`] uses.

use std::cell::RefCell;
use std::sync::Mutex;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{FILETIME, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    FindWindowW, GetClassInfoExW, GetMessageW, PeekMessageW, PostQuitMessage, RegisterClassExW,
    SendMessageW, TranslateMessage, WaitMessage, MSG, MSGFLT_ALLOW, PM_NOREMOVE, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_COPYDATA, WNDCLASSEXW,
};

/// Everything SDK error codes.
pub const EVERYTHING_OK: u32 = 0;
pub const EVERYTHING_ERROR_MEMORY: u32 = 1;
pub const EVERYTHING_ERROR_IPC: u32 = 2;
pub const EVERYTHING_ERROR_REGISTERCLASSEX: u32 = 3;
pub const EVERYTHING_ERROR_CREATEWINDOW: u32 = 4;
pub const EVERYTHING_ERROR_CREATETHREAD: u32 = 5;
pub const EVERYTHING_ERROR_INVALIDINDEX: u32 = 6;
pub const EVERYTHING_ERROR_INVALIDCALL: u32 = 7;
pub const EVERYTHING_ERROR_INVALIDREQUEST: u32 = 8;
pub const EVERYTHING_ERROR_INVALIDPARAMETER: u32 = 9;

const EVERYTHING_IPC_WNDCLASSW: PCWSTR = w!("EVERYTHING_TASKBAR_NOTIFICATION");
const EVERYTHING_DLL_CLASS: PCWSTR = w!("EVERYTHING_DLL");

const EVERYTHING_SORT_DATE_MODIFIED_DESCENDING: u32 = 14;

const EVERYTHING_REQUEST_FILE_NAME: u32 = 0x0000_0001;
const EVERYTHING_REQUEST_PATH: u32 = 0x0000_0002;
const EVERYTHING_REQUEST_FULL_PATH_AND_FILE_NAME: u32 = 0x0000_0004;
const EVERYTHING_REQUEST_EXTENSION: u32 = 0x0000_0008;
const EVERYTHING_REQUEST_SIZE: u32 = 0x0000_0010;
const EVERYTHING_REQUEST_DATE_CREATED: u32 = 0x0000_0020;
const EVERYTHING_REQUEST_DATE_MODIFIED: u32 = 0x0000_0040;
const EVERYTHING_REQUEST_DATE_ACCESSED: u32 = 0x0000_0080;
const EVERYTHING_REQUEST_ATTRIBUTES: u32 = 0x0000_0100;
const EVERYTHING_REQUEST_FILE_LIST_FILE_NAME: u32 = 0x0000_0200;
const EVERYTHING_REQUEST_RUN_COUNT: u32 = 0x0000_0400;
const EVERYTHING_REQUEST_DATE_RUN: u32 = 0x0000_0800;
const EVERYTHING_REQUEST_DATE_RECENTLY_CHANGED: u32 = 0x0000_1000;
const EVERYTHING_REQUEST_HIGHLIGHTED_FILE_NAME: u32 = 0x0000_2000;
const EVERYTHING_REQUEST_HIGHLIGHTED_PATH: u32 = 0x0000_4000;
const EVERYTHING_REQUEST_HIGHLIGHTED_FULL_PATH_AND_FILE_NAME: u32 = 0x0000_8000;

const EVERYTHING_IPC_COPYDATAQUERYW: usize = 2;
const EVERYTHING_IPC_COPYDATA_QUERY2W: usize = 18;

const EVERYTHING_IPC_FOLDER: u32 = 0x0000_0001;

const COPYDATA_QUERYREPLY: usize = 0;

/// One Everything search hit.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EverythingSearchResult {
    /// Display name (file name, or the file name parsed from the path).
    pub name: String,
    /// Full file-system path.
    pub path: String,
    /// Last modified time.
    pub date_modified: FILETIME,
    /// Whether the hit is a folder.
    pub is_directory: bool,
}

thread_local! {
    static QUERY_IS_UNICODE_VERSION: RefCell<u8> = const { RefCell::new(0) };
    static REPLY_DATA: RefCell<Option<(u8, Vec<u8>)>> = const { RefCell::new(None) };
}

/// Serializes queries like the SDK's global critical section.
static QUERY_LOCK: Mutex<()> = Mutex::new(());

fn wide_nul(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

unsafe extern "system" fn everything_window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_COPYDATA {
        let cds = lparam.0 as *const COPYDATASTRUCT;
        if !cds.is_null() {
            let cds = unsafe { &*cds };
            if cds.dwData == COPYDATA_QUERYREPLY {
                let version = QUERY_IS_UNICODE_VERSION.with(|cell| *cell.borrow());
                if version == 2 || version == 1 {
                    let mut data = Vec::new();
                    if !cds.lpData.is_null() && cds.cbData > 0 {
                        let slice = unsafe {
                            std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize)
                        };
                        data.extend_from_slice(slice);
                    }
                    REPLY_DATA.with(|cell| {
                        *cell.borrow_mut() = Some((version, data));
                    });
                    unsafe { PostQuitMessage(0) };
                    return LRESULT(1);
                }
            }
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn wide_string_from_len_dword(bytes: &[u8], offset: usize) -> Option<String> {
    let length = read_u32(bytes, offset)? as usize;
    let start = offset.checked_add(4)?;
    let byte_len = length.checked_mul(2)?;
    let slice = bytes.get(start..start.checked_add(byte_len)?)?;
    let mut units = Vec::with_capacity(length);
    for chunk in slice.chunks_exact(2) {
        units.push(u16::from_le_bytes([chunk[0], chunk[1]]));
    }
    Some(String::from_utf16_lossy(&units))
}

fn wide_string_at_offset(bytes: &[u8], offset: usize) -> Option<String> {
    if offset >= bytes.len() {
        return None;
    }
    let mut units = Vec::new();
    let mut cursor = offset;
    while cursor + 1 < bytes.len() {
        let unit = u16::from_le_bytes([bytes[cursor], bytes[cursor + 1]]);
        if unit == 0 {
            break;
        }
        units.push(unit);
        cursor += 2;
    }
    Some(String::from_utf16_lossy(&units))
}

fn is_scheme_name(value: &str) -> bool {
    let units: Vec<u16> = value.encode_utf16().collect();
    let mut index = 0;
    while index < units.len() {
        if units[index] == b':' as u16 {
            let slash = b'/' as u16;
            return units.get(index + 1) == Some(&slash) && units.get(index + 2) == Some(&slash);
        }
        index += 1;
    }
    false
}

#[derive(Clone, Copy)]
enum RequestField {
    String(u32),
    Fixed(u32, usize),
}

const REQUEST_LAYOUT: [RequestField; 16] = [
    RequestField::String(EVERYTHING_REQUEST_FILE_NAME),
    RequestField::String(EVERYTHING_REQUEST_PATH),
    RequestField::String(EVERYTHING_REQUEST_FULL_PATH_AND_FILE_NAME),
    RequestField::String(EVERYTHING_REQUEST_EXTENSION),
    RequestField::Fixed(EVERYTHING_REQUEST_SIZE, 8),
    RequestField::Fixed(EVERYTHING_REQUEST_DATE_CREATED, 8),
    RequestField::Fixed(EVERYTHING_REQUEST_DATE_MODIFIED, 8),
    RequestField::Fixed(EVERYTHING_REQUEST_DATE_ACCESSED, 8),
    RequestField::Fixed(EVERYTHING_REQUEST_ATTRIBUTES, 4),
    RequestField::String(EVERYTHING_REQUEST_FILE_LIST_FILE_NAME),
    RequestField::Fixed(EVERYTHING_REQUEST_RUN_COUNT, 4),
    RequestField::Fixed(EVERYTHING_REQUEST_DATE_RUN, 8),
    RequestField::Fixed(EVERYTHING_REQUEST_DATE_RECENTLY_CHANGED, 8),
    RequestField::String(EVERYTHING_REQUEST_HIGHLIGHTED_FILE_NAME),
    RequestField::String(EVERYTHING_REQUEST_HIGHLIGHTED_PATH),
    RequestField::String(EVERYTHING_REQUEST_HIGHLIGHTED_FULL_PATH_AND_FILE_NAME),
];

/// Mirrors `_Everything_GetRequestData` returning the byte offset of the
/// requested field inside a `EVERYTHING_IPC_LIST2` reply.
fn list2_request_data(bytes: &[u8], index: usize, request_type: u32) -> Option<usize> {
    let request_flags = read_u32(bytes, 12)?;
    let item_offset = 20usize.checked_add(index.checked_mul(8)?)?;
    let data_offset = read_u32(bytes, item_offset.checked_add(4)?)? as usize;
    if data_offset > bytes.len() {
        return None;
    }
    let mut offset = data_offset;
    for field in REQUEST_LAYOUT {
        match field {
            RequestField::String(flag) => {
                if request_flags & flag == 0 {
                    continue;
                }
                if request_type == flag {
                    return (offset <= bytes.len()).then_some(offset);
                }
                let length = read_u32(bytes, offset)? as usize;
                offset = offset
                    .checked_add(4)?
                    .checked_add(length.checked_add(1)?.checked_mul(2)?)?;
            }
            RequestField::Fixed(flag, size) => {
                if request_flags & flag == 0 {
                    continue;
                }
                if request_type == flag {
                    return (offset.checked_add(size)? <= bytes.len()).then_some(offset);
                }
                offset = offset.checked_add(size)?;
            }
        }
    }
    None
}

fn list2_item_flags(bytes: &[u8], index: usize) -> Option<u32> {
    let item_offset = 20usize.checked_add(index.checked_mul(8)?)?;
    read_u32(bytes, item_offset)
}

fn list2_num_items(bytes: &[u8]) -> Option<usize> {
    Some(read_u32(bytes, 4)? as usize)
}

fn list1_num_items(bytes: &[u8]) -> Option<usize> {
    Some(read_u32(bytes, 20)? as usize)
}

fn list1_item(bytes: &[u8], index: usize) -> Option<(u32, usize, usize)> {
    let item_offset = 28usize.checked_add(index.checked_mul(12)?)?;
    Some((
        read_u32(bytes, item_offset)?,
        read_u32(bytes, item_offset.checked_add(4)?)? as usize,
        read_u32(bytes, item_offset.checked_add(8)?)? as usize,
    ))
}

fn list1_full_path_and_name(bytes: &[u8], index: usize) -> String {
    let Some((_, filename_offset, path_offset)) = list1_item(bytes, index) else {
        return String::new();
    };
    let path = wide_string_at_offset(bytes, path_offset).unwrap_or_default();
    let name = wide_string_at_offset(bytes, filename_offset).unwrap_or_default();
    let mut result = path.clone();
    if !result.is_empty() {
        result.push(if is_scheme_name(&path) { '/' } else { '\\' });
        result.push_str(&name);
    } else {
        result = name;
    }
    result
}

fn list2_full_path_and_name(bytes: &[u8], index: usize) -> String {
    if let Some(offset) =
        list2_request_data(bytes, index, EVERYTHING_REQUEST_FULL_PATH_AND_FILE_NAME)
    {
        return wide_string_from_len_dword(bytes, offset).unwrap_or_default();
    }
    let Some(path_offset) = list2_request_data(bytes, index, EVERYTHING_REQUEST_PATH) else {
        return String::new();
    };
    let path = wide_string_from_len_dword(bytes, path_offset).unwrap_or_default();
    let Some(name_offset) = list2_request_data(bytes, index, EVERYTHING_REQUEST_FILE_NAME) else {
        return String::new();
    };
    let name = wide_string_from_len_dword(bytes, name_offset).unwrap_or_default();
    let mut result = path.clone();
    if !result.is_empty() {
        result.push(if is_scheme_name(&path) { '/' } else { '\\' });
        result.push_str(&name);
    } else {
        result = name;
    }
    result
}

fn list2_file_name(bytes: &[u8], index: usize) -> Option<String> {
    let offset = list2_request_data(bytes, index, EVERYTHING_REQUEST_FILE_NAME)?;
    wide_string_from_len_dword(bytes, offset)
}

fn list2_date_modified(bytes: &[u8], index: usize) -> Option<FILETIME> {
    let offset = list2_request_data(bytes, index, EVERYTHING_REQUEST_DATE_MODIFIED)?;
    let low = read_u32(bytes, offset)?;
    let high = read_u32(bytes, offset.checked_add(4)?)?;
    Some(FILETIME {
        dwLowDateTime: low,
        dwHighDateTime: high,
    })
}

pub(crate) fn file_name_from_path(path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    // PathFindFileNameW returns the pointer after the last path separator.
    match path.rfind(['\\', '/', ':']) {
        Some(index) => path[index + 1..].to_string(),
        None => path.to_string(),
    }
}

struct Reply {
    version: u8,
    bytes: Vec<u8>,
}

struct QuerySpec<'a> {
    query: &'a str,
    max_results: u32,
    request_flags: u32,
    sort: u32,
}

fn send_query_message(
    everything_hwnd: HWND,
    reply_hwnd: HWND,
    bytes: &mut [u8],
    data_id: usize,
) -> bool {
    let mut cds = COPYDATASTRUCT {
        dwData: data_id,
        cbData: bytes.len() as u32,
        lpData: bytes.as_mut_ptr() as *mut core::ffi::c_void,
    };
    // SAFETY: `bytes` and `cds` stay alive for the duration of the call.
    let result = unsafe {
        SendMessageW(
            everything_hwnd,
            WM_COPYDATA,
            Some(WPARAM(reply_hwnd.0 as usize)),
            Some(LPARAM(&mut cds as *mut COPYDATASTRUCT as isize)),
        )
    };
    result.0 != 0
}

fn build_query2(
    query: &str,
    max_results: u32,
    request_flags: u32,
    sort: u32,
    reply_hwnd: HWND,
) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(28 + (query.len() + 1) * 2);
    bytes.extend_from_slice(&(reply_hwnd.0 as usize as u32).to_le_bytes());
    bytes.extend_from_slice(&(COPYDATA_QUERYREPLY as u32).to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes()); // search_flags
    bytes.extend_from_slice(&0u32.to_le_bytes()); // offset
    bytes.extend_from_slice(&max_results.to_le_bytes());
    bytes.extend_from_slice(&request_flags.to_le_bytes());
    bytes.extend_from_slice(&sort.to_le_bytes());
    for unit in query.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes
}

fn build_query1(query: &str, max_results: u32, reply_hwnd: HWND) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(20 + (query.len() + 1) * 2);
    bytes.extend_from_slice(&(reply_hwnd.0 as usize as u32).to_le_bytes());
    bytes.extend_from_slice(&(COPYDATA_QUERYREPLY as u32).to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes()); // search_flags
    bytes.extend_from_slice(&0u32.to_le_bytes()); // offset
    bytes.extend_from_slice(&max_results.to_le_bytes());
    for unit in query.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes
}

fn run_query(spec: QuerySpec<'_>) -> Result<Reply, u32> {
    // Find the Everything taskbar notification window.
    let everything_hwnd = match unsafe { FindWindowW(EVERYTHING_IPC_WNDCLASSW, PCWSTR::null()) } {
        Ok(hwnd) if !hwnd.0.is_null() => hwnd,
        _ => return Err(EVERYTHING_ERROR_IPC),
    };

    let hinstance = match unsafe { GetModuleHandleW(None) } {
        Ok(module) => module,
        Err(_) => return Err(EVERYTHING_ERROR_REGISTERCLASSEX),
    };

    let mut existing: WNDCLASSEXW = unsafe { core::mem::zeroed() };
    let class_info = unsafe {
        GetClassInfoExW(
            Some(hinstance.into()),
            EVERYTHING_DLL_CLASS,
            &mut existing as *mut WNDCLASSEXW,
        )
    };
    if class_info.is_err() {
        let class_name = wide_nul("EVERYTHING_DLL");
        let mut wcex: WNDCLASSEXW = unsafe { core::mem::zeroed() };
        wcex.cbSize = core::mem::size_of::<WNDCLASSEXW>() as u32;
        wcex.hInstance = hinstance.into();
        wcex.lpfnWndProc = Some(everything_window_proc);
        wcex.lpszClassName = PCWSTR(class_name.as_ptr());
        if unsafe { RegisterClassExW(&wcex) } == 0 {
            return Err(EVERYTHING_ERROR_REGISTERCLASSEX);
        }
    }

    let window_name = wide_nul("");
    let hwnd = match unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            EVERYTHING_DLL_CLASS,
            PCWSTR(window_name.as_ptr()),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
    } {
        Ok(hwnd) if !hwnd.0.is_null() => hwnd,
        _ => return Err(EVERYTHING_ERROR_CREATEWINDOW),
    };

    // SAFETY: allow Everything to send the reply to our hidden window.
    let _ = unsafe { ChangeWindowMessageFilterEx(hwnd, WM_COPYDATA, MSGFLT_ALLOW, None) };

    QUERY_IS_UNICODE_VERSION.with(|cell| *cell.borrow_mut() = 2);
    REPLY_DATA.with(|cell| *cell.borrow_mut() = None);

    // Try version 2 first (request flags/sort need it), then fall back to v1.
    let mut query2 = build_query2(
        spec.query,
        spec.max_results,
        spec.request_flags,
        spec.sort,
        hwnd,
    );
    let mut sent = send_query_message(
        everything_hwnd,
        hwnd,
        &mut query2,
        EVERYTHING_IPC_COPYDATA_QUERY2W,
    );
    if !sent {
        QUERY_IS_UNICODE_VERSION.with(|cell| *cell.borrow_mut() = 1);
        let mut query1 = build_query1(spec.query, spec.max_results, hwnd);
        sent = send_query_message(
            everything_hwnd,
            hwnd,
            &mut query1,
            EVERYTHING_IPC_COPYDATAQUERYW,
        );
    }

    let result = if sent {
        // Message pump, mirroring the SDK worker thread loop.
        'pump: loop {
            if unsafe { WaitMessage() }.is_err() {
                break;
            }
            let mut msg = MSG::default();
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE) }.as_bool() {
                let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
                if ret.0 == -1 || ret.0 == 0 {
                    break 'pump;
                }
                let _ = unsafe { TranslateMessage(&msg) };
                let _ = unsafe { DispatchMessageW(&msg) };
            }
        }
        Ok(())
    } else {
        Err(EVERYTHING_ERROR_IPC)
    };

    let _ = unsafe { DestroyWindow(hwnd) };

    result?;

    let reply = REPLY_DATA.with(|cell| cell.borrow_mut().take());
    match reply {
        Some((version, bytes)) => Ok(Reply { version, bytes }),
        None => Ok(Reply {
            version: 2,
            bytes: Vec::new(),
        }),
    }
}

fn query_everything(spec: QuerySpec<'_>) -> Result<Reply, u32> {
    let query = spec.query.to_string();
    let max_results = spec.max_results;
    let request_flags = spec.request_flags;
    let sort = spec.sort;
    let handle = std::thread::Builder::new()
        .name("EverythingQuery".into())
        .spawn(move || {
            run_query(QuerySpec {
                query: &query,
                max_results,
                request_flags,
                sort,
            })
        });
    match handle {
        Ok(join) => match join.join() {
            Ok(result) => result,
            Err(_) => Err(EVERYTHING_ERROR_CREATETHREAD),
        },
        Err(_) => Err(EVERYTHING_ERROR_CREATETHREAD),
    }
}

/// Everything search client mirroring the legacy `EverythingSearchClient`.
pub struct EverythingSearchClient {
    last_error: u32,
}

impl Default for EverythingSearchClient {
    fn default() -> Self {
        Self::new()
    }
}

impl EverythingSearchClient {
    /// Creates a client, like the legacy default constructor.
    pub fn new() -> Self {
        Self {
            last_error: EVERYTHING_OK,
        }
    }

    /// Last error code from the Everything SDK.
    pub fn last_error(&self) -> u32 {
        self.last_error
    }

    /// Executes an Everything query and returns up to `max_results` hits.
    pub fn search(&mut self, query: &str, max_results: u32) -> Vec<EverythingSearchResult> {
        let mut results = Vec::new();
        if query.is_empty() || max_results == 0 {
            return results;
        }

        let _guard = QUERY_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let request_flags = EVERYTHING_REQUEST_FILE_NAME
            | EVERYTHING_REQUEST_FULL_PATH_AND_FILE_NAME
            | EVERYTHING_REQUEST_DATE_MODIFIED;

        let reply = match query_everything(QuerySpec {
            query,
            max_results,
            request_flags,
            sort: EVERYTHING_SORT_DATE_MODIFIED_DESCENDING,
        }) {
            Ok(reply) => reply,
            Err(error) => {
                self.last_error = error;
                return results;
            }
        };

        let bytes = &reply.bytes;
        let count = if reply.version == 2 {
            list2_num_items(bytes).unwrap_or(0)
        } else {
            list1_num_items(bytes).unwrap_or(0)
        };
        let count = count.min(max_results as usize);
        results.reserve(count);

        for index in 0..count {
            let (path, name, date_modified, is_directory) = if reply.version == 2 {
                let path = list2_full_path_and_name(bytes, index);
                if path.is_empty() {
                    continue;
                }
                let name = list2_file_name(bytes, index).unwrap_or_default();
                let date_modified = list2_date_modified(bytes, index).unwrap_or_default();
                let is_directory = list2_item_flags(bytes, index)
                    .map(|flags| flags & EVERYTHING_IPC_FOLDER != 0)
                    .unwrap_or(false);
                (path, name, date_modified, is_directory)
            } else {
                if bytes.is_empty() {
                    continue;
                }
                let path = list1_full_path_and_name(bytes, index);
                if path.is_empty() {
                    continue;
                }
                let name = list1_item(bytes, index)
                    .and_then(|(_, filename_offset, _)| {
                        wide_string_at_offset(bytes, filename_offset)
                    })
                    .unwrap_or_default();
                let is_directory = list1_item(bytes, index)
                    .map(|(flags, _, _)| flags & EVERYTHING_IPC_FOLDER != 0)
                    .unwrap_or(false);
                (path, name, FILETIME::default(), is_directory)
            };

            let name = if name.is_empty() {
                file_name_from_path(&path)
            } else {
                name
            };
            results.push(EverythingSearchResult {
                name,
                path,
                date_modified,
                is_directory,
            });
        }

        self.last_error = EVERYTHING_OK;
        results
    }
}

impl Drop for EverythingSearchClient {
    fn drop(&mut self) {
        // The legacy destructor calls Everything_CleanUp(); this port keeps
        // no global SDK state, so there is nothing to release here.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_query_and_zero_max_return_nothing() {
        let mut client = EverythingSearchClient::new();
        assert!(client.search("", 10).is_empty());
        assert!(client.search("foo", 0).is_empty());
        assert_eq!(client.last_error(), EVERYTHING_OK);
    }

    #[test]
    fn scheme_name_detection() {
        assert!(is_scheme_name("http://example"));
        assert!(!is_scheme_name("C:\\Windows"));
        assert!(!is_scheme_name("no-colon"));
        assert!(!is_scheme_name("http:/one-slash"));
    }

    #[test]
    fn file_name_from_path_behaves_like_path_find_file_name() {
        assert_eq!(file_name_from_path("C:\\dir\\file.txt"), "file.txt");
        assert_eq!(file_name_from_path("C:/dir/file.txt"), "file.txt");
        assert_eq!(file_name_from_path("plain.txt"), "plain.txt");
        assert_eq!(file_name_from_path(""), "");
    }

    #[test]
    fn parses_list2_reply_layout() {
        // Build a synthetic LIST2 reply with one item:
        // request flags FILE_NAME | FULL_PATH_AND_FILE_NAME | DATE_MODIFIED.
        let request_flags = EVERYTHING_REQUEST_FILE_NAME
            | EVERYTHING_REQUEST_FULL_PATH_AND_FILE_NAME
            | EVERYTHING_REQUEST_DATE_MODIFIED;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&1u32.to_le_bytes()); // totitems
        bytes.extend_from_slice(&1u32.to_le_bytes()); // numitems
        bytes.extend_from_slice(&0u32.to_le_bytes()); // offset
        bytes.extend_from_slice(&request_flags.to_le_bytes());
        bytes.extend_from_slice(&14u32.to_le_bytes()); // sort_type
                                                       // item 0: flags (folder), data_offset
        let data_offset = 20 + 8;
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&(data_offset as u32).to_le_bytes());
        // data: name "a.txt"
        let name: Vec<u16> = "a.txt".encode_utf16().collect();
        bytes.extend_from_slice(&(name.len() as u32).to_le_bytes());
        for unit in &name {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes.extend_from_slice(&0u16.to_le_bytes());
        // data: full path "C:\\a.txt"
        let full: Vec<u16> = "C:\\a.txt".encode_utf16().collect();
        bytes.extend_from_slice(&(full.len() as u32).to_le_bytes());
        for unit in &full {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes.extend_from_slice(&0u16.to_le_bytes());
        // data: date modified
        bytes.extend_from_slice(&0x1122_3344u32.to_le_bytes());
        bytes.extend_from_slice(&0x5566_7788u32.to_le_bytes());

        assert_eq!(list2_num_items(&bytes), Some(1));
        assert_eq!(list2_item_flags(&bytes, 0), Some(1));
        assert_eq!(list2_file_name(&bytes, 0).as_deref(), Some("a.txt"));
        assert_eq!(list2_full_path_and_name(&bytes, 0), "C:\\a.txt");
        assert_eq!(
            list2_date_modified(&bytes, 0),
            Some(FILETIME {
                dwLowDateTime: 0x1122_3344,
                dwHighDateTime: 0x5566_7788,
            })
        );
    }
}
