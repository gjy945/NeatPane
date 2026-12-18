//! Foreground keyboard layout / input-language indicator.

use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayout;
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImeSample {
    /// Short label rendered in the bar (e.g. `中`, `EN`, `あ`).
    pub label: String,
}

/// Maps a Windows LANGID (low 10 bits = primary language) to a compact label.
pub fn label_for_lang_id(lang_id: u16) -> String {
    let primary = lang_id & 0x3ff;
    match primary {
        0x04 => "中".to_owned(),
        0x11 => "あ".to_owned(),
        0x12 => "한".to_owned(),
        0x09 => "EN".to_owned(),
        0x07 => "DE".to_owned(),
        0x0c => "FR".to_owned(),
        0x0a => "ES".to_owned(),
        0x16 => "PT".to_owned(),
        0x13 => "NL".to_owned(),
        0x10 => "IT".to_owned(),
        0x19 => "RU".to_owned(),
        0x01 => "AR".to_owned(),
        0x05 => "CS".to_owned(),
        0x15 => "PL".to_owned(),
        0x1f => "TR".to_owned(),
        0x22 => "UK".to_owned(),
        _ => format!("{primary:02X}"),
    }
}

pub struct ImeSampler;

impl ImeSampler {
    pub fn new() -> Self {
        Self
    }

    pub fn sample(&mut self) -> Result<ImeSample, String> {
        // SAFETY: plain foreground/thread/layout queries; zero means current thread.
        let thread_id = unsafe {
            let foreground = GetForegroundWindow();
            if foreground.0.is_null() {
                0
            } else {
                GetWindowThreadProcessId(foreground, None)
            }
        };
        // SAFETY: GetKeyboardLayout accepts 0 for the calling thread.
        let hkl = unsafe { GetKeyboardLayout(thread_id) };
        let lang_id = (hkl.0 as usize & 0xffff) as u16;
        if lang_id == 0 {
            return Err("no active keyboard layout".to_owned());
        }
        Ok(ImeSample {
            label: label_for_lang_id(lang_id),
        })
    }
}

impl Default for ImeSampler {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_language_ids_map_to_compact_labels() {
        assert_eq!(label_for_lang_id(0x0804), "中");
        assert_eq!(label_for_lang_id(0x0409), "EN");
        assert_eq!(label_for_lang_id(0x0411), "あ");
        assert_eq!(label_for_lang_id(0x0412), "한");
        assert_eq!(label_for_lang_id(0x0407), "DE");
    }
}
