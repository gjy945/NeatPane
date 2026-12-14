//! In-place rename editor, ported from the legacy `app_rename_editor.cpp`.
//!
//! The legacy editor is not a modal dialog: it floats a native `EDIT`
//! popup directly over the item's label, uses the item label font, selects
//! the file stem (leaving the extension out) and commits on `Enter` or on
//! focus loss. `Esc` cancels. The desktop session keeps receiving input and
//! is told the result through [`COMMITTED_MESSAGE`].

use std::cell::RefCell;
use std::mem::size_of;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, DeleteObject, GetMonitorInfoW, MonitorFromRect, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, FF_DONTCARE, FONT_OUTPUT_PRECISION, HFONT,
    HGDIOBJ, MONITORINFO, MONITOR_DEFAULTTONEAREST, OUT_DEFAULT_PRECIS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetWindowTextLengthW, GetWindowTextW, PostMessageW,
    SendMessageW, SetForegroundWindow, SetWindowPos, ES_AUTOHSCROLL, ES_AUTOVSCROLL, ES_CENTER,
    ES_MULTILINE, ES_WANTRETURN, HWND_TOPMOST, SWP_SHOWWINDOW, WINDOW_STYLE, WM_APP, WM_KEYDOWN,
    WM_KILLFOCUS, WM_SETFONT, WS_EX_CLIENTEDGE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    WS_VISIBLE,
};

const SUBCLASS_ID: usize = 1;
/// `EM_SETSEL` from the edit-control message set.
const EM_SETSEL: u32 = 0x00B1;
/// `EM_SETMARGINS` from the edit-control message set.
const EM_SETMARGINS: u32 = 0x00D3;
const EC_LEFTMARGIN_VALUE: usize = 0x0001;
const EC_RIGHTMARGIN_VALUE: usize = 0x0002;
const VK_RETURN: usize = 0x0D;
const VK_ESCAPE: usize = 0x1B;

/// Posted to the owner window when the editor commits or cancels.
pub const COMMITTED_MESSAGE: u32 = WM_APP + 11;

struct Editor {
    owner: HWND,
    edit: HWND,
    font: HFONT,
}

thread_local! {
    static EDITOR: RefCell<Option<Editor>> = const { RefCell::new(None) };
    static RESULT: RefCell<Option<(bool, String)>> = const { RefCell::new(None) };
}

/// True while an in-place rename field is open.
#[must_use]
pub fn is_active() -> bool {
    EDITOR.with(|slot| slot.borrow().is_some())
}

/// Opens the editor over `label_rect` (screen pixels).
///
/// `scale` is the monitor DPI factor and `font_size` the label size in DIPs.
/// Returns the edit window handle, or `None` when the control cannot be
/// created.
#[must_use]
pub fn begin(
    owner: HWND,
    text: &str,
    label_rect: RECT,
    scale: f32,
    font_size: f32,
    is_directory: bool,
) -> Option<HWND> {
    let mut rect = label_rect;
    rect.left -= 2;
    rect.top -= 2;
    rect.right += 2;
    rect.bottom += 2;
    let style = WINDOW_STYLE((ES_MULTILINE | ES_CENTER | ES_AUTOVSCROLL | ES_WANTRETURN) as u32);
    create(owner, text, rect, scale, font_size, style, is_directory)
}

/// Opens the dock variant of the editor, placed next to the dock entry.
///
/// Mirrors `BeginDockAnchoredRename`: a 180 × 30 DIP field beside the entry,
/// clamped to the monitor work area. The legacy bottom dock is the default
/// until the dock position preference is ported.
#[must_use]
pub fn begin_dock(
    owner: HWND,
    text: &str,
    anchor: RECT,
    scale: f32,
    font_size: f32,
    is_directory: bool,
) -> Option<HWND> {
    let px = |value: i32| (value as f32 * scale).round() as i32;
    let width = px(180).max(px(150));
    let height = px(30).max(px(26));
    let gap = px(6).max(3);
    let margin = px(5).max(3);

    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is a valid MONITORINFO with its size set.
    let monitor = unsafe { MonitorFromRect(&anchor, MONITOR_DEFAULTTONEAREST) };
    let work = unsafe { GetMonitorInfoW(monitor, &mut info) }
        .as_bool()
        .then_some(info.rcWork);

    let mut rect = RECT {
        left: (anchor.left + anchor.right) / 2 - width / 2,
        top: anchor.top - gap - height,
        right: 0,
        bottom: 0,
    };
    rect.right = rect.left + width;
    rect.bottom = rect.top + height;
    if let Some(work) = work {
        let available_width = (work.right - work.left - margin * 2).max(1);
        let available_height = (work.bottom - work.top - margin * 2).max(1);
        let width = width.clamp(1, available_width);
        let height = height.clamp(1, available_height);
        let minimum_left = work.left + margin;
        let maximum_left = (work.right - margin - width).max(minimum_left);
        let minimum_top = work.top + margin;
        let maximum_top = (work.bottom - margin - height).max(minimum_top);
        rect.left = rect.left.clamp(minimum_left, maximum_left);
        rect.top = rect.top.clamp(minimum_top, maximum_top);
        rect.right = rect.left + width;
        rect.bottom = rect.top + height;
    }
    let style = WINDOW_STYLE((ES_CENTER | ES_AUTOHSCROLL) as u32);
    create(owner, text, rect, scale, font_size, style, is_directory)
}

#[allow(clippy::too_many_arguments)]
fn create(
    owner: HWND,
    text: &str,
    rect: RECT,
    scale: f32,
    font_size: f32,
    style: WINDOW_STYLE,
    is_directory: bool,
) -> Option<HWND> {
    if is_active() {
        return None;
    }
    let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }
        .map(|module| HINSTANCE(module.0))
        .unwrap_or_default();

    let family: Vec<u16> = "Segoe UI".encode_utf16().chain([0]).collect();
    let height = -((font_size * scale).round() as i32).max(1);
    // SAFETY: the family string is NUL-terminated and lives through the call.
    let font = unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            FONT_OUTPUT_PRECISION(OUT_DEFAULT_PRECIS.0),
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            PCWSTR(family.as_ptr()),
        )
    };
    let title = wide(text);
    let margin = (6.0 * scale).round().max(1.0) as isize;

    // SAFETY: every string outlives the calls that read it; the window is
    // created and owned on this thread.
    let edit = unsafe {
        CreateWindowExW(
            WS_EX_CLIENTEDGE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            w!("EDIT"),
            PCWSTR(title.as_ptr()),
            style | WS_POPUP | WS_VISIBLE,
            rect.left,
            rect.top,
            (rect.right - rect.left).max(24),
            (rect.bottom - rect.top).max(16),
            Some(owner),
            None,
            Some(instance),
            None,
        )
    };
    let Ok(edit) = edit else {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(font.0));
        }
        return None;
    };

    unsafe {
        SendMessageW(
            edit,
            WM_SETFONT,
            Some(WPARAM(font.0 as usize)),
            Some(LPARAM(1)),
        );
        SendMessageW(
            edit,
            EM_SETMARGINS,
            Some(WPARAM(EC_LEFTMARGIN_VALUE | EC_RIGHTMARGIN_VALUE)),
            Some(LPARAM(margin | (margin << 16))),
        );
        let _ = SetWindowSubclass(edit, Some(rename_proc), SUBCLASS_ID, 0);
        let _ = SetWindowPos(
            edit,
            Some(HWND_TOPMOST),
            rect.left,
            rect.top,
            (rect.right - rect.left).max(24),
            (rect.bottom - rect.top).max(16),
            SWP_SHOWWINDOW,
        );
        SendMessageW(
            edit,
            EM_SETSEL,
            Some(WPARAM(0)),
            Some(LPARAM(selection_end(text, is_directory) as isize)),
        );
        let _ = SetForegroundWindow(edit);
        let _ = SetFocus(Some(edit));
    }

    EDITOR.with(|slot| *slot.borrow_mut() = Some(Editor { owner, edit, font }));
    Some(edit)
}

/// Reads the committed text and clears the pending result.
///
/// The boolean is `true` when the user cancelled.
#[must_use]
pub fn take_commit() -> Option<(bool, String)> {
    RESULT.with(|slot| slot.borrow_mut().take())
}

/// Closes an open editor without committing (used when surfaces rebuild).
pub fn close() {
    let editor = EDITOR.with(|slot| slot.borrow_mut().take());
    if let Some(editor) = editor {
        unsafe {
            let _ = RemoveWindowSubclass(editor.edit, Some(rename_proc), SUBCLASS_ID);
            let _ = DestroyWindow(editor.edit);
            let _ = DeleteObject(HGDIOBJ(editor.font.0));
        }
    }
    RESULT.with(|slot| *slot.borrow_mut() = None);
}

/// The legacy selection rule: everything except the extension for files,
/// everything for folders.
fn selection_end(name: &str, is_directory: bool) -> i32 {
    if is_directory || name.is_empty() {
        return -1;
    }
    let units: Vec<u16> = name.encode_utf16().collect();
    let Some(dot) = units.iter().rposition(|unit| *unit == u16::from(b'.')) else {
        return -1;
    };
    if dot == 0 || dot + 1 >= units.len() {
        return -1;
    }
    dot as i32
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn read_text(edit: HWND) -> String {
    unsafe {
        let length = GetWindowTextLengthW(edit);
        if length <= 0 {
            return String::new();
        }
        let mut buffer = vec![0u16; length as usize + 1];
        let written = GetWindowTextW(edit, &mut buffer);
        String::from_utf16_lossy(&buffer[..written.max(0) as usize])
    }
}

fn commit(hwnd: HWND, cancel: bool) {
    let editor = EDITOR.with(|slot| slot.borrow_mut().take());
    let Some(editor) = editor else {
        return;
    };
    if editor.edit != hwnd {
        EDITOR.with(|slot| *slot.borrow_mut() = Some(editor));
        return;
    }
    let text = if cancel {
        String::new()
    } else {
        read_text(editor.edit)
    };
    unsafe {
        let _ = RemoveWindowSubclass(editor.edit, Some(rename_proc), SUBCLASS_ID);
        let _ = DestroyWindow(editor.edit);
        let _ = DeleteObject(HGDIOBJ(editor.font.0));
    }
    RESULT.with(|slot| *slot.borrow_mut() = Some((cancel, text)));
    unsafe {
        let _ = PostMessageW(Some(editor.owner), COMMITTED_MESSAGE, WPARAM(0), LPARAM(0));
    }
}

unsafe extern "system" fn rename_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _subclass_id: usize,
    _ref_data: usize,
) -> LRESULT {
    match message {
        WM_KEYDOWN => {
            let key = wparam.0 & 0xFFFF;
            if key == VK_RETURN {
                commit(hwnd, false);
                return LRESULT(0);
            }
            if key == VK_ESCAPE {
                commit(hwnd, true);
                return LRESULT(0);
            }
        }
        WM_KILLFOCUS => {
            commit(hwnd, false);
            return LRESULT(0);
        }
        _ => {}
    }
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::selection_end;

    #[test]
    fn files_select_the_stem_only() {
        assert_eq!(selection_end("report.txt", false), 6);
        assert_eq!(selection_end("archive.tar.gz", false), 11);
    }

    #[test]
    fn folders_and_edge_cases_select_everything() {
        assert_eq!(selection_end("Folder", true), -1);
        assert_eq!(selection_end(".gitignore", false), -1);
        assert_eq!(selection_end("trailing.", false), -1);
        assert_eq!(selection_end("", false), -1);
    }
}
