//! Inline search field for the page-two file card.
//!
//! The legacy card filters as the user types, so a modal prompt would break
//! the interaction. This module floats a borderless, themed edit control over
//! the drawn search box and posts a message to the desktop window whenever the
//! text changes; the desktop session turns that into `SetFileSearch`.

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, CreateSolidBrush, DeleteObject, FillRect, SetBkColor, SetTextColor,
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, FF_DONTCARE,
    FONT_OUTPUT_PRECISION, HBRUSH, HFONT, HGDIOBJ, OUT_TT_ONLY_PRECIS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, GetWindowTextW,
    PostMessageW, RegisterClassW, SendMessageW, SetForegroundWindow, SetWindowLongPtrW, ShowWindow,
    ES_AUTOHSCROLL, ES_LEFT, GWLP_USERDATA, SW_SHOW, WINDOW_STYLE, WM_APP, WM_COMMAND,
    WM_CTLCOLOREDIT, WM_DESTROY, WM_ERASEBKGND, WM_PAINT, WM_SETFONT, WNDCLASSW, WS_CHILD,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

const CLASS_NAME: &str = "NeatPaneInlineSearch";
const EN_CHANGE: u32 = 0x0300;
const EM_SETSEL: u32 = 0x00B1;
const EM_SETCUEBANNER: u32 = 0x1501;
const EM_SETMARGINS: u32 = 0x00D3;

/// Posted to the owner window when the search text changes.
pub const CHANGED_MESSAGE: u32 = WM_APP + 10;

const FIELD: u32 = 0x002A_2A2A;
const TEXT: u32 = 0x00F0_F0F0;

struct SearchState {
    owner: HWND,
    edit: HWND,
    font: HFONT,
    brush: HBRUSH,
}

/// A live inline search control floating over the file card.
pub struct InlineSearch {
    /// Top-level host window placed over the drawn search box.
    pub host: HWND,
    /// Child edit control that owns the keyboard focus.
    pub edit: HWND,
    state: *mut SearchState,
}

impl InlineSearch {
    /// Returns keyboard focus to the search box.
    pub fn focus(&self) {
        unsafe {
            let _ = SetFocus(Some(self.edit));
        }
    }

    /// Reads the current search text.
    #[must_use]
    pub fn text(&self) -> String {
        let mut buffer = [0u16; 256];
        let length = unsafe { GetWindowTextW(self.edit, &mut buffer) };
        String::from_utf16_lossy(&buffer[..length.max(0) as usize])
    }
}

/// Opens the inline editor over `rect` in virtual-desktop pixels.
///
/// `scale` converts DIP font sizes to physical pixels.
#[must_use]
pub fn open(owner: HWND, rect: RECT, scale: f32, initial: &str) -> Option<InlineSearch> {
    ensure_class();
    let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }
        .map(|module| HINSTANCE(module.0))
        .unwrap_or_default();
    let family: Vec<u16> = "Segoe UI".encode_utf16().chain([0]).collect();
    let font = unsafe {
        CreateFontW(
            -(14.0 * scale).round() as i32,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            FONT_OUTPUT_PRECISION(OUT_TT_ONLY_PRECIS.0),
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            PCWSTR(family.as_ptr()),
        )
    };
    let brush = unsafe { CreateSolidBrush(COLORREF(FIELD)) };
    let state = Box::new(SearchState {
        owner,
        edit: HWND::default(),
        font,
        brush,
    });
    let pointer = Box::into_raw(state);

    let host = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            PCWSTR(wide(CLASS_NAME).as_ptr()),
            PCWSTR::null(),
            WS_POPUP,
            rect.left,
            rect.top,
            (rect.right - rect.left).max(40),
            (rect.bottom - rect.top).max(20),
            None,
            None,
            Some(instance),
            Some(pointer.cast()),
        )
    };
    let Ok(host) = host else {
        unsafe { drop(Box::from_raw(pointer)) };
        return None;
    };
    unsafe {
        SetWindowLongPtrW(host, GWLP_USERDATA, pointer as isize);
    }

    let edit = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("EDIT"),
            PCWSTR::null(),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE((ES_LEFT | ES_AUTOHSCROLL) as u32),
            0,
            0,
            (rect.right - rect.left).max(40),
            (rect.bottom - rect.top).max(20),
            Some(host),
            None,
            Some(instance),
            None,
        )
    };
    let Ok(edit) = edit else {
        unsafe {
            let _ = DestroyWindow(host);
            drop(Box::from_raw(pointer));
        }
        return None;
    };
    let text = wide(initial);
    let cue = wide("搜索");
    unsafe {
        (*pointer).edit = edit;
        SendMessageW(
            edit,
            WM_SETFONT,
            Some(WPARAM(font.0 as usize)),
            Some(LPARAM(1)),
        );
        fill_text(edit, &text);
        SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        SendMessageW(edit, EM_SETMARGINS, Some(WPARAM(0)), Some(LPARAM(4)));
        SendMessageW(
            edit,
            EM_SETCUEBANNER,
            Some(WPARAM(1)),
            Some(LPARAM(cue.as_ptr() as isize)),
        );
        let _ = ShowWindow(host, SW_SHOW);
        let _ = SetForegroundWindow(host);
        let _ = SetFocus(Some(edit));
    }
    Some(InlineSearch {
        host,
        edit,
        state: pointer,
    })
}

fn fill_text(edit: HWND, text: &[u16]) {
    unsafe {
        SendMessageW(
            edit,
            0x000C, // WM_SETTEXT
            None,
            Some(LPARAM(text.as_ptr() as isize)),
        );
    }
}

/// Destroys the editor and releases its GDI objects.
pub fn close(search: InlineSearch) {
    unsafe {
        let _ = DestroyWindow(search.host);
        let state: &SearchState = &*search.state;
        let _ = DeleteObject(HGDIOBJ(state.font.0));
        let _ = DeleteObject(HGDIOBJ(state.brush.0));
        drop(Box::from_raw(search.state));
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe extern "system" fn search_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SearchState;
    if pointer.is_null() {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    let state = unsafe { &*pointer };
    match message {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut paint = windows::Win32::Graphics::Gdi::PAINTSTRUCT::default();
            let hdc = unsafe { windows::Win32::Graphics::Gdi::BeginPaint(hwnd, &mut paint) };
            let mut rect = RECT::default();
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rect);
                FillRect(hdc, &rect, state.brush);
                let _ = windows::Win32::Graphics::Gdi::EndPaint(hwnd, &paint);
            }
            LRESULT(0)
        }
        WM_CTLCOLOREDIT => {
            let hdc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut core::ffi::c_void);
            unsafe {
                SetBkColor(hdc, COLORREF(FIELD));
                SetTextColor(hdc, COLORREF(TEXT));
            }
            LRESULT(state.brush.0 as isize)
        }
        WM_COMMAND => {
            if (wparam.0 >> 16) as u32 == EN_CHANGE {
                unsafe {
                    let _ = PostMessageW(Some(state.owner), CHANGED_MESSAGE, WPARAM(0), LPARAM(0));
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => LRESULT(0),
        // Child creation notifications crash `DefWindowProcW` when the popup
        // is owned by a WorkerW surface; they carry nothing we need.
        0x0210 => LRESULT(0), // WM_PARENTNOTIFY
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

fn ensure_class() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static REGISTERED: AtomicBool = AtomicBool::new(false);
    if REGISTERED.load(Ordering::Relaxed) {
        return;
    }
    let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }
        .map(|module| HINSTANCE(module.0))
        .unwrap_or_default();
    let class = WNDCLASSW {
        lpfnWndProc: Some(search_proc),
        hInstance: instance,
        lpszClassName: PCWSTR(wide(CLASS_NAME).as_ptr()),
        ..Default::default()
    };
    // SAFETY: registering our own class name is safe to attempt once.
    unsafe {
        let _ = RegisterClassW(&class);
    }
    REGISTERED.store(true, Ordering::Relaxed);
}
