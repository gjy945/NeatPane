/* NeatPane Web 设置界面 — 桥接层 (chrome.webview JSON 消息) */
"use strict";

const bridge = {
  nextId: 1,
  pending: new Map(),
  listeners: {},

  init() {
    window.chrome.webview.addEventListener("message", (e) => {
      // C++ PostWebMessageAsJson 发来的 e.data 已是对象(WebView2 自动解析);
      // 字符串则手动 parse(兼容两种通道)
      const frame = (typeof e.data === "object" && e.data !== null)
        ? e.data
        : (() => { try { return JSON.parse(e.data); } catch { return null; } })();
      if (!frame) return;
      if (frame.event) {
        (this.listeners[frame.event] || []).forEach(fn => fn(frame.data));
      } else if (frame.id !== undefined && this.pending.has(frame.id)) {
        const { resolve, reject } = this.pending.get(frame.id);
        this.pending.delete(frame.id);
        frame.ok ? resolve(frame.data) : reject(new Error(frame.error));
      }
    });
  },

  call(cmd, args = {}) {
    return new Promise((resolve, reject) => {
      const id = this.nextId++;
      this.pending.set(id, { resolve, reject });
      window.chrome.webview.postMessage({ id, cmd, args });
    });
  },

  on(event, fn) {
    (this.listeners[event] ||= []).push(fn);
  },
};

bridge.init();

/* ── JS 错误/console 转发到 C++ 诊断日志(排查 UI 故障的关键) ── */
window.onerror = (msg, file, line, col) => {
  try {
    window.chrome.webview.postMessage({
      event: "js.error",
      data: { msg: String(msg), line, col }
    });
  } catch { }
};
const origError = console.error;
console.error = (...a) => {
  origError(...a);
  try {
    window.chrome.webview.postMessage({
      event: "js.error",
      data: { msg: a.map(x => {
        try { return typeof x === "object" ? JSON.stringify(x) : String(x); }
        catch { return "[obj]"; }
      }).join(" ") }
    });
  } catch { }
};

/* ── 常量与工具 ─────────────────────────── */

const RULE_ACTIONS = ["保持", "暂停", "停止", "仅静音"];
const PAGE_SIZE = 60;           // 每页条数
const $ = (sel) => document.querySelector(sel);
const $$ = (sel) => document.querySelectorAll(sel);
const esc = (s) => String(s).replace(/[&<>"]/g,
  c => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));

/* ── 商店分类英文 → 简体中文 (Sucrose/Wallpaper Engine 惯用译名) ── */
// 分类中文映射: 对照 Sucrose 官方 ZH 语言包
// (Portal.Category.ZH.xaml, key 为分类名去空格)逐条校准。
// Soferity 官方索引当前 65 个分类全部覆盖; 新分类回退英文(catZh)。
const CATEGORY_ZH = {
  "Abstract": "抽象",
  "Ambience": "氛围",
  "Animals": "动物",
  "Animation": "动画",
  "Anime": "动漫",
  "Architecture and Buildings": "建筑与建筑物",
  "Artificial Intelligence": "人工智能",
  "Artworks": "艺术作品",
  "Bard": "诗人",
  "Black and White": "黑白",
  "Brands": "品牌",
  "Cartoon and Comics": "卡通与漫画",
  "Cities and Places": "城市与地点",
  "Clouds and Skies": "云和天空",
  "Colorful": "多彩的",
  "Colorful Gradients": "多彩渐变",
  "Comic Books": "漫画书",
  "Cute": "可爱",
  "Digital Art": "数字艺术",
  "Dynamic": "动态",
  "Education": "教育",
  "Enchanted Forests": "仙境森林",
  "Fantasy": "幻想",
  "Fashion": "时尚",
  "Film and TV": "电影和电视",
  "Food and Drinks": "食品与饮料",
  "Galaxy": "星系",
  "Game": "游戏",
  "Geometric Patterns": "几何图案",
  "Halloween": "万圣节",
  "Holidays": "假期",
  "Horror": "恐怖",
  "Inspirational Quotes": "启发引用",
  "Kids and Cartoon": "儿童和卡通",
  "Landscape": "风景",
  "Lifestyle": "生活方式",
  "Line Art": "线条艺术",
  "Love": "爱",
  "Medieval": "中世纪",
  "Minimalist": "极简",
  "Music": "音乐",
  "Nature": "自然",
  "Nightscapes": "夜景",
  "Patterns and Textures": "图案和纹理",
  "Persons": "人物",
  "Pixel Art": "像素艺术",
  "Retro": "复古",
  "Science": "科学",
  "Science Fiction": "科幻小说",
  "Seasons": "季节",
  "Sky": "天空",
  "Software": "软件",
  "Space": "太空",
  "Sports": "体育",
  "Superheroes": "超级英雄",
  "System": "系统",
  "Tavern": "酒馆",
  "Technology": "技术",
  "Temple": "寺庙",
  "Time": "时间",
  "Underwater and Marine": "水下和海洋",
  "Vehicles": "车辆",
  "Vintage": "复古",
  "War": "战争",
  "Workshop": "工作坊",
};
const catZh = (name) => CATEGORY_ZH[name] || name; // 未映射新分类回退英文

/* ── 导航 ───────────────────────────────── */

function switchPage(name) {
  $$(".nav-tab").forEach(t =>
    t.classList.toggle("active", t.dataset.page === name));
  $$(".page").forEach(p =>
    p.classList.toggle("active", p.id === "page-" + name));
}

$$(".nav-tab").forEach(t =>
  t.addEventListener("click", () => switchPage(t.dataset.page)));

$("#btnTheme").addEventListener("click", () => {
  const dark = document.body.dataset.theme === "dark";
  document.body.dataset.theme = dark ? "light" : "dark";
});

/* ── 壁纸来源 tabs ─────────────────────── */

let currentSource = "local"; // local | we | store
let storeCategory = "";      // 商店分类筛选(空 = 全部)
// 类型筛选已移除: Soferity 官方索引(Store.json)不含壁纸类型, Sucrose
// 官方商店 UI 也没有类型筛选 — 留着必是死功能。类型仅在下载枚举时可知。
let downloadedStoreIds = new Set(); // 已下载壁纸的 storeId(唯一键, 非名字)
let currentWallpaperPath = "";    // 当前应用中的壁纸路径("已设置"标记用)
let listState = {
  items: [], total: 0, loaded: false, scanning: false,
  fetching: false, search: "", indexRequested: false,
};

function switchSource(src) {
  currentSource = src;
  $$(".src-tab").forEach(t =>
    t.classList.toggle("active", t.dataset.src === src));
  // 分类筛选 + 刷新按钮仅商店源显示
  const cat = $("#wpCategory");
  const refresh = $("#btnStoreRefresh");
  const launchWe = $("#btnLaunchWe");
  if (cat) cat.hidden = (src !== "store");
  if (refresh) refresh.hidden = (src !== "store");
  // 启动 WE 按钮仅 Steam 工坊源显示
  if (launchWe) launchWe.hidden = (src !== "we");
  // 搜索框所有 tab 可用(按当前 tab 搜索); 在线商店 tab 因多了分类
  // 筛选器, 空间不足会把左侧文字挤换行, 故缩窄搜索框。
  // 搜索词按来源隔离: 切走保存当前词, 切回恢复该来源自己的词。
  const search = $("#wpSearch");
  if (search) {
    search.style.visibility = "";
    search.classList.toggle("compact-store", src === "store");
    search.value = sourceSearches[src] || "";
  }
  resetList();
}

$$(".src-tab").forEach(t =>
  t.addEventListener("click", () => switchSource(t.dataset.src)));

function resetList() {
  listState = { items: [], total: 0, loaded: false, scanning: false,
    fetching: false, search: $("#wpSearch").value.trim(), indexRequested: false };
  const grid = $("#wpGrid");
  grid.innerHTML = "";
  loadNextPage();
}

/* ── 懒加载核心: 分页取数据 + IntersectionObserver 触底续拉 ── */

// 请求序号: 每次 resetList 自增, 过期的异步响应(搜索/切源时仍在途的
// 旧请求) 据此丢弃, 不再出现"搜索被上一次 in-flight 请求吞掉"的 bug。
let requestSeq = 0;

async function loadNextPage() {
  const mySeq = ++requestSeq;
  const have = listState.items.length;
  // 本地/WE: 后台扫描中时等事件; 商店: 索引未载时先触发加载
  listState.fetching = true;
  // 立即显示加载态(网格为空时用户必须看到"正在加载", 不能白屏)
  if (!listState.items.length) {
    $("#wpGrid").innerHTML = `<div class="grid-state"><div class="spinner"></div>
      <span>${
        currentSource === "store" ? "正在获取壁纸目录…"
        : currentSource === "downloads" ? "正在读取已下载壁纸…"
        : currentSource === "we" ? "正在扫描 Steam 工坊…"
        : "正在扫描壁纸…"}</span></div>`;
  }
  updateGridState();
  try {
    let data;
    if (currentSource === "downloads") {
      // 已下载列表: 一次拉全量(文件数量有限, 不分页), 前端过滤搜索
      data = await bridge.call("store.downloads", {});
      if (mySeq !== requestSeq) return; // 已被新请求取代
      let items = data.items || [];
      // 合并进行中的下载(仿 WE: 下载中条目也显示, 带进度)
      const pending = [...downloadingItems.values()].filter(
        (it) => !items.some((d) => d.storeId === it.storeId));
      items = [...pending, ...items];
      if (listState.search)
        items = items.filter((it) =>
          it.title.toLowerCase().includes(listState.search.toLowerCase()));
      if (!items.length) {
        $("#wpGrid").innerHTML = `<div class="grid-state">
          <span>${data.items && data.items.length
            ? "没有匹配的已下载壁纸" : "还没有下载过在线壁纸"}</span>
          <span class="hint">去"在线商店"下载, 完成后出现在这里</span></div>`;
        listState.fetching = false;
        return;
      }
      listState.total = items.length;
      listState.items = items;
      listState.loaded = true;
      listState.scanning = false;
      appendDownloadedCards(items);
      listState.fetching = false;
      updateGridState();
      return;
    }
    if (currentSource === "store") {
      if (!listState.loaded && !listState.indexRequested) {
        listState.indexRequested = true;
        listState.scanning = true;
        updateGridState();
        await bridge.call("store.load"); // 后台拉索引, store.ready/store.error 事件续
        listState.fetching = false;
        return;
      }
      if (!listState.loaded) {
        // 已请求但索引尚未就绪: 保持转圈, 等待事件
        listState.fetching = false;
        return;
      }
      data = await bridge.call("wallpaper.list",
        { source: "store", offset: have, limit: PAGE_SIZE,
          search: listState.search, category: storeCategory });
      if (mySeq !== requestSeq) return; // 已被新请求取代
      fillCategorySelect(data.categories || []);
      // 拉已下载列表(第一次页时), 用于给商店卡片标"已下载"(按 storeId)
      if (!downloadedStoreIds.size) {
        try {
          const dl = await bridge.call("store.downloads", {});
          if (mySeq === requestSeq)
            for (const d of (dl.items || []))
              if (d.storeId) downloadedStoreIds.add(d.storeId);
        } catch { /* 失败不阻塞商店列表 */ }
      }
    } else {
      data = await bridge.call("wallpaper.list",
        { source: currentSource === "we" ? "we" : "local",
          offset: have, limit: PAGE_SIZE, search: listState.search });
      if (mySeq !== requestSeq) return; // 已被新请求取代
      // 本地源: 常驻文件夹管理面板(首屏渲染, 支持添加/移除/重新选择)
      if (currentSource === "local" && !have && !data.scanning) {
        await renderFolderManager();
        if (!listState.items.length && data.hasFolders === false) {
          listState.fetching = false;
          return; // 无文件夹: 只显示管理面板
        }
      }
    }
    if (mySeq !== requestSeq) return; // 双保险
    listState.scanning = !!data.scanning;
    listState.total = data.count || 0;
    const fresh = data.items || [];
    for (const it of fresh) listState.items.push(it);
    listState.loaded = listState.items.length > 0 || !listState.scanning;
    appendCards(fresh, have);
  } catch (e) {
    if (mySeq === requestSeq) showError(e.message);
  } finally {
    if (mySeq === requestSeq) {
      listState.fetching = false;
      updateGridState();
    }
  }
}

/* 扫描完成事件 → 仅刷新对应来源的 tab (data 带 source) */
bridge.on("scan.done", (data) => {
  const src = data && data.source ? data.source : null;
  if (!src) return;
  if (currentSource === src) resetList();
});

/* 商店索引就绪 → 直接标记已载入并取第一页(不再 resetList: resetList 会
   把 loaded 清回 false → loadNextPage 又发 store.load → 30 次/秒死循环,
   日志实锤 40ms 内连发 30 次) */
bridge.on("store.ready", () => {
  listState.indexRequested = false;
  if (currentSource === "store") {
    if (!listState.loaded) {
      listState.loaded = true;
      loadNextPage();
    }
  }
});
bridge.on("store.error", (data) => {
  listState.indexRequested = false;
  if (currentSource === "store") {
    listState.fetching = false;
    listState.scanning = false;
    const msg = (data && data.msg) ? data.msg : "在线壁纸加载失败";
    showError(msg);
  }
});
bridge.on("store.applied", () => toast("✅ 已应用商店壁纸"));

/* 下载进度: 按会话键(dir|media)挂到对应卡片, 多并发不错乱;
   切走页面再回来时 resetList 重渲染, 走中的下载恢复遮罩 */
const downloading = new Map(); // sessionKey → {mask, ring, label, storeId}
const downloadingStoreIds = new Set(); // 进行中的 storeId(重渲染恢复用)
const downloadingItems = new Map(); // storeId → 商店条目信息(已下载页合成进行中卡片)
function storeKey(dir, media) { return dir + "|" + media; }

// 给卡片挂进度遮罩(新建或重渲染恢复共用)
function attachDownloadMask(card, key, storeId) {
  const wrap = card.querySelector(".wp-thumb-wrap");
  if (!wrap || wrap.querySelector(".dl-mask")) return null;
  const mask = document.createElement("div");
  mask.className = "dl-mask";
  mask.innerHTML = `
    <svg class="dl-ring" viewBox="0 0 36 36">
      <circle class="dl-ring-bg" cx="18" cy="18" r="15.9"/>
      <circle class="dl-ring-fg" cx="18" cy="18" r="15.9"/>
    </svg>
    <span class="dl-ring-label">下载中…</span>`;
  const ringFg = mask.querySelector(".dl-ring-fg");
  const label = mask.querySelector(".dl-ring-label");
  wrap.appendChild(mask);
  const entry = { mask, ring: ringFg, label, storeId };
  downloading.set(key, entry);
  return entry;
}

bridge.on("store.progress", (data) => {
  if (!data || !data.key) return;
  const entry = downloading.get(data.key);
  if (!entry) return; // 卡片已不在 DOM(切走页面): 进度后台继续, 回来时重挂
  const pct = data.total > 0
    ? Math.min(100, Math.round(data.received * 100 / data.total)) : -1;
  if (pct >= 0)
    entry.ring.style.setProperty("--p", pct);
  const mb = (n) => (n / 1048576).toFixed(1) + "MB";
  entry.label.textContent = pct >= 0
    ? `${pct}%  ${mb(data.received)} / ${mb(data.total)}`
    : `下载中 ${mb(data.received)}`;
});

/* 下载完成 → 回 UI 线程应用(wallpaper.apply 命令在 UI 线程执行,
   修"下载成功但不生效需重启"的线程 bug) */
bridge.on("store.downloaded", (data) => {
  const key = data && data.key;
  const entry = key ? downloading.get(key) : null;
  const storeId = entry ? entry.storeId : "";
  if (entry) { entry.mask.remove(); downloading.delete(key); }
  if (storeId) {
    downloadedStoreIds.add(storeId);
    downloadingStoreIds.delete(storeId);
    downloadingItems.delete(storeId);
  }
  // 正在看"已下载"页: 完成的条目立即从"下载中"变为可应用
  if (currentSource === "downloads") resetList();
  if (!data || !data.path) return;
  applyWallpaper(data.path, "sucrose_store")
    .then(() => toast("✅ 已应用商店壁纸"))
    .catch((e) => toast("⚠ 应用失败: " + e.message));
});

bridge.on("store.applyFailed", (data) => {
  const key = data && data.key;
  const entry = key ? downloading.get(key) : null;
  if (entry) { entry.mask.remove(); downloading.delete(key); }
  if (entry && entry.storeId) {
    downloadingStoreIds.delete(entry.storeId);
    downloadingItems.delete(entry.storeId);
  }
  toast("⚠ 下载失败，请检查网络");
});

/* 应用成功后更新当前壁纸路径(所有应用按钮统一走此函数) */
async function applyWallpaper(path, source) {
  const r = await bridge.call("wallpaper.apply", { path, source });
  currentWallpaperPath = path;
  // 全部 tab 重渲染以显示"使用中"标记
  resetList();
  return r;
}

function updateGridState() {
  const grid = $("#wpGrid");
  const have = listState.items.length;
  $("#wpCount").textContent =
    listState.scanning ? "扫描中…" :
    (listState.total ? `${listState.total} 项` : "");
  // 底部哨兵: 触底续拉
  let sentinel = document.getElementById("sentinel");
  if (sentinel) sentinel.remove();
  if (have < listState.total || listState.scanning) {
    sentinel = document.createElement("div");
    sentinel.id = "sentinel";
    sentinel.innerHTML = listState.scanning
      ? '<div class="spinner"></div><span>正在扫描壁纸…</span>'
      : '<div class="spinner"></div>';
    grid.appendChild(sentinel);
  }
}

/* 商店分类下拉: 填充(保留当前选择) + change 重取列表 */
function fillCategorySelect(categories) {
  const sel = $("#wpCategory");
  if (!sel || !categories.length) return;
  const prev = storeCategory;
  // 无变化不重建(分页续拉时 categories 相同)
  if (sel.options.length === categories.length + 1 &&
      [...sel.options].every((o, i) =>
        o.value === (i === 0 ? "" : categories[i - 1])))
    return;
  sel.innerHTML = "";
  const optAll = document.createElement("option");
  optAll.value = ""; optAll.textContent = "全部分类";
  sel.appendChild(optAll);
  for (const c of categories) {
    const opt = document.createElement("option");
    opt.value = c; opt.textContent = catZh(c); // 显示中文, 值保持英文原值
    sel.appendChild(opt);
  }
  sel.value = prev && categories.includes(prev) ? prev : "";
  storeCategory = sel.value;
}
$("#wpCategory").addEventListener("change", (e) => {
  storeCategory = e.target.value;
  resetList();
});
// 类型筛选(#wpType)已整体移除: Soferity 官方索引无类型数据。

function showError(msg) {
  const grid = $("#wpGrid");
  if (!listState.items.length) {
    grid.innerHTML = `<div class="grid-state"><span>⚠ ${
      esc(msg)}</span></div>`;
  } else {
    toast("⚠ " + msg);
  }
}

/* 本地源: 文件夹管理面板(添加/移除/重新选择), 数据来自 wallpaper.folders */
async function showLocalEmptyHint() {
  await renderFolderManager();
}

async function renderFolderManager() {
  const grid = $("#wpGrid");
  grid.querySelectorAll(".grid-state").forEach(el => el.remove());
  grid.querySelectorAll(".folder-manager").forEach(el => el.remove());
  const mgr = document.createElement("div");
  mgr.className = "folder-manager";
  let folders = [];
  try {
    const r = await bridge.call("wallpaper.folders", {});
    folders = r.folders || [];
  } catch { /* 忽略 */ }
  let listHtml = "";
  for (const f of folders) {
    listHtml += `
      <div class="folder-row" data-path="${esc(f.path)}">
        <span class="folder-path" title="${esc(f.path)}">${esc(f.path)}</span>
        <button class="btn secondary btn-remove-folder">移除</button>
      </div>`;
  }
  mgr.innerHTML = `
    <div class="folder-manager-title">壁纸文件夹</div>
    ${listHtml || '<div class="hint" style="padding:8px 0">尚未添加文件夹</div>'}
    <button class="btn" id="btnPickFolder" style="margin-top:10px">
      ${folders.length ? "添加 / 重新选择文件夹" : "选择壁纸文件夹"}</button>`;
  grid.prepend(mgr);
  $("#btnPickFolder").addEventListener("click", async () => {
    try {
      const r = await bridge.call("wallpaper.folder");
      if (r && r.ok) {
        // scan.done(source=local) 事件会触发 resetList
        toast("文件夹已更新");
      }
    } catch (e) { toast("⚠ " + e.message); }
  });
  mgr.querySelectorAll(".btn-remove-folder").forEach((btn) => {
    btn.addEventListener("click", async () => {
      const row = btn.closest(".folder-row");
      const path = row.dataset.path;
      try {
        await bridge.call("wallpaper.removeFolder", { path });
        toast("已移除");
        resetList();
      } catch (e) { toast("⚠ " + e.message); }
    });
  });
}

/* 追加卡片(缩略图占位 + 可见时按需取 thumb) */
function appendCards(items, baseIndex) {
  const grid = $("#wpGrid");
  // 移除加载态占位(spinner/grid-state): 扫描完成时它仍挂在列表上方,
  // 用户看到"上面一直转圈、下面已出列表"就是这个残留。
  grid.querySelectorAll(".grid-state").forEach(el => el.remove());
  for (let i = 0; i < items.length; i++) {
    const it = items[i];
    // C++ wallpaper.list 已把"原始快照下标"放进每个条目的 index 字段,
    // 它对应 wallpaper.thumb 在 wallpaperItems_/wallpaperItemsWe_ 中的位置,
    // 据此才能取到正确缩略图。搜索过滤后显示顺序≠快照顺序, 若用显示位置
    // (baseIndex+i) 会取到别的壁纸的预览图 —— 这就是"名字对但图错"的根因。
    it.__absIndex = (it.index !== undefined) ? it.index : (baseIndex + i);
    grid.appendChild(currentSource === "store"
      ? buildStoreCard(it) : buildLocalCard(it));
  }
}

/* 缩略图懒取: IntersectionObserver, 进入视口才向 C++ 要 URL */
const thumbObserver = new IntersectionObserver((entries) => {
  for (const en of entries) {
    if (!en.isIntersecting) continue;
    const img = en.target;
    thumbObserver.unobserve(img);
    fetchThumbFor(img);
  }
}, { root: null, rootMargin: "300px" });

async function fetchThumbFor(img) {
  try {
    const r = await bridge.call("wallpaper.thumb",
      { index: Number(img.dataset.absIndex), source: currentSource === "we" ? "we" : "local" });
    if (r.thumb) img.src = r.thumb;
    else img.style.opacity = 0.15;
  } catch { img.style.opacity = 0.15; }
}

/* ── 卡片 ───────────────────────────────── */

function makeCard(it, badge, actionText, onAction) {
  const card = document.createElement("div");
  card.className = "wp-card";
  // 类型保护: it.title 可能是对象(如某些扫描器返回 {zh,en})
  const title = (typeof it?.title === 'string') ? it.title : String(it?.title ?? '');
  card.innerHTML = `
    <img class="wp-thumb" alt="" data-abs-index="${it.__absIndex}">
    <div class="wp-body">
      <div class="wp-title">${esc(title)}${badge}</div>
      ${actionText ? `<button class="btn">${esc(actionText)}</button>` : ""}
    </div>`;
  const img = card.querySelector(".wp-thumb");
  if (currentSource === "store") {
    img.src = it.thumb || "";      // 商店: 直接远程 URL(带 loading=lazy)
    img.loading = "lazy";
    img.onerror = () => { img.style.opacity = 0.15; };
  } else {
    thumbObserver.observe(img);    // 本地/WE: 视口内按需取
  }
  if (actionText && onAction) {
    card.querySelector("button").addEventListener("click", async (e) => {
      const btn = e.currentTarget;
      btn.disabled = true; const orig = btn.textContent;
      btn.textContent = "应用中…";
      try { await onAction(); }
      catch (err) { toast("⚠ " + err.message); }
      setTimeout(() => { btn.disabled = false; btn.textContent = orig; }, 600);
    });
  }
  return card;
}

function buildLocalCard(it) {
  const inUse = it.path === currentWallpaperPath;
  const card = makeCard(it,
    it.needsEngine ? '<span class="wp-badge">需 WE 引擎</span>'
      : (it.isVideo ? '<span class="wp-badge">视频</span>'
                    : '<span class="wp-badge">图片</span>'),
    it.needsEngine ? null
      : (inUse ? "✓ 使用中" : (it.isVideo ? "应用动态壁纸" : "设为桌面壁纸")),
    it.needsEngine ? null
      : () => applyWallpaper(it.path, it.source));
  // 右键: 打开所在文件夹(本地/WE 不提供删除)
  card.addEventListener("contextmenu", (e) => {
    e.preventDefault();
    showCardMenu(e.clientX, e.clientY, [
      { label: "📁 打开所在文件夹", fn: () =>
          bridge.call("wallpaper.openLocation", { path: it.path }) },
    ]);
  });
  return card;
}

function buildStoreCard(it) {
  const card = document.createElement("div");
  card.className = "wp-card";
  const downloaded = downloadedStoreIds.has(it.storeId);
  card.innerHTML = `
    <div class="wp-thumb-wrap">
      <img class="wp-thumb" src="${esc(it.thumb)}" loading="lazy" alt=""
           onerror="this.style.opacity=.15">
      ${downloaded ? '<span class="dl-done-badge">✓ 已下载</span>' : ""}
    </div>
    <div class="wp-body">
      <div class="wp-title">${esc(it.title)}${
        it.needsBrowser ? '<span class="wp-badge">需浏览器引擎</span>'
          : (it.type === "web" ? '<span class="wp-badge">HTML 场景</span>'
             : (it.type === "video" ? '<span class="wp-badge">视频</span>'
             : (it.type === "image" ? '<span class="wp-badge">图片</span>'
                                    : '')))}</div>
      <div class="wp-sub">${esc(catZh(it.category))}</div>
      ${it.needsBrowser ? ""
        : downloaded ? '<button class="btn secondary" disabled>已下载, 见"已下载"列表</button>'
                     : '<button class="btn">下载并应用</button>'}
    </div>`;
  if (!it.needsBrowser && !downloaded) {
    const key = storeKey(it.dir, it.media);
    card.dataset.dlkey = key;
    const dlBtn = card.querySelector("button");
    // 重渲染恢复: 该壁纸仍在下载中 → 重新挂遮罩, 按钮保持禁用
    if (downloadingStoreIds.has(it.storeId)) {
      attachDownloadMask(card, key, it.storeId);
      if (dlBtn) { dlBtn.disabled = true; dlBtn.textContent = "下载中…"; }
    } else if (dlBtn) {
      dlBtn.addEventListener("click", async (e) => {
        const btn = e.currentTarget;
        btn.disabled = true; btn.textContent = "下载中…";
        downloadingStoreIds.add(it.storeId);
        downloadingItems.set(it.storeId, it); // 已下载页合成进行中卡片
        attachDownloadMask(card, key, it.storeId);
        try {
          await bridge.call("store.apply", { dir: it.dir, media: it.media });
          // 完成态由 store.downloaded / store.applyFailed 事件收尾
        } catch (err) {
          const entry = downloading.get(key);
          if (entry) { entry.mask.remove(); downloading.delete(key); }
          downloadingStoreIds.delete(it.storeId);
          toast("⚠ " + err.message);
        } finally {
          setTimeout(() => {
            if (!downloadingStoreIds.has(it.storeId)) {
              btn.disabled = false; btn.textContent = "下载并应用";
            }
          }, 800);
        }
      });
    }
  }
  return card;
}

/* 已下载列表卡片: 预览图 + 标题 + 大小 + 应用按钮 + 右键菜单 */
function appendDownloadedCards(items) {
  const grid = $("#wpGrid");
  grid.querySelectorAll(".grid-state").forEach(el => el.remove());
  for (const it of items) grid.appendChild(buildDownloadedCard(it));
}

function buildDownloadedCard(it) {
  const card = document.createElement("div");
  card.className = "wp-card";
  // 进行中的下载(仿 WE 下载页): 无 path, 挂进度条, 完成后由事件触发 resetList
  if (!it.path) {
    const key = storeKey(it.dir, it.media);
    card.innerHTML = `
      <div class="wp-thumb-wrap">
        ${it.thumb
          ? `<img class="wp-thumb" src="${esc(it.thumb)}" loading="lazy"
               alt="" onerror="this.style.opacity=.15">`
          : `<div class="wp-thumb wp-thumb-placeholder">⬇</div>`}
      </div>
      <div class="wp-body">
        <div class="wp-title">${esc(it.title)}<span class="wp-badge">下载中</span></div>
        <div class="wp-sub dl-inline">等待进度…</div>
        <button class="btn secondary" disabled>下载中…</button>
      </div>`;
    attachDownloadMask(card, key, it.storeId);
    return card;
  }
  const mb = (it.size / 1048576).toFixed(1) + " MB";
  card.innerHTML = `
    <div class="wp-thumb-wrap">
      ${it.thumb
        ? `<img class="wp-thumb" src="${esc(it.thumb)}" loading="lazy"
             alt="" onerror="this.style.opacity=.15">`
        : `<div class="wp-thumb wp-thumb-placeholder">${
            it.isVideo ? "🎬" : "🖼"}</div>`}
    </div>
    <div class="wp-body">
      <div class="wp-title">${esc(it.title)}${
        it.isVideo ? '<span class="wp-badge">视频</span>'
                   : '<span class="wp-badge">图片</span>'}</div>
      <div class="wp-sub">${esc(mb)}</div>
      <button class="btn">${it.path === currentWallpaperPath
        ? "✓ 使用中" : "应用"}</button>
    </div>`;
  card.querySelector("button").addEventListener("click", async (e) => {
    const btn = e.currentTarget;
    btn.disabled = true; btn.textContent = "应用中…";
    try {
      await applyWallpaper(it.path, "sucrose_store");
      toast("✅ 已应用");
    } catch (err) {
      toast("⚠ " + err.message);
    } finally {
      setTimeout(() => {
        btn.disabled = false; btn.textContent = "应用";
      }, 600);
    }
  });
  // 右键菜单: 删除 / 打开文件夹
  card.addEventListener("contextmenu", (e) => {
    e.preventDefault();
    showCardMenu(e.clientX, e.clientY, [
      { label: "📁 打开所在文件夹", fn: async () => {
          await bridge.call("store.openFolder", { dir: it.dir }); } },
      { label: "🗑 从本地删除", fn: async () => {
          if (!confirm(`确定删除已下载的「${it.title}」吗?`)) return;
          try {
            await bridge.call("store.delete", { dir: it.dir });
            toast("✅ 已删除");
            // 实时重建已下载集合(按 storeId), 让在线商店标签页的
            // "已下载" 徽标立即刷新(修复: 删除后仍显示已下载)。
            try {
              const dl = await bridge.call("store.downloads", {});
              downloadedStoreIds = new Set(
                (dl.items || []).map(d => d.storeId).filter(Boolean));
            } catch { /* 失败则用当前集合, 至少本列表已刷新 */ }
            resetList();
          } catch (err) { toast("⚠ " + err.message); } } },
    ]);
  });
  return card;
}

/* 卡片右键菜单 (点击其他区域关闭) */
let cardMenu = null;
function showCardMenu(x, y, entries) {
  hideCardMenu();
  cardMenu = document.createElement("div");
  cardMenu.className = "ctx-menu";
  for (const en of entries) {
    const item = document.createElement("div");
    item.className = "ctx-item";
    item.textContent = en.label;
    item.addEventListener("click", () => { hideCardMenu(); en.fn(); });
    cardMenu.appendChild(item);
  }
  document.body.appendChild(cardMenu);
  const rect = cardMenu.getBoundingClientRect();
  cardMenu.style.left = Math.min(x, innerWidth - rect.width - 8) + "px";
  cardMenu.style.top = Math.min(y, innerHeight - rect.height - 8) + "px";
}
function hideCardMenu() {
  if (cardMenu) { cardMenu.remove(); cardMenu = null; }
}
document.addEventListener("click", hideCardMenu);
document.addEventListener("contextmenu", (e) => {
  if (cardMenu && !e.target.closest(".wp-card")) hideCardMenu();
});

/* 触底哨兵观察器 */
const sentinelObserver = new IntersectionObserver((entries) => {
  if (entries.some(e => e.isIntersecting)) loadNextPage();
}, { root: null, rootMargin: "600px" });

const gridEl = $("#wpGrid");
const gridObs = new MutationObserver(() => {
  const sentinel = document.getElementById("sentinel");
  if (sentinel) sentinelObserver.observe(sentinel);
});
gridObs.observe(gridEl, { childList: true });

// 搜索词按来源隔离: 每个来源(local/we/store/downloads)各自记忆
const sourceSearches = {}; // src → 该来源的搜索词

$("#wpSearch").addEventListener("input", () => {
  clearTimeout(window.__searchTimer);
  window.__searchTimer = setTimeout(() => {
    // 记忆当前来源的搜索词(切换来源时由 switchSource 恢复各自的词)
    sourceSearches[currentSource] = $("#wpSearch").value.trim();
    // 重新发起一次列表加载(带最新搜索词); loadNextPage 内用 requestSeq
    // 丢弃过期响应, 不会再出现"搜索被 in-flight 请求吞掉"的问题。
    resetList();
  }, 300);
});

// 在线商店: 手动刷新(强制重新从 GitHub 拉取, 与 Sucrose 在线商店对齐)
$("#btnStoreRefresh").addEventListener("click", async () => {
  if (currentSource !== "store") return;
  toast("正在刷新在线壁纸…");
  downloadedStoreIds = new Set();
  listState = { items: [], total: 0, loaded: false, scanning: false,
    fetching: false, search: $("#wpSearch").value.trim(), indexRequested: false };
  $("#wpGrid").innerHTML = '<div class="grid-state"><div class="spinner"></div>' +
    '<span>正在刷新壁纸目录…</span></div>';
  try {
    await bridge.call("store.load", { force: true });
  } catch (e) { toast("⚠ " + e.message); }
});

/* 启动 Wallpaper Engine (Steam 未运行先启动 Steam; 都没有则让用户选 Steam 目录) */
$("#btnLaunchWe").addEventListener("click", async () => {
  const btn = $("#btnLaunchWe");
  btn.disabled = true;
  try {
    const r = await bridge.call("wallpaper.launchWe", {});
    if (r.ok) {
      toast("正在启动 Wallpaper Engine…");
    } else if (r.error === "not_installed") {
      // 自动检测失败: 让用户手动选 Steam 目录(选完自动重试启动)
      toast("未自动找到 Wallpaper Engine，请选择 Steam 安装文件夹");
      await bridge.call("wallpaper.setSteamPath", {});
    } else if (r.error === "exe_missing") {
      toast("Wallpaper Engine 主程序缺失，请选择 Steam 安装文件夹");
      await bridge.call("wallpaper.setSteamPath", {});
    } else {
      toast("⚠ 启动失败: " + (r.error || "未知错误"));
    }
  } catch (e) {
    toast("⚠ " + e.message);
  } finally {
    setTimeout(() => { btn.disabled = false; }, 3000);
  }
});

// Steam 目录选完 → 自动重试启动 WE
bridge.on("steamPath.saved", () => {
  toast("Steam 目录已保存，正在启动 Wallpaper Engine…");
  bridge.call("wallpaper.launchWe", {}).then((r) => {
    if (!r.ok && r.error === "not_installed")
      toast("所选目录下仍未找到 wallpaper_engine，请确认 Steam 库中已安装 WE");
  });
});

/* ── Toast ──────────────────────────────── */

function toast(text) {
  const el = document.createElement("div");
  el.className = "toast";
  el.textContent = text;
  document.body.appendChild(el);
  setTimeout(() => el.classList.add("show"), 20);
  setTimeout(() => { el.classList.remove("show");
    setTimeout(() => el.remove(), 300); }, 2400);
}

/* ── 退出确认弹窗(托盘菜单"退出"→C++ 推 exit.confirm 事件) ── */

function showExitConfirm() {
  // 单例: 已有弹窗不重复弹
  if (document.getElementById("exitConfirmOverlay")) return;
  const overlay = document.createElement("div");
  overlay.id = "exitConfirmOverlay";
  overlay.className = "exit-overlay";
  overlay.innerHTML = `
    <div class="exit-dialog" role="alertdialog" aria-modal="true">
      <h3>退出确认</h3>
      <p>确定要退出 NeatPane 吗？</p>
      <p class="hint">退出后将恢复 Windows 原生桌面。</p>
      <div class="exit-actions">
        <button class="btn danger" id="exitConfirmOk">确定退出</button>
        <button class="btn secondary" id="exitConfirmCancel">取消</button>
      </div>
    </div>`;
  document.body.appendChild(overlay);
  const close = () => overlay.remove();
  overlay.querySelector("#exitConfirmOk").addEventListener("click", async () => {
    close();
    try { await bridge.call("app.exit", {}); }
    catch (e) { toast("⚠ 退出失败: " + e.message); }
  });
  overlay.querySelector("#exitConfirmCancel")
    .addEventListener("click", close);
  // 点遮罩空白处 = 取消(与旧 ImGui 框的宽松行为一致, 误点不丢工作)
  overlay.addEventListener("mousedown", (e) => {
    if (e.target === overlay) close();
  });
  // Esc 取消; 确认按钮聚焦(键盘可达)
  const onKey = (e) => {
    if (e.key === "Escape") { close(); document.removeEventListener("keydown", onKey); }
  };
  document.addEventListener("keydown", onKey);
  overlay.querySelector("#exitConfirmOk").focus();
}

bridge.on("exit.confirm", () => showExitConfirm());

/* ── 设置页 ─────────────────────────────── */

let settingsData = null; // 全量设置缓存

// 设置导航切换
$$("#settingsNav .set-nav").forEach(b => b.addEventListener("click", () => {
  $$("#settingsNav .set-nav").forEach(b2 => b2.classList.toggle("active", b2 === b));
  $$("#settingsContent .set-group").forEach(g =>
    g.classList.toggle("active", g.id === "set-" + b.dataset.group));
}));

// 热键映射: 网页 key 码 → C++ VK
const MOD_CTRL = 2, MOD_ALT = 1, MOD_SHIFT = 4, MOD_WIN = 8;
const modNames = { [MOD_CTRL]: "Ctrl", [MOD_ALT]: "Alt", [MOD_SHIFT]: "Shift", [MOD_WIN]: "Win" };
function keyToVk(ev) {
  if (ev.keyCode >= 65 && ev.keyCode <= 90) return ev.keyCode; // A-Z
  if (ev.keyCode >= 48 && ev.keyCode <= 57) return ev.keyCode; // 0-9 (top row)
  if (ev.keyCode >= 112 && ev.keyCode <= 123) return ev.keyCode; // F1-F12
  if (ev.keyCode === 32) return 32; // Space
  if (ev.keyCode === 13) return 13; // Enter
  if (ev.keyCode === 9) return 9;   // Tab
  if (ev.keyCode === 27) return 27; // Escape
  if (ev.keyCode === 192) return 192; // `
  if (ev.keyCode === 189) return 189; // -
  if (ev.keyCode === 187) return 187; // =
  if (ev.keyCode === 219) return 219; // [
  if (ev.keyCode === 221) return 221; // ]
  if (ev.keyCode === 186) return 186; // ;
  if (ev.keyCode === 222) return 222; // '
  if (ev.keyCode === 188) return 188; // ,
  if (ev.keyCode === 190) return 190; // .
  if (ev.keyCode === 191) return 191; // /
  return 0;
}
function keyName(vk) {
  if (vk >= 65 && vk <= 90) return String.fromCharCode(vk);
  if (vk >= 48 && vk <= 57) return String.fromCharCode(vk);
  if (vk >= 112 && vk <= 123) return "F" + (vk - 111);
  const names = { 32: "Space", 13: "Enter", 9: "Tab", 27: "Esc", 192: "`", 189: "-", 187: "=", 219: "[", 221: "]", 186: ";", 222: "'", 188: ",", 190: ".", 191: "/" };
  return names[vk] || "?";
}
function formatHotkey(mods, vk) {
  let s = "";
  if (mods & MOD_CTRL) s += "Ctrl+";
  if (mods & MOD_ALT) s += "Alt+";
  if (mods & MOD_SHIFT) s += "Shift+";
  if (mods & MOD_WIN) s += "Win+";
  return s + keyName(vk);
}

// 热键录制
let hotkeyActive = null; // {target, el, resolve}
function startHotkeyCapture(target, el) {
  if (hotkeyActive) return;
  hotkeyActive = { target, el, resolve: null };
  el.classList.add("hotkey-recording");
  el.textContent = "按下按键组合…";
  el.focus();
}
function cancelHotkeyCapture() {
  if (!hotkeyActive) return;
  hotkeyActive.el.classList.remove("hotkey-recording");
  hotkeyActive = null;
}
document.addEventListener("keydown", (e) => {
  if (!hotkeyActive) return;
  e.preventDefault();
  let mods = 0;
  if (e.ctrlKey) mods |= MOD_CTRL;
  if (e.altKey) mods |= MOD_ALT;
  if (e.shiftKey) mods |= MOD_SHIFT;
  if (e.metaKey) mods |= MOD_WIN;
  const vk = keyToVk(e);
  if (!vk) return;
  const el = hotkeyActive.el;
  const target = hotkeyActive.target;
  cancelHotkeyCapture();
  bridge.call("settings.hotkey", { target, modifiers: mods, vk }).then((r) => {
    if (r && r.error === "hotkey_conflict") {
      toast("⚠ 该快捷键组合已被占用，请换一个");
      el.textContent = "按下按键组合…";
      setTimeout(() => { if (el.textContent === "按下按键组合…") el.textContent = "点击录制"; }, 1500);
    } else {
      el.textContent = formatHotkey(mods, vk);
    }
  }, () => { el.textContent = "点击录制"; });
});

// 设置项渲染工具
function makeSwitch(id, label, checked, onChange) {
  const row = document.createElement("div");
  row.className = "row";
  row.innerHTML = `<label>${label}</label><label class="switch"><input type="checkbox" id="${id}" ${checked ? "checked" : ""}><i></i></label>`;
  row.querySelector("input").addEventListener("change", onChange);
  return row;
}
function makeSlider(id, label, val, min, max, step, fmt, onChange) {
  const row = document.createElement("div");
  row.className = "row";
  row.innerHTML = `<label>${label}</label><input type="range" id="${id}" min="${min}" max="${max}" step="${step}" value="${val}"><span id="${id}Lbl">${fmt ? fmt(val) : val}</span>`;
  row.querySelector("input").addEventListener("input", (e) => {
    const v = parseFloat(e.target.value);
    if (fmt) row.querySelector(`#${id}Lbl`).textContent = fmt(v);
    onChange(v);
  });
  return row;
}
function makeSelect(id, label, value, options, onChange) {
  const row = document.createElement("div");
  row.className = "row";
  let html = `<label>${label}</label><select id="${id}">`;
  for (const [v, t] of Object.entries(options)) html += `<option value="${v}" ${v == value ? "selected" : ""}>${t}</option>`;
  html += "</select>";
  row.innerHTML = html;
  row.querySelector("select").addEventListener("change", (e) => onChange(e.target.value));
  return row;
}
function makeButton(label, cls, onClick) {
  const row = document.createElement("div");
  row.className = "row";
  row.innerHTML = `<button class="btn ${cls || ""}">${label}</button>`;
  row.querySelector("button").addEventListener("click", onClick);
  return row;
}
function makeHotkey(label, target, mods, vk, displayed) {
  const row = document.createElement("div");
  row.className = "row";
  row.innerHTML = `<label>${label}</label><button class="btn hotkey-btn" data-target="${target}">${displayed || formatHotkey(mods, vk)}</button>`;
  row.querySelector("button").addEventListener("click", () => startHotkeyCapture(target, row.querySelector("button")));
  return row;
}
function makeColorPicker(id, label, r, g, b, onChange) {
  const toHex = (v) => {
    const c = Math.round(v * 255);
    return (c < 16 ? "0" : "") + c.toString(16);
  };
  const hex = "#" + toHex(r) + toHex(g) + toHex(b);
  const row = document.createElement("div");
  row.className = "row";
  row.innerHTML = `<label>${label}</label><input type="color" id="${id}" value="${hex}">`;
  row.querySelector("input").addEventListener("input", (e) => {
    const c = e.target.value;
    onChange(parseInt(c.slice(1,3), 16) / 255, parseInt(c.slice(3,5), 16) / 255, parseInt(c.slice(5,7), 16) / 255);
  });
  return row;
}
function makeSettingCard(summary, body) {
  const det = document.createElement("details");
  det.className = "card";
  det.open = true;
  det.innerHTML = `<summary>${summary}</summary><div class="card-body"></div>`;
  det.querySelector(".card-body").append(...body);
  return det;
}

// 加载设置
async function loadSettings() {
  try {
    settingsData = await bridge.call("settings.read", {});
    renderGeneral(settingsData.general);
    renderPersonalization(settingsData.personalization);
    renderCategory(settingsData.category);
    renderBackup(null);
    renderAbout(settingsData.about);
    renderWidgets();
  } catch (e) {
    document.querySelectorAll(".set-group").forEach(g => g.innerHTML = `<div class="card"><div class="card-body"><p class="hint">⚠ 加载设置失败: ${e.message}</p></div></div>`);
  }
}

// 写设置辅助: 组 + 数据
function writeSettings(group, data, after) {
  return bridge.call("settings.write", { group, data }).then(
    () => { if (after) after(); },
    (e) => toast("⚠ " + e.message));
}

// ── 通用页 ──
function renderGeneral(data) {
  const el = $("#set-general");
  if (!el || !data) return;
  el.innerHTML = "";

  const langSel = makeSelect("selLang", "界面语言", data.language, {
    "system": "跟随系统", "zh-CN": "简体中文", "zh-TW": "繁體中文", "en-US": "English",
    "de-DE": "Deutsch", "es-ES": "Español", "fr-FR": "Français", "ja-JP": "日本語",
    "ko-KR": "한국어", "pt-BR": "Português"
  }, (v) => writeSettings("general", { language: v }));

  el.append(makeSettingCard("基础", [
    makeSwitch("swAutoStart", "开机自启", data.autoStart, (e) =>
      writeSettings("general", { autoStart: e.target.checked })),
    makeSwitch("swSoftwareDesktop", "软件桌面(替代系统图标)", data.softwareDesktopEnabled, (e) => {
      writeSettings("general", { softwareDesktopEnabled: e.target.checked });
      loadSettings();
    }),
    langSel,
  ]));

  el.append(makeSettingCard("快捷导航", [
    makeSwitch("swQuickNav", "启用全局快捷导航", data.quickNavEnabled, (e) =>
      writeSettings("general", { quickNavEnabled: e.target.checked })),
    makeHotkey("呼出快捷键", "quicknav", data.quickNavModifiers, data.quickNavVirtualKey),
  ]));

  el.append(makeSettingCard("桌面交互", [
    makeSwitch("swPassthrough", "桌面穿透快捷键", data.desktopPassthroughEnabled, (e) => {
      writeSettings("general", { desktopPassthroughEnabled: e.target.checked });
      loadSettings();
    }),
    ...(data.desktopPassthroughEnabled ? [makeHotkey("穿透快捷键", "passthrough",
      data.desktopPassthroughModifiers, data.desktopPassthroughVirtualKey)] : []),
    makeSwitch("swDblHide", "双击空白处隐藏桌面", data.doubleClickHide, (e) =>
      writeSettings("general", { doubleClickHide: e.target.checked })),
  ]));

  appendDockCard(el);
}

function appendDockCard(el) {
  const data = settingsData?.dock;
  if (!data) return;
  el.append(makeSettingCard("Dock 栏", [
    makeSwitch("swDock", "启用 Dock", data.enabled, (e) => {
      writeSettings("dock", { enabled: e.target.checked });
      loadSettings();
    }),
    ...(data.enabled ? [
      makeSwitch("swDockFloat", "快捷键唤出模式", data.floatingShortcutMode, (e) =>
        writeSettings("dock", { floatingShortcutMode: e.target.checked })),
      makeHotkey("Dock 快捷键", "dock", data.floatingModifiers, data.floatingVirtualKey),
      makeSwitch("swDockSwipe", "屏幕边缘手势唤出", data.floatingEdgeSwipe, (e) =>
        writeSettings("dock", { floatingEdgeSwipe: e.target.checked })),
      makeSelect("selDockPos", "位置", String(data.position),
        { "0": "底部", "1": "顶部", "2": "左侧", "3": "右侧" }, (v) =>
        writeSettings("dock", { position: parseInt(v) })),
      makeSelect("selDockMon", "显示范围", String(data.monitorScope),
        { "0": "第一屏", "1": "末屏", "2": "所有屏幕" }, (v) =>
        writeSettings("dock", { monitorScope: parseInt(v) })),
      makeSelect("selDockLayout", "布局", data.edgeAttached ? "1" : "0",
        { "0": "岛式", "1": "贴边" }, (v) =>
        writeSettings("dock", { edgeAttached: v === "1" })),
      makeSlider("slDockThick", "Dock 厚度", Math.round(data.thicknessScale * 100), 50, 100, 1,
        (v) => v + "%", (v) => writeSettings("dock", { thicknessScale: v / 100 })),
      makeButton("厚度恢复默认", "secondary", () => writeSettings("dock", { thicknessScale: 1 }, loadSettings)),
      makeSlider("slDockIconOpacity", "Dock 图标透明度", Math.round((settingsData?.personalization?.dockIconOpacity ?? 1) * 100), 0, 100, 1, (v) => v + "%", (v) =>
        writeSettings("personalization", { dockIconOpacity: v / 100 })),
      makeButton("Dock 图标透明度恢复默认", "secondary", () =>
        writeSettings("personalization", { dockIconOpacity: 1 }, loadSettings)),
      makeSlider("slDockTitleOpacity", "Dock 标题透明度", Math.round((settingsData?.personalization?.dockTitleOpacity ?? 1) * 100), 0, 100, 1, (v) => v + "%", (v) =>
        writeSettings("personalization", { dockTitleOpacity: v / 100 })),
      makeButton("Dock 标题透明度恢复默认", "secondary", () =>
        writeSettings("personalization", { dockTitleOpacity: 1 }, loadSettings)),
      makeSwitch("swWinBtn", "显示 Windows 按钮", data.showWindowsButton, (e) =>
        writeSettings("dock", { showWindowsButton: e.target.checked })),
      makeSwitch("swFreq", "显示常用项目", data.showFrequentItems, (e) => {
        writeSettings("dock", { showFrequentItems: e.target.checked });
        loadSettings();
      }),
      ...(data.showFrequentItems ? [makeSlider("slFreqCnt", "项目数量", data.frequentItemCount, 1, 8, 1,
        null, (v) => writeSettings("dock", { frequentItemCount: v }))] : []),
    ] : []),
  ]));
}

// ── 个性化页 ──
function renderPersonalization(data) {
  const el = $("#set-personalization");
  if (!el || !data) return;
  el.innerHTML = "";
  const presets = { "0": "深色", "1": "浅色", "6": "深色毛玻璃", "7": "浅色毛玻璃", "10": "深色亚克力", "11": "浅色亚克力", "9": "自定义" };
  const cmStyles = { "0": "跟随系统", "1": "浅色模糊", "2": "深色模糊", "3": "浅色不透明", "4": "深色不透明" };
  const themes = { "0": "浅色（白字）", "1": "深色（黑字）" };

  el.append(makeSettingCard("全局主题", [
    makeSelect("selPreset", "主题", String(data.backgroundPreset), presets, (v) => {
      writeSettings("personalization", { backgroundPreset: parseInt(v) }, loadSettings);
    }),
  ]));

  const isCustom = data.backgroundPreset === 9;
  if (isCustom) {
    el.append(makeSettingCard("自定义颜色", [
      makeSelect("selQuickNavTheme", "快捷导航主题", String(settingsData.general.quickNavTheme),
        { "0": "深色", "1": "浅色", "2": "深色亚克力", "3": "浅色亚克力" }, (v) =>
        writeSettings("general", { quickNavTheme: parseInt(v) })),
      makeColorPicker("cpBg", "组件背景色", data.widgetBgR, data.widgetBgG, data.widgetBgB, (r, g, b) =>
        writeSettings("personalization", { widgetBgR: r, widgetBgG: g, widgetBgB: b })),
      makeColorPicker("cpBorder", "组件边框色", data.widgetBorderR, data.widgetBorderG, data.widgetBorderB, (r, g, b) =>
        writeSettings("personalization", { widgetBorderR: r, widgetBorderG: g, widgetBorderB: b })),
      makeSlider("slBgAlpha", "背景透明度", Math.round(data.widgetAlpha * 100), 0, 100, 1, (v) => v + "%", (v) =>
        writeSettings("personalization", { widgetAlpha: v / 100 })),
      makeSlider("slBorderAlpha", "边框透明度", Math.round(data.widgetBorderAlpha * 100), 0, 100, 1, (v) => v + "%", (v) =>
        writeSettings("personalization", { widgetBorderAlpha: v / 100 })),
      makeSwitch("swGradient", "启用渐变", data.gradientEnabled, (e) => {
        writeSettings("personalization", { gradientEndA: e.target.checked ? 0.65 : 0 }, loadSettings);
      }),
      ...(data.gradientEnabled ? [makeSlider("slGradEnd", "渐变末端透明度", Math.round(data.gradientEndA * 100), 0, 100, 1, (v) => v + "%", (v) =>
        writeSettings("personalization", { gradientEndA: v / 100 }))] : []),
      makeSwitch("swGlass", "毛玻璃效果", data.glassEnabled, (e) => {
        writeSettings("personalization", { glassEnabled: e.target.checked });
        loadSettings();
      }),
      ...(data.glassEnabled ? [
        makeSlider("slBlur", "模糊半径", data.glassBlurRadius, 4, 48, 1, (v) => v + "px", (v) =>
          writeSettings("personalization", { glassBlurRadius: v })),
        makeSwitch("swAcrylic", "亚克力噪点(需毛玻璃)", data.acrylicEnabled, (e) =>
          writeSettings("personalization", { acrylicEnabled: e.target.checked })),
      ] : []),
      makeSelect("selContentTheme", "文字颜色主题", String(data.contentTheme), themes, (v) =>
        writeSettings("personalization", { contentTheme: parseInt(v) })),
    ]));
  }

  el.append(makeSettingCard("右键菜单外观", [
    makeSelect("selCtxMenu", "右键菜单样式", String(data.contextMenuStyle), cmStyles, (v) =>
      writeSettings("personalization", { contextMenuStyle: parseInt(v) })),
  ]));

  el.append(makeSettingCard("组件布局", [
    makeSlider("slSpacing", "组件间距", data.componentSpacingPct, 50,
      Math.max(50, data.componentSpacingMax || 150), 1, (v) => v + "%", (v) =>
      writeSettings("personalization", { componentSpacingPct: v })),
    makeButton("间距恢复默认", "secondary", () =>
      writeSettings("personalization", { componentSpacingPct: 100 }, loadSettings)),
    makeSlider("slCorner", "圆角半径", data.cornerRadius, 4, 28, 1, (v) => v + " cu", (v) =>
      writeSettings("personalization", { cornerRadius: v })),
    makeButton("圆角恢复默认", "secondary", () =>
      writeSettings("personalization", { cornerRadius: 12 }, loadSettings)),
    makeSlider("slBarH", "底栏高度", data.barHeight, 16, 48, 1, (v) => v + " cu", (v) =>
      writeSettings("personalization", { barHeight: v })),
    makeButton("底栏恢复默认", "secondary", () =>
      writeSettings("personalization", { barHeight: 24 }, loadSettings)),
    makeSlider("slTabFont", "分类标签字号", data.categorizedTabFontSize, 10, 22, 1, (v) => v + " cu", (v) =>
      writeSettings("personalization", { categorizedTabFontSize: v })),
    makeButton("标签字号恢复默认", "secondary", () =>
      writeSettings("personalization", { categorizedTabFontSize: 15 }, loadSettings)),
  ]));

  appendDisplayCard(el);
  appendTaskbarCard(el);
}

// ── 桌面图标 (原 DrawDisplayPage) ──
function appendDisplayCard(el) {
  const data = settingsData?.display;
  if (!data) return;
  el.append(makeSettingCard("桌面图标", [
    makeSlider("slIconSp", "图标间距", data.iconSpacingPct, 50, 200, 1, (v) => v + "%", (v) =>
      writeSettings("display", { iconSpacingPct: v })),
    makeButton("图标间距恢复默认", "secondary", () =>
      writeSettings("display", { iconSpacingPct: 100 }, loadSettings)),
    makeSlider("slItemFont", "标题字号", data.itemFontSize, 10, 24, 0.5, (v) => v + " pt", (v) =>
      writeSettings("display", { itemFontSize: v })),
    makeButton("标题字号恢复默认", "secondary", () =>
      writeSettings("display", { itemFontSize: 15 }, loadSettings)),
    makeSlider("slItemWeight", "标题字重", data.itemFontWeight, 100, 900, 10, (v) => String(v), (v) =>
      writeSettings("display", { itemFontWeight: v })),
    makeButton("标题字重恢复默认", "secondary", () =>
      writeSettings("display", { itemFontWeight: 600 }, loadSettings)),
    makeSlider("slIconOpacity", "图标透明度", Math.round((settingsData?.personalization?.iconOpacity ?? 1) * 100), 0, 100, 1, (v) => v + "%", (v) =>
      writeSettings("personalization", { iconOpacity: v / 100 })),
    makeButton("图标透明度恢复默认", "secondary", () =>
      writeSettings("personalization", { iconOpacity: 1 }, loadSettings)),
    makeSlider("slTitleOpacity", "标题透明度", Math.round((settingsData?.personalization?.titleOpacity ?? 1) * 100), 0, 100, 1, (v) => v + "%", (v) =>
      writeSettings("personalization", { titleOpacity: v / 100 })),
    makeButton("标题透明度恢复默认", "secondary", () =>
      writeSettings("personalization", { titleOpacity: 1 }, loadSettings)),
    makeSelect("selArrow", "快捷方式小箭头", String(data.shortcutArrowMode),
      { "0": "默认", "1": "全部隐藏", "2": "全部显示" }, (v) =>
      writeSettings("display", { shortcutArrowMode: parseInt(v) })),
    makeSwitch("swBeautify", "图标美化", data.iconBeautifyEnabled, (e) => {
      writeSettings("display", { iconBeautifyEnabled: e.target.checked });
      loadSettings();
    }),
    ...(data.iconBeautifyEnabled ? [
      makeSelect("selBfMode", "美化模式", String(data.iconBeautifyMode),
        { "0": "智能", "1": "缩小加背景" }, (v) =>
        writeSettings("display", { iconBeautifyMode: parseInt(v) })),
      makeSelect("selBfPreset", "背景预设", String(data.iconBeautifyBgPreset),
        { "1": "默认灰", "2": "白色光晕", "3": "蓝色渐变", "4": "暖色渐变", "5": "深色玻璃", "0": "自定义" }, (v) => {
        writeSettings("display", { iconBeautifyBgPreset: parseInt(v) }, loadSettings);
      }),
      ...(data.iconBeautifyBgPreset === 0 ? [
        makeColorPicker("cpBfStart", "背景色", data.iconBeautifyBgStartR, data.iconBeautifyBgStartG, data.iconBeautifyBgStartB, (r, g, b) =>
          writeSettings("display", { iconBeautifyBgStartR: r, iconBeautifyBgStartG: g, iconBeautifyBgStartB: b })),
        makeSlider("slBfOpacity", "背景不透明度", Math.round(data.iconBeautifyBgOpacity * 100), 0, 100, 1, (v) => v + "%", (v) =>
          writeSettings("display", { iconBeautifyBgOpacity: v / 100 })),
        makeSwitch("swBfGrad", "启用渐变背景", data.iconBeautifyGradientEnabled, (e) => {
          writeSettings("display", { iconBeautifyGradientEnabled: e.target.checked });
          loadSettings();
        }),
        ...(data.iconBeautifyGradientEnabled ? [
          makeColorPicker("cpBfEnd", "渐变末端色", data.iconBeautifyBgEndR, data.iconBeautifyBgEndG, data.iconBeautifyBgEndB, (r, g, b) =>
            writeSettings("display", { iconBeautifyBgEndR: r, iconBeautifyBgEndG: g, iconBeautifyBgEndB: b })),
          makeSelect("selBfDir", "渐变方向", String(data.iconBeautifyGradientDirection),
            { "0": "上下", "1": "左右", "2": "左上→右下", "3": "左下→右上" }, (v) =>
            writeSettings("display", { iconBeautifyGradientDirection: parseInt(v) })),
        ] : []),
      ] : []),
    ] : []),
  ]));
}

// ── 系统任务栏主题 (原外观页"系统外观"区) ──
const TASKBAR_THEMES = {
  "0": "Windows 原生", "1": "跟随全局主题", "2": "深色", "3": "浅色",
  "4": "深色毛玻璃", "5": "浅色毛玻璃", "6": "深色亚克力", "7": "浅色亚克力",
  "8": "自定义", "9": "透明"
};
function taskbarThemeModeOf(t) {
  if (!t.backdropEnabled) return 0;
  if (t.followPersonalization) return 1;
  const preset = t.appearancePreset;
  if (preset === 9) return 8;
  return ({ 0: 2, 1: 3, 6: 4, 7: 5, 10: 6, 11: 7 })[preset] || 2;
}
function appendTaskbarCard(el) {
  const t = settingsData?.taskbar;
  if (!t) return;
  const d = settingsData?.dock;
  const mode = taskbarThemeModeOf(t);
  const card = makeSettingCard("系统任务栏", []);
  const body = card.querySelector(".card-body");

  const rows = [];
  rows.push(makeSelect("selTbTheme", "任务栏主题", String(mode), TASKBAR_THEMES, (v) =>
    writeSettings("taskbar", { themeMode: parseInt(v) }, loadSettings)));

  if (mode !== 0) {
    if (mode === 8) {
      rows.push(makeSelect("selTbCt", "内容颜色主题", String(t.contentTheme < 0 ? t.appearanceContentTheme : t.contentTheme),
        { "0": "浅色", "1": "深色" }, (v) =>
        writeSettings("taskbar", { contentTheme: parseInt(v) })));
    } else {
      rows.push(makeSelect("selTbCt", "内容颜色主题", String(t.contentTheme + 1),
        { "0": "跟随主题", "1": "浅色", "2": "深色" }, (v) =>
        writeSettings("taskbar", { contentTheme: parseInt(v) - 1 })));
    }
  }
  if (mode === 8) {
    rows.push(makeColorPicker("cpTbBg", "背景色", t.appearanceBgR, t.appearanceBgG, t.appearanceBgB, (r, g, b) =>
      writeSettings("taskbar", { appearanceBgR: r, appearanceBgG: g, appearanceBgB: b })));
    rows.push(makeColorPicker("cpTbBorder", "边框色", t.appearanceBorderR, t.appearanceBorderG, t.appearanceBorderB, (r, g, b) =>
      writeSettings("taskbar", { appearanceBorderR: r, appearanceBorderG: g, appearanceBorderB: b })));
    rows.push(makeSlider("slTbAlpha", "背景透明度", Math.round(t.appearanceAlpha * 100), 0, 100, 1, (v) => v + "%", (v) =>
      writeSettings("taskbar", { appearanceAlpha: v / 100 })));
    rows.push(makeSlider("slTbBAlpha", "边框透明度", Math.round(t.appearanceBorderAlpha * 100), 0, 100, 1, (v) => v + "%", (v) =>
      writeSettings("taskbar", { appearanceBorderAlpha: v / 100 })));
    rows.push(makeSwitch("swTbGlass", "毛玻璃", t.appearanceGlassEnabled, (e) => {
      writeSettings("taskbar", { appearanceGlassEnabled: e.target.checked });
      loadSettings();
    }));
    if (t.appearanceGlassEnabled) {
      rows.push(makeSlider("slTbBlur", "模糊半径", t.appearanceGlassBlurRadius, 4, 48, 1, (v) => v + "px", (v) =>
        writeSettings("taskbar", { appearanceGlassBlurRadius: v })));
      rows.push(makeSwitch("swTbAcrylic", "亚克力噪点", t.appearanceAcrylicEnabled, (e) =>
        writeSettings("taskbar", { appearanceAcrylicEnabled: e.target.checked })));
    }
  }
  body.append(...rows);

  // 动态规则
  const dynNames = { dynamicVisibleWindow: "有可见窗口时", dynamicMaximizedWindow: "有最大化窗口时", dynamicShellUi: "显示 Shell UI 时" };
  for (const [key, label] of Object.entries(dynNames)) {
    const r = t[key];
    if (!r) continue;
    const dynCard = makeSettingCard(label, [
      makeSwitch(`sw-${key}`, "启用规则", r.enabled, (e) => {
        writeSettings("taskbar", { [key]: { enabled: e.target.checked } });
        loadSettings();
      }),
      ...(r.enabled ? [
        makeSelect(`sel-${key}-mode`, "切换主题", String(r.themeMode), TASKBAR_THEMES, (v) =>
          writeSettings("taskbar", { [key]: { themeMode: parseInt(v) } })),
        makeSelect(`sel-${key}-ct`, "内容颜色", String(r.contentTheme + 1),
          { "0": "跟随主题", "1": "浅色", "2": "深色" }, (v) =>
          writeSettings("taskbar", { [key]: { contentTheme: parseInt(v) - 1 } })),
      ] : []),
    ]);
    body.appendChild(dynCard);
  }

  body.appendChild(makeSettingCard("Windows 系统外观", [
    makeSelect("selWinTheme", "系统面板", t.windowsSystemLightTheme ? "0" : "1",
      { "0": "浅色", "1": "深色" }, (v) =>
      writeSettings("taskbar", { windowsSystemLightTheme: v === "0" })),
    makeButton("重启资源管理器", "secondary", () =>
      bridge.call("settings.action", { action: "restartExplorer" })),
  ]));

  el.append(card);

  if (d) {
    const policyValue = (d.taskbarPolicy === "autoHide")
      ? "autoHide" : "keep";
    el.append(makeSettingCard("任务栏行为", [
      makeSelect("selTbPolicy", "系统任务栏处置", policyValue,
        { "keep": "保留（默认）", "autoHide": "自动隐藏" }, (v) =>
        writeSettings("dock", { taskbarPolicy: v })),
      makeSelect("selTbAlign", "任务栏对齐", String(d.taskbarAlignment),
        { "0": "靠左", "1": "居中" }, (v) =>
        writeSettings("dock", { taskbarAlignment: parseInt(v) })),
    ]));
  }
}

// ── 分类设置页 ──
function renderCategory(data) {
  const el = $("#set-category");
  if (!el || !data) return;
  el.innerHTML = "";

  el.append(makeSettingCard("显示", [
    makeSlider("slCatFont", "标签字号", data.tabFontSize, 12, 20, 0.5, (v) => v + "px", (v) =>
      writeSettings("category", { tabFontSize: v })),
  ]));

  const rulesCard = makeSettingCard("文件分类规则 <span class='hint'>按扩展名把文件归入分类</span>", []);
  const rb = rulesCard.querySelector(".card-body");
  rb.id = "catRulesBody";
  const rules = (data.rules || []).map((r, i) => `
    <div class="row" style="padding:6px 0;border-bottom:1px solid var(--border)" data-i="${i}">
      <input class="cat-label" type="text" style="flex:1" maxlength="64" value="${esc(r.label || "")}" placeholder="分类名">
      <input class="cat-ext" type="text" style="flex:1.4" maxlength="256" value="${esc(r.extensions || "")}" placeholder="扩展名, 如 .txt .md">
      <button class="btn secondary" data-act="del">删除</button>
    </div>`).join("");
  rb.innerHTML = rules + `
    <div class="row" style="padding:6px 0">
      <input id="newCatLabel" type="text" style="flex:1" maxlength="64" placeholder="新分类名">
      <input id="newCatExt" type="text" style="flex:1.4" maxlength="256" placeholder="扩展名, 如 .pdf .doc">
      <button class="btn" id="btnAddCat">添加</button>
    </div>
    <div class="row" style="margin-top:8px">
      <button class="btn" id="btnApplyCats">应用</button>
      <button class="btn secondary" id="btnResetCats">恢复默认</button>
      <span class="hint" id="catSaveHint"></span>
    </div>`;

  setTimeout(() => {
    const collectRules = () => {
      const out = [];
      rb.querySelectorAll("[data-i]").forEach(row => {
        const label = row.querySelector(".cat-label").value.trim();
        const ext = row.querySelector(".cat-ext").value.trim();
        if (!label && !ext) return;
        const orig = data.rules[parseInt(row.dataset.i)];
        out.push({ id: orig ? orig.id : `custom-${Date.now()}`, label, extensions: ext });
      });
      return out;
    };
    rb.querySelectorAll("[data-act=del]").forEach(btn => btn.addEventListener("click", () => {
      const idx = parseInt(btn.closest("[data-i]").dataset.i);
      const rules2 = collectRules();
      rules2.splice(idx, 1);
      writeSettings("category", { rules: rules2 }, loadSettings);
    }));
    $("#btnAddCat").addEventListener("click", () => {
      const label = $("#newCatLabel").value.trim() || "新分类";
      const ext = $("#newCatExt").value.trim();
      if (!ext) { toast("请输入扩展名"); return; }
      const rules2 = collectRules();
      rules2.push({ id: `custom-${Date.now()}`, label, extensions: ext });
      writeSettings("category", { rules: rules2 }, loadSettings);
    });
    $("#btnApplyCats").addEventListener("click", () => {
      writeSettings("category", { rules: collectRules() }, loadSettings);
      const h = $("#catSaveHint");
      if (h) { h.textContent = "已保存"; setTimeout(() => { h.textContent = ""; }, 2000); }
    });
    $("#btnResetCats").addEventListener("click", () =>
      writeSettings("category", { restoreDefaults: true }, loadSettings));
  }, 0);

  el.append(rulesCard);
}

// ── 组件管理页 (全量: 筛选/启停/卸载确认/回滚/旧版迁移/开发者工具) ──
const WIDGET_PERMISSION_ZH = {
  "desktop.action": "桌面操作", "desktop.read": "读取桌面",
  "everything.search": "Everything 搜索", "media.action": "媒体控制",
  "media.read": "读取媒体", "network.http": "网络访问",
  "system.read": "读取系统", "ui.contextMenu": "右键菜单", "ui.input": "输入",
  "ui.notify": "通知"
};
function permSummary(perms) {
  if (!perms || !perms.length) return "";
  const zh = perms.map(p => WIDGET_PERMISSION_ZH[p] || p);
  const desktop = zh.includes("桌面操作") || zh.includes("读取桌面");
  const media = zh.includes("媒体控制") || zh.includes("读取媒体");
  const rest = zh.filter(p => !["桌面操作", "读取桌面", "媒体控制", "读取媒体", "输入", "右键菜单"].includes(p));
  let out = [...rest];
  if (desktop) out.push("桌面访问");
  if (media) out.push("媒体访问");
  return out.join(", ");
}
let widgetFilter = 0; // 0=全部 1=内置 2=已安装 3=开发中
let widgetInstallPending = null; // {path, error} 待确认安装

async function renderWidgets() {
  const el = $("#set-widgets");
  if (!el) return;
  el.innerHTML = '<div class="card"><div class="card-body"><p class="hint">加载组件列表…</p></div></div>';
  let data;
  try {
    data = await bridge.call("widgets.list", {});
  } catch (e) {
    el.innerHTML = `<div class="card"><div class="card-body"><p class="hint">⚠ 加载组件失败: ${esc(e.message)}</p></div></div>`;
    return;
  }
  el.innerHTML = "";
  const packages = data.items || [];
  const active = packages.filter(p => p.active);

  // 管理操作
  el.append(makeSettingCard("组件管理", [
    makeButton("安装组件包…", "primary", async () => {
      const r = await bridge.call("widgets.action", { action: "installLocal" });
      if (r.confirm) {
        widgetInstallPending = r;
        toast("⚠ 需要确认: " + (r.error || "").substring(0, 80));
      } else if (r.ok) {
        toast("✅ 安装成功"); renderWidgets();
      } else if (r.error !== "cancelled") {
        toast("⚠ " + r.error);
      }
    }),
  ]));

  // 待确认安装弹层
  if (widgetInstallPending) {
    const conf = makeSettingCard("⚠ 安装确认", [
      document.createTextNode("该组件请求新的权限或来源变更:"),
      document.createElement("br"),
      document.createTextNode(widgetInstallPending.error || ""),
      document.createElement("br"),
      makeButton("确认安装", "primary", async () => {
        const r = await bridge.call("widgets.action", {
          action: "installLocalConfirmed", path: widgetInstallPending.path });
        widgetInstallPending = null;
        toast(r.ok ? "✅ 安装成功" : "⚠ " + r.error);
        renderWidgets();
      }),
      makeButton("取消", "secondary", () => { widgetInstallPending = null; renderWidgets(); }),
    ]);
    el.append(conf);
  }

  // 筛选标签 + 我的组件
  const counts = {
    0: active.length,
    1: active.filter(p => p.builtin).length,
    2: active.filter(p => !p.builtin && !p.development).length,
    3: active.filter(p => p.development).length,
  };
  if ((widgetFilter === 1 && !counts[1]) || (widgetFilter === 2 && !counts[2]) || (widgetFilter === 3 && !counts[3]))
    widgetFilter = 0;
  const filterCard = makeSettingCard("我的组件", []);
  const fb = filterCard.querySelector(".card-body");
  const tabs = [["全部", 0], ["内置", 1], ["已安装", 2], ["开发中", 3]]
    .filter(([n, k]) => k === 0 || counts[k] > 0)
    .map(([n, k]) => `<button class="btn ${widgetFilter === k ? "" : "secondary"}" data-f="${k}">${n} ${counts[k]}</button>`).join(" ");
  fb.innerHTML = `<div class="row">${tabs}</div><div id="widgetList"></div>`;
  fb.querySelectorAll("[data-f]").forEach(b => b.addEventListener("click", () => {
    widgetFilter = parseInt(b.dataset.f); renderWidgets();
  }));
  const listDiv = fb.querySelector("#widgetList");
  const visible = active.filter(p =>
    widgetFilter === 0 ||
    (widgetFilter === 1 && p.builtin) ||
    (widgetFilter === 2 && !p.builtin && !p.development) ||
    (widgetFilter === 3 && p.development));
  listDiv.innerHTML = visible.length ? visible.map((p, i) => `
    <div class="row" style="padding:8px 0;border-bottom:1px solid var(--border)" data-i="${i}">
      <div style="flex:1;min-width:0">
        <div><b>${esc(p.name)}</b> <span class="hint">v${esc(p.version)}</span>
          <span class="hint">${p.builtin ? "内置" : p.development ? "开发中" : p.enabled ? "启用" : "已禁用"}</span></div>
        ${p.description ? `<div class="hint" style="font-size:12px">${esc(p.description)}</div>` : ""}
        ${permSummary(p.permissions) ? `<div class="hint" style="font-size:11px">权限: ${esc(permSummary(p.permissions))}</div>` : ""}
      </div>
      ${(!p.builtin && !p.development) ? `
        <button class="btn secondary" data-act="toggle">${p.enabled ? "禁用" : "启用"}</button>
        <button class="btn danger" data-act="uninstall">卸载</button>` : ""}
    </div>`).join("") : '<span class="hint">没有组件</span>';
  listDiv.querySelectorAll("[data-act]").forEach(btn => btn.addEventListener("click", async () => {
    const p = visible[parseInt(btn.closest("[data-i]").dataset.i)];
    if (btn.dataset.act === "toggle") {
      const r = await bridge.call("widgets.action", { action: "setEnabled", id: p.id, enabled: !p.enabled });
      if (!r.ok) toast("⚠ " + (r.error || "失败"));
      renderWidgets();
    } else {
      // 卸载确认 (旧页为模态确认框)
      if (btn.textContent === "卸载") {
        btn.textContent = "确认卸载?";
        setTimeout(() => { if (btn.isConnected) btn.textContent = "卸载"; }, 2500);
        return;
      }
      const r = await bridge.call("widgets.action", { action: "uninstall", id: p.id });
      if (!r.ok) toast("⚠ " + (r.error || "卸载失败"));
      renderWidgets();
    }
  }));
  el.append(filterCard);

  // 旧版本回滚
  const older = packages.filter(p => !p.active && !p.builtin && !p.development);
  if (older.length) {
    const rollCard = makeSettingCard(`旧版本 (${older.length})`, []);
    const rc = rollCard.querySelector(".card-body");
    rc.innerHTML = older.map((p, i) => `
      <div class="row" style="padding:6px 0">
        <span style="flex:1">${esc(p.name)} <span class="hint">v${esc(p.version)}</span></span>
        <button class="btn secondary" data-i="${i}">回滚到此版本</button>
      </div>`).join("");
    rc.querySelectorAll("button").forEach(b => b.addEventListener("click", async () => {
      const p = older[parseInt(b.dataset.i)];
      const r = await bridge.call("widgets.action", { action: "rollback", id: p.id, version: p.version });
      toast(r.ok ? "✅ 已回滚" : "⚠ " + (r.error || "失败"));
      renderWidgets();
    }));
    el.append(rollCard);
  }

  // 旧版组件迁移
  const legacy = data.legacy || [];
  if (legacy.length) {
    el.append(makeSettingCard(`旧版组件 (${legacy.length} 个待迁移)`, [
      document.createTextNode("检测到旧版桌面组件, 迁移后才能在组件系统中使用。"),
      makeButton("全部迁移", "primary", async () => {
        const r = await bridge.call("widgets.action", { action: "migrateLegacyAll" });
        toast(`已迁移 ${r.migrated}/${r.total}` + (r.failures ? "\n" + r.failures : ""));
        renderWidgets();
      }),
    ]));
  }

  // 开发者工具
  const devCard = makeSettingCard("开发者工具", [
    makeButton("打开组件开发文件夹", "secondary", () =>
      bridge.call("widgets.action", { action: "openDevFolder" })),
    makeButton("打开组件制作 Skill", "secondary", () =>
      bridge.call("widgets.action", { action: "openBuildSkill" })),
  ]);
  el.append(devCard);
}

// ── 备份与迁移页 (全量) ──
function renderBackup(data) {
  const el = $("#set-backup");
  if (!el) return;
  el.innerHTML = "";

  const layoutCard = makeSettingCard("布局备份", []);
  const lb = layoutCard.querySelector(".card-body");
  lb.innerHTML = `<div class="row">
      <input id="backupName" type="text" maxlength="40" placeholder="备份名称(可选)" style="flex:1">
      <button class="btn" id="btnBackupCreate">保存当前布局</button>
      <button class="btn secondary" id="btnOpenData">打开数据文件夹</button>
    </div><div id="layoutBackupList" class="hint">加载中…</div>`;
  el.appendChild(layoutCard);

  const fullCard = makeSettingCard("完整数据备份 <span class='hint'>备份布局/设置/组件/壁纸配置</span>", []);
  const fbc = fullCard.querySelector(".card-body");
  fbc.innerHTML = `<div class="row">
      <button class="btn" id="btnFullCreate">创建完整备份</button>
      <button class="btn secondary" id="btnFullImport">从备份文件导入</button>
      <button class="btn secondary" id="btnFullOpen">打开备份文件夹</button>
    </div><div id="fullBackupList" class="hint">加载中…</div>`;
  el.appendChild(fullCard);

  el.append(makeSettingCard("数据迁移", [
    document.createTextNode("把其他 NeatPane/桌面整理工具的数据迁移到当前目录。"),
    makeButton("迁移所有数据", "primary", () =>
      bridge.call("settings.backup", { action: "full.create" }).then(() => {
        toast("已开始迁移"); loadSettings();
      })),
    makeButton("打开数据文件夹", "secondary", () =>
      bridge.call("settings.action", { action: "openDataFolder" })),
    makeButton("重启资源管理器", "secondary", () =>
      bridge.call("settings.action", { action: "restartExplorer" })),
  ]));

  setTimeout(() => {
    $("#btnBackupCreate").addEventListener("click", async () => {
      const name = $("#backupName").value.trim();
      await bridge.call("settings.backup", { action: "create", name: name || undefined });
      $("#backupName").value = "";
      loadBackupList();
    });
    $("#btnOpenData").addEventListener("click", () =>
      bridge.call("settings.action", { action: "openDataFolder" }));
    $("#btnFullCreate").addEventListener("click", async () => {
      await bridge.call("settings.backup", { action: "full.create" });
      toast("✅ 完整备份已创建");
      loadBackupList();
    });
    $("#btnFullImport").addEventListener("click", async () => {
      await bridge.call("settings.backup", { action: "full.import" });
      loadBackupList();
    });
    $("#btnFullOpen").addEventListener("click", () =>
      bridge.call("settings.backup", { action: "full.openFolder" }));
    loadBackupList();
  }, 0);
}

async function loadBackupList() {
  try {
    const r = await bridge.call("settings.backup", { action: "list" });
    const lb = $("#layoutBackupList");
    if (lb) {
      if (r.items && r.items.length) {
        lb.innerHTML = r.items.map((b, i) => `<div class="row" style="padding:4px 0">
          <span style="flex:1">${esc(b.name)}</span>
          <button class="btn secondary" data-idx="${i}" data-action="restore">恢复</button>
          <button class="btn secondary" data-idx="${i}" data-action="delete">删除</button>
        </div>`).join("");
        lb.querySelectorAll("[data-action]").forEach(btn => btn.addEventListener("click", async () => {
          await bridge.call("settings.backup", {
            action: btn.dataset.action, filename: r.items[parseInt(btn.dataset.idx)].filename });
          loadBackupList();
        }));
      } else lb.innerHTML = '<span class="hint">尚无布局备份</span>';
    }
    const fb = $("#fullBackupList");
    if (fb) {
      if (r.fullItems && r.fullItems.length) {
        fb.innerHTML = r.fullItems.map((b, i) => `<div class="row" style="padding:4px 0">
          <span style="flex:1">${esc(b.createdAt)} (${b.fileCount} 文件, ${(b.totalBytes / 1048576).toFixed(1)}MB)</span>
          <button class="btn secondary" data-idx="${i}" data-action="full.restore">恢复</button>
          <button class="btn secondary" data-idx="${i}" data-action="full.export">导出</button>
          <button class="btn secondary" data-idx="${i}" data-action="full.open">打开</button>
          <button class="btn danger" data-idx="${i}" data-action="full.delete">删除</button>
        </div>`).join("");
        fb.querySelectorAll("[data-action]").forEach(btn => btn.addEventListener("click", async () => {
          await bridge.call("settings.backup", {
            action: btn.dataset.action, id: r.fullItems[parseInt(btn.dataset.idx)].id });
          loadBackupList();
        }));
      } else fb.innerHTML = '<span class="hint">尚无完整备份</span>';
    }
  } catch { /* 忽略 */ }
}

// ── 关于页 (全量: 描述/作者/版权/链接/第三方库/版本彩蛋) ──
function renderAbout(data) {
  const el = $("#set-about");
  if (!el || !data) return;
  el.innerHTML = "";

  el.append(makeSettingCard("关于 NeatPane", [
    document.createTextNode("简洁、高效的 Windows 桌面整理工具: 自动分类、Dock 栏、动态壁纸与小组件。"),
  ]));

  el.append(makeSettingCard("作者与版权", [
    document.createTextNode("作者: gjy945"),
    document.createElement("br"),
    document.createTextNode("版权所有 © gjy945 · 保留所有权利"),
  ]));

  const linkCard = makeSettingCard("相关链接", []);
  const lk = linkCard.querySelector(".card-body");
  lk.innerHTML = `
    <div class="row"><span style="flex:1">GitHub 主页</span><button class="btn secondary" data-url="https://github.com/gjy945/">打开</button></div>
    <div class="row"><span style="flex:1">项目发布页 (Releases)</span><button class="btn secondary" data-url="https://github.com/gjy945/NeatPane/releases">打开</button></div>
    <div class="row"><span style="flex:1">项目源码</span><button class="btn secondary" data-url="https://github.com/gjy945/NeatPane">打开</button></div>`;
  lk.querySelectorAll("[data-url]").forEach(b => b.addEventListener("click", () =>
    bridge.call("settings.action", { action: "openUrl", url: b.dataset.url })));
  el.append(linkCard);

  const verCard = makeSettingCard("版本", []);
  const vb = verCard.querySelector(".card-body");
  vb.innerHTML = `<div class="row"><span style="flex:1">NeatPane v${esc(data.version)}</span>
    <button class="btn secondary" id="btnVerClick">${settingsData?.debug?.unlocked ? "调试已解锁" : "版本"}</button></div>
    <div class="row"><span style="flex:1">检查更新</span><button class="btn" id="btnCheckUp">检查</button></div>`;
  vb.querySelector("#btnVerClick").addEventListener("click", async () => {
    const r = await bridge.call("settings.action", { action: "debug.unlock" });
    if (r.unlocked) { toast("调试页已解锁"); loadSettings(); }
  });
  vb.querySelector("#btnCheckUp").addEventListener("click", async () => {
    const r = await bridge.call("settings.action", { action: "checkUpdate" });
    toast(`当前版本 v${r.version}`);
  });
  el.append(verCard);

  const libsCard = makeSettingCard("第三方库", []);
  const lc = libsCard.querySelector(".card-body");
  lc.innerHTML = `
    <div class="hint" style="padding:2px 0">Everything SDK (MIT) · Dear ImGui (MIT) · Lua (MIT) · spdlog (MIT) · pinyin-data (MIT)</div>
    <div class="hint" style="padding:2px 0">TranslucentTB (GPL-3.0-only, 修改部分)</div>`;
  el.append(libsCard);

  // 调试页 (解锁后显示)
  if (settingsData?.debug?.unlocked) {
    el.append(makeSettingCard("调试 (实验性)", [
      makeSwitch("swAnimDiag", "动画诊断", settingsData.debug.animationDiagnosticsEnabled, async (e) => {
        await writeSettings("debug", { animationDiagnosticsEnabled: e.target.checked });
        const r = await bridge.call("settings.action", { action: "debug.diagnostics" });
        if (r.status) toast(r.status);
      }),
      makeButton("触发崩溃测试", "danger", () =>
        bridge.call("settings.action", { action: "debug.crashTest" })),
    ]));
  }
}

// 设置页初始化
async function initSettings() {
  // 首次加载设置
  await loadSettings();
  // 默认显示"通用"分组
  const first = $$("#settingsNav .set-nav")[1] || $$("#settingsNav .set-nav")[0];
  if (first) first.click();
}

async function loadState() {
  const st = await bridge.call("wallpaper.state");
  currentWallpaperPath = st.currentPath || "";
  $("#volSlider").value = Math.round((st.volume || 0) * 100);
  $("#volLabel").textContent = `${Math.round((st.volume || 0) * 100)}%`;
  $("#volMute").checked = st.muted;
  $("#wpCurrent").textContent = st.active
    ? (st.playing ? "正在播放" : "已设置") : "未设置";
  $$("#ruleTable tbody tr").forEach(tr => {
    const select = tr.querySelector("select");
    if (select) select.value = st.rules[tr.dataset.rule];
  });
}

function buildRuleSelectors() {
  $$("#ruleTable tbody tr").forEach(tr => {
    const td = tr.querySelector("td:last-child");
    const select = document.createElement("select");
    const isAudio = tr.dataset.rule === "audio";
    (isAudio ? RULE_ACTIONS : RULE_ACTIONS.slice(0, 3)).forEach((name, i) => {
      const opt = document.createElement("option");
      opt.value = i; opt.textContent = name;
      select.appendChild(opt);
    });
    select.addEventListener("change", async () => {
      const rules = {};
      rules[tr.dataset.rule] = Number(select.value);
      await bridge.call("wallpaper.rules", { rules });
    });
    td.appendChild(select);
  });
}

let volTimer = 0;
$("#volSlider").addEventListener("input", (e) => {
  $("#volLabel").textContent = `${e.target.value}%`;
  clearTimeout(volTimer);
  volTimer = setTimeout(() =>
    bridge.call("wallpaper.volume",
      { volume: Number(e.target.value) / 100 }), 200);
});
$("#volMute").addEventListener("change", (e) =>
  bridge.call("wallpaper.volume", { muted: e.target.checked }));

$("#btnStop").addEventListener("click", async () => {
  await bridge.call("wallpaper.stop");
  loadState();
});

/* ── 壁纸定时轮换 ─────────────────────────── */

async function loadRotation() {
  try {
    const r = await bridge.call("rotation.read", {});
    $("#rotEnable").checked = !!r.enabled;
    $("#rotInterval").value = String(r.intervalMinutes || 30);
    $("#rotOrder").value = String(r.order || 0);
    $("#rotLocal").checked = !!r.includeLocal;
    $("#rotDownloads").checked = !!r.includeDownloads;
    $("#rotWorkshop").checked = !!r.includeWorkshop;
    $("#rotStatus").textContent =
      r.enabled ? (r.running ? "轮换运行中" : "已启用") : "未启用";
    $("#rotCandidates").textContent = `参与轮换 ${r.candidates || 0} 张`;
  } catch (e) { /* 读失败不阻塞设置页 */ }
}

async function saveRotation() {
  try {
    const r = await bridge.call("rotation.write", {
      enabled: $("#rotEnable").checked,
      intervalMinutes: Number($("#rotInterval").value),
      order: Number($("#rotOrder").value),
      includeLocal: $("#rotLocal").checked,
      includeDownloads: $("#rotDownloads").checked,
      includeWorkshop: $("#rotWorkshop").checked,
    });
    if (r && r.error) toast("⚠ " + r.error);
    await loadRotation(); // 回显运行态/候选数
  } catch (e) { toast("⚠ 保存轮换设置失败: " + e.message); }
}

["#rotEnable", "#rotInterval", "#rotOrder",
 "#rotLocal", "#rotDownloads", "#rotWorkshop"].forEach(sel =>
  $(sel).addEventListener("change", () => { saveRotation(); }));

$("#btnRotNext").addEventListener("click", async () => {
  try {
    const r = await bridge.call("rotation.advance", {});
    if (r && r.error) toast("⚠ " + r.error);
    else toast("▶ 已切换到下一张壁纸");
  } catch (e) { toast("⚠ " + e.message); }
});

/* ── 状态栏实时刷新 (C++ 1s 推送) ─────────── */

bridge.on("status", (data) => {
  $("#sbMem").textContent =
    `${(Number(data.memoryMb) || 0).toFixed(1)} MB`;
  const play = $("#sbPlay");
  play.textContent = data.playing ? "壁纸播放中" : "壁纸已停止";
  play.classList.toggle("playing", !!data.playing);
});

/* ── 启动 ───────────────────────────────── */

(async () => {
  try {
    const info = await bridge.call("host.info");
    $("#sbVersion").textContent = `NeatPane ${info.version}`;
    // 版本信息改由设置页"关于"分组渲染(settings.read about.version)
    if (info.dark === false)
      document.body.dataset.theme = "light";
  } catch { /* 主机信息失败不阻塞界面 */ }
  buildRuleSelectors();
    await Promise.all([resetList(), loadState()]);
    // 设置页初始化
    initSettings();
    // 轮换设置加载(壁纸组卡片)
    loadRotation();
    dismissBootSplash();
  })();

/* 启动 splash 淡出: 初始化完成后移除(index.html 内嵌的加载占位,
   与 C++ 侧"正在打开设置"动画接力, 避免页面加载期空白)。
   双保险: 8s 超时强制隐藏, 防初始化卡住时 splash 永不消失。 */
function dismissBootSplash() {
  const splash = document.getElementById("bootSplash");
  if (!splash) return;
  splash.classList.add("hide");
  setTimeout(() => splash.remove(), 300);
}
setTimeout(() => {
  const splash = document.getElementById("bootSplash");
  if (splash) { splash.classList.add("hide");
    setTimeout(() => splash.remove(), 300); }
}, 8000);
