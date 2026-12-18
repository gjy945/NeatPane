//! Pure model for the custom Win-key launcher and search panel.
//!
//! Keeps target identity, pinned/frequent persistence, time-decayed usage
//! ranking and result assembly free of Win32 dependencies so the rules can be
//! unit tested directly.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::{json, Value};

use crate::search_match::{name_search_match_rank, K_NAME_SEARCH_NO_MATCH_RANK};
use crate::utils::to_upper_invariant;

/// Maximum number of entries in the launcher home grid.
pub const LAUNCHER_MAX_ITEMS: usize = 12;
/// Half-life for the exponential usage frequency decay.
pub const LAUNCHER_HALF_LIFE_DAYS: f64 = 21.0;
const MS_PER_DAY: f64 = 86_400_000.0;

/// Serializable description of a launch target.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum LauncherTarget {
    /// Member of the desktop model, resolved by its layout key.
    DesktopItem { layout_key: String },
    /// File-system path (folder entry, Everything result, search capsule app).
    Path { path: String },
    /// `shell:AppsFolder` application identified by its parsing name.
    App { parsing_name: String },
    /// Built-in NeatPane command.
    Tool { command: String },
}

impl LauncherTarget {
    /// Stable identity used for pinned/hidden/frequency bookkeeping.
    #[must_use]
    pub fn key(&self) -> String {
        match self {
            Self::DesktopItem { layout_key } => path_like_key(layout_key),
            Self::Path { path } => path_like_key(path),
            Self::App { parsing_name } => {
                format!("app:{}", to_upper_invariant(parsing_name.trim()))
            }
            Self::Tool { command } => format!("tool:{}", command.trim().to_ascii_lowercase()),
        }
    }

    /// Full target text shown on demand (right-click detail).
    #[must_use]
    pub fn detail(&self) -> String {
        match self {
            Self::DesktopItem { layout_key } | Self::Path { path: layout_key } => {
                layout_key.clone()
            }
            Self::App { parsing_name } => parsing_name.clone(),
            Self::Tool { command } => command.clone(),
        }
    }
}

fn path_like_key(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    format!("path:{}", to_upper_invariant(trimmed))
}

/// Broad category shown as a small chip on launcher/search rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LauncherKind {
    #[default]
    App,
    Collection,
    Tool,
    File,
    Desktop,
}

impl LauncherKind {
    #[must_use]
    pub const fn l10n_key(self) -> &'static str {
        match self {
            Self::App => "app.launcher.type_app",
            Self::Collection => "app.launcher.type_collection",
            Self::Tool => "app.launcher.type_tool",
            Self::File => "app.launcher.type_file",
            Self::Desktop => "app.launcher.type_desktop",
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Collection => "collection",
            Self::Tool => "tool",
            Self::File => "file",
            Self::Desktop => "desktop",
        }
    }

    #[must_use]
    pub fn parse(text: &str) -> Self {
        match text {
            "collection" => Self::Collection,
            "tool" => Self::Tool,
            "file" => Self::File,
            "desktop" => Self::Desktop,
            _ => Self::App,
        }
    }

    const fn search_order(self) -> u8 {
        match self {
            Self::App => 0,
            Self::Collection => 1,
            Self::Tool => 2,
            Self::File => 3,
            Self::Desktop => 4,
        }
    }
}

/// One launcher or search result entry.
#[derive(Clone, Debug)]
pub struct LauncherEntry {
    pub key: String,
    pub name: String,
    pub kind: LauncherKind,
    pub target: LauncherTarget,
    /// Full path / parsing name; only surfaced on demand.
    pub detail: String,
    pub pinned: bool,
    /// Filled from frequency or cold-start fallback (can be hidden).
    pub dynamic: bool,
}

impl LauncherEntry {
    #[must_use]
    pub fn new(name: &str, kind: LauncherKind, target: LauncherTarget, detail: &str) -> Self {
        let key = target.key();
        let detail = if detail.trim().is_empty() {
            target.detail()
        } else {
            detail.trim().to_owned()
        };
        Self {
            key,
            name: name.trim().to_owned(),
            kind,
            target,
            detail,
            pinned: false,
            dynamic: false,
        }
    }

    /// Applies a caller-supplied dedupe key (for example a resolved `.lnk`
    /// target path) while keeping the launch target intact.
    #[must_use]
    pub fn with_key(mut self, key: String) -> Self {
        if !key.is_empty() {
            self.key = key;
        }
        self
    }
}

/// Persisted pinned entry (target plus display-name snapshot for missing items).
#[derive(Clone, Debug)]
pub struct PinnedItem {
    /// Dedupe key captured from the live entry (resolved `.lnk` target etc.).
    pub key: String,
    pub target: LauncherTarget,
    pub name: String,
    pub kind: LauncherKind,
}

/// One usage record; `score` is updated with an exponential decay on launch.
#[derive(Clone, Debug)]
pub struct UsageRecord {
    pub count: u32,
    pub score: f64,
    pub last_ms: u64,
    pub target: Option<LauncherTarget>,
    pub name: String,
    pub kind: LauncherKind,
}

impl Default for UsageRecord {
    fn default() -> Self {
        Self {
            count: 0,
            score: 0.0,
            last_ms: 0,
            target: None,
            name: String::new(),
            kind: LauncherKind::App,
        }
    }
}

/// Persistent launcher data stored in `NeatPane.launcher.json`.
#[derive(Clone, Debug, Default)]
pub struct LauncherStore {
    pub pinned: Vec<PinnedItem>,
    pub hidden: Vec<String>,
    pub usage: HashMap<String, UsageRecord>,
}

impl LauncherStore {
    /// Loads the store; a missing or malformed file yields an empty store.
    #[must_use]
    pub fn load(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            return Self::default();
        };
        let mut store = Self::default();
        if let Some(items) = value.get("pinned").and_then(Value::as_array) {
            for item in items {
                let Some(target) = item.get("target").and_then(parse_target) else {
                    continue;
                };
                let name = item
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let kind = item
                    .get("kind")
                    .and_then(Value::as_str)
                    .map(LauncherKind::parse)
                    .unwrap_or(LauncherKind::App);
                let key = item
                    .get("key")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|key| !key.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| target.key());
                store.pinned.push(PinnedItem {
                    key,
                    target,
                    name,
                    kind,
                });
            }
        }
        if let Some(items) = value.get("hidden").and_then(Value::as_array) {
            for item in items {
                if let Some(key) = item.as_str() {
                    let key = key.trim();
                    if !key.is_empty() && !store.hidden.iter().any(|existing| existing == key) {
                        store.hidden.push(key.to_owned());
                    }
                }
            }
        }
        if let Some(usage) = value.get("usage").and_then(Value::as_object) {
            for (key, item) in usage {
                let mut record = UsageRecord::default();
                record.count = item
                    .get("count")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    .min(u64::from(u32::MAX)) as u32;
                record.score = item.get("score").and_then(Value::as_f64).unwrap_or(0.0);
                if !record.score.is_finite() || record.score < 0.0 {
                    record.score = 0.0;
                }
                record.last_ms = item.get("last").and_then(Value::as_u64).unwrap_or(0);
                record.target = item.get("target").and_then(parse_target);
                record.name = item
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                record.kind = item
                    .get("kind")
                    .and_then(Value::as_str)
                    .map(LauncherKind::parse)
                    .unwrap_or(LauncherKind::App);
                store.usage.insert(key.clone(), record);
            }
        }
        store
    }

    /// Persists the store as pretty-printed JSON.
    pub fn save(&self, path: &Path) -> bool {
        let pinned: Vec<Value> = self
            .pinned
            .iter()
            .map(|item| {
                json!({
                    "key": item.key,
                    "name": item.name,
                    "kind": item.kind.as_str(),
                    "target": target_to_json(&item.target),
                })
            })
            .collect();
        let mut usage = serde_json::Map::new();
        for (key, record) in &self.usage {
            let mut object = serde_json::Map::new();
            object.insert("count".to_owned(), json!(record.count));
            object.insert("score".to_owned(), json!(record.score));
            object.insert("last".to_owned(), json!(record.last_ms));
            object.insert("name".to_owned(), json!(record.name));
            object.insert("kind".to_owned(), json!(record.kind.as_str()));
            if let Some(target) = record.target.as_ref() {
                object.insert("target".to_owned(), target_to_json(target));
            }
            usage.insert(key.clone(), Value::Object(object));
        }
        let document = json!({
            "pinned": pinned,
            "hidden": self.hidden,
            "usage": Value::Object(usage),
        });
        let Ok(text) = serde_json::to_string_pretty(&document) else {
            return false;
        };
        std::fs::write(path, text).is_ok()
    }

    /// Records one successful launch, decaying the old score to `now_ms`.
    pub fn record_launch(
        &mut self,
        key: &str,
        target: Option<&LauncherTarget>,
        name: &str,
        kind: LauncherKind,
        now_ms: u64,
    ) {
        let key = key.trim();
        if key.is_empty() {
            return;
        }
        let record = self.usage.entry(key.to_owned()).or_default();
        let decay = decay_factor(record.last_ms, now_ms);
        record.score = if record.count == 0 {
            1.0
        } else {
            record.score * decay + 1.0
        };
        record.count = record.count.saturating_add(1);
        record.last_ms = now_ms;
        if let Some(target) = target {
            record.target = Some(target.clone());
        }
        if !name.trim().is_empty() {
            record.name = name.trim().to_owned();
        }
        record.kind = kind;
    }

    /// Convenience wrapper recording a full launcher entry.
    pub fn record_entry_launch(&mut self, entry: &LauncherEntry, now_ms: u64) {
        self.record_launch(
            &entry.key,
            Some(&entry.target),
            &entry.name,
            entry.kind,
            now_ms,
        );
    }

    /// Pins a target; already-pinned targets are left untouched. `key` is
    /// the live entry key (for example a resolved `.lnk` target path).
    pub fn pin(
        &mut self,
        key: &str,
        target: LauncherTarget,
        name: &str,
        kind: LauncherKind,
    ) -> bool {
        let key = if key.trim().is_empty() {
            target.key()
        } else {
            key.trim().to_owned()
        };
        if key.is_empty() || self.pinned.iter().any(|item| item.key == key) {
            return false;
        }
        self.pinned.push(PinnedItem {
            key,
            target,
            name: name.trim().to_owned(),
            kind,
        });
        true
    }

    /// Removes a pinned target by key.
    pub fn unpin(&mut self, key: &str) -> bool {
        let before = self.pinned.len();
        self.pinned.retain(|item| item.key != key);
        self.pinned.len() != before
    }

    #[must_use]
    pub fn is_pinned(&self, key: &str) -> bool {
        self.pinned.iter().any(|item| item.key == key)
    }

    /// Hides a key from the dynamic launcher fallback entries.
    pub fn hide(&mut self, key: &str) -> bool {
        let key = key.trim();
        if key.is_empty() || self.hidden.iter().any(|existing| existing == key) {
            return false;
        }
        self.hidden.push(key.to_owned());
        true
    }

    #[must_use]
    pub fn is_hidden(&self, key: &str) -> bool {
        self.hidden.iter().any(|existing| existing == key)
    }

    /// Usage keys ordered by their score decayed to `now_ms`.
    #[must_use]
    pub fn frequent_keys(&self, now_ms: u64) -> Vec<(String, f64)> {
        let mut scored: Vec<(String, f64, u64)> = self
            .usage
            .iter()
            .filter_map(|(key, record)| {
                let score = decayed_score(record, now_ms);
                (score > 0.0).then(|| (key.clone(), score, record.last_ms))
            })
            .collect();
        scored.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| a.0.cmp(&b.0))
        });
        scored
            .into_iter()
            .map(|(key, score, _)| (key, score))
            .collect()
    }
}

fn decay_factor(previous_ms: u64, now_ms: u64) -> f64 {
    if now_ms <= previous_ms {
        return 1.0;
    }
    let days = (now_ms - previous_ms) as f64 / MS_PER_DAY;
    0.5_f64.powf(days / LAUNCHER_HALF_LIFE_DAYS)
}

fn decayed_score(record: &UsageRecord, now_ms: u64) -> f64 {
    record.score * decay_factor(record.last_ms, now_ms)
}

fn parse_target(value: &Value) -> Option<LauncherTarget> {
    let kind = value.get("kind")?.as_str()?;
    match kind {
        "desktop" => Some(LauncherTarget::DesktopItem {
            layout_key: value.get("layoutKey")?.as_str()?.to_owned(),
        }),
        "path" => Some(LauncherTarget::Path {
            path: value.get("path")?.as_str()?.to_owned(),
        }),
        "app" => Some(LauncherTarget::App {
            parsing_name: value.get("parsingName")?.as_str()?.to_owned(),
        }),
        "tool" => Some(LauncherTarget::Tool {
            command: value.get("command")?.as_str()?.to_owned(),
        }),
        _ => None,
    }
}

fn target_to_json(target: &LauncherTarget) -> Value {
    match target {
        LauncherTarget::DesktopItem { layout_key } => {
            json!({ "kind": "desktop", "layoutKey": layout_key })
        }
        LauncherTarget::Path { path } => json!({ "kind": "path", "path": path }),
        LauncherTarget::App { parsing_name } => {
            json!({ "kind": "app", "parsingName": parsing_name })
        }
        LauncherTarget::Tool { command } => json!({ "kind": "tool", "command": command }),
    }
}

/// Assembles the launcher home grid:
/// pinned (in stored order) -> frequent (decayed score) -> cold-start
/// fallback (Dock -> collection -> Start menu), deduplicated and capped.
#[must_use]
pub fn assemble_launcher_entries(
    store: &LauncherStore,
    pinned_entries: Vec<LauncherEntry>,
    pool: &[LauncherEntry],
    cold_start: &[LauncherEntry],
    now_ms: u64,
    max_items: usize,
) -> Vec<LauncherEntry> {
    let limit = max_items.max(1);
    let hidden: HashSet<&str> = store.hidden.iter().map(String::as_str).collect();
    let mut out: Vec<LauncherEntry> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for mut entry in pinned_entries {
        if entry.key.is_empty() || !seen.insert(entry.key.clone()) {
            continue;
        }
        entry.pinned = true;
        entry.dynamic = false;
        out.push(entry);
        if out.len() >= limit {
            return out;
        }
    }

    let mut pool_map: HashMap<&str, &LauncherEntry> = HashMap::new();
    for entry in pool {
        if !entry.key.is_empty() {
            pool_map.entry(entry.key.as_str()).or_insert(entry);
        }
    }

    for (key, _) in store.frequent_keys(now_ms) {
        if out.len() >= limit {
            break;
        }
        if hidden.contains(key.as_str()) || seen.contains(&key) {
            continue;
        }
        let from_pool = pool_map.get(key.as_str()).map(|entry| (*entry).clone());
        let entry = from_pool.or_else(|| {
            let record = store.usage.get(&key)?;
            let target = record.target.clone()?;
            if record.name.trim().is_empty() {
                return None;
            }
            Some(LauncherEntry {
                key: key.clone(),
                name: record.name.clone(),
                kind: record.kind,
                detail: target.detail(),
                target,
                pinned: false,
                dynamic: false,
            })
        });
        if let Some(mut entry) = entry {
            entry.pinned = false;
            entry.dynamic = true;
            seen.insert(key);
            out.push(entry);
        }
    }

    for entry in cold_start {
        if out.len() >= limit {
            break;
        }
        if entry.key.is_empty()
            || hidden.contains(entry.key.as_str())
            || !seen.insert(entry.key.clone())
        {
            continue;
        }
        let mut entry = entry.clone();
        entry.pinned = false;
        entry.dynamic = true;
        out.push(entry);
    }

    out
}

/// Ranks local matches (name rank -> pinned -> kind -> name) and appends
/// deduplicated Everything results.
#[must_use]
pub fn rank_launcher_results(
    query: &str,
    local: &[LauncherEntry],
    everything: Vec<LauncherEntry>,
    max_results: usize,
) -> Vec<LauncherEntry> {
    let normalized = to_upper_invariant(query.trim());
    if normalized.is_empty() || max_results == 0 {
        return Vec::new();
    }
    let mut ranked: Vec<(i32, bool, u8, String, LauncherEntry)> = Vec::new();
    for entry in local {
        if entry.name.trim().is_empty() {
            continue;
        }
        let rank = name_search_match_rank(&entry.name, &normalized);
        if rank >= K_NAME_SEARCH_NO_MATCH_RANK {
            continue;
        }
        ranked.push((
            rank,
            entry.pinned,
            entry.kind.search_order(),
            to_upper_invariant(&entry.name),
            entry.clone(),
        ));
    }
    ranked.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| a.3.cmp(&b.3))
    });
    let mut out: Vec<LauncherEntry> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for (_, _, _, _, entry) in ranked {
        if out.len() >= max_results {
            break;
        }
        if entry.key.is_empty() || !seen.insert(entry.key.clone()) {
            continue;
        }
        out.push(entry);
    }
    for entry in everything {
        if out.len() >= max_results {
            break;
        }
        if entry.name.trim().is_empty()
            || entry.key.is_empty()
            || !seen.insert(entry.key.clone())
        {
            continue;
        }
        out.push(entry);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path_entry(name: &str, path: &str) -> LauncherEntry {
        LauncherEntry::new(
            name,
            LauncherKind::File,
            LauncherTarget::Path {
                path: path.to_owned(),
            },
            path,
        )
    }

    #[test]
    fn target_keys_are_normalized() {
        let target = LauncherTarget::Path {
            path: r"C:\Users\Me\App.LNK".to_owned(),
        };
        assert_eq!(target.key(), r"path:C:\USERS\ME\APP.LNK");
        let app = LauncherTarget::App {
            parsing_name: "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".to_owned(),
        };
        assert_eq!(
            app.key(),
            "app:MICROSOFT.WINDOWSCALCULATOR_8WEKYB3D8BBWE!APP"
        );
        let tool = LauncherTarget::Tool {
            command: "OpenSettings".to_owned(),
        };
        assert_eq!(tool.key(), "tool:opensettings");
    }

    #[test]
    fn save_and_load_round_trip() {
        let root = std::env::temp_dir().join(format!(
            "neatpane-launcher-store-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("NeatPane.launcher.json");
        let mut store = LauncherStore::default();
        let target = LauncherTarget::Path {
            path: r"C:\Tools\demo.exe".to_owned(),
        };
        assert!(store.pin(&target.key(), target.clone(), "Demo", LauncherKind::App));
        assert!(store.hide(&target.key()));
        store.record_launch(&target.key(), Some(&target), "Demo", LauncherKind::App, 1000);
        assert!(store.save(&path));

        let loaded = LauncherStore::load(&path);
        assert_eq!(loaded.pinned.len(), 1);
        assert_eq!(loaded.pinned[0].target, target);
        assert_eq!(loaded.pinned[0].name, "Demo");
        assert!(loaded.is_hidden(&target.key()));
        let record = loaded.usage.get(&target.key()).unwrap();
        assert_eq!(record.count, 1);
        assert_eq!(record.last_ms, 1000);
        assert_eq!(record.target.as_ref(), Some(&target));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn usage_decays_with_a_21_day_half_life() {
        let mut store = LauncherStore::default();
        let key = "path:C:\\A.EXE";
        store.record_launch(key, None, "A", LauncherKind::App, 0);
        store.record_launch(key, None, "A", LauncherKind::App, 0);
        assert!((store.usage[key].score - 2.0).abs() < 1e-9);
        let after = (LAUNCHER_HALF_LIFE_DAYS * MS_PER_DAY) as u64;
        // One half-life later the old two points are worth one, then +1.
        store.record_launch(key, None, "A", LauncherKind::App, after);
        assert!((store.usage[key].score - 2.0).abs() < 1e-6);
        let decayed = decayed_score(&store.usage[key], after * 2);
        assert!((decayed - 1.0).abs() < 1e-6);
    }

    #[test]
    fn frequent_keys_prefer_recent_high_score() {
        let mut store = LauncherStore::default();
        let day = MS_PER_DAY as u64;
        store.record_launch("path:OLD", None, "Old", LauncherKind::App, 0);
        store.record_launch("path:OLD", None, "Old", LauncherKind::App, 0);
        store.record_launch("path:NEW", None, "New", LauncherKind::App, 40 * day);
        let keys: Vec<String> = store
            .frequent_keys(40 * day)
            .into_iter()
            .map(|(key, _)| key)
            .collect();
        // OLD decayed for 40 days: 2 * 0.5^(40/21) ~= 0.534 < NEW's 1.0.
        assert_eq!(keys, vec!["path:NEW", "path:OLD"]);
    }

    #[test]
    fn pinned_entries_come_first_and_are_not_filled_when_full() {
        let mut store = LauncherStore::default();
        for index in 0..LAUNCHER_MAX_ITEMS {
            let target = LauncherTarget::Path {
                path: format!(r"C:\Pinned\p{index}.exe"),
            };
            assert!(store.pin(&target.key(), target, &format!("P{index}"), LauncherKind::App));
        }
        let pinned: Vec<LauncherEntry> = store
            .pinned
            .iter()
            .map(|item| {
                LauncherEntry::new(
                    &item.name,
                    item.kind,
                    item.target.clone(),
                    &item.target.detail(),
                )
            })
            .collect();
        let cold = vec![path_entry("Cold", r"C:\Cold\c.exe")];
        let result = assemble_launcher_entries(
            &store,
            pinned,
            &cold,
            &cold,
            MS_PER_DAY as u64,
            LAUNCHER_MAX_ITEMS,
        );
        assert_eq!(result.len(), LAUNCHER_MAX_ITEMS);
        assert!(result.iter().all(|entry| entry.pinned && !entry.dynamic));
    }

    #[test]
    fn assembly_fills_with_frequent_then_cold_start_deduplicated() {
        let mut store = LauncherStore::default();
        let pinned_target = LauncherTarget::Path {
            path: r"C:\Pinned\pin.exe".to_owned(),
        };
        store.pin(&pinned_target.key(), pinned_target.clone(), "Pin", LauncherKind::App);
        let pinned = vec![LauncherEntry::new(
            "Pin",
            LauncherKind::App,
            pinned_target,
            r"C:\Pinned\pin.exe",
        )];
        let dock = path_entry("DockApp", r"C:\Dock\dock.exe");
        let collection = path_entry("CollectionApp", r"C:\Collection\col.exe");
        let start_menu = path_entry("StartApp", r"C:\Start\start.exe");
        let hidden = path_entry("HiddenApp", r"C:\Cold\hidden.exe");
        store.hide(&hidden.key);
        store.record_launch(
            &collection.key,
            Some(&collection.target),
            &collection.name,
            collection.kind,
            1000,
        );
        // Frequent entry that is not in the pool is rebuilt from usage.
        let ghost = LauncherEntry::new(
            "Ghost",
            LauncherKind::File,
            LauncherTarget::Path {
                path: r"C:\Ghost\ghost.txt".to_owned(),
            },
            r"C:\Ghost\ghost.txt",
        );
        store.record_entry_launch(&ghost, 2000);

        let pool = vec![dock.clone(), collection.clone(), start_menu.clone()];
        let cold = vec![
            dock.clone(),
            dock.clone(),
            collection.clone(),
            hidden,
            start_menu.clone(),
        ];
        let result = assemble_launcher_entries(
            &store,
            pinned,
            &pool,
            &cold,
            3000,
            LAUNCHER_MAX_ITEMS,
        );
        let names: Vec<&str> = result.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "Pin",
                "Ghost",
                "CollectionApp",
                "DockApp",
                "StartApp"
            ]
        );
        assert!(result[0].pinned);
        assert!(result[1..].iter().all(|entry| entry.dynamic));
    }

    #[test]
    fn ranking_prefers_name_matches_and_dedupes_everything() {
        let local = vec![
            LauncherEntry::new(
                "Notepad",
                LauncherKind::App,
                LauncherTarget::App {
                    parsing_name: "notepad".to_owned(),
                },
                "notepad",
            ),
            path_entry("notes", r"C:\Notes\notes.txt"),
            path_entry("unrelated", r"C:\unrelated.txt"),
        ];
        let mut duplicate = path_entry("notes", r"C:\Notes\notes.txt");
        duplicate.key = local[1].key.clone();
        let everything = vec![
            duplicate,
            path_entry("notes2", r"C:\Notes\notes2.txt"),
        ];
        let results = rank_launcher_results("note", &local, everything, 10);
        let names: Vec<&str> = results.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, vec!["Notepad", "notes", "notes2"]);
    }
}
