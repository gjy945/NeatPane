//! Public online wallpaper providers (Wallhaven / Unsplash / Wikimedia
//! Commons) plus shared settings and query plumbing.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::sucrose_store_wallpaper_source::{http_get, SucroseStoreWallpaperSource};
use crate::json_value::{parse_json, JsonValue};
use crate::utils::json_escape_utf8;

pub(crate) const PROVIDER_SUCROSE: &str = "sucrose";
pub(crate) const PROVIDER_WALLHAVEN: &str = "wallhaven";
pub(crate) const PROVIDER_UNSPLASH: &str = "unsplash";
pub(crate) const PROVIDER_WIKIMEDIA: &str = "wikimedia";

const PAGE_SIZE_WALLHAVEN: i32 = 24;
const PAGE_SIZE_UNSPLASH: i32 = 30;
const PAGE_SIZE_WIKIMEDIA: i32 = 24;

/// API keys persisted in `NeatPane.onlineWallpapers.json`.
#[derive(Debug, Clone, Default)]
pub(crate) struct OnlineConfig {
    pub wallhaven_key: String,
    pub unsplash_key: String,
}

impl OnlineConfig {
    pub(crate) fn load(path: &str) -> Self {
        let mut config = Self::default();
        let Ok(bytes) = std::fs::read(path) else {
            return config;
        };
        let text = String::from_utf8_lossy(&bytes);
        let Ok(value) = parse_json(&text) else {
            return config;
        };
        config.wallhaven_key = json_string(&value, "wallhavenApiKey");
        config.unsplash_key = json_string(&value, "unsplashAccessKey");
        config
    }

    pub(crate) fn save(&self, path: &str) {
        let body = format!(
            "{{\n  \"wallhavenApiKey\": {},\n  \"unsplashAccessKey\": {}\n}}\n",
            json_str(&self.wallhaven_key),
            json_str(&self.unsplash_key)
        );
        if let Some(parent) = Path::new(path).parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, body);
    }

    pub(crate) fn to_json(&self) -> String {
        format!(
            "{{\"wallhaven\":{},\"unsplash\":{}}}",
            json_str(&self.wallhaven_key),
            json_str(&self.unsplash_key)
        )
    }
}

#[derive(Debug, Clone)]
pub(crate) struct OnlineQuery {
    pub provider: String,
    pub search: String,
    pub category: String,
    pub sort: String,
    pub page: i32,
    pub force: bool,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct OnlineItem {
    pub title: String,
    pub store_id: String,
    pub category: String,
    pub author: String,
    pub sub: String,
    pub thumb: String,
    pub download_url: String,
    pub is_video: bool,
    pub kind: String,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct OnlinePage {
    pub items: Vec<OnlineItem>,
    pub total: i32,
    pub page_size: i32,
    pub has_more: bool,
    pub categories: Vec<(String, String)>,
    pub error: String,
}

fn json_str(value: &str) -> String {
    format!("\"{}\"", json_escape_utf8(value))
}

fn json_string(value: &JsonValue, key: &str) -> String {
    value
        .find(key)
        .filter(|field| field.is_string())
        .map(|field| field.string.clone())
        .unwrap_or_default()
}

fn json_number(value: &JsonValue, key: &str) -> f64 {
    value
        .find(key)
        .filter(|field| field.is_number())
        .map(|field| field.number)
        .unwrap_or(0.0)
}

fn nested_string(value: &JsonValue, path: &[&str]) -> String {
    let mut current = value;
    for key in path {
        let Some(next) = current.find(key) else {
            return String::new();
        };
        current = next;
    }
    if current.is_string() {
        current.string.clone()
    } else {
        String::new()
    }
}

fn percent_encode(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(value.len() * 3);
    for &byte in value.as_bytes() {
        let allowed = byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'_' | b'.' | b'~');
        if allowed {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0xF) as usize] as char);
        }
    }
    out
}

fn strip_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn fetch_json(url: &str, headers: &[(&str, &str)]) -> Result<JsonValue, String> {
    let mut out = Vec::new();
    let mut error = String::new();
    if !http_get(url, headers, &mut out, Some(&mut error), None) {
        return Err(if error.is_empty() {
            "网络请求失败".to_owned()
        } else {
            error
        });
    }
    let text = String::from_utf8_lossy(&out);
    parse_json(&text).map_err(|_| "返回数据解析失败".to_owned())
}

fn root_error(root: &JsonValue) -> String {
    let Some(error) = root.find("error") else {
        return String::new();
    };
    if error.is_string() {
        return error.string.clone();
    }
    for key in ["info", "message", "code"] {
        let value = json_string(error, key);
        if !value.is_empty() {
            return value;
        }
    }
    if let Some(errors) = error.find("errors") {
        if let Some(first) = errors.array.first() {
            if first.is_string() {
                return first.string.clone();
            }
        }
    }
    String::new()
}

fn network_error(error: &str) -> String {
    if error.contains("HTTP 401") || error.contains("HTTP 403") {
        "API Key 无效或无访问权限，请在 设置 → 壁纸 中检查".to_owned()
    } else if error.contains("HTTP 429") {
        "请求过于频繁，请稍后重试".to_owned()
    } else if error.contains("HTTP") {
        format!("服务返回错误（{error}）")
    } else {
        format!("网络请求失败：{error}")
    }
}

/// Provider descriptor for the online page selector.
pub(crate) fn meta_json(config: &OnlineConfig) -> String {
    let providers = [
        (
            PROVIDER_SUCROSE,
            "Sucrose Store".to_owned(),
            false,
            true,
        ),
        (
            PROVIDER_WALLHAVEN,
            "Wallhaven".to_owned(),
            false,
            true,
        ),
        (
            PROVIDER_UNSPLASH,
            if config.unsplash_key.trim().is_empty() {
                "Unsplash（未配置 Key）".to_owned()
            } else {
                "Unsplash".to_owned()
            },
            true,
            !config.unsplash_key.trim().is_empty(),
        ),
        (
            PROVIDER_WIKIMEDIA,
            "Wikimedia Commons".to_owned(),
            false,
            true,
        ),
    ];
    let mut out = String::from("[");
    for (index, (id, name, needs_key, configured)) in providers.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        let sorts = provider_sorts(id);
        let categories = provider_categories(id);
        out.push_str(&format!(
            "{{\"id\":{},\"name\":{},\"needsKey\":{},\"configured\":{},\"sorts\":[{}],\"categories\":[{}]}}",
            json_str(id),
            json_str(name),
            bool_str(*needs_key),
            bool_str(*configured),
            sorts_json(&sorts),
            categories_json(&categories)
        ));
    }
    out.push(']');
    format!("{{\"providers\":{out}}}")
}

fn bool_str(value: bool) -> &'static str {
    if value {
        "true"
    } else {
        "false"
    }
}

fn sorts_json(sorts: &[(&str, &str)]) -> String {
    sorts
        .iter()
        .map(|(id, label)| format!("{{\"id\":{},\"label\":{}}}", json_str(id), json_str(label)))
        .collect::<Vec<_>>()
        .join(",")
}

fn categories_json(categories: &[(&str, &str)]) -> String {
    categories
        .iter()
        .map(|(id, label)| format!("{{\"id\":{},\"label\":{}}}", json_str(id), json_str(label)))
        .collect::<Vec<_>>()
        .join(",")
}

pub(crate) fn provider_sorts(provider: &str) -> Vec<(&'static str, &'static str)> {
    match provider {
        PROVIDER_WALLHAVEN => vec![
            ("date_added", "最新发布"),
            ("relevance", "相关度（搜索时）"),
            ("toplist_1d", "近一天最热"),
            ("toplist_3d", "近三天最热"),
            ("toplist_1w", "近一周最热"),
            ("toplist_1M", "近一月最热"),
            ("favorites", "最多收藏"),
            ("views", "最多浏览"),
            ("random", "随机发现"),
        ],
        PROVIDER_UNSPLASH => vec![
            ("latest", "最新"),
            ("popular", "最热 / 相关"),
        ],
        PROVIDER_WIKIMEDIA => vec![
            ("relevance", "相关度"),
            ("latest", "最新上传"),
            ("edit_desc", "最近编辑"),
            ("random", "随机发现"),
        ],
        _ => vec![
            ("default", "默认排序"),
            ("title_asc", "名称 A→Z"),
            ("title_desc", "名称 Z→A"),
        ],
    }
}

pub(crate) fn provider_categories(provider: &str) -> Vec<(&'static str, &'static str)> {
    if provider == PROVIDER_WALLHAVEN {
        vec![("general", "通用"), ("anime", "动漫"), ("people", "人物")]
    } else {
        Vec::new()
    }
}

pub(crate) fn query_page(
    provider: &str,
    query: &OnlineQuery,
    config: &OnlineConfig,
    sucrose: Option<Arc<SucroseStoreWallpaperSource>>,
) -> OnlinePage {
    match provider {
        PROVIDER_SUCROSE => query_sucrose(query, sucrose),
        PROVIDER_WALLHAVEN => query_wallhaven(query, config),
        PROVIDER_UNSPLASH => query_unsplash(query, config),
        PROVIDER_WIKIMEDIA => query_wikimedia(query),
        _ => OnlinePage {
            error: "未知的在线壁纸来源".to_owned(),
            ..Default::default()
        },
    }
}

fn query_sucrose(
    query: &OnlineQuery,
    source: Option<Arc<SucroseStoreWallpaperSource>>,
) -> OnlinePage {
    let Some(source) = source else {
        return OnlinePage {
            error: "在线壁纸来源未初始化".to_owned(),
            ..Default::default()
        };
    };
    let loaded = if query.force {
        source.force_refresh_index()
    } else {
        source.ensure_index_loaded() && !source.entries().is_empty()
    };
    if !loaded {
        return OnlinePage {
            error: "Sucrose 在线壁纸索引加载失败（需访问 sucrose.soferity.com / GitHub，请稍后重试）"
                .to_owned(),
            ..Default::default()
        };
    }
    let mut entries = source.entries();
    match query.sort.as_str() {
        "title_asc" => entries.sort_by(|a, b| a.title.cmp(&b.title)),
        "title_desc" => entries.sort_by(|a, b| b.title.cmp(&a.title)),
        _ => entries.sort_by(|a, b| a.category.cmp(&b.category).then_with(|| a.title.cmp(&b.title))),
    }
    let mut categories: Vec<(String, String)> = Vec::new();
    for entry in &entries {
        if !categories.iter().any(|(id, _)| id == &entry.category) {
            categories.push((entry.category.clone(), entry.category.clone()));
        }
    }
    categories.sort_by(|a, b| a.1.cmp(&b.1));

    let search = query.search.to_ascii_lowercase();
    let matched: Vec<_> = entries
        .iter()
        .filter(|entry| query.category.is_empty() || entry.category == query.category)
        .filter(|entry| search.is_empty() || entry.title.to_ascii_lowercase().contains(&search))
        .collect();
    let total = matched.len() as i32;
    let limit = 60i32;
    let offset = ((query.page.max(1) - 1) * limit) as usize;
    let items: Vec<OnlineItem> = matched
        .iter()
        .skip(offset)
        .take(limit as usize)
        .map(|entry| {
            let (kind, is_video) = match entry.kind {
                super::wallpaper_source::WallpaperKind::Video => ("video", true),
                super::wallpaper_source::WallpaperKind::Image => ("image", false),
                super::wallpaper_source::WallpaperKind::Web => ("web", false),
                _ => ("other", false),
            };
            OnlineItem {
                title: entry.title.clone(),
                store_id: entry.store_dir.clone(),
                category: entry.category.clone(),
                author: entry.author.clone(),
                sub: String::new(),
                thumb: source.thumb_url(entry),
                download_url: entry.media_path.clone(),
                is_video,
                kind: kind.to_owned(),
            }
        })
        .collect();
    OnlinePage {
        has_more: offset + items.len() < matched.len(),
        total,
        page_size: limit,
        items,
        categories,
        error: String::new(),
    }
}

fn query_wallhaven(query: &OnlineQuery, config: &OnlineConfig) -> OnlinePage {
    let categories = match query.category.as_str() {
        "general" => "100",
        "anime" => "010",
        "people" => "001",
        _ => "111",
    };
    let (sorting, top_range, order) = match query.sort.as_str() {
        "relevance" if !query.search.trim().is_empty() => ("relevance", None, "desc"),
        "toplist_1d" => ("toplist", Some("1d"), "desc"),
        "toplist_3d" => ("toplist", Some("3d"), "desc"),
        "toplist_1w" => ("toplist", Some("1w"), "desc"),
        "toplist_1M" => ("toplist", Some("1M"), "desc"),
        "favorites" => ("favorites", None, "desc"),
        "views" => ("views", None, "desc"),
        "random" => ("random", None, "desc"),
        _ => ("date_added", None, "desc"),
    };
    let mut url = format!(
        "https://wallhaven.cc/api/v1/search?sorting={}&order={}&categories={}&purity=100&page={}",
        percent_encode(sorting),
        order,
        categories,
        query.page.max(1)
    );
    if let Some(range) = top_range {
        url.push_str(&format!("&topRange={}", percent_encode(range)));
    }
    if !query.search.trim().is_empty() {
        url.push_str(&format!("&q={}", percent_encode(query.search.trim())));
    }
    let key = config.wallhaven_key.trim();
    if !key.is_empty() {
        url.push_str(&format!("&apikey={}", percent_encode(key)));
    }
    let root = match fetch_json(&url, &[]) {
        Ok(value) => value,
        Err(error) => {
            return OnlinePage {
                error: network_error(&error),
                ..Default::default()
            };
        }
    };
    let root_err = root_error(&root);
    if !root_err.is_empty() {
        return OnlinePage {
            error: format!("Wallhaven 返回错误：{root_err}"),
            ..Default::default()
        };
    }
    let meta = root.find("meta");
    let total = meta.map(|m| json_number(m, "total") as i32).unwrap_or(0);
    let last_page = meta.map(|m| json_number(m, "last_page") as i32).unwrap_or(1);
    let mut items = Vec::new();
    if let Some(data) = root.find("data") {
        for entry in &data.array {
            let id = json_string(entry, "id");
            if id.is_empty() {
                continue;
            }
            let thumb = nested_string(entry, &["thumbs", "large"]);
            let thumb = if thumb.is_empty() {
                nested_string(entry, &["thumbs", "original"])
            } else {
                thumb
            };
            let resolution = json_string(entry, "resolution");
            let category = json_string(entry, "category");
            let category_label = match category.as_str() {
                "general" => "通用",
                "anime" => "动漫",
                "people" => "人物",
                _ => "",
            };
            let uploader = nested_string(entry, &["uploader", "username"]);
            let mut sub = resolution;
            if !category_label.is_empty() {
                if !sub.is_empty() {
                    sub.push_str(" · ");
                }
                sub.push_str(category_label);
            }
            if !uploader.is_empty() {
                if !sub.is_empty() {
                    sub.push_str(" · ");
                }
                sub.push('@');
                sub.push_str(&uploader);
            }
            items.push(OnlineItem {
                title: format!("Wallhaven #{}", id),
                store_id: format!("wallhaven-{}", id),
                category,
                author: uploader,
                sub,
                thumb,
                download_url: json_string(entry, "path"),
                is_video: false,
                kind: "image".to_owned(),
            });
        }
    }
    OnlinePage {
        items,
        total,
        page_size: PAGE_SIZE_WALLHAVEN,
        has_more: query.page.max(1) < last_page,
        categories: Vec::new(),
        error: String::new(),
    }
}

fn query_unsplash(query: &OnlineQuery, config: &OnlineConfig) -> OnlinePage {
    let key = config.unsplash_key.trim();
    if key.is_empty() {
        return OnlinePage {
            error: "使用 Unsplash 前请在 设置 → 壁纸 中填写 Unsplash Access Key（免费申请）"
                .to_owned(),
            ..Default::default()
        };
    }
    let page = query.page.max(1);
    let mut search = query.search.trim().to_owned();
    if search.is_empty() {
        search = "wallpaper".to_owned();
    }
    // The /photos feed ignores order_by, so always use search: "latest" sorts
    // by upload time while "relevant" surfaces the most liked/popular matches.
    let order_by = if query.sort == "latest" {
        "latest"
    } else {
        "relevant"
    };
    let url = format!(
        "https://api.unsplash.com/search/photos?query={}&order_by={}&page={}&per_page={}&content_filter=high",
        percent_encode(&search),
        order_by,
        page,
        PAGE_SIZE_UNSPLASH
    );
    let auth = format!("Client-ID {}", key);
    let root = match fetch_json(&url, &[("Authorization", auth.as_str())]) {
        Ok(value) => value,
        Err(error) => {
            return OnlinePage {
                error: network_error(&error),
                ..Default::default()
            };
        }
    };
    let root_err = root_error(&root);
    if !root_err.is_empty() {
        return OnlinePage {
            error: format!("Unsplash 返回错误：{root_err}"),
            ..Default::default()
        };
    }
    let entries = root
        .find("results")
        .map(|value| value.array.clone())
        .unwrap_or_default();
    let total = json_number(&root, "total") as i32;
    let total_pages = json_number(&root, "total_pages") as i32;
    let mut items = Vec::new();
    for entry in &entries {
        let id = json_string(entry, "id");
        if id.is_empty() {
            continue;
        }
        let mut title = json_string(entry, "alt_description");
        if title.is_empty() {
            title = json_string(entry, "description");
        }
        if title.is_empty() {
            title = format!("Unsplash #{}", id);
        }
        let thumb = nested_string(entry, &["urls", "small"]);
        let mut download = nested_string(entry, &["urls", "full"]);
        if download.is_empty() {
            download = nested_string(entry, &["urls", "regular"]);
        }
        let width = json_number(entry, "width") as i32;
        let height = json_number(entry, "height") as i32;
        let author = nested_string(entry, &["user", "name"]);
        let sub = if author.is_empty() {
            format!("{}×{}", width, height)
        } else {
            format!("{}×{} · {}", width, height, author)
        };
        items.push(OnlineItem {
            title,
            store_id: format!("unsplash-{}", id),
            category: String::new(),
            author,
            sub,
            thumb,
            download_url: download,
            is_video: false,
            kind: "image".to_owned(),
        });
    }
    OnlinePage {
        items,
        total,
        page_size: PAGE_SIZE_UNSPLASH,
        has_more: page < total_pages,
        categories: Vec::new(),
        error: String::new(),
    }
}

fn query_wikimedia(query: &OnlineQuery) -> OnlinePage {
    let page = query.page.max(1);
    let offset = (page - 1) * PAGE_SIZE_WIKIMEDIA;
    let sort = match query.sort.as_str() {
        "latest" => "create_timestamp_desc",
        "edit_desc" => "last_edit_desc",
        "random" => "random",
        _ => "relevance",
    };
    let search = query.search.trim();
    let term = if search.is_empty() {
        "filetype:bitmap".to_owned()
    } else {
        format!("filetype:bitmap {}", search)
    };
    let url = format!(
        "https://commons.wikimedia.org/w/api.php?action=query&generator=search&gsrsearch={}&gsrnamespace=6&gsrlimit={}&gsroffset={}&gsrsort={}&prop=imageinfo&iiprop=url%7Cextmetadata%7Csize%7Cmime&iiurlwidth=480&format=json&formatversion=2",
        percent_encode(&term),
        PAGE_SIZE_WIKIMEDIA,
        offset,
        sort
    );
    let root = match fetch_json(
        &url,
        &[(
            "User-Agent",
            "NeatPane/1.0 (https://github.com/gjy945/NeatPane)",
        )],
    ) {
        Ok(value) => value,
        Err(error) => {
            return OnlinePage {
                error: network_error(&error),
                ..Default::default()
            };
        }
    };
    let root_err = root_error(&root);
    if !root_err.is_empty() {
        return OnlinePage {
            error: format!("Wikimedia 返回错误：{root_err}"),
            ..Default::default()
        };
    }
    let mut items = Vec::new();
    let query_obj = root.find("query");
    let total = query_obj
        .and_then(|q| q.find("searchinfo"))
        .map(|info| json_number(info, "totalhits") as i32)
        .unwrap_or(0);
    let has_more = root.find("continue").is_some();
    if let Some(pages) = query_obj.and_then(|q| q.find("pages")) {
        for page_value in &pages.array {
            let Some(info) = page_value
                .find("imageinfo")
                .and_then(|info| info.array.first())
            else {
                continue;
            };
            let mime = json_string(info, "mime");
            if !mime.starts_with("image/") || mime.contains("svg") {
                continue;
            }
            let download = json_string(info, "url");
            let thumb = json_string(info, "thumburl");
            if download.is_empty() {
                continue;
            }
            let mut title = json_string(page_value, "title");
            if let Some(rest) = title.strip_prefix("File:") {
                title = rest.to_owned();
            }
            if title.is_empty() {
                title = "Wikimedia 图片".to_owned();
            }
            let page_id = json_number(page_value, "pageid") as i64;
            let mut author = String::new();
            let mut license = String::new();
            if let Some(meta) = info.find("extmetadata") {
                author = strip_html(&nested_string(meta, &["Artist", "value"]));
                license = strip_html(&nested_string(meta, &["LicenseShortName", "value"]));
            }
            let width = json_number(info, "width") as i32;
            let height = json_number(info, "height") as i32;
            let mut sub = format!("{}×{}", width, height);
            if !license.is_empty() {
                sub.push_str(" · ");
                sub.push_str(&license);
            }
            if !author.is_empty() {
                sub.push_str(" · ");
                sub.push_str(&author);
            }
            items.push(OnlineItem {
                title,
                store_id: format!("wikimedia-{}", page_id),
                category: String::new(),
                author,
                sub,
                thumb,
                download_url: download,
                is_video: false,
                kind: "image".to_owned(),
            });
        }
    }
    let total = if total > 0 {
        total
    } else {
        offset + items.len() as i32 + if has_more { PAGE_SIZE_WIKIMEDIA } else { 0 }
    };
    OnlinePage {
        items,
        total,
        page_size: PAGE_SIZE_WIKIMEDIA,
        has_more,
        categories: Vec::new(),
        error: String::new(),
    }
}

// ── Wallhaven uploader enrichment ───────────────────────────────────────
//
// The Wallhaven search endpoint does not include the uploader in its list
// items; only `/api/v1/w/{id}` exposes it. Details are fetched in the
// background with a shared rate budget and returned to the UI as
// `online.details` events so the page itself stays responsive.

const WALLHAVEN_DETAIL_BUDGET: usize = 40;
const WALLHAVEN_RATE_WINDOW: Duration = Duration::from_secs(60);

static WALLHAVEN_UPLOADER_CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
static WALLHAVEN_RATE: OnceLock<Mutex<VecDeque<Instant>>> = OnceLock::new();
static WALLHAVEN_GENERATION: AtomicU64 = AtomicU64::new(0);

fn uploader_cache() -> &'static Mutex<HashMap<String, String>> {
    WALLHAVEN_UPLOADER_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn rate_slots() -> &'static Mutex<VecDeque<Instant>> {
    WALLHAVEN_RATE.get_or_init(|| Mutex::new(VecDeque::new()))
}

/// Marks a new enrichment batch as current; older background batches stop.
pub(crate) fn begin_wallhaven_enrichment() -> u64 {
    WALLHAVEN_GENERATION.fetch_add(1, Ordering::SeqCst) + 1
}

fn wallhaven_enrichment_current(generation: u64) -> bool {
    WALLHAVEN_GENERATION.load(Ordering::SeqCst) == generation
}

/// Waits until a detail request fits inside the Wallhaven rate budget.
/// Returns false when a newer batch has superseded this one.
fn acquire_wallhaven_slot(generation: u64) -> bool {
    loop {
        if !wallhaven_enrichment_current(generation) {
            return false;
        }
        let mut slots = rate_slots().lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        while let Some(&oldest) = slots.front() {
            if now.duration_since(oldest) >= WALLHAVEN_RATE_WINDOW {
                slots.pop_front();
            } else {
                break;
            }
        }
        if slots.len() < WALLHAVEN_DETAIL_BUDGET {
            slots.push_back(now);
            return true;
        }
        let wait = WALLHAVEN_RATE_WINDOW
            .saturating_sub(now.duration_since(*slots.front().unwrap_or(&now)));
        drop(slots);
        std::thread::sleep(wait.min(Duration::from_millis(500)));
    }
}

pub(crate) fn cached_wallhaven_uploader(id: &str) -> Option<String> {
    uploader_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(id)
        .cloned()
}

fn fetch_wallhaven_uploader(id: &str, api_key: &str) -> Result<String, String> {
    if let Some(cached) = cached_wallhaven_uploader(id) {
        return Ok(cached);
    }
    let mut url = format!("https://wallhaven.cc/api/v1/w/{}", percent_encode(id));
    let key = api_key.trim();
    if !key.is_empty() {
        url.push_str(&format!("?apikey={}", percent_encode(key)));
    }
    let root = fetch_json(&url, &[])?;
    let root_err = root_error(&root);
    if !root_err.is_empty() {
        return Err(root_err);
    }
    let uploader = root
        .find("data")
        .map(|data| nested_string(data, &["uploader", "username"]))
        .unwrap_or_default();
    if !uploader.is_empty() {
        uploader_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.to_owned(), uploader.clone());
    }
    Ok(uploader)
}

/// Fetches uploader names for a page of Wallhaven items in the background.
/// `emit` receives `(wallhaven-id, uploader)` pairs as they arrive.
pub(crate) fn enrich_wallhaven_uploaders(
    generation: u64,
    ids: Vec<String>,
    api_key: String,
    emit: &(dyn Fn(&str, &str) + Sync),
) {
    let workers = 6usize.min(ids.len()).max(1);
    let chunk_size = ids.len().div_ceil(workers).max(1);
    std::thread::scope(|scope| {
        for chunk in ids.chunks(chunk_size) {
            let api_key = &api_key;
            scope.spawn(move || {
                for id in chunk {
                    if !wallhaven_enrichment_current(generation) {
                        break;
                    }
                    if let Some(uploader) = cached_wallhaven_uploader(id) {
                        if !uploader.is_empty() {
                            emit(id, &uploader);
                        }
                        continue;
                    }
                    if !acquire_wallhaven_slot(generation) {
                        break;
                    }
                    match fetch_wallhaven_uploader(id, api_key) {
                        Ok(uploader) if !uploader.is_empty() => emit(id, &uploader),
                        Ok(_) => {}
                        Err(error) => {
                            if error.contains("429") {
                                // Budget is exhausted for this window; back off.
                                std::thread::sleep(Duration::from_millis(800));
                            }
                        }
                    }
                }
            });
        }
    });
}

/// Builds the `online.details` event payload with a batch of uploaders.
pub(crate) fn detail_event_json(seq: u64, updates: &[(String, String)]) -> String {
    let mut list = String::new();
    for (index, (store_id, uploader)) in updates.iter().enumerate() {
        if index > 0 {
            list.push(',');
        }
        list.push_str(&format!(
            "{{\"storeId\":{},\"uploader\":{}}}",
            json_str(store_id),
            json_str(uploader)
        ));
    }
    format!(
        "{{\"seq\":{},\"provider\":\"wallhaven\",\"updates\":[{list}]}}",
        seq
    )
}

/// Formats an `online.result` event payload for the Slint UI thread.
pub(crate) fn result_event_json(seq: u64, provider: &str, page: i32, result: &OnlinePage) -> String {
    let mut items = String::new();
    for (index, item) in result.items.iter().enumerate() {
        if index > 0 {
            items.push(',');
        }
        items.push_str(&format!(
            "{{\"index\":{},\"title\":{},\"storeId\":{},\"category\":{},\"author\":{},\"sub\":{},\"dir\":{},\"media\":{},\"thumb\":{},\"type\":{},\"isVideo\":{},\"needsBrowser\":false,\"provider\":{}}}",
            index,
            json_str(&item.title),
            json_str(&item.store_id),
            json_str(&item.category),
            json_str(&item.author),
            json_str(&item.sub),
            json_str(&item.store_id),
            json_str(&item.download_url),
            json_str(&item.thumb),
            json_str(&item.kind),
            bool_str(item.is_video),
            json_str(provider)
        ));
    }
    let mut categories = String::new();
    for (index, (id, label)) in result.categories.iter().enumerate() {
        if index > 0 {
            categories.push(',');
        }
        categories.push_str(&format!(
            "{{\"id\":{},\"label\":{}}}",
            json_str(id),
            json_str(label)
        ));
    }
    format!(
        "{{\"seq\":{},\"provider\":{},\"page\":{},\"items\":[{items}],\"count\":{},\"pageSize\":{},\"hasMore\":{},\"categories\":[{categories}],\"error\":{}}}",
        seq,
        json_str(provider),
        page.max(1),
        result.total.max(0),
        result.page_size.max(0),
        bool_str(result.has_more),
        json_str(&result.error)
    )
}

pub(crate) fn is_direct_store_id(store_id: &str) -> bool {
    [
        "wallhaven-",
        "unsplash-",
        "wikimedia-",
    ]
    .iter()
    .any(|prefix| store_id.starts_with(prefix))
}

fn extension_from_url(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let last = path.rsplit('/').next().unwrap_or("");
    let ext = last
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "webp" | "bmp" | "gif" | "mp4" | "webm" => ext,
        _ => "jpg".to_owned(),
    }
}

/// Downloads a direct-URL provider item into the shared Store download folder.
pub(crate) fn download_direct(
    store_id: &str,
    url: &str,
    download_dir: &str,
    progress: Option<&dyn Fn(usize, usize)>,
) -> String {
    if !is_direct_store_id(store_id)
        || store_id.len() > 96
        || !store_id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        return String::new();
    }
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return String::new();
    }
    let ext = extension_from_url(url);
    let item_dir = Path::new(download_dir).join(store_id);
    if std::fs::create_dir_all(&item_dir).is_err() {
        return String::new();
    }
    let local = item_dir.join(format!("{store_id}.{ext}"));
    if local.is_file() && std::fs::metadata(&local).map(|m| m.len() > 0).unwrap_or(false) {
        write_direct_marker(&item_dir, store_id);
        return local.to_string_lossy().into_owned();
    }
    let mut data = Vec::new();
    let mut error = String::new();
    if !http_get(url, &[], &mut data, Some(&mut error), progress) || data.is_empty() {
        return String::new();
    }
    if std::fs::write(&local, &data).is_err() {
        return String::new();
    }
    write_direct_marker(&item_dir, store_id);
    local.to_string_lossy().into_owned()
}

fn write_direct_marker(item_dir: &Path, store_id: &str) {
    let marker = format!("{{\"storeId\":{}}}", json_str(store_id));
    let _ = std::fs::write(item_dir.join("store.json"), marker);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_for_each_provider_are_stable() {
        assert!(provider_sorts(PROVIDER_SUCROSE)
            .iter()
            .any(|(id, _)| *id == "default"));
        let wallhaven: Vec<_> = provider_sorts(PROVIDER_WALLHAVEN)
            .iter()
            .map(|(id, _)| *id)
            .collect();
        assert!(wallhaven.contains(&"toplist_1d"));
        assert!(wallhaven.contains(&"toplist_1w"));
        assert!(wallhaven.contains(&"toplist_1M"));
        assert!(wallhaven.contains(&"favorites"));
        assert_eq!(provider_categories(PROVIDER_WALLHAVEN).len(), 3);
    }

    #[test]
    fn direct_store_ids_are_recognized() {
        assert!(is_direct_store_id("wallhaven-abc123"));
        assert!(is_direct_store_id("unsplash-xyz"));
        assert!(is_direct_store_id("wikimedia-456"));
        assert!(!is_direct_store_id("src/Anime/Nahida-1"));
    }

    #[test]
    fn url_extensions_fall_back_to_jpg() {
        assert_eq!(extension_from_url("https://img.example/a.png?x=1"), "png");
        assert_eq!(extension_from_url("https://img.example/photo-123"), "jpg");
        assert_eq!(extension_from_url("https://img.example/clip.webm#t"), "webm");
    }

    #[test]
    fn html_tags_are_stripped_for_author_names() {
        assert_eq!(
            strip_html("<a href=\"x\">Alice &amp; Bob</a>"),
            "Alice & Bob"
        );
    }

    #[test]
    fn config_round_trips() {
        let path = std::env::temp_dir().join(format!(
            "neatpane_online_cfg_{}.json",
            std::process::id()
        ));
        let path_text = path.to_string_lossy().into_owned();
        let config = OnlineConfig {
            wallhaven_key: "w\"key".to_owned(),
            unsplash_key: "u-key".to_owned(),
        };
        config.save(&path_text);
        let loaded = OnlineConfig::load(&path_text);
        assert_eq!(loaded.wallhaven_key, "w\"key");
        assert_eq!(loaded.unsplash_key, "u-key");
        let _ = std::fs::remove_file(path);
    }
}
