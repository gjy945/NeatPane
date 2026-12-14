//! Port of the legacy `src/search_match.h/.cpp`.
//!
//! Name search ranking shared by quick navigation and component search.

use crate::name_pinyin::{build_name_pinyin_full_key, build_name_pinyin_initial_key};
use crate::utils::to_upper_invariant;

/// Rank returned when a name does not match the query.
pub const K_NAME_SEARCH_NO_MATCH_RANK: i32 = 9;

fn to_utf16(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}

fn starts_with_bytes(value: &str, prefix: &str) -> bool {
    value.len() >= prefix.len() && &value[..prefix.len()] == prefix
}

/// Returns the byte offset of the extension dot in a file name, mirroring
/// `PathFindExtensionW` for the cases used here (a dot after the last
/// separator, not at the very beginning).
fn extension_offset(name: &str) -> Option<usize> {
    let bytes = name.as_bytes();
    let dot = bytes.iter().rposition(|&b| b == b'.')?;
    if dot == 0 {
        return None;
    }
    if bytes[dot..].iter().any(|&b| b == b'\\' || b == b'/') {
        return None;
    }
    Some(dot)
}

/// Ranks how well `name` matches `query` (0 is best, 9 is no match).
pub fn name_search_match_rank(name: &str, query: &str) -> i32 {
    if query.is_empty() {
        return 0;
    }

    let normalized_query = to_upper_invariant(query);
    let normalized_name = to_upper_invariant(name);
    if normalized_name == normalized_query {
        return 0;
    }

    if let Some(offset) = extension_offset(name) {
        let stem = &name[..offset];
        if !stem.is_empty() && to_upper_invariant(stem) == normalized_query {
            return 0;
        }
    }

    let query_utf16 = to_utf16(query);
    let name_utf16 = to_utf16(name);
    let pinyin_query = build_name_pinyin_full_key(&query_utf16);
    let mut full_pinyin = String::new();
    let mut initials = String::new();
    if !pinyin_query.is_empty() {
        full_pinyin = build_name_pinyin_full_key(&name_utf16);
        if full_pinyin == pinyin_query {
            return 1;
        }

        initials = build_name_pinyin_initial_key(&name_utf16);
        if initials == pinyin_query {
            return 2;
        }

        if starts_with_bytes(&full_pinyin, &pinyin_query) {
            return 3;
        }

        if starts_with_bytes(&initials, &pinyin_query) {
            return 4;
        }
    }

    if normalized_name.starts_with(&normalized_query) {
        return 5;
    }

    if !pinyin_query.is_empty() {
        if full_pinyin.contains(&pinyin_query) {
            return 6;
        }

        if initials.contains(&pinyin_query) {
            return 7;
        }
    }

    if normalized_name.contains(&normalized_query) {
        8
    } else {
        K_NAME_SEARCH_NO_MATCH_RANK
    }
}

/// Returns true when `name` matches `query` at any rank.
pub fn name_matches_query(name: &str, query: &str) -> bool {
    name_search_match_rank(name, query) < K_NAME_SEARCH_NO_MATCH_RANK
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_query_matches_first() {
        assert_eq!(name_search_match_rank("anything", ""), 0);
        assert!(name_matches_query("anything", ""));
    }

    #[test]
    fn exact_and_stem_matches() {
        assert_eq!(name_search_match_rank("Report.txt", "report.txt"), 0);
        assert_eq!(name_search_match_rank("Report.txt", "report"), 0);
        assert_eq!(name_search_match_rank(".gitignore", ".gitignore"), 0);
    }

    #[test]
    fn pinyin_ranks() {
        assert_eq!(name_search_match_rank("中国", "zhongguo"), 1);
        assert_eq!(name_search_match_rank("中国", "zg"), 2);
        assert_eq!(name_search_match_rank("中国", "zhong"), 3);
        assert_eq!(name_search_match_rank("中国", "z"), 3);
        assert_eq!(name_search_match_rank("中国银行", "zg"), 4);
    }

    #[test]
    fn substring_and_prefix_ranks() {
        assert_eq!(name_search_match_rank("abcdef", "abc"), 3);
        assert_eq!(name_search_match_rank("-abc", "-"), 5);
        assert_eq!(name_search_match_rank("a-b", "-"), 8);
        assert_eq!(name_search_match_rank("xxabcxx", "abc"), 6);
        assert_eq!(name_search_match_rank("abcdef", "zzz"), 9);
        assert!(!name_matches_query("abcdef", "zzz"));
    }
}
