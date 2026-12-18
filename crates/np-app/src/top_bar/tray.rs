//! System tray overflow bridge.
//!
//! Opens the real Windows hidden-icons flyout instead of drawing a fake tray:
//! 1. UI Automation finds the "Show hidden icons" button in `Shell_TrayWnd`
//!    (works with the Windows 11 XAML tray and the classic tray alike).
//! 2. Fallback: click the classic `Button` child of `TrayNotifyWnd`.
//! 3. Fallback: toggle the `NotifyIconOverflowWindow` visibility.

use windows::core::BSTR;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern,
    UIA_ButtonControlTypeId, UIA_ControlTypePropertyId, UIA_InvokePatternId,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, FindWindowExW, FindWindowW, SendMessageW, ShowWindow, BM_CLICK, SW_HIDE,
    SW_SHOWNA,
};

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn find_window(class: &str) -> HWND {
    let class = wide_z(class);
    // SAFETY: class name is NUL-terminated.
    unsafe { FindWindowW(windows::core::PCWSTR(class.as_ptr()), None) }.unwrap_or_default()
}

fn find_child(parent: HWND, class: &str) -> HWND {
    let class = wide_z(class);
    // SAFETY: class name is NUL-terminated; parent is a valid window handle.
    unsafe {
        FindWindowExW(
            Some(parent),
            None,
            windows::core::PCWSTR(class.as_ptr()),
            None,
        )
    }
    .unwrap_or_default()
}

fn is_hidden_icons_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.contains("hidden icons")
        || lower.contains("show hidden")
        || name.contains("隐藏")
        || lower.contains("overflow")
}

fn invoke_hidden_icons_uia(shell_tray: HWND) -> bool {
    // SAFETY: standard COM activation on the UI thread.
    let Ok(automation): Result<IUIAutomation, _> =
        (unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) })
    else {
        return false;
    };
    // SAFETY: element lookup on a live window handle.
    let Ok(root): Result<IUIAutomationElement, _> =
        (unsafe { automation.ElementFromHandle(shell_tray) })
    else {
        return false;
    };
    let variant = windows::Win32::System::Variant::VARIANT::from(UIA_ButtonControlTypeId.0);
    // SAFETY: property condition creation on live automation objects.
    let Ok(condition) = (unsafe {
        automation.CreatePropertyCondition(UIA_ControlTypePropertyId, &variant)
    }) else {
        return false;
    };
    // SAFETY: descendant search under the taskbar element.
    let Ok(elements) = (unsafe {
        root.FindAll(
            windows::Win32::UI::Accessibility::TreeScope_Descendants,
            &condition,
        )
    }) else {
        return false;
    };
    let length = unsafe { elements.Length() }.unwrap_or(0);
    let mut fallback: Option<IUIAutomationElement> = None;
    for index in 0..length {
        let Ok(element) = (unsafe { elements.GetElement(index) }) else {
            continue;
        };
        let name = unsafe { element.CurrentName() }
            .map(|value: BSTR| value.to_string())
            .unwrap_or_default();
        if is_hidden_icons_name(&name) {
            if let Ok(pattern) = unsafe {
                element.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
            } {
                if unsafe { pattern.Invoke() }.is_ok() {
                    return true;
                }
            }
        }
        fallback = Some(element);
    }
    // Last resort: Windows 11's rightmost tray button is the overflow chevron.
    if let Some(element) = fallback {
        let rect = unsafe { element.CurrentBoundingRectangle() }.ok();
        if let Some(rect) = rect {
            // Only treat narrow buttons near the right edge as the chevron.
            if rect.right - rect.left <= 56 && rect.bottom - rect.top <= 56 {
                if let Ok(pattern) = unsafe {
                    element.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                } {
                    return unsafe { pattern.Invoke() }.is_ok();
                }
            }
        }
    }
    false
}

unsafe extern "system" fn click_classic_button(child: HWND, lparam: LPARAM) -> windows::core::BOOL {
    let result = &mut *(lparam.0 as *mut bool);
    if *result {
        return false.into();
    }
    let mut class = [0u16; 64];
    // SAFETY: buffer is writable.
    let length = unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetClassNameW(child, &mut class)
    }
    .max(0) as usize;
    let class = String::from_utf16_lossy(&class[..length]);
    if class.eq_ignore_ascii_case("Button") {
        // SAFETY: BM_CLICK on the tray chevron button.
        unsafe {
            SendMessageW(child, BM_CLICK, Some(WPARAM(0)), Some(LPARAM(0)));
        }
        *result = true;
        return false.into();
    }
    true.into()
}

fn click_classic_chevron(tray_notify: HWND) -> bool {
    if tray_notify.0.is_null() {
        return false;
    }
    let mut clicked = false;
    // SAFETY: enumerates child windows of the tray notify window.
    unsafe {
        let _ = EnumChildWindows(
            Some(tray_notify),
            Some(click_classic_button),
            LPARAM((&mut clicked as *mut bool) as isize),
        );
    }
    clicked
}

fn toggle_overflow_window() -> bool {
    let overflow = find_window("NotifyIconOverflowWindow");
    if overflow.0.is_null() {
        return false;
    }
    // SAFETY: plain visibility toggle of the shell's overflow window.
    let visible = unsafe {
        windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(overflow)
    }
    .as_bool();
    unsafe {
        let _ = ShowWindow(overflow, if visible { SW_HIDE } else { SW_SHOWNA });
    }
    true
}

/// Opens (or toggles) the native system tray hidden-icons flyout.
pub fn toggle_native_tray_overflow() -> Result<(), String> {
    let shell_tray = find_window("Shell_TrayWnd");
    if shell_tray.0.is_null() {
        return Err("Shell_TrayWnd not found".to_owned());
    }
    if invoke_hidden_icons_uia(shell_tray) {
        return Ok(());
    }
    let tray_notify = find_child(shell_tray, "TrayNotifyWnd");
    if click_classic_chevron(tray_notify) {
        return Ok(());
    }
    if toggle_overflow_window() {
        return Ok(());
    }
    Err("tray overflow button unavailable".to_owned())
}

/// Opens the Windows network flyout (`ms-availablenetworks:`), falling back to
/// the network settings page.
pub fn open_network_flyout(owner: HWND) {
    let uri = wide_z("ms-availablenetworks:");
    let verb = wide_z("open");
    // SAFETY: ShellExecuteW with NUL-terminated strings.
    let result = unsafe {
        ShellExecuteW(
            Some(owner),
            windows::core::PCWSTR(verb.as_ptr()),
            windows::core::PCWSTR(uri.as_ptr()),
            None,
            None,
            windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        )
    };
    if result.0 as isize <= 32 {
        let fallback = wide_z("ms-settings:network-status");
        unsafe {
            ShellExecuteW(
                Some(owner),
                windows::core::PCWSTR(verb.as_ptr()),
                windows::core::PCWSTR(fallback.as_ptr()),
                None,
                None,
                windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
            );
        }
    }
}
