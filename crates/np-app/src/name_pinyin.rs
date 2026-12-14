//! Port of the legacy `src/name_pinyin.h`.

use crate::pinyin_full_table::pinyin_full_syllable_for_codepoint;

pub fn is_ascii_letter_or_digit(ch: u16) -> bool {
    let ch = ch as u32;
    (b'A' as u32..=b'Z' as u32).contains(&ch)
        || (b'a' as u32..=b'z' as u32).contains(&ch)
        || (b'0' as u32..=b'9' as u32).contains(&ch)
}

pub fn to_ascii_search_char(ch: u16) -> u8 {
    let ch = ch as u32;
    if (b'a' as u32..=b'z' as u32).contains(&ch) {
        (ch - b'a' as u32 + b'A' as u32) as u8
    } else {
        ch as u8
    }
}

pub fn is_latin_umlaut(ch: u16) -> bool {
    matches!(
        ch as u32,
        0x00FC | 0x01D6 | 0x01D8 | 0x01DA | 0x01DC | 0x00DC | 0x01D5 | 0x01D7 | 0x01D9 | 0x01DB
    )
}

/// Builds the full-pinyin sort/search key for a UTF-16 name.
pub fn build_name_pinyin_full_key(name: &[u16]) -> String {
    let mut result = String::with_capacity(name.len() * 4);
    for &ch in name {
        let syllable = pinyin_full_syllable_for_codepoint(ch as u32);
        if !syllable.is_empty() {
            result.push_str(syllable);
        } else if is_ascii_letter_or_digit(ch) {
            result.push(to_ascii_search_char(ch) as char);
        } else if is_latin_umlaut(ch) {
            result.push('V');
        }
    }
    result
}

/// Builds the pinyin initial key for a UTF-16 name.
pub fn build_name_pinyin_initial_key(name: &[u16]) -> String {
    let mut result = String::with_capacity(name.len());
    for &ch in name {
        let syllable = pinyin_full_syllable_for_codepoint(ch as u32);
        if !syllable.is_empty() {
            if let Some(first) = syllable.chars().next() {
                result.push(first);
            }
        } else if is_ascii_letter_or_digit(ch) {
            result.push(to_ascii_search_char(ch) as char);
        } else if is_latin_umlaut(ch) {
            result.push('V');
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn pinyin_keys_for_mixed_names() {
        let name = wide("中国abc-ü");
        assert_eq!(build_name_pinyin_full_key(&name), "ZHONGGUOABCV");
        assert_eq!(build_name_pinyin_initial_key(&name), "ZGABCV");
    }

    #[test]
    fn ascii_helpers() {
        assert!(is_ascii_letter_or_digit(b'9' as u16));
        assert!(!is_ascii_letter_or_digit(b'-' as u16));
        assert_eq!(to_ascii_search_char(b'z' as u16), b'Z');
        assert_eq!(to_ascii_search_char(b'7' as u16), b'7');
        assert!(is_latin_umlaut(0x00FC));
        assert!(is_latin_umlaut(0x01DB));
        assert!(!is_latin_umlaut(0x00E9));
    }
}
