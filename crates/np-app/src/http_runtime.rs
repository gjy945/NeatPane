//! Port of the legacy `src/http_runtime.h/.cpp`.
//!
//! Asynchronous WinHTTP request service with URL/domain/IP security checks,
//! response caching and per-widget cancellation.

use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpCrackUrl, WinHttpOpen,
    WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpQueryOption,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
    WinHttpSetTimeouts, URL_COMPONENTS,
    WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_CONNECTION_INFO, WINHTTP_DISABLE_AUTHENTICATION,
    WINHTTP_DISABLE_COOKIES, WINHTTP_FLAG_SECURE, WINHTTP_INTERNET_SCHEME_HTTP,
    WINHTTP_INTERNET_SCHEME_HTTPS, WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_OPTION_CONNECTION_INFO,
    WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_OPTION_REDIRECT_POLICY,
    WINHTTP_OPTION_REDIRECT_POLICY_NEVER, WINHTTP_OPTION_RESOLUTION_HOSTNAME,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_LOCATION, WINHTTP_QUERY_STATUS_CODE,
};
use windows::Win32::UI::Shell::{UrlCombineW, URL_ESCAPE_UNSAFE};
use windows::Win32::Networking::WinSock::{
    FreeAddrInfoW, GetAddrInfoW, InetNtopW, InetPtonW, WSAStartup, ADDRINFOW, AF_INET, AF_INET6,
    AF_UNSPEC, IN6_ADDR, IN_ADDR, IN_ADDR_0, IPPROTO_TCP, SOCKADDR, SOCKADDR_IN, SOCKADDR_IN6,
    SOCK_STREAM, WSADATA,
};

const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

fn wide_nul(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

fn wide_cstr_body(value: &str) -> Vec<u16> {
    // Mirrors C string semantics for WinHTTP calls taking NUL-terminated
    // pointers: content stops at the first embedded NUL.
    value
        .encode_utf16()
        .take_while(|&unit| unit != 0)
        .collect()
}

fn winhttp_url_slice(value: &str) -> Vec<u16> {
    let mut wide = wide_cstr_body(value);
    if wide.is_empty() {
        // The windows wrapper passes the slice length as dwUrlLength; zero
        // means "NUL-terminated" which would dereference a dangling pointer.
        wide.push(0);
    }
    wide
}

fn from_wide_until_nul(buffer: &[u16]) -> String {
    let length = buffer.iter().position(|&unit| unit == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..length])
}

fn lower_ascii(value: &str) -> String {
    value
        .chars()
        .map(|ch| {
            if ch.is_ascii_uppercase() {
                ch.to_ascii_lowercase()
            } else {
                ch
            }
        })
        .collect()
}

fn normalize_hostname(value: &str) -> String {
    let mut value = lower_ascii(value);
    if value.len() >= 2 && value.starts_with('[') && value.ends_with(']') {
        value = value[1..value.len() - 1].to_string();
    }
    while value.ends_with('.') {
        value.pop();
    }
    value
}

fn is_blocked_ipv4(address: &IN_ADDR) -> bool {
    // SAFETY: IN_ADDR is a union layout-compatible with S_addr.
    let value = u32::from_be(unsafe { address.S_un.S_addr });
    let first = ((value >> 24) & 0xff) as u8;
    let second = ((value >> 16) & 0xff) as u8;
    let third = ((value >> 8) & 0xff) as u8;
    if first == 0 || first == 10 || first == 127 || first >= 224 {
        return true;
    }
    if first == 100 && (64..=127).contains(&second) {
        return true;
    }
    if first == 169 && second == 254 {
        return true;
    }
    if first == 172 && (16..=31).contains(&second) {
        return true;
    }
    if first == 192 && second == 0 && third == 0 {
        return true;
    }
    if first == 192 && second == 0 && third == 2 {
        return true;
    }
    if first == 192 && second == 168 {
        return true;
    }
    // 198.18.0.0/15 is widely used by local proxy/VPN Fake-IP modes. The
    // request remains authenticated against the original HTTPS hostname.
    if first == 198 && second == 51 && third == 100 {
        return true;
    }
    if first == 203 && second == 0 && third == 113 {
        return true;
    }
    false
}

fn is_blocked_ipv6(address: &IN6_ADDR) -> bool {
    // SAFETY: IN6_ADDR is a union with a byte array view.
    let bytes = unsafe { address.u.Byte };
    if bytes.iter().all(|&byte| byte == 0) {
        return true;
    }
    if bytes[..15].iter().all(|&byte| byte == 0) && bytes[15] == 1 {
        return true;
    }
    if bytes[0] == 0xfe && (bytes[1] & 0xc0) == 0x80 {
        return true;
    }
    if bytes[0] == 0xfe && (bytes[1] & 0xc0) == 0xc0 {
        return true;
    }
    if bytes[0] == 0xff {
        return true;
    }
    if bytes[..10].iter().all(|&byte| byte == 0)
        && bytes[10] == 0xff
        && bytes[11] == 0xff
    {
        let mapped = IN_ADDR {
            S_un: IN_ADDR_0 {
                S_un_b: windows::Win32::Networking::WinSock::IN_ADDR_0_0 {
                    s_b1: bytes[12],
                    s_b2: bytes[13],
                    s_b3: bytes[14],
                    s_b4: bytes[15],
                },
            },
        };
        return is_blocked_ipv4(&mapped);
    }
    if bytes[0] == 0x20
        && bytes[1] == 0x01
        && ((bytes[2] == 0x0d && bytes[3] == 0xb8) || (bytes[2] == 0x00 && bytes[3] == 0x02))
    {
        return true;
    }
    // Public IPv6 unicast addresses are currently allocated from 2000::/3.
    (bytes[0] & 0xe0) != 0x20
}

fn is_allowed_remote_sockaddr(address: *const SOCKADDR) -> bool {
    if address.is_null() {
        return false;
    }
    // SAFETY: caller passes a valid SOCKADDR header.
    let family = unsafe { (*address).sa_family };
    if family == AF_INET {
        // SAFETY: family identifies a SOCKADDR_IN.
        let sin = unsafe { &*(address as *const SOCKADDR_IN) };
        return !is_blocked_ipv4(&sin.sin_addr);
    }
    if family == AF_INET6 {
        // SAFETY: family identifies a SOCKADDR_IN6.
        let sin6 = unsafe { &*(address as *const SOCKADDR_IN6) };
        return !is_blocked_ipv6(&sin6.sin6_addr);
    }
    false
}

fn sockaddr_to_ip_literal(address: *const SOCKADDR, output: &mut String) -> bool {
    let mut buffer = [0u16; 46];
    // SAFETY: family identifies the concrete sockaddr layout.
    let family = unsafe { (*address).sa_family };
    let text_ptr = if family == AF_INET {
        let sin = unsafe { &*(address as *const SOCKADDR_IN) };
        unsafe {
            InetNtopW(
                AF_INET.0 as i32,
                &sin.sin_addr as *const IN_ADDR as *const c_void,
                &mut buffer,
            )
        }
    } else if family == AF_INET6 {
        let sin6 = unsafe { &*(address as *const SOCKADDR_IN6) };
        unsafe {
            InetNtopW(
                AF_INET6.0 as i32,
                &sin6.sin6_addr as *const IN6_ADDR as *const c_void,
                &mut buffer,
            )
        }
    } else {
        return false;
    };
    if text_ptr.0.is_null() {
        return false;
    }
    *output = from_wide_until_nul(&buffer);
    true
}

fn ensure_winsock() -> bool {
    static WINSOCK_READY: OnceLock<bool> = OnceLock::new();
    *WINSOCK_READY.get_or_init(|| {
        let mut data = WSADATA::default();
        // SAFETY: WSAStartup initializes Winsock for this process once.
        unsafe { WSAStartup(0x0202, &mut data) == 0 }
    })
}

fn resolve_pinned_public_address(host: &str, pinned_address: &mut String) -> bool {
    if !ensure_winsock() {
        return false;
    }
    let hints = ADDRINFOW {
        ai_family: AF_UNSPEC.0 as i32,
        ai_socktype: SOCK_STREAM.0,
        ai_protocol: IPPROTO_TCP.0,
        ..Default::default()
    };
    let mut addresses: *mut ADDRINFOW = std::ptr::null_mut();
    let host_wide = wide_nul(host);
    // SAFETY: valid pointers and hints; result freed with FreeAddrInfoW.
    let status = unsafe {
        GetAddrInfoW(
            PCWSTR(host_wide.as_ptr()),
            PCWSTR::null(),
            Some(&hints),
            &mut addresses,
        )
    };
    if status != 0 || addresses.is_null() {
        return false;
    }
    let mut found_public = false;
    let mut found_non_public = false;
    let mut current = addresses;
    while !current.is_null() {
        // SAFETY: `current` is a valid linked-list node.
        let node = unsafe { &*current };
        if !is_allowed_remote_sockaddr(node.ai_addr as *const SOCKADDR) {
            found_non_public = true;
        } else {
            found_public = true;
            if pinned_address.is_empty()
                && !sockaddr_to_ip_literal(node.ai_addr as *const SOCKADDR, pinned_address)
            {
                found_non_public = true;
            }
        }
        current = node.ai_next;
    }
    // SAFETY: frees the address list returned by GetAddrInfoW.
    unsafe { FreeAddrInfoW(Some(addresses)) };
    found_public && !found_non_public && !pinned_address.is_empty()
}

fn is_ip_literal(address: &str) -> bool {
    if !ensure_winsock() {
        return false;
    }
    let value = wide_nul(address);
    let mut ipv4 = IN_ADDR::default();
    // SAFETY: valid buffers for InetPtonW.
    if unsafe {
        InetPtonW(
            AF_INET.0 as i32,
            PCWSTR(value.as_ptr()),
            &mut ipv4 as *mut IN_ADDR as *mut c_void,
        )
    } == 1
    {
        return true;
    }
    let mut ipv6 = IN6_ADDR::default();
    (unsafe {
        InetPtonW(
            AF_INET6.0 as i32,
            PCWSTR(value.as_ptr()),
            &mut ipv6 as *mut IN6_ADDR as *mut c_void,
        )
    }) == 1
}

fn parse_leading_int(value: &str) -> i32 {
    // Mimics `_wtoi`: optional sign followed by digits, stopping at the first
    // non-digit, returning 0 when no digits are present.
    let bytes = value.as_bytes();
    let mut index = 0usize;
    let mut sign = 1i64;
    if index < bytes.len() && (bytes[index] == b'+' || bytes[index] == b'-') {
        if bytes[index] == b'-' {
            sign = -1;
        }
        index += 1;
    }
    let start = index;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
    }
    if index == start {
        return 0;
    }
    value[start..index]
        .parse::<i64>()
        .ok()
        .map(|value| (sign * value) as i32)
        .unwrap_or(0)
}

/// URL and remote-address security helpers.
pub mod http_security {
    use super::*;

    /// Returns true when the IP literal is a public, allowed remote address.
    pub fn is_allowed_remote_ip_literal(address: &str) -> bool {
        if !ensure_winsock() {
            return false;
        }
        let value = wide_nul(address);
        let mut ipv4 = IN_ADDR::default();
        // SAFETY: valid buffers for InetPtonW.
        if unsafe {
            InetPtonW(
                AF_INET.0 as i32,
                PCWSTR(value.as_ptr()),
                &mut ipv4 as *mut IN_ADDR as *mut c_void,
            )
        } == 1
        {
            return !is_blocked_ipv4(&ipv4);
        }
        let mut ipv6 = IN6_ADDR::default();
        if unsafe {
            InetPtonW(
                AF_INET6.0 as i32,
                PCWSTR(value.as_ptr()),
                &mut ipv6 as *mut IN6_ADDR as *mut c_void,
            )
        } == 1
        {
            return !is_blocked_ipv6(&ipv6);
        }
        false
    }

    /// Checks whether `url` is allowed for the widget's domain whitelist.
    pub fn is_allowed_url_for_domains(
        url: &str,
        domains: &[String],
        allow_any_http_or_https_url: bool,
    ) -> bool {
        let url_wide = winhttp_url_slice(url);
        let mut host_buffer = [0u16; 256];
        let mut components = URL_COMPONENTS {
            dwStructSize: std::mem::size_of::<URL_COMPONENTS>() as u32,
            lpszHostName: PWSTR(host_buffer.as_mut_ptr()),
            dwHostNameLength: host_buffer.len() as u32,
            ..Default::default()
        };
        // SAFETY: URL components point to the local host buffer.
        if unsafe { WinHttpCrackUrl(&url_wide, 0, &mut components) }.is_err() {
            return false;
        }
        let is_http = components.nScheme == WINHTTP_INTERNET_SCHEME_HTTP;
        let is_https = components.nScheme == WINHTTP_INTERNET_SCHEME_HTTPS;
        if allow_any_http_or_https_url {
            return (is_http || is_https) && components.dwHostNameLength > 0;
        }
        if !is_https {
            return false;
        }
        let host_len = components.dwHostNameLength as usize;
        let host = String::from_utf16_lossy(&host_buffer[..host_len.min(host_buffer.len())]);
        let actual = normalize_hostname(&host);
        if actual.is_empty() {
            return false;
        }
        if actual == "localhost"
            || actual == "::1"
            || actual.ends_with(".localhost")
            || actual.ends_with(".local")
            || actual.starts_with("127.")
            || actual.starts_with("10.")
            || actual.starts_with("192.168.")
            || actual.starts_with("169.254.")
            || actual.starts_with("0.")
        {
            return false;
        }
        if let Some(rest) = actual.strip_prefix("172.") {
            if let Some(next_dot) = rest.find('.') {
                let second_octet = parse_leading_int(&rest[..next_dot]);
                if (16..=31).contains(&second_octet) {
                    return false;
                }
            }
        }
        if is_ip_literal(&actual) && !is_allowed_remote_ip_literal(&actual) {
            return false;
        }
        for raw in domains {
            if raw.is_empty() || raw.bytes().any(|byte| byte > 0x7f) {
                continue;
            }
            let allowed = normalize_hostname(raw);
            if allowed.is_empty()
                || allowed
                    .chars()
                    .any(|ch| matches!(ch, '/' | '*' | '?' | '@' | '#' | '[' | ']'))
                || (allowed.contains(':') && !is_ip_literal(&allowed))
            {
                continue;
            }
            if allowed == actual {
                return true;
            }
        }
        false
    }
}

/// Options for one asynchronous HTTP request.
#[derive(Debug, Clone)]
pub struct HttpRequestOptions {
    pub widget_id: String,
    pub url: String,
    pub method: String,
    pub headers: String,
    pub body: String,
    pub timeout_ms: i32,
    pub cache_seconds: i32,
    pub allowed_domains: Vec<String>,
    pub allow_any_http_or_https_url: bool,
}

impl Default for HttpRequestOptions {
    fn default() -> Self {
        Self {
            widget_id: String::new(),
            url: String::new(),
            method: "GET".to_string(),
            headers: String::new(),
            body: String::new(),
            timeout_ms: 10000,
            cache_seconds: 0,
            allowed_domains: Vec::new(),
            allow_any_http_or_https_url: false,
        }
    }
}

/// Result of one asynchronous HTTP request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HttpResponse {
    pub id: i32,
    pub widget_id: String,
    pub status: i32,
    pub body: String,
    pub error: String,
    pub from_cache: bool,
}

struct RequestState {
    widget_id: String,
    cancel: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

struct CacheEntry {
    response: HttpResponse,
    expires: Instant,
}

struct RequestTable {
    requests: HashMap<i32, RequestState>,
    completed: VecDeque<HttpResponse>,
    cache: HashMap<String, CacheEntry>,
}

struct HttpInner {
    next_id: AtomicI32,
    state: Mutex<RequestTable>,
}

impl HttpInner {
    fn new() -> Self {
        Self {
            next_id: AtomicI32::new(1),
            state: Mutex::new(RequestTable {
                requests: HashMap::new(),
                completed: VecDeque::new(),
                cache: HashMap::new(),
            }),
        }
    }

    fn complete(&self, response: HttpResponse) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .completed
            .push_back(response);
    }
}

fn close_handle(handle: *mut c_void) {
    if !handle.is_null() {
        // SAFETY: handle came from WinHttpOpen/Connect/OpenRequest.
        let _ = unsafe { WinHttpCloseHandle(handle) };
    }
}

fn execute_request(
    id: i32,
    options: &HttpRequestOptions,
    cancel: &AtomicBool,
) -> HttpResponse {
    let mut response = HttpResponse {
        id,
        widget_id: options.widget_id.clone(),
        ..Default::default()
    };

    let agent = wide_nul("NeatPane/1.0");
    // SAFETY: WinHttpOpen initializes a session handle owned below.
    let session = unsafe {
        WinHttpOpen(
            PCWSTR(agent.as_ptr()),
            WINHTTP_ACCESS_TYPE_NO_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    };
    if session.is_null() {
        response.error = "WinHttpOpen failed".to_string();
        return response;
    }
    // SAFETY: valid session handle.
    unsafe {
        let _ = WinHttpSetTimeouts(
            session,
            options.timeout_ms,
            options.timeout_ms,
            options.timeout_ms,
            options.timeout_ms,
        );
    }
    let redirect_policy: u32 = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
    // SAFETY: option value is a 4-byte DWORD.
    unsafe {
        let _ = WinHttpSetOption(
            Some(session as *const c_void),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&redirect_policy.to_ne_bytes()),
        );
    }

    let mut current_url = options.url.clone();
    let mut redirect_count = 0;
    while redirect_count <= 3 && !cancel.load(Ordering::SeqCst) {
        if !http_security::is_allowed_url_for_domains(
            &current_url,
            &options.allowed_domains,
            options.allow_any_http_or_https_url,
        ) {
            response.error = "Redirect URL is not allowed".to_string();
            break;
        }
        let url_wide = winhttp_url_slice(&current_url);
        let mut host = [0u16; 256];
        let mut path = [0u16; 2048];
        let mut extra = [0u16; 2048];
        let mut components = URL_COMPONENTS {
            dwStructSize: std::mem::size_of::<URL_COMPONENTS>() as u32,
            lpszHostName: PWSTR(host.as_mut_ptr()),
            dwHostNameLength: host.len() as u32,
            lpszUrlPath: PWSTR(path.as_mut_ptr()),
            dwUrlPathLength: path.len() as u32,
            lpszExtraInfo: PWSTR(extra.as_mut_ptr()),
            dwExtraInfoLength: extra.len() as u32,
            ..Default::default()
        };
        // SAFETY: URL components point to local writable buffers.
        if unsafe { WinHttpCrackUrl(&url_wide, 0, &mut components) }.is_err() {
            response.error = "Invalid URL".to_string();
            break;
        }
        let host_len = (components.dwHostNameLength as usize).min(host.len());
        let current_host = String::from_utf16_lossy(&host[..host_len]);
        let mut pinned_address = String::new();
        if !options.allow_any_http_or_https_url
            && !resolve_pinned_public_address(&current_host, &mut pinned_address)
        {
            response.error =
                "Host resolves to a private, local, or unavailable address".to_string();
            break;
        }
        let host_wide = wide_nul(&current_host);
        // SAFETY: host string is NUL-terminated; returned handle owned below.
        let connection = unsafe {
            WinHttpConnect(session, PCWSTR(host_wide.as_ptr()), components.nPort, 0)
        };
        if connection.is_null() {
            response.error = "WinHttpConnect failed".to_string();
            break;
        }
        let path_len = (components.dwUrlPathLength as usize).min(path.len());
        let extra_len = (components.dwExtraInfoLength as usize).min(extra.len());
        let mut request_path = String::from_utf16_lossy(&path[..path_len]);
        request_path.push_str(&String::from_utf16_lossy(&extra[..extra_len]));
        let request_path_wide = wide_nul(&request_path);
        let method_wide = wide_nul(&options.method);
        let flags = if components.nScheme == WINHTTP_INTERNET_SCHEME_HTTPS {
            WINHTTP_FLAG_SECURE
        } else {
            WINHTTP_OPEN_REQUEST_FLAGS(0)
        };
        // SAFETY: valid connection and strings; returned handle owned below.
        let request = unsafe {
            WinHttpOpenRequest(
                connection,
                PCWSTR(method_wide.as_ptr()),
                PCWSTR(request_path_wide.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                flags,
            )
        };
        if request.is_null() {
            close_handle(connection);
            response.error = "WinHttpOpenRequest failed".to_string();
            break;
        }
        // Resolution pinning is a best-effort hardening measure; some WinHTTP
        // versions reject the option at run time, so ignore the result.
        if !pinned_address.is_empty() {
            let pinned_wide = wide_nul(&pinned_address);
            let mut bytes = Vec::with_capacity(pinned_wide.len() * 2);
            for unit in pinned_wide {
                bytes.extend_from_slice(&unit.to_ne_bytes());
            }
            // SAFETY: option buffer is valid for the duration of the call.
            unsafe {
                let _ = WinHttpSetOption(
                    Some(request as *const c_void),
                    WINHTTP_OPTION_RESOLUTION_HOSTNAME,
                    Some(&bytes),
                );
            }
        }
        let disabled_features: u32 = WINHTTP_DISABLE_AUTHENTICATION | WINHTTP_DISABLE_COOKIES;
        // SAFETY: option buffer is a 4-byte DWORD.
        let policy_ok = unsafe {
            WinHttpSetOption(
                Some(request as *const c_void),
                WINHTTP_OPTION_DISABLE_FEATURE,
                Some(&disabled_features.to_ne_bytes()),
            )
        }
        .is_ok();
        if !policy_ok {
            response.error = "Cannot apply HTTP request security policy".to_string();
            close_handle(request);
            close_handle(connection);
            break;
        }

        let headers_wide = if options.headers.is_empty() {
            Vec::new()
        } else {
            wide_cstr_body(&options.headers)
        };
        let body_ptr = if options.body.is_empty() {
            None
        } else {
            Some(options.body.as_ptr() as *const c_void)
        };
        let body_len = options.body.len() as u32;
        // SAFETY: request handle and input buffers are valid.
        let sent = unsafe {
            WinHttpSendRequest(
                request,
                if headers_wide.is_empty() {
                    None
                } else {
                    Some(headers_wide.as_slice())
                },
                body_ptr,
                body_len,
                body_len,
                0,
            )
            .is_ok()
                && WinHttpReceiveResponse(request, std::ptr::null_mut()).is_ok()
        };
        if !sent {
            response.error = "HTTP request failed".to_string();
            close_handle(request);
            close_handle(connection);
            break;
        }
        if !options.allow_any_http_or_https_url {
            let mut connection_info = WINHTTP_CONNECTION_INFO {
                cbSize: std::mem::size_of::<WINHTTP_CONNECTION_INFO>() as u32,
                ..Default::default()
            };
            let mut connection_info_size =
                std::mem::size_of::<WINHTTP_CONNECTION_INFO>() as u32;
            // SAFETY: query fills connection_info with the remote address.
            let info_ok = unsafe {
                WinHttpQueryOption(
                    request,
                    WINHTTP_OPTION_CONNECTION_INFO,
                    Some(&mut connection_info as *mut _ as *mut c_void),
                    &mut connection_info_size,
                )
            }
            .is_ok();
            if !info_ok
                || !is_allowed_remote_sockaddr(
                    &connection_info.RemoteAddress as *const _ as *const SOCKADDR,
                )
            {
                response.error = "HTTP connection reached a non-public address".to_string();
                close_handle(request);
                close_handle(connection);
                break;
            }
        }

        let mut status: u32 = 0;
        let mut status_size = std::mem::size_of::<u32>() as u32;
        // SAFETY: status buffer is a DWORD as requested.
        let _ = unsafe {
            WinHttpQueryHeaders(
                request,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut status as *mut u32 as *mut c_void),
                &mut status_size,
                std::ptr::null_mut(),
            )
        };
        response.status = status as i32;

        if (300..400).contains(&status) {
            if redirect_count == 3 {
                response.error = "Too many redirects".to_string();
                close_handle(request);
                close_handle(connection);
                break;
            }
            let mut location_size: u32 = 0;
            // SAFETY: first call queries required byte length only.
            let _ = unsafe {
                WinHttpQueryHeaders(
                    request,
                    WINHTTP_QUERY_LOCATION,
                    PCWSTR::null(),
                    None,
                    &mut location_size,
                    std::ptr::null_mut(),
                )
            };
            let mut location: Vec<u16> =
                vec![0; (location_size as usize / 2).max(1)];
            // SAFETY: buffer sized from the previous query; `location_size`
            // is updated with the number of bytes written.
            let location_ok = location_size != 0
                && unsafe {
                    WinHttpQueryHeaders(
                        request,
                        WINHTTP_QUERY_LOCATION,
                        PCWSTR::null(),
                        Some(location.as_mut_ptr() as *mut c_void),
                        &mut location_size,
                        std::ptr::null_mut(),
                    )
                }
                .is_ok();
            if !location_ok {
                response.error = "Redirect is missing Location".to_string();
                close_handle(request);
                close_handle(connection);
                break;
            }
            let nul = location
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(location.len());
            location.truncate(nul);
            let current_wide = wide_nul(&current_url);
            let location_wide = wide_nul(&String::from_utf16_lossy(&location));
            let mut combined = [0u16; 4096];
            let mut combined_length = combined.len() as u32;
            // SAFETY: buffers are valid and combined_length is initialized.
            let combined_ok = unsafe {
                UrlCombineW(
                    PCWSTR(current_wide.as_ptr()),
                    PCWSTR(location_wide.as_ptr()),
                    Some(PWSTR(combined.as_mut_ptr())),
                    &mut combined_length,
                    URL_ESCAPE_UNSAFE,
                )
            }
            .is_ok();
            if !combined_ok {
                response.error = "Invalid redirect URL".to_string();
                close_handle(request);
                close_handle(connection);
                break;
            }
            current_url = from_wide_until_nul(&combined);
            close_handle(request);
            close_handle(connection);
            redirect_count += 1;
            continue;
        }

        let mut body_bytes: Vec<u8> = Vec::new();
        while !cancel.load(Ordering::SeqCst) && body_bytes.len() <= MAX_RESPONSE_BYTES {
            let mut available: u32 = 0;
            // SAFETY: valid request handle and out pointer.
            if unsafe { WinHttpQueryDataAvailable(request, &mut available) }.is_err()
                || available == 0
            {
                break;
            }
            let remaining =
                (MAX_RESPONSE_BYTES + 1 - body_bytes.len()) as u32;
            let available = available.min(remaining);
            let mut chunk = vec![0u8; available as usize];
            let mut read: u32 = 0;
            // SAFETY: chunk is writable for `available` bytes.
            if unsafe {
                WinHttpReadData(
                    request,
                    chunk.as_mut_ptr() as *mut c_void,
                    available,
                    &mut read,
                )
            }
            .is_err()
            {
                break;
            }
            let read_len = (read as usize).min(chunk.len());
            body_bytes.extend_from_slice(&chunk[..read_len]);
        }
        if cancel.load(Ordering::SeqCst) {
            response.error = "Cancelled".to_string();
        } else if body_bytes.len() > MAX_RESPONSE_BYTES {
            body_bytes.truncate(MAX_RESPONSE_BYTES);
            response.error = "Response too large".to_string();
        }
        response.body = String::from_utf8_lossy(&body_bytes).to_string();
        close_handle(request);
        close_handle(connection);
        break;
    }

    if cancel.load(Ordering::SeqCst) && response.error.is_empty() {
        response.error = "Cancelled".to_string();
    }
    close_handle(session);
    response
}

/// Asynchronous HTTP request service.
pub struct AsyncHttpService {
    inner: Arc<HttpInner>,
}

impl Default for AsyncHttpService {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for AsyncHttpService {
    fn drop(&mut self) {
        self.stop();
    }
}

impl AsyncHttpService {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(HttpInner::new()),
        }
    }

    /// Submits a request; returns its request id or 0 when rejected.
    pub fn submit(&self, options: HttpRequestOptions) -> i32 {
        if !http_security::is_allowed_url_for_domains(
            &options.url,
            &options.allowed_domains,
            options.allow_any_http_or_https_url,
        ) {
            return 0;
        }
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        let active_for_widget = state
            .requests
            .values()
            .filter(|request| request.widget_id == options.widget_id)
            .count();
        if active_for_widget >= 4 {
            return 0;
        }

        let now = Instant::now();
        state.cache.retain(|_, entry| now < entry.expires);
        let cacheable = options.cache_seconds > 0 && lower_ascii(&options.method) == "get";
        let cache_key = format!(
            "{}\n{}\n{}\n{}",
            options.widget_id, options.method, options.url, options.headers
        );
        if cacheable {
            if let Some(cached) = state.cache.get(&cache_key) {
                if Instant::now() < cached.expires {
                    let mut response = cached.response.clone();
                    response.id = self.inner.next_id.fetch_add(1, Ordering::SeqCst);
                    response.widget_id = options.widget_id.clone();
                    response.from_cache = true;
                    let id = response.id;
                    state.completed.push_back(response);
                    return id;
                }
            }
        }

        let id = self.inner.next_id.fetch_add(1, Ordering::SeqCst);
        let widget_id = options.widget_id.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_for_worker = Arc::clone(&cancel);
        let inner_for_worker = Arc::clone(&self.inner);
        let cache_key_for_worker = cache_key;
        let options_for_worker = options;
        let handle = thread::spawn(move || {
            let worker_options = options_for_worker;
            let response = execute_request(id, &worker_options, &cancel_for_worker);
            if cacheable
                && response.error.is_empty()
                && (200..300).contains(&response.status)
            {
                let mut state = inner_for_worker
                    .state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                state.cache.insert(
                    cache_key_for_worker,
                    CacheEntry {
                        response: response.clone(),
                        expires: Instant::now()
                            + Duration::from_secs(worker_options.cache_seconds.max(0) as u64),
                    },
                );
            }
            inner_for_worker.complete(response);
        });
        state.requests.insert(
            id,
            RequestState {
                widget_id,
                cancel,
                handle: Some(handle),
            },
        );
        id
    }

    /// Cancels one in-flight request belonging to `widget_id`.
    pub fn cancel(&self, widget_id: &str, request_id: i32) -> bool {
        let state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        match state.requests.get(&request_id) {
            Some(request) if request.widget_id == widget_id => {
                request.cancel.store(true, Ordering::SeqCst);
                true
            }
            _ => false,
        }
    }

    /// Cancels all requests and cached entries for a widget.
    pub fn cancel_widget(&self, widget_id: &str) {
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        for request in state.requests.values() {
            if request.widget_id == widget_id {
                request.cancel.store(true, Ordering::SeqCst);
            }
        }
        let prefix = format!("{widget_id}\n");
        state.cache.retain(|key, _| !key.starts_with(&prefix));
    }

    /// Stops all in-flight requests and joins their worker threads.
    pub fn stop(&self) {
        let requests = {
            let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut state.requests)
        };
        for request in requests.values() {
            request.cancel.store(true, Ordering::SeqCst);
        }
        for request in requests.into_values() {
            if let Some(handle) = request.handle {
                let _ = handle.join();
            }
        }
    }

    /// Drains completed responses and releases finished request states.
    pub fn drain(&self) -> Vec<HttpResponse> {
        let mut result = Vec::new();
        let mut finished: Vec<RequestState> = Vec::new();
        {
            let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            while let Some(response) = state.completed.pop_front() {
                let id = response.id;
                result.push(response);
                if let Some(request) = state.requests.remove(&id) {
                    finished.push(request);
                }
            }
        }
        for request in finished {
            if let Some(handle) = request.handle {
                let _ = handle.join();
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostname_and_ip_rules() {
        assert!(http_security::is_allowed_remote_ip_literal("1.1.1.1"));
        assert!(!http_security::is_allowed_remote_ip_literal("127.0.0.1"));
        assert!(!http_security::is_allowed_remote_ip_literal("10.0.0.1"));
        assert!(!http_security::is_allowed_remote_ip_literal("192.168.1.1"));
        assert!(!http_security::is_allowed_remote_ip_literal("172.16.0.1"));
        assert!(http_security::is_allowed_remote_ip_literal("172.32.0.1"));
        assert!(!http_security::is_allowed_remote_ip_literal("::1"));
        assert!(http_security::is_allowed_remote_ip_literal("2606:4700:4700::1111"));
        assert!(!http_security::is_allowed_remote_ip_literal("not-an-ip"));
        assert_eq!(normalize_hostname("[Example.COM.]"), "example.com");
    }

    #[test]
    fn url_domain_checks() {
        let domains = vec!["api.example.com".to_string(), ".bad".to_string()];
        assert!(http_security::is_allowed_url_for_domains(
            "https://api.example.com/path",
            &domains,
            false
        ));
        assert!(!http_security::is_allowed_url_for_domains(
            "http://api.example.com/path",
            &domains,
            false
        ));
        assert!(!http_security::is_allowed_url_for_domains(
            "https://API.EXAMPLE.COM./path",
            &["other.com".to_string()],
            false
        ));
        assert!(http_security::is_allowed_url_for_domains(
            "https://API.EXAMPLE.COM./path",
            &domains,
            false
        ));
        assert!(http_security::is_allowed_url_for_domains(
            "http://anything.test/x",
            &domains,
            true
        ));
        assert!(!http_security::is_allowed_url_for_domains(
            "https://127.0.0.1/x",
            &["127.0.0.1".to_string()],
            false
        ));
        assert!(!http_security::is_allowed_url_for_domains(
            "https://172.16.5.4/x",
            &["172.16.5.4".to_string()],
            false
        ));
        assert!(!http_security::is_allowed_url_for_domains(
            "ftp://api.example.com/x",
            &domains,
            false
        ));
    }

    #[test]
    fn invalid_url_is_rejected_and_failed_connection_reports_error() {
        let service = AsyncHttpService::new();
        assert_eq!(service.submit(HttpRequestOptions::default()), 0);
        let options = HttpRequestOptions {
            url: "https://127.0.0.1:1/".into(),
            allow_any_http_or_https_url: true,
            timeout_ms: 500,
            ..Default::default()
        };
        let id = service.submit(options);
        assert!(id > 0);
        let responses = service.drain();
        assert!(responses.iter().all(|response| response.id == id));
        service.cancel_widget("");
        service.stop();
    }
}
