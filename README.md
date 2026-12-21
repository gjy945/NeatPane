<p align="center">
  <img src="assets/branding/neatpane-logo.jpg" alt="NeatPane logo" width="180">
</p>

<h1 align="center">清序桌面 · NeatPane</h1>

<p align="center">
  现代化、原生、可离线运行的 Windows 桌面整理工具（Rust 重写版）
</p>

NeatPane（清序桌面）用自绘的 Direct2D / Direct3D 11 / DirectComposition 桌面层替代资源管理器的图标层，
把桌面图标、文件夹、组件和 Dock 栏组织成多显示器网格分页；同时提供原生 Slint 设置窗口、Lua 5.4 组件运行时、
libmpv 动态壁纸、在线壁纸库、完整数据备份与迁移能力。

本项目是旧版 C++ 桌面整理软件（TidyDesktop，最初源自 SnowDesktop）的从零 Rust 逐文件移植版本，
当前活动实现位于 `crates/np-app`，构建产物为 `neatpane-next.exe`（便携包中重命名为 `NeatPane.exe`）。

> 当前版本：`1.3.15.0`（以 [`version.json`](version.json) 为准）。
> 主体功能已经可用，旧版核对清单中的占位分支已基本补齐；仅剩少量非功能性差异与性能优化项，详见
> [已知限制](#已知限制与待移植项)和 [`docs/placeholder-audit.md`](docs/placeholder-audit.md)。

## 目录

- [功能特性](#功能特性)
- [系统要求](#系统要求)
- [快速开始](#快速开始)
- [构建与测试](#构建与测试)
- [命令行参数](#命令行参数)
- [运行时文件与数据目录](#运行时文件与数据目录)
- [项目结构](#项目结构)
- [组件开发](#组件开发)
- [打包与发布](#打包与发布)
- [已知限制与待移植项](#已知限制与待移植项)
- [多语言](#多语言)
- [文档索引](#文档索引)
- [许可与致谢](#许可与致谢)

## 功能特性

### 桌面接管与交互

- 在每个显示器上创建透明合成层，隐藏 Explorer 桌面图标层，接管图标显示、命中测试与绘制。
- 多显示器网格分页：每个显示器拥有独立网格、页面布局、首/末屏锁定、离线显示器页面保留与热插拔重排。
- 按显示器 DPI 缩放（Per-Monitor V2），支持图标字号、字重、图标间距、网格尺寸等设置。
- 桌面图标、文件夹、组件与 Dock 的选中、框选、Ctrl/Shift 多选、键盘 2D 导航、重命名、剪贴板剪切/复制/粘贴/删除。
- 启动/打开桌面项、文件夹与组件内条目；支持 Shell 右键菜单、显示位置、属性、新建、整理、刷新。
- 支持拖拽移动、组件移动/缩放、集合弹窗拖拽投放、桌面与外部文件（OLE `IDropTarget`/`IDataObject`）拖放、回收站识别。
- 双击空白处可隐藏/恢复桌面图标（“双击空白处隐藏桌面”开关），隐藏状态下保留 Dock 与标记为“隐藏桌面时保留”的组件。
- 集合组件弹窗带 DirectComposition 快照过渡动画，并通过离屏渲染缓存避免打开时重复绘制导致的卡顿。
- 托盘图标提供设置/退出等入口；单实例互斥避免重复接管；崩溃日志、自动重启与 `--restore-explorer-icons` 恢复入口。

### Dock 栏与任务栏

- 支持贴边 Dock 栏与浮动 Dock，可配置位置、显示器范围、布局、任务栏策略、图标大小/透明度、放大倍数等。
- Dock 可显示常用项（桌面项 / 集合 / 文件夹映射等）、运行中应用、窗口预览与悬停高亮、Windows 按钮。
- Dock 文件夹项支持弹窗列表（复制/打开集合弹窗一致的定位与过渡动画、排序菜单、子项拖拽重排/投放、重命名、
  剪贴板剪切/复制/粘贴、右键菜单与图标异步加载）。
- Dock 快捷搜索弹窗：按名称搜索桌面项、Dock 条目、文件夹映射条目、开始菜单应用等并直接打开。
- 任务栏美化：通过注入 Explorer 的 `NeatPaneTaskbarHook.dll` 实现任务栏透明/毛玻璃/亚克力背景与内容主题，
  支持系统任务栏动态隐藏/显示策略、开机自启与托盘控制。
- 支持在设置中重启资源管理器以重新加载钩子或恢复图标层。

### 组件系统

- 内置组件类型：集合（Collection）、集合分组（CollectionGroup）、文件分类（FileCategories）、
  文件夹映射（FolderMapping）、文件分组（FileGroup）、引导页（Guide）和 Lua 脚本组件。
- 内置 Lua 组件包（位于 [`widgets/`](widgets)）：
  - 时钟：`clock`、`analog-clock`、`digital-clock`
  - 日历与日程：`month-calendar`、`agenda`
  - 效率工具：`pomodoro`、`reminders`、`sticky-note`、`quick-launcher`
  - 信息与媒体：`media-controls`、`system-monitor`、`rss-reader`
- Lua 5.4 运行时（`mlua`，vendored），每个组件实例隔离 Lua 状态；提供 `draw.*`、`layout.*`、`storage.*`、
  `widget.*`、`sys.*`、`media.*`、`http.*`、`ui.*`、`desktop.*`、`everything.*`、`calendar.*`、`l10n.*`、
  `imgui.*`（权限 `ui.input`）等主机 API。
- 组件编辑器：右键菜单“详细设置”、`widget.openSettings()` 或组件菜单打开设置窗口的编辑页；支持清单/脚本声明的
  设置项与预设、自定义样式外观（`useCustomStyle`）以及 `imguiRender()` 回放生成的输入框、按钮、滑块、颜色、
  下拉、选择项、折叠标题等控件，修改即时写回组件存储并刷新桌面组件。
- 组件包管理器：本地目录/压缩包安装、启用/停用、卸载、数据迁移与旧版松散组件导入；
  已安装/开发/暂存/隔离目录与注册表位于数据目录 `widgets/` 下。
- 面向组件作者的 Agent Skill 随包分发：[`widgets/neatpane-lua-widget/SKILL.md`](widgets/neatpane-lua-widget/SKILL.md)。

### 壁纸

- 本地静态图片壁纸与 libmpv 视频动态壁纸；支持本地文件夹/多选单个文件、外部变更监听与缩略图缓存。
- 动态壁纸 8 条播放规则：前台窗口、最大化、全屏、其他音频、休眠、屏保、电池供电、节电模式，
  每条规则可独立启用并选择 `保持 / 暂停 / 停止 / 仅静音`。
- 动态壁纸性能选项：帧率上限（不限制 / 30 / 60 FPS）、画质、省电模式、音量、静音。
- 在线壁纸来源：Sucrose Store（默认）、Wallhaven、Unsplash、Wikimedia Commons；支持分类、排序、分页与搜索，
  Wallhaven / Unsplash 的 API Key 仅保存在本地。
- Steam 工坊 / Wallpaper Engine 集成：配置 Steam 路径、启动 Wallpaper Engine、扫描工坊项目与缩略图。
- WebView2 HTML 壁纸宿主与壁纸轮播（`NeatPane.wallpaperRotation.json`）。
- 壁纸库页面支持本地/Steam/在线来源、多选卡片操作、下载管理、删除确认与分页跳转。

### 设置与个性化

- 原生 Slint 设置窗口（按需创建、关闭即销毁，不再依赖 WebView2 设置页）。
- 设置页面：
  - **壁纸库**：本地文件夹/文件管理、Steam 工坊、在线商店、收藏与下载。
  - **设置 / 壁纸**：当前壁纸、音量/静音、播放规则、帧率/画质/省电、在线来源 API Key。
  - **设置 / 通用**：开机自启、软件桌面开关、界面语言、双击空白处隐藏桌面、Dock 栏开关与选项。
  - **设置 / 个性化**：主题模式（跟随系统/浅色/深色）、桌面卡片背景样式与透明度/边框/底栏渐变/颜色、
    毛玻璃与亚克力、图标与名称不透明度、是否显示图标名称（隐藏后桌面图标自动紧凑排列）、
    窗口/控件圆角、字号、间距、快捷方式箭头与图标美化等。
  - **设置 / 分类设置**：按扩展名维护文件分类规则。
  - **设置 / 组件**：安装本地组件包、启用/停用/卸载、旧组件迁移。
  - **设置 / 备份与迁移**：布局备份、完整数据备份、导入/导出/恢复、跨目录与旧版数据迁移、重启资源管理器。
  - **设置 / 关于**：版本信息、项目信息、更新日志/检查更新、第三方许可。
- 主题持久化到 `NeatPane.theme.json`，其余设置分别写入独立 JSON 文件（见下文数据目录）。

### 备份与迁移

- **布局备份**：保存/恢复布局及组件存储快照到 `data/backups/`；布局主文件损坏时自动回退到
  `NeatPane.layout.json.last-good`。
- **完整数据备份**：对 `data/` 做带 manifest、文件清单与 SHA-256 校验的快照，支持进度事件、后台执行、
  恢复、导出 ZIP、从备份文件导入、删除；备份保存在可执行文件目录（MSIX 为 `LocalState`）的 `FullBackups/`。
- **自动回滚备份**：便携数据目录迁移前的自动快照会从 `TempState/PortableMigration/backup-*` 提升为
  `FullBackups/rollback-*`，在完整备份列表中统计真实文件数与大小并标记为“自动备份”，同样可恢复/删除。
- **数据迁移**：支持将旧便携目录数据迁移到当前目录，并在首次启动时迁移旧品牌前缀文件
  （`SnowDesktop*` / `TidyDesktop*` → `NeatPane*`）与旧版目录布局。

## 系统要求

- Windows 10 版本 2004（Build 19041）或更高版本，64 位（x64）。
- 支持 Direct3D 11 / Direct2D / DirectComposition 的显卡与驱动。
- WebView2 Runtime（仅使用 HTML 壁纸时需要）。
- 可选运行时：
  - `mpv-2.dll`：视频动态壁纸必需。
  - `NeatPaneTaskbarHook.dll`：任务栏毛玻璃/透明与动态任务栏功能需要。
- 构建需要：Rust stable（MSVC 工具链，见 `rust-toolchain.toml`，`rust-version = 1.85`）、
  Visual Studio 2022 Build Tools（MSVC C++ 工作负载）、Windows 10/11 SDK（含 C++/WinRT 投影，编译任务栏钩子 DLL 需要）。

## 快速开始

### 使用发行包

1. 下载并解压便携包 `NeatPane-portable-x64-<version>.zip`。
2. 确保以下文件与 `NeatPane.exe` 位于同一目录：
   - `NeatPaneTaskbarHook.dll`
   - `mpv-2.dll`（使用视频壁纸时）
   - `widgets/`（内置 Lua 组件包）
   - `lang/`（界面语言资源）
   - `version.json`
3. 运行 `NeatPane.exe`。首次启动会在可执行文件同级创建 `data/` 目录。
4. 通过托盘图标打开设置，或使用命令行 `NeatPane.exe --open-settings` 启动后直接打开设置窗口。
5. 如异常退出后桌面图标未恢复，可运行 `NeatPane.exe --restore-explorer-icons`。

### 从源码运行（调试）

```powershell
# 仅构建当前活动实现（np-app）
cargo build -p np-app

# 运行调试版
cargo run -p np-app -- --open-settings
```

调试可执行文件位于 `target\debug\neatpane-next.exe`，数据目录默认是 `target\debug\data\`。
调试运行时，请把运行时资源放到 `target\debug\` 同级目录（或使用目录联接）：

- `widgets\`、`lang\`、`version.json`
- `mpv-2.dll`（视频壁纸）
- `NeatPaneTaskbarHook.dll`（由 `crates/hook-dll` 构建出的 `hook_dll.dll` 改名复制）

> 提示：`target\debug\data\` 中的布局、设置、组件存储和备份是本地调试数据；清理 `target` 前请先备份。

## 构建与测试

### 常用命令

```powershell
# 调试构建（活动程序 np-app）
cargo build -p np-app

# 发布构建
cargo build --release -p np-app

# 运行 np-app 单元测试
cargo test -p np-app --lib

# 格式检查
cargo fmt --all -- --check

# Clippy（CI 使用全 workspace）
cargo clippy --workspace --all-targets -- -D warnings
```

当前 `np-app` 包含 235 个 Rust 源文件（约 15.8 万行），库单元测试约 438 个；运行 `cargo test -p np-app --lib`
可在数秒到数十秒内完成（取决于机器性能）。工作区中仍保留早期 `td-*` crate 作为历史参考实现，
`cargo test --workspace` 会同时其测试；日常开发建议先跑 `-p np-app` 的定向测试。

### 构建任务栏钩子 DLL

任务栏钩子是一个独立 workspace（为 Explorer 注入安全性使用静态 CRT）：

```powershell
Push-Location crates\hook-dll
cargo build --release --target-dir ..\..\target
Pop-Location
```

产物为 `target\release\hook_dll.dll`，打包脚本会将其重命名为 `NeatPaneTaskbarHook.dll`。
如果自动探测 Windows SDK 失败，可设置环境变量 `NEATPANE_WINDOWS_SDK_DIR` 指向 SDK 根目录。
详见 [`crates/hook-dll/README.md`](crates/hook-dll/README.md)。

## 命令行参数

当前 `np-app` 支持的启动参数：

| 参数 | 说明 |
| --- | --- |
| `--open-settings` | 启动后自动打开设置窗口（常规启动也可从托盘打开）。 |
| `--register-autostart` | 注册开机自启任务后退出。 |
| `--unregister-autostart` | 取消开机自启后退出。 |
| `--restore-explorer-icons` | 恢复 Explorer 桌面图标层后退出，用于异常退出后的恢复。 |
| `--wait-for-pid=<PID>` | 内部使用：崩溃自动重启时等待前一个进程退出，避免单实例竞争。 |

端口/打包/MSIX 下还支持打包清单中的声明式启动；WebView2 HTML 壁纸宿主会自动识别其子进程参数并执行 CEF/WebView 子进程分发。

## 运行时文件与数据目录

### 数据目录位置

- **便携版**：`<NeatPane.exe 所在目录>\data\`
- **MSIX / Store 安装版**：`%LOCALAPPDATA%\Packages\<PackageFamilyName>\LocalState\data\`
  （完整备份与便携迁移临时目录位于 `LocalState\` 根目录下）

首次启动时，旧版放在可执行文件同级的同名配置文件/目录会被迁移进 `data/`；旧品牌前缀文件也会迁移为 `NeatPane*`。

### 常见数据文件

| 路径（相对 `data/`） | 说明 |
| --- | --- |
| `NeatPane.layout.json` | 桌面布局：页面、项位置、组件、Dock 条目等。 |
| `NeatPane.layout.json.last-good` | 上一次有效布局的自动备份。 |
| `NeatPane.general.json` | 通用设置（软件桌面开关、语言、开机自启、双击隐藏等）。 |
| `NeatPane.dock.json` | Dock 栏设置。 |
| `NeatPane.personalization.json` | 个性化/外观设置。 |
| `NeatPane.theme.json` | 设置窗口与界面主题模式（跟随系统/浅色/深色）。 |
| `NeatPane.categories.json` | 文件分类规则。 |
| `NeatPane.storage.json` | 组件持久化键值存储。 |
| `NeatPane.dock-usage.json` | Dock 使用频率/常用项数据。 |
| `NeatPane.calendar.json` | 日历/日程相关数据。 |
| `NeatPane.wallpaperFolders.json` / `NeatPane.wallpaperPlayback.json` | 壁纸文件夹与播放设置。 |
| `NeatPane.wallpaperRotation.json` | 壁纸轮播配置。 |
| `NeatPane.onlineWallpapers.json` | 在线壁纸来源配置/API Key 等。 |
| `NeatPane.log`（及轮转 `.1`） | 诊断日志（单文件上限约 1 MiB，自动轮转）。 |
| `backups/` | 布局备份（布局 JSON + 对应组件存储备份）。 |
| `widgets/` | 已安装/开发/暂存/隔离/迁移组件包与 `packages.json` 注册表。 |
| `thumb-cache/store/` | 在线壁纸缩略图缓存。 |
| `crashdumps/` | 崩溃转储。 |
| `WebViewWallpaper/` | WebView2 HTML 壁纸用户数据目录。 |
| `../FullBackups/`（便携版为 exe 同级 `FullBackups/`） | 完整数据快照 `backup-*` 与自动回滚快照 `rollback-*`。 |
| `../TempState/PortableMigration/` | 便携数据迁移暂存、事务与回滚备份。 |

> 组件包与备份属于用户数据：不要随意删除 `data/`、`FullBackups/` 或 `backups/`；升级/覆盖程序前建议先使用设置中的
> “创建完整备份”或手动复制整个 `data/` 目录。

## 项目结构

```text
NeatPane/
├─ crates/
│  ├─ np-app/                 当前活动实现（Cargo 包名 np-app，可执行文件 neatpane-next）
│  │  ├─ src/
│  │  │  ├─ main.rs           程序入口：单实例、崩溃处理、自启动、运行 DesktopApp
│  │  │  ├─ app/              DesktopApp 各子系统（约 100 个模块）
│  │  │  │                   桌面/网格/渲染/指针/键盘/拖拽/OLE/Dock/浮动 Dock/
│  │  │  │                   弹窗/动画/Lua 面板/菜单/托盘/任务栏钩子宿主/快捷搜索等
│  │  │  ├─ core/             运行时容器模型：桌面网格、Dock、槽位、拖拽会话、放置模型
│  │  │  ├─ widgets/          组件实现：集合/集合分组/文件分类/文件夹映射/文件分组/Lua/引导
│  │  │  ├─ widget_engine/    Lua 5.4 组件引擎、主机 API、D2D 绘制命令回放
│  │  │  ├─ wallpaper/        本地/在线壁纸、mpv 视频播放器、WebView2 宿主、缩略图、轮播
│  │  │  ├─ settings/         设置命令桥、壁纸设置、Web 设置兼容桥
│  │  │  ├─ settings_slint/   Slint 设置模型、命令/事件分发与图片加载
│  │  │  ├─ taskbar_hook/     任务栏钩子协议/可见性检测宿主侧
│  │  │  ├─ taskbar_dynamic/  动态任务栏检测
│  │  │  ├─ ui/               Slint 界面源码（main.slint、components、pages/*）
│  │  │  ├─ assets/           图标、字体（Fluent 图标/Font Awesome）、资源脚本
│  │  │  ├─ vendor/webview2_sdk/  WebView2 头文件/绑定
│  │  │  └─ 其他顶层模块      布局/备份/迁移/设置模型/分类/多语言/主题/搜索/单实例等
│  │  ├─ ui/                  Slint 页面与主题（与 src/settings_slint 对应）
│  │  └─ Cargo.toml
│  ├─ hook-dll/               任务栏钩子 DLL（独立 workspace，C++/WinRT + Rust 入口）
│  ├─ td-core/ td-render/ td-media/ td-lua/ td-search/ td-settings-ui/ td-app/
│  │                          早期原型/参考 crate，当前不是活动程序
│  └─ ...
├─ widgets/                   内置 Lua 组件包 + 面向作者的 neatpane-lua-widget Skill
├─ lang/                      界面语言资源（10 种语言 JSON）
├─ assets/
│  ├─ branding/               品牌 Logo
│  └─ web-settings/           旧版 Web 设置页静态资源（历史兼容/参考）
├─ docs/                      架构、契约、移植进度、占位分支核对清单等
├─ packaging/                 AppxManifest.xml
├─ scripts/                   打包与图标生成脚本（见 scripts/README.md）
├─ .github/workflows/         CI 与 Release 工作流
├─ version.json               应用版本号（A.B.C.D）
├─ Cargo.toml / Cargo.lock    工作区清单
├─ rust-toolchain.toml
├─ LICENSE / NOTICE
└─ README.md
```

## 组件开发

NeatPane 的 Lua 组件采用“包目录 + 清单”的形式：

```text
my-widget/
├─ widget.json     组件清单（id、slug、entry、版本、权限、默认尺寸、设置项等）
└─ main.lua        入口脚本（实现 onPaint / 事件回调等）
```

- 清单格式与 API 版本见 `crates/np-app/src/widget_package.rs`；当前主机 API 版本为 `1`。
- 组件可以实时预览、安装到用户数据目录 `data/widgets/installed/`，或放在开发目录 `data/widgets/dev/`。
- 内置组件位于可执行文件同级的 `widgets/`；同 ID 的已启用用户包可覆盖内置包。
- 组件作者指南与 API Skill 位于 [`widgets/neatpane-lua-widget/SKILL.md`](widgets/neatpane-lua-widget/SKILL.md)。
- Lua 主机 API 包含：`draw.*`、`layout.*`、`storage.*`、`widget.*`、`sys.*`、`media.*`、`http.*`、`ui.*`、
  `desktop.*`、`everything.*`、`calendar.*`、`l10n.*`；`imgui.*` 在授予 `ui.input` 权限的组件中可用，由设置窗口的
  组件编辑器在回放 `imguiRender()` 时驱动。

## 打包与发布

### 便携包

标准便携包由 [`scripts/package.ps1`](scripts/package.ps1) 生成：

```powershell
# 构建 release 并打包
./scripts/package.ps1

# 复用已有 release 构建
./scripts/package.ps1 -SkipBuild

# 指定版本（默认读取 version.json）
./scripts/package.ps1 -Version 1.3.15.0

# 指定 mpv-2.dll 路径（默认查找 mpv_dev\mpv-2.dll 或 mpv_dev\libmpv-2.dll）
./scripts/package.ps1 -MpvDll E:\path\to\mpv-2.dll
```

输出位于 `artifacts\v<version>\`：

- `NeatPane-portable-x64-<version>.zip`
- `SHA256SUMS.txt`

脚本会构建 `np-app` release 和 `hook-dll`，并将以下运行时组件放入包内：
`NeatPane.exe`、`NeatPaneTaskbarHook.dll`、`mpv-2.dll`、`widgets/`、`lang/`、`version.json`、
`LICENSE`、`NOTICE`、`README.md`（以及存在时的 `THIRD_PARTY_NOTICES.md` / `README.en.md`）。
`mpv-2.dll` 小于 1 MiB 会被判定为未拉取的 Git LFS 指针并中止打包。

### MSIX

[`scripts/package-msix.ps1`](scripts/package-msix.ps1) 可生成未签名的 MSIX 包（需要 Windows SDK `MakeAppx.exe`，
分发前需自行签名/配置证书）。脚本默认读取 `version.json` 的四段版本号，产物输出到 `artifacts\v<version>\`。

### CI / Release

- [`.github/workflows/ci.yml`](.github/workflows/ci.yml)：在 Windows runner 上执行格式检查、Clippy、测试、构建和任务栏钩子构建。
- [`.github/workflows/release.yml`](.github/workflows/release.yml)：推送 `v*` 标签时运行 `scripts/package.ps1`，
  上传构建产物并创建/更新 GitHub Release 附件。

## 已知限制与待移植项

当前版本已经可以日常使用。`docs/placeholder-audit.md` 记录的占位分支（Dock 文件夹弹窗、分组拖放回调、
`DesktopHost`/`DockHost` 桥接、Lua 组件编辑器与 `imgui.*`、小型行为缺口 M1–M12 及过期注释）均已补齐并通过单元测试；
仍存在的差异为：

1. **拖拽静态渲染缓存未接入（性能优化）**：旧版在主场景拖拽期间使用 `dragRenderCache_` 缓存静态位图；当前实现拖拽时仍逐帧
   重绘静态场景，功能正常但高负载场景下 CPU/GPU 开销略高于旧版（M13）。
2. **组件编辑器界面实现方式不同**：旧版使用 ImGui 即时模式绘制编辑器；当前使用原生 Slint 设置窗口的组件编辑页，支持同样的
   设置项/预设/外观与 `imgui.*` 控件语义，但视觉排版为新版 Fluent 风格，与旧版逐像素外观不同。
3. **旧文档状态可能滞后**：`docs/parity-port.md`、`docs/architecture.md`、`docs/roadmap.md` 保留了早期脚手架阶段的描述，
   实际代码与当前状态以本 README、源码及 `docs/placeholder-audit.md` 为准。

## 多语言

- 语言目录位于可执行文件同级的 `lang/`，当前包含：`zh-CN`、`zh-TW`、`en-US`、`ja-JP`、`ko-KR`、`de-DE`、
  `fr-FR`、`es-ES`、`es-419`、`pt-BR`。
- 默认 `en-US` 兜底，选定语言覆盖在 `en-US` 之上；默认“跟随系统”按 Windows 用户语言匹配，并支持区域回退。
- 新增语言：复制 `lang/en-US.json` 为 `lang/<代码>.json` 并按 key 翻译，程序启动时会自动扫描 `lang/` 目录。

## 文档索引

- [`docs/placeholder-audit.md`](docs/placeholder-audit.md)：剩余占位分支与未移植能力逐项核对清单（最新）。
- [`docs/parity-port.md`](docs/parity-port.md)：旧版 C++ → Rust 逐文件移植对照表（部分状态较旧）。
- [`docs/architecture.md`](docs/architecture.md)：早期架构设计说明（描述 `td-*` 脚手架阶段，供背景参考）。
- [`docs/contracts.md`](docs/contracts.md)：早期渲染/设置/拖拽契约说明。
- [`docs/roadmap.md`](docs/roadmap.md)：早期阶段规划与里程碑记录。
- [`scripts/README.md`](scripts/README.md)：打包脚本说明。
- [`crates/hook-dll/README.md`](crates/hook-dll/README.md)：任务栏钩子 DLL 的构建与 C++/WinRT 说明。
- [`widgets/neatpane-lua-widget/SKILL.md`](widgets/neatpane-lua-widget/SKILL.md)：Lua 组件开发指南。

## 许可与致谢

- 本项目以 **GPL-3.0-or-later** 许可发布，详见 [`LICENSE`](LICENSE) 与 [`NOTICE`](NOTICE)。
- 原始项目 [SnowDesktop](https://github.com/FreeFallingSnow/SnowDesktop) 由 Guo Yunzhe（FreeFallingSnow）创建，
  后续以 TidyDesktop 名义维护；NeatPane 是其 GPLv3 兼容的 Rust 重写。
- 任务栏钩子中的 XAML TAP 注入代码源自 TranslucentTB（GPL-3.0-only），说明见 `crates/hook-dll/README.md`。
- 在线壁纸商店数据来源包含 Sucrose Store（Taiizor/Store，MIT）及其他第三方来源，具体署名见程序“关于”页与相关源码说明。
