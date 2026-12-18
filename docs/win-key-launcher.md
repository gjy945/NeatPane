# 自定义 Win 键启动与搜索面板（Custom Win-Key Launcher & Search Panel）

本文档描述 NeatPane 桌面工具的自定义启动/搜索面板：单按 Windows 键（Start 菜单触发时机）或备用热键
`Ctrl+Alt+Space`（被占用时自动回退到 `Ctrl+Alt+K` → `Ctrl+Alt+Q` → `Ctrl+Shift+P`）、Dock 搜索槽唤出。面板把「启动器默认态」与「一体化轻量搜索」融合在同一个紧凑浮层里，
不复刻臃肿开始菜单。

关键取舍（已与用户确认）：

- **统一入口**：Dock 搜索槽与 Win 键 / 备用热键打开同一个面板，替换原有 `quick_search` 单列表弹窗。
- **默认安全**：Win 键单按接管默认**关闭**；备用热键 `Ctrl+Alt+Space` 默认**开启**；Dock 搜索图标随时可点。
  三个入口都在设置页与托盘菜单可一键切换。
- **常用项分层混排**：显式固定（Pinned）→ 本地高频（Frequent，频次 + 时间衰减）→ 冷启动兜底
  （Dock 条目 → 集合成员 → 开始菜单应用）。同一解析目标去重；最多 12 项。
- **视觉与输入基座**：沿用 `modern_menu` 的 `UpdateLayeredWindow` + DWM 亚克力/圆角/阴影方案与
  `WH_KEYBOARD_LL` 状态机，渲染使用 GDI 到 32bpp DIB（浅色清透为主，深色主题兼容）。

---

## 1. 面板布局与视觉规格书

### 1.1 窗口与尺寸（DIP，按显示器 DPI 缩放）

| 项目 | 规格 |
| --- | --- |
| 面板宽度 | 720（工作区不足时收窄：`min(720, work_w - 32)`，下限 420） |
| 启动器态高度 | 392 |
| 搜索态高度 | 536（高度变化以 160ms 缓动过渡，底部锚点固定） |
| 圆角 | 16（直径 32） |
| 投影留白 | 24（窗口尺寸 = 面板 + 48，用于解析阴影） |
| 面板内边距 | 左右 20，顶部 16，底部 12 |
| 搜索输入区 | 高 52，圆角 14；左侧搜索图标 18；右侧清空按钮（有查询时）或 `ESC` 弱徽章 |
| 分割线 | 1px，位于搜索区下方 12 |
| 结果行 | 高 56，圆角 10，左右缩进 12 |
| 启动器网格 | 6 列 × 2 行，单元 108×92；图标块 44×44（圆角 12），名称 14px 单行省略 |
| 底部动作位 | 高 40；左侧「设置」「刷新」文字按钮，右侧极弱热键状态文字 |

### 1.2 双态结构

**启动器默认态（空查询）**

```
┌──────────────────────────────────────────────┐
│  🔍  搜索应用、文件、集合或工具…        [ESC] │
├──────────────────────────────────────────────┤
│  常用                                          │
│  ┌────┐ ┌────┐ ┌────┐ ┌────┐ ┌────┐ ┌────┐  │
│  │ ▣  │ │ ▣  │ │ ▣  │ │ ▣  │ │ ▣  │ │ ▣  │  │
│  │名称│ │名称│ │名称│ │名称│ │名称│ │名称│  │
│  └────┘ └────┘ └────┘ └────┘ └────┘ └────┘  │
│  ┌────┐ ┌────┐ …（第二行，共 6~12 项）        │
│ 设置   刷新                 Ctrl+Alt+Space / 实际热键 │
└──────────────────────────────────────────────┘
```

- 固定项排在前面（右上角可画一个极弱的小圆点/图钉标记），动态补位项在后。
- 右键：`固定到首页` / `取消固定`；动态项额外提供 `从常用中隐藏`（持久化黑名单）；
  有路径的项提供 `打开文件所在位置`、`复制路径`。
- 不展示长路径；路径类目标（文件/应用）只显示短名称与类型标签。

**搜索结果态（输入关键词后）**

```
┌──────────────────────────────────────────────┐
│  🔍  记事本                              [×]  │
├──────────────────────────────────────────────┤
│  ┌────┐ 记事本                         [应用] │
│  └────┘                                       │
│  ┌────┐ notes.txt                      [文件] │
│  └────┘                                       │
│  …                                            │
│ 设置   刷新                 Ctrl+Alt+Space / 实际热键 │
└──────────────────────────────────────────────┘
```

- 结果项：32×32 圆角图标块 + 名称（15px 半粗，单行省略）+ 右侧极小类型标签（`应用` / `集合` / `工具` /
  `文件` / `桌面`）。完整路径不铺在行内，仅右键菜单首行（弱化展示）与「复制路径 / 打开文件所在位置」按需提供。
- 空结果：居中弱化提示「未找到匹配项」，次级小字「试试应用名、文件名或拼音首字母」；不弹任何模态框。
- Everything 不可用：静默跳过远端结果，不显示错误条；本地检索仍然工作（无感降级）。
- 最多展示 60 条结果，列表可视约 7 行，滚轮 / 方向键 / PageUp / PageDown 滚动。

### 1.3 浅色 / 深色配色与层级

| 语义 | 浅色 | 深色 |
| --- | --- | --- |
| 面板底色 | RGB(247,249,252) α≈0.90 | RGB(30,33,40) α≈0.92 |
| 边框 | RGB(255,255,255) 高光 + RGB(0,0,0,18) 细线（1px） | RGB(255,255,255,16) |
| 搜索输入框底色 | RGB(255,255,255) | RGB(42,46,56) |
| 主文字 | RGB(24,27,32) | RGB(240,243,248) |
| 次文字 / 占位 | RGB(98,106,120) | RGB(154,164,180) |
| 分割线 | RGB(0,0,0,14) | RGB(255,255,255,18) |
| 悬停态 | RGB(0,0,0,10) tint 圆角块 | RGB(255,255,255,16) |
| 键盘选中态 | RGB(0,120,212,28) + 1px 淡描边 | RGB(96,165,250,40) |
| 类型标签 | 主色弱化 + 8% 背景胶囊 | 同色系低饱和 |
| 阴影 | 柔和黑色 α≈34，24px 内二次衰减 | 同 |

主题解析复用 `modern_menu_appearance_rules::is_light_theme`（跟随个性化设置 / 系统 AppsUseLightTheme），
DPI 由 `GetDpiForMonitor(MDT_EFFECTIVE_DPI)` 获取并全程用 `MulDiv` 缩放。

### 1.4 多屏、高 DPI 与防越界定位

1. **锚定显示器**：优先取前台窗口所在显示器；若前台是桌面壳层（`Progman` / `WorkerW` /
   `Shell_TrayWnd`）或本应用窗口，则回退到光标所在显示器。
2. **工作区**：`GetMonitorInfoW().rcWork`（已排除系统任务栏）。
3. **Dock 避让**：若 NeatPane 自身的 Dock 容器可见，且其顶部位于工作区下缘附近，则把安全底边收敛到
   `min(work.bottom - 16, dock.top - 16)`。
4. **尺寸**：`w = clamp(720, 420, work_w - 32) * dpi/96`；高度取 392/536 并受 `work_h - 32` 限制。
5. **坐标**：
   - `left = work.left + (work_w - w) / 2`
   - `panel_bottom = safe_bottom - 16 * dpi/96`
   - `top = max(work.top + 12 * dpi/96, panel_bottom - h)`
   - 高度动画时保持 `panel_bottom` 不变，仅重算 `top`，视觉上始终贴靠任务栏/Dock 上方。
6. 坐标使用虚拟屏幕坐标（支持负坐标副屏），所有尺寸四舍五入到像素。

### 1.5 动效（120–240ms，ease-out）

- 呼出：160ms，`ease-out-cubic`，整体透明度 0→1，垂直位移 10 DIP→0。
- 收起：120ms，`ease-out-cubic`，透明度 1→0，位移 0→6 DIP；完成后销毁窗口，不残留焦点。
- 双态切换：高度 160ms 插值 + 内容 140ms 从面板底色淡入（颜色插值），无闪烁放大。
- 光标闪烁：530ms；仅动画期间运行 16ms 定时器，静止后只保留闪烁定时器。

---

## 2. Win 键单按拦截与面板状态机设计

### 2.1 判定时序（`WH_KEYBOARD_LL`）

```
键盘事件 ──► 钩子启用? ──否─► CallNextHookEx（零开销放行）
                │是
             注入事件? ──是─► 放行
                │否
       ┌────────┴─────────┐
   Win 按下              Win 抬起             其它键
       │                    │                   │
 已有 Win 跟踪? ──是─► chord=是,放行     若正在跟踪 Win:
       │否                                任何其它键按下 → chord=是
 已有 Ctrl/Alt/Shift 按住? ──是─► chord=是,记录 down,放行
       │否
  记录 down=Win, chord=否, down_tick=now, 放行（不拦截按下）
                                              │
                                       Win 抬起时:
                                         chord=否 且未超时 且前台非全屏独占?
                                           ├─ 是 ─► 吞掉 Win-up（返回 1）
                                           │         PostMessage(control, WM_WIN_KEY_LAUNCHER)
                                           └─ 否 ─► 放行（系统行为完整保留）
```

- 只吞 **Win 抬起**：Win 按下必须先放行，否则 `Win+E / Win+L / Win+D / Win+Shift+S / Win+Tab / Win+I /
  Win+X` 等组合键会被系统忽略。只要跟踪期间出现任何其它键，`chord=true`，Win-up 一律放行。
- Win 按下时若 Ctrl/Alt/Shift 或另一枚 Win 已经按住，直接视为组合键（`chord=true`），不拦截。
- Win 自动重复（按住时的重复 KEYDOWN）不改变状态。
- 注入事件（`LLKHF_INJECTED`）直接放行，不受钩子影响。
- **全屏独占保护**：单独释放 Win 时若前台窗口是非壳层、覆盖整块显示器的窗口（游戏/全屏视频），不吞事件，
  维持系统默认行为，避免在独占应用上弹出浮层。
- **防卡键**：
  - 状态机全部在钩子线程本地 `thread_local!` 中，无锁、无分配、无 IO；回调只访问原子开关与本地状态。
  - 任意事件前检查 `now - down_tick > 8000ms` → 超时复位。
  - 禁用接管、注销钩子、面板销毁、应用退出、`WM_DESTROY` 时强制 `reset()`。
  - 钩子只负责判定与 `PostMessage`；打开面板、检索、Shell 调用全部在主线程控制窗口消息中完成。
  - 钩子安装失败时记录日志并保持备用热键可用。

### 2.2 面板状态机

```
        ┌──────────── Closed ────────────┐
        │  Win 单击 / Ctrl+Alt+Space /    │
        │  Dock 搜索槽                    │
        ▼                                │
   Opening (160ms, 自动聚焦输入框)       │
        │                                │
        ▼                                │
   ┌─ Launcher 态 (query 为空) ◄──► Search 态 (query 非空)
   │   • 6~12 常用网格               • 结果列表 / 空状态
   │   • 方向键移动、Enter/单击启动   • ↑↓/PgUp/PgDn 切换、Enter/单击启动
   │   • 右键固定/隐藏/路径          • 右键固定/隐藏/路径
   └───────────────┬──────────────────┘
                   │ Esc / 失焦 / 启动目标 / 再次按 Win / 外部点击关闭
                   ▼
            Closing (120ms) ──► DestroyWindow + 释放状态
```

边界行为：

- **打开**：清空临时查询词；若窗口已存在则重新聚焦并重置为空查询启动器态。
- **自动聚焦**：创建后 `AttachThreadInput` 前台线程 + `SetForegroundWindow` + `SetFocus`，可直接打字与
  IME 中文输入（`ImmSetCompositionWindow` / 候选窗定位）。
- **输入**：`WM_CHAR`（含代理对）在光标处插入；Backspace/Delete/左右/Home/End；Ctrl+V 粘贴；
  `WM_IME_COMPOSITION` 处理组合串与提交结果。
- **切项**：方向键 / 鼠标悬停只移动选中，不改变窗口尺寸；列表自动滚动保证选中项可见。
- **启动**：先立即销毁面板（清理查询词）再执行启动，保证目标窗口拿到前台；随后记录一次使用频率
  （频次 + 衰减分），用于下次启动器动态补位。
- **失焦**：`WM_ACTIVATE(WA_INACTIVE)` 触发收起；右键菜单打开期间挂起该逻辑，菜单关闭后重新聚焦面板。
- **右键菜单**：`固定到首页` / `取消固定` / `从常用中隐藏` / `打开文件所在位置` / `复制路径`。
- **设置/刷新**：底栏「设置」关闭面板并打开设置页；「刷新」重载桌面项并重建结果。
- **开关**：设置页或托盘菜单切换 Win 键接管时立即安装/卸载钩子并复位状态；关闭后系统开始菜单完全恢复。
- **备用热键抢占**：注册依次尝试 `Ctrl+Alt+Space` → `Ctrl+Alt+K` → `Ctrl+Alt+Q` → `Ctrl+Shift+P`；成功后记录日志，底部与设置页提示展示实际生效的组合。
- **应用退出 / 控制窗口销毁**：注销备用热键、卸载钩子、销毁面板。

---

## 3. 模块化接口与核心实现

| 模块 | 职责 |
| --- | --- |
| `crates/np-app/src/launcher_model.rs` | 纯数据与规则：目标模型、持久化（`NeatPane.launcher.json`）、频率衰减、固定/高频/冷启动混排、去重、排序、搜索结果组装与排序 |
| `crates/np-app/src/win_key_hook.rs` | Win 键状态机（可单测）、`WH_KEYBOARD_LL` 安装/卸载、全屏保护、备用热键 `RegisterHotKey` 封装 |
| `crates/np-app/src/app/app_launcher_data.rs` | 从 `DesktopApp` 收集候选（桌面/集合/Dock/文件夹映射/开始菜单应用/内置工具）、解析目标、执行启动、记录使用频率 |
| `crates/np-app/src/app/launcher_panel.rs` | 分层浮窗：DPI/多屏定位、GDI 渲染、浅/深色、动画、输入与 IME、悬停/键盘导航、右键菜单；取代旧 `quick_search.rs` |
| `crates/np-app/src/general_settings.rs` + `settings/web_settings_commands.rs` + `assets/web-settings/bridge.js` | 两个开关：`launcherWinKeyEnabled`（默认 false）、`launcherBackupHotkeyEnabled`（默认 true） |
| `crates/np-app/src/app/app_window_dispatch.rs` / `app_tray.rs` | 控制窗口处理 `WM_HOTKEY` 与钩子投递消息；托盘菜单一键切换 Win 键接管 |

主要接口：

```rust
// launcher_model.rs
pub enum LauncherTarget { DesktopItem { layout_key: String }, Path { path: String }, App { parsing_name: String }, Tool { command: String } }
pub struct LauncherStore { pub pinned: Vec<PinnedItem>, pub hidden: Vec<String>, pub usage: HashMap<String, UsageRecord> }
impl LauncherStore {
    pub fn load(path: &Path) -> Self;
    pub fn save(&self, path: &Path) -> bool;
    pub fn record_launch(&mut self, key: &str, now_ms: u64);
    pub fn pin(&mut self, target: LauncherTarget, name: &str) -> bool;
    pub fn unpin(&mut self, key: &str) -> bool;
    pub fn hide(&mut self, key: &str);
}
pub fn assemble_launcher_entries(store: &LauncherStore, pinned: Vec<LauncherEntry>, pool: &[LauncherEntry], cold_start: &[LauncherEntry], now_ms: u64, max_items: usize) -> Vec<LauncherEntry>;
pub fn rank_launcher_results(query: &str, local: &[LauncherEntry], everything: &[LauncherEntry], max_results: usize) -> Vec<LauncherEntry>;

// win_key_hook.rs
pub enum WinKeyDecision { Pass, InterceptOpen }
pub struct WinKeyState { /* ... */ }
impl WinKeyState { pub fn on_event(&mut self, event: KeyEvent) -> WinKeyDecision; pub fn reset(&mut self); }
pub fn set_enabled(enabled: bool, target_window: HWND) -> bool;
pub fn register_backup_hotkey(window: HWND) -> bool;
pub fn unregister_backup_hotkey(window: HWND);
pub const WM_WIN_KEY_LAUNCHER: u32;

// app_launcher_data.rs (DesktopApp methods)
fn launcher_home_entries(&mut self) -> Vec<LauncherEntry>;
fn launcher_search_entries(&mut self, query: &str) -> Vec<LauncherEntry>;
fn execute_launcher_target(&mut self, target: &LauncherTarget) -> bool;
fn record_launcher_launch_for_key(&mut self, key: &str);

// launcher_panel.rs (DesktopApp methods)
pub(crate) fn open_launcher_panel(&mut self);
pub(crate) fn close_launcher_panel(&mut self);
pub(crate) fn toggle_launcher_panel(&mut self);
```

### 3.1 常用项混排算法

```
pinned（按持久化顺序，去重，上限 12）
  └─ 未满 12 时：usage 按衰减分降序 → 在候选池中按 key 查找、去重、排除 hidden
       └─ 仍未满 12 时：cold_start 顺序 = Dock 条目 → 集合组件成员 → 开始菜单应用
            （按解析后的目标 key 去重，排除 hidden）
```

- `key`：文件系统目标为 `path:<大写解析路径>`（`.lnk` 尝试解析到实际目标再回退快捷方式路径）；
  UWP/AppsFolder 为 `app:<大写 parsing_name>`；内置工具为 `tool:<command>`。
- 衰减：每次启动 `score = score * 0.5^(Δ天 / 21) + 1`，排序时再按当前时间衰减到 `now`。
- `hidden`：右键「从常用中隐藏」写入，只影响启动器默认态动态补位，不影响搜索。

---

## 4. 集成自检清单

- [ ] **Win 单按**：开启接管后，轻点左/右 Win → 面板呼出、系统开始菜单不出现；再次轻点 Win → 面板关闭。
- [ ] **组合键不误伤**：`Win+E`、`Win+L`、`Win+D`、`Win+Shift+S`、`Win+Tab`、`Win+I`、`Win+X`、
      `Ctrl+Esc`、`Alt+Tab`、`Win+方向键`、`Win+数字` 均保持系统原有行为。
- [ ] **不卡键**：按住 Win 后按其它键再松开、长按 Win 超时、钩子启用时 Win 已按下、切换开关、
      退出应用、快速连点 Win，均不残留状态；后续正常打字与 Win 组合键不受影响。
- [ ] **一键开关**：设置页与托盘菜单切换后立即生效；关闭后单击 Win 恢复系统开始菜单；
      默认值为 Win 关闭、备用热键开启。
- [ ] **备用热键**：优先注册 `Ctrl+Alt+Space`，被占用时按回退链自动选择可用组合并记录日志；面板底部提示显示实际生效热键；与 Win 接管互不影响；注销/重启应用后仍生效。
- [ ] **多屏 / DPI**：100%/125%/150%/200% 缩放下布局与文字清晰；副屏（含负坐标）居中不越界；
      任务栏在上下左右、NeatPane Dock 可见时面板不被遮挡或裁切。
- [ ] **启动器态**：空查询显示 6~12 个常用项；固定项优先且顺序稳定；满 12 个固定不再补动态项；
      Dock/集合冷启动兜底正常；同一目标不重复出现；右键固定/取消固定/从常用中隐藏持久化生效。
- [ ] **搜索态**：输入应用名、桌面/集合条目、文件名、中文/拼音首字母即时出结果；类型标签正确；
      空结果显示克制空状态；Everything 未运行时不报错且本地结果正常；长名称单行省略不撑高。
- [ ] **键盘与输入**：打开后无需点击即可输入；中文 IME 组合与候选窗位置正常；Ctrl+V 粘贴；
      方向键/PgUp/PgDn/Home/End/Enter/Esc 行为正确；启动后查询词被清理、下次打开为启动器态。
- [ ] **失焦与右键**：点击面板外自动收起；右键菜单打开时面板不误关；菜单项执行正确；
      悬停/选中视觉克制无闪烁。
- [ ] **回归**：Dock 搜索槽打开同一面板；原快捷搜索功能（桌面、集合、应用、Everything）不回退；
      `cargo test -p np-app --lib` 全部通过且新增模型/状态机测试通过；调试版与 Release 构建无新增警告。
