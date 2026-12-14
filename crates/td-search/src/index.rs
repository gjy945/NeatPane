//! Ranked quick-navigation search over desktop items and applications.

use crate::apps::AppEntry;

/// Where a search result came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchKind {
    /// Start-menu application shortcut.
    App,
    /// Desktop file.
    File,
    /// Desktop folder.
    Folder,
    /// Desktop shortcut.
    Shortcut,
    /// Result returned by Everything.
    Everything,
    /// Anything else.
    Other,
}

impl SearchKind {
    /// Short label used by the quick-navigation UI.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::App => "应用 / App",
            Self::File => "文件 / File",
            Self::Folder => "文件夹 / Folder",
            Self::Shortcut => "快捷方式 / Shortcut",
            Self::Everything => "Everything",
            Self::Other => "其他 / Other",
        }
    }
}

/// One searchable item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchEntry {
    /// Display title.
    pub title: String,
    /// Launch or reveal path.
    pub path: String,
    /// Result category.
    pub kind: SearchKind,
}

/// A ranked result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    /// Matched entry.
    pub entry: SearchEntry,
    /// Higher is better.
    pub score: i32,
}

/// Searchable entries in a stable order.
#[derive(Debug, Clone, Default)]
pub struct SearchIndex {
    entries: Vec<SearchEntry>,
}

impl SearchIndex {
    /// Builds an index from entries.
    #[must_use]
    pub fn new(entries: Vec<SearchEntry>) -> Self {
        Self { entries }
    }

    /// Builds entries from discovered applications.
    #[must_use]
    pub fn from_apps(apps: &[AppEntry]) -> Self {
        Self::new(
            apps.iter()
                .map(|app| SearchEntry {
                    title: app.name.clone(),
                    path: app.target.to_string_lossy().into_owned(),
                    kind: SearchKind::App,
                })
                .collect(),
        )
    }

    /// Adds one entry.
    pub fn push(&mut self, entry: SearchEntry) {
        self.entries.push(entry);
    }

    /// Number of entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns whether the index is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns the best matches for `query`, at most `limit`.
    ///
    /// Matching is case-insensitive. Ranking prefers exact titles, then prefix,
    /// word-boundary, substring, fuzzy subsequence and finally path matches.
    #[must_use]
    pub fn search(&self, query: &str, limit: usize) -> Vec<SearchHit> {
        let query = query.trim().to_lowercase();
        if query.is_empty() || limit == 0 {
            return Vec::new();
        }

        let mut hits: Vec<SearchHit> = self
            .entries
            .iter()
            .filter_map(|entry| {
                score(&query, entry).map(|score| SearchHit {
                    entry: entry.clone(),
                    score,
                })
            })
            .collect();
        hits.sort_by(|left, right| {
            right
                .score
                .cmp(&left.score)
                .then_with(|| {
                    left.entry
                        .title
                        .to_lowercase()
                        .cmp(&right.entry.title.to_lowercase())
                })
                .then_with(|| left.entry.path.cmp(&right.entry.path))
        });
        hits.truncate(limit);
        hits
    }
}

fn score(query: &str, entry: &SearchEntry) -> Option<i32> {
    let title = entry.title.to_lowercase();
    if title == query {
        return Some(10_000);
    }
    if title.starts_with(query) {
        return Some(9_000 - title.len() as i32);
    }
    if word_boundary_match(&title, query) {
        return Some(8_000 - title.len() as i32);
    }
    if let Some(position) = title.find(query) {
        return Some(7_000 - position as i32 * 10 - title.len() as i32);
    }
    if let Some(gaps) = subsequence_gaps(&title, query) {
        return Some(5_000 - gaps as i32 * 20 - title.len() as i32);
    }
    let path = entry.path.to_lowercase();
    if path.contains(query) {
        return Some(3_000 - path.len().min(2_000) as i32);
    }
    None
}

fn word_boundary_match(title: &str, query: &str) -> bool {
    title
        .split(|character: char| !character.is_alphanumeric())
        .any(|word| word.starts_with(query))
}

/// Returns the number of skipped characters when `query` is a subsequence.
fn subsequence_gaps(title: &str, query: &str) -> Option<usize> {
    let mut haystack = title.chars().enumerate();
    let mut last = 0usize;
    let mut matched = 0usize;
    for needle in query.chars() {
        let mut found = None;
        for (index, candidate) in haystack.by_ref() {
            if candidate == needle {
                found = Some(index);
                break;
            }
        }
        let index = found?;
        matched += 1;
        last = index;
    }
    (matched == query.chars().count()).then(|| last.saturating_sub(matched - 1))
}

#[cfg(test)]
mod tests {
    use super::{SearchEntry, SearchIndex, SearchKind};

    fn entry(title: &str, path: &str) -> SearchEntry {
        SearchEntry {
            title: title.into(),
            path: path.into(),
            kind: SearchKind::App,
        }
    }

    fn index() -> SearchIndex {
        SearchIndex::new(vec![
            entry("Chrome", "C:/Start/Chrome.lnk"),
            entry("Chromium", "C:/Start/Chromium.lnk"),
            entry("Visual Studio Code", "C:/Start/Code.lnk"),
            entry("Calculator", "C:/Start/calc.lnk"),
            entry("Notes", "C:/Users/me/Desktop/notes.txt"),
        ])
    }

    #[test]
    fn ranks_exact_then_prefix_then_substring() {
        let hits = index().search("chrom", 10);
        let titles: Vec<&str> = hits.iter().map(|hit| hit.entry.title.as_str()).collect();
        assert_eq!(titles, ["Chrome", "Chromium"]);
        assert!(hits[0].score > hits[1].score);

        let exact = index().search("chrome", 10);
        assert_eq!(exact.len(), 1);
        assert_eq!(exact[0].entry.title, "Chrome");
    }

    #[test]
    fn matches_word_starts_case_insensitively() {
        let hits = index().search("code", 10);
        assert_eq!(
            hits.first().map(|hit| hit.entry.title.as_str()),
            Some("Visual Studio Code")
        );
    }

    #[test]
    fn falls_back_to_fuzzy_and_path_matches() {
        assert!(!index().search("clcltr", 10).is_empty());
        let hits = index().search("desktop", 10);
        assert_eq!(
            hits.first().map(|hit| hit.entry.title.as_str()),
            Some("Notes")
        );
    }

    #[test]
    fn empty_queries_and_zero_limits_return_nothing() {
        assert!(index().search("  ", 10).is_empty());
        assert!(index().search("chrome", 0).is_empty());
        assert!(index().search("zzzz", 10).is_empty());
    }

    #[test]
    fn limit_truncates_results() {
        assert_eq!(index().search("c", 2).len(), 2);
    }
}
