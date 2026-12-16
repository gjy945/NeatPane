//! 快捷键录制：在 Slint UI 线程安装低级键盘钩子。
//!
//! 与旧 Web 设置页行为一致：
//! - 修饰键单独按下不结束录制；
//! - 只接受设置页支持的按键（字母 / 数字 / F1-F12 / 空格 / 回车 / Tab / Esc / 符号）；
//! - 无法识别的按键被忽略，录制继续；
//! - Esc 也是合法按键（与 Web 版一致，不用于取消）。

use std::cell::RefCell;

use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, KBDLLHOOKSTRUCT, SetWindowsHookExW, UnhookWindowsHookEx, HC_ACTION,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_SYSKEYDOWN,
};

const MOD_CTRL: u32 = 0x0002;
const MOD_ALT: u32 = 0x0001;
const MOD_SHIFT: u32 = 0x0004;
const MOD_WIN: u32 = 0x0008;

pub(super) enum CaptureOutcome {
    Key { modifiers: u32, virtual_key: u32 },
}

type CaptureCallback = Box<dyn Fn(CaptureOutcome)>;

thread_local! {
    static STATE: RefCell<CaptureState> = RefCell::new(CaptureState::default());
}

#[derive(Default)]
struct CaptureState {
    hook: isize,
    callback: Option<CaptureCallback>,
}

/// 开始录制；若已有录制在进行则先取消旧的。
pub(super) fn install(callback: CaptureCallback) -> bool {
    uninstall();
    let module = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
    let hook = unsafe {
        SetWindowsHookExW(
            WH_KEYBOARD_LL,
            Some(keyboard_hook_proc),
            Some(HINSTANCE(module.0)),
            0,
        )
    };
    let Ok(hook) = hook else {
        return false;
    };
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        state.hook = hook.0 as isize;
        state.callback = Some(callback);
    });
    true
}

/// 结束录制（窗口关闭时调用）。
pub(super) fn uninstall() {
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        if state.hook != 0 {
            unsafe {
                let _ = UnhookWindowsHookEx(windows::Win32::UI::WindowsAndMessaging::HHOOK(
                    state.hook as *mut std::ffi::c_void,
                ));
            }
            state.hook = 0;
        }
        state.callback = None;
    });
}

fn is_modifier(vk: u32) -> bool {
    matches!(vk, 0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

fn key_to_vk(vk: u32) -> Option<u32> {
    const SYMBOLS: &[u32] = &[192, 189, 187, 219, 221, 186, 222, 188, 190, 191];
    let supported = (0x41..=0x5A).contains(&vk)
        || (0x30..=0x39).contains(&vk)
        || (0x70..=0x87).contains(&vk)
        || matches!(vk, 0x20 | 0x0D | 0x09 | 0x1B)
        || SYMBOLS.contains(&vk);
    supported.then_some(vk)
}

fn current_modifiers() -> u32 {
    let down = |vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY| unsafe {
        (GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000) != 0
    };
    let mut modifiers = 0;
    if down(VK_CONTROL) {
        modifiers |= MOD_CTRL;
    }
    if down(VK_MENU) {
        modifiers |= MOD_ALT;
    }
    if down(VK_SHIFT) {
        modifiers |= MOD_SHIFT;
    }
    if down(VK_LWIN) || down(VK_RWIN) {
        modifiers |= MOD_WIN;
    }
    modifiers
}

unsafe extern "system" fn keyboard_hook_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code == HC_ACTION as i32
        && (wparam.0 as u32 == WM_KEYDOWN || wparam.0 as u32 == WM_SYSKEYDOWN)
    {
        let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let vk = info.vkCode;
        if !is_modifier(vk) {
            if let Some(virtual_key) = key_to_vk(vk) {
                let modifiers = current_modifiers();
                let callback = STATE.with(|state| state.borrow_mut().callback.take());
                uninstall();
                if let Some(callback) = callback {
                    callback(CaptureOutcome::Key {
                        modifiers,
                        virtual_key,
                    });
                }
                // 吞掉该按键，避免触发其他界面行为。
                return LRESULT(1);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}
