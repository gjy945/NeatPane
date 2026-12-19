# 独立灵动岛（Dynamic Island）设计与验收

本版本彻底移除了旧的“替代型顶栏”，改为顶部居中的独立灵动岛浮窗。Windows 原生任务栏保持原样，不再被隐藏、自动隐藏或预留工作区。

## 1. 旧顶栏删改清单与原生任务栏恢复确认

### 已删除的旧模块与文件

| 文件/目录 | 原职责 | 处理 |
| --- | --- | --- |
| `crates/np-app/src/app/app_top_bar.rs` | 旧顶栏全宽渲染、窗口过程、启动/退出/定时器、启动器与各类弹层 | 删除 |
| `crates/np-app/src/top_bar/mod.rs` | 旧 `TopBar` 运行时状态、文本格式 | 删除 |
| `top_bar/appbar.rs` | `SHAppBarMessage` 注册/预留工作区 | 删除 |
| `top_bar/taskbar.rs` | `takeover` 自动隐藏原生任务栏、租约与恢复标记 | 删除 |
| `top_bar/launcher.rs`、`top_bar/layout.rs`、`top_bar/pinned.rs`、`top_bar/tasks.rs` | 应用槽位、固定应用、溢出与启动/搜索浮层 | 删除 |
| `top_bar/calendar.rs`、`volume.rs`、`tray.rs`、`network.rs`、`ime.rs`、`audio.rs`、`menu.rs` | 系统图标接管与系统弹层替换 | 删除 |
| `top_bar/island.rs` | 旧顶栏内的局部灵动岛状态 | 删除（由 `island/model.rs` 替代） |
| `top_bar/settings.rs`、`theme.rs`、`geometry.rs`、`backdrop.rs`、`wallpaper.rs` | 旧配置/主题/几何/材质/壁纸采样 | 清理旧字段后迁移到 `crates/np-app/src/island/` |

### 已修改的接入点

- `app/mod.rs` / `lib.rs`：模块由 `app_top_bar` / `top_bar` 改为 `app_island` / `island`。
- `desktop_app.rs`：字段 `top_bar` 改为 `island: IslandHost`；消息分发改为 `ISLAND_REFRESH_MESSAGE`。
- `app_run.rs`：移除 `recover_stale_lease_at_startup()`；移除 6 个旧窗口类注册（顶栏、日历、音量、托盘、网络、启动器），仅注册 `NeatPaneIsland`；启动调用 `island_init()`。
- `app_window_dispatch.rs`：移除 `TaskbarCreated` 顶栏重注册、`ABN_POSCHANGED` AppBar 消息、紧急隐藏热键分支。
- `app_timer_dispatch.rs`：`TOP_BAR_TIMER_ID` 改为 `ISLAND_TIMER_ID`。
- `app_lifecycle.rs`：退出调用 `island_shutdown()`。
- `app_settings_apply.rs`：设置变更回调改为 `island_reload_settings()`。
- `app_tray.rs`：托盘菜单「顶部灵动岛 / Dynamic Island」开关改用 `TRAY_TOGGLE_ISLAND_COMMAND` 和 10 语言新文案。
- `app_item_menu.rs`：菜单明暗跟随 `island.tokens.light`。
- `app_shell_file_operation.rs`：Shell 文件操作完成时向灵动岛投递高优先级 `TaskComplete` / `Alert`。
- `constants.rs`：删除 `TOP_BAR_*` 常量，新增 `ISLAND_REFRESH_MESSAGE`、`ISLAND_WINDOW_CLASS_NAME = "NeatPaneIsland"`、`ISLAND_TIMER_ID`。
- `settings/web_settings_commands.rs` 与 `settings_slint/model/settings_ui.rs`：设置卡片改为「顶部灵动岛（Dynamic Island）」，只保留灵动岛相关项；保存的 `NeatPane.topbar.json` 仅写灵动岛字段，旧 `taskbarMode` / `showPinnedApps` / 遥测项被忽略。
- `telemetry/providers/active_window.rs`：活跃窗口过滤类名更新为 `NeatPaneIsland`。

### 原生任务栏恢复确认项

1. 代码中已无 `SHAppBarMessage`、`ABM_NEW`、`ABM_SETPOS`、`ABM_SETSTATE` 调用与 `TaskbarLease`；灵动岛窗口不注册 AppBar、不修改 `rcWork`。
2. 代码中不再对 `Shell_TrayWnd` / `Shell_SecondaryTrayWnd` 执行隐藏或自动隐藏设置；旧的 `takeover` 设置字段不再读取或应用。
3. 启动时执行一次兼容清理 `island::restore_legacy_taskbar_lease_once()`：若发现旧版本异常退出遗留的 `NeatPane.topbar-recovery.json`，按其中原始 `taskbarAutoHide` 值恢复系统设置并删除标记；没有标记时不做任何任务栏操作。
4. 人工确认：启动 NeatPane 后原生任务栏仍在原位置显示，任务栏右键属性中的“自动隐藏”未被改动；拖动窗口、最大化窗口与更改显示器后工作区高度保持系统默认。
5. 关闭、重启、切换灵动岛开关不会改变原生任务栏的可见性；仅当用户自己在 Dock 设置中启用了独立的系统任务栏策略时，才由既有 Dock 功能控制。

## 2. 灵动岛状态机、队列与弹簧参数

### 四态骨架

| 状态 | 触发 | 目标尺寸（DIP） | 内容与交互 |
| --- | --- | --- | --- |
| `Idle` | 无事件且队列为空；事件超时/被收起后回到此态 | 主胶囊 60×20，圆角 10，透明度 0.72，内容透明度 0 | 克制的浅色毛玻璃月锚点（中心 3px 冷色光点 + 柔光晕）；不占视觉中心；命中测试透明（点击穿透） |
| `Compact` | 低优先级短状态：剪贴板、截图、热键、短状态 | 高 34、圆角 17、内边距 14/7，宽 136–280 且 ≤ `CompactMax(300)` / 安全宽度 | 单行图标 + 标题 + 次要文本；点击/右键/悬停展开 |
| `Split` | 媒体、进度、系统告警、长任务完成 | 高 40、圆角 20、内边距 14/8、兄弟胶囊间距 8；总宽 ≤ 设置上限 ≤ 380 与 `工作区宽 - 48` | 主胶囊承载标题/详情，兄弟胶囊承载动态频谱（播放中）/进度百分比与液态条/状态图标；点击展开 |
| `Expanded` | 点击（固定展开）、右键或悬停停留 240ms | 340×116、圆角 22、内边距 16/14 | 大标题 + 说明 + 中排频谱或液态进度 + 快捷动作按钮（暂停/播放、下一首、打开目录、复制、收起）；点击收起/超时 6000ms/失焦/外部点击自动回缩 |

### 事件队列与抢占规则

| 优先级 | 事件 | 默认寿命 |
| --- | --- | --- |
| `High` | 系统告警 `Alert`、长任务完成 `TaskComplete`（如 Shell 文件操作完成） | 6000–6500ms |
| `Normal` | 媒体切歌 `Media`、任务进度 `Progress` | 4600ms（进度 10s，可更新） |
| `Low` | 剪贴板 `Clipboard`、截图 `Screenshot`、媒体键/组合键 `Hotkey`、短状态 `Status` | 1800–3600ms |

- **抢占**：新事件优先级高于当前事件时立即抢占；被抢占的低优先级事件仅在剩余寿命 > 450ms 且不是 `Low` 时放回队首；`Low` 事件直接丢弃，避免旧复制提示在告警后反扑。
- **同级排队**：优先级相同进入 FIFO 队列（最多 8 条）；队列溢出时丢弃优先级最低、创建最早的事件。
- **合并去重**：相同 `source_key`（如 `media`、`clipboard`、`export`、`shell-file-op`）合并/原地更新：标题或详情变化触发一次边缘回波，不叠加多条提示；进度更新原地刷新；队列内相同 key 覆盖旧事件并保留原创建时间。
- **出队**：当前事件到期或被收起后，从队列中取优先级最高、创建最早的事件；队列空则回到 `Idle`。
- **去抖来源**：剪贴板按 `GetClipboardSequenceNumber` 变化触发，并过滤与上次相同文本（自身“复制”动作不会循环弹窗）；截图按 `Pictures\Screenshots` 最新文件时间触发；媒体键与 `Win+Shift+S` 使用异步键状态低字节边沿检测并按 `hotkey-media` / `hotkey-snip` 合并。

### 弹簧参数表

| 参数 | 值 | 说明 |
| --- | --- | --- |
| 刚度 `SPRING_STIFFNESS` | 320 | 所有通道共用同一弹簧曲线 |
| 阻尼比 `SPRING_DAMPING_RATIO` | 0.82 | 微弱过冲约 0.32%，无僵硬回弹抖动 |
| 质量 `SPRING_MASS` | 1.0 | 归一化 |
| 积分步长 `SPRING_SUBSTEP_SECONDS` | 1/120 s | 半隐式欧拉，多子步独立于 16–50ms 帧抖动 |
| 收敛阈值 | 位移 < 0.01 DIP 且速度 < 0.05 DIP/s | 达到后吸附目标值，停止动画定时器 |
| 动画定时器 | 16ms（约 60fps）；低功耗 33ms；空闲 200ms | 仅动画期间提升刷新率 |
| 驱动通道 | `main_width`、`second_width`、`gap`、`height`、`radius`、`pad_x`、`pad_y`、`alpha`、`content_alpha`、`glow`、`progress` | 宽高/圆角/内边距/内容透明度/高光/液态进度统一弹簧 |
| 触发回波 `ECHO_DURATION_MS` | 560ms | 二次衰减 `(1-t)^2`；低功耗或关闭 `edgeEcho` 时不渲染 |
| 悬停展开延迟 / 离开回缩延迟 | 240ms / 180ms | 悬停展开不固定；离开/超时回缩 |
| 展开超时 | 6000ms | 点击固定展开也受超时与失焦约束 |
| 最大宽度 / 安全边距 | 380 DIP（可配 240–380）/ 左右各 24 DIP | 由 `clamp_width_for_work_area` 再按显示器工作区钳制 |

## 3. 渲染 / 合成实现、降级与命中穿透

- **窗口**：`NeatPaneIsland`，样式 `WS_POPUP`，扩展样式 `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST`；`WM_MOUSEACTIVATE` 返回 `MA_NOACTIVATE`，任何点击都不激活窗口、不抢占前台焦点。
- **合成**：固定尺寸宿主窗口（约 `maxWidth + 48` × 160 DIP，随显示器 DPI 缩放，不逐帧改 HWND 尺寸）；`IDCompositionDesktopDevice` 创建 DComp surface/visual；每帧 Direct2D 绘制透明背景、低饱和软阴影、浅色毛玻璃 Tint（`0.44` 白 / 深色 `0.10` 白）、1px 月华边缘高光与细描边、回波外描边、胶囊内容。
- **背景模糊**：非降级模式调用 `DesktopBackdropCompositor`（WinComp `CompositionBackdropBrush` + Gaussian blur），每帧将主胶囊与分体胶囊矩形及圆角同步为面板范围；Idle 与低功耗时隐藏 backdrop helper，避免其小窗口留下拖动死区。
- **流体细节**：媒体胶囊 7 根柱状频谱随播放相位起伏，并叠加 1900ms 周期流光扫过；进度兄弟胶囊/展开卡使用弹簧驱动的液态填充、前缘高光与呼吸脉冲；数字（百分比等）显式启用 OpenType `tnum` 等宽数字。
- **无模糊 / 低功耗降级**：`lowPowerMode` 或 `DesktopBackdropCompositor` 初始化失败时，隐藏 backdrop helper，改用 `fallback_surface_rgba`（浅色 0.90 / 深色 0.90，保持冷色相）与相同圆角/描边；不渲染边缘回波；动画定时器降到 33ms；悬停自动展开关闭，避免持续动画唤醒。
- **局部命中 / 点击穿透**：采用跨进程可靠的窗口级裁剪而非仅靠 `HTTRANSPARENT`：
  - 活动态（有当前事件）：用 GDI `SetWindowRgn` 把宿主窗口裁剪为主胶囊 + 分体胶囊（外扩 3 DIP 圆角）联合区域，Region 之外宿主窗口在系统命中测试中根本不存在，因此胶囊附近的 Padding/阴影区可正常点击、拖动下方窗口标题栏；胶囊内仍由 `WM_NCHITTEST` 返回 `HTCLIENT`，`WM_MOUSEACTIVATE` 返回 `MA_NOACTIVATE`。
  - 空闲态（Idle 或无事件）：整窗附加 `WS_EX_LAYERED | WS_EX_TRANSPARENT`，不注册窗口 Region，并隐藏 backdrop helper；月锚点仍正常绘制显示，但全宿主区域点击与拖动都穿透到下层窗口（实测 `WindowFromPoint` 返回下层 Chrome/Unity 窗口）。
  - 状态切换时由 `island_sync_input_region` 原子同步 Region/扩展样式，仅在 Region 矩形变化时重建。命中测试纯函数 `point_hits_island` + `client_island_rects` 单测覆盖 96/144 DPI、分体兄弟胶囊、窗口内边距与 Idle 不可点。
- **输入**：左键单击在胶囊内展开/收起；展开后点击动作按钮执行（媒体控制走 SMTC `TryTogglePlayPauseAsync` / `TrySkipNextAsync`，打开目录走 `ShellExecuteW`，复制走 `CF_UNICODETEXT`）；右键切换展开；全局轮询检测外部左键、前景窗口变化自动收起。
- **全屏 / 独占避让**：每 500ms 检查前台窗口是否覆盖当前目标显示器（排除最大化窗口、桌面/任务栏类、自身进程，以及 Remote Desktop 容器 `TscShellContainerClass`，避免远程桌面会话中误判为独占全屏而永久隐藏）；命中时将窗口 `HWND_NOTOPMOST` + `SW_HIDE`、隐藏 backdrop、清空当前事件并停止新事件入队与媒体/截图/热键轮询；离开全屏后恢复 `HWND_TOPMOST`、显示并重新锚定。
- **多屏与 DPI**：默认 `monitor = activeWindow`，每 500ms 按策略重新解析目标显示器（主屏 / 活动窗口所在屏 / 鼠标所在屏），重新计算居中宿主矩形与工作区安全宽度；显示器变化或 DPI 变化时重建 DComp surface 与 DirectWrite 文本格式（按 DPI 缩放字号），同屏不移动跨屏；`geometry` 单测覆盖负坐标副屏与 144 DPI。
- **测试覆盖**：`cargo test -p np-app --lib` 共 489 项通过，其中新增/迁移的灵动岛测试覆盖状态机、优先级抢占、同级合并、弹簧过冲/收敛、悬停展开回缩、展开超时、安全宽度钳制、命中穿透、高 DPI 居中、动作按钮布局、剪贴板预览、负坐标副屏窗口矩形与旧配置迁移。

## 4. 逐项验收清单

### 动效顺滑度

- [ ] 任意两态切换（Idle→Compact→Split→Expanded→Split/Idle）宽度、高度、圆角、内边距、内容透明度均连续弹簧过渡，无整块闪现或硬跳。
- [ ] 过冲幅度轻微（约 0.3%），回弹不抖动；动画停止后 200ms 状态定时器接管，CPU 占用回落。
- [ ] 触发瞬间可见短促月华边缘回波；回波 560ms 内衰减完毕。
- [ ] 媒体播放时频谱随节奏起伏且有柔和流光扫过；暂停时频谱回落为静态低柱。
- [ ] 进度卡片/展开卡液态填充平滑推进，百分比数字不横向抖动（`tnum`）。

### 不抢焦点与零侵入

- [ ] 悬停、左键/右键点击胶囊与动作按钮时，当前前台应用标题栏焦点保持不变（Alt-Tab 目标不变）。
- [ ] 胶囊区域外点击完全穿透到下方窗口/桌面；Idle 月锚点肉眼可辨且区域点击穿透。
- [ ] 展开卡在点击外部、切到其他应用窗口或 6s 超时后自动回缩。
- [ ] 拖拽/滚动经过胶囊边缘不产生拦截或拖影。

### 队列与抢占

- [ ] 低优先级复制提示显示期间触发高优先级文件任务完成/系统告警，立即显示高优先级内容，且旧复制提示不会在高优先级之后重复弹出。
- [ ] 连续多次复制/媒体键事件只保留一条合并提示，不出现弹窗连锁。
- [ ] 媒体进度更新原地刷新，不叠加队列条目。

### 全屏避让与多屏 DPI

- [ ] 全屏游戏、全屏视频或独占窗口覆盖灵动岛所在屏幕时，胶囊在 ≤0.5s 内隐藏且不再弹出新提示；退出全屏后恢复显示并回到 TopMost。
- [ ] 多屏下切换活动窗口到另一台显示器时，胶囊在 ≤0.5s 内重新锚定到该显示器顶部居中，无跨屏残影或撕裂。
- [ ] 100% / 150% / 200% DPI 下胶囊与文字锐利、居中一致；更改缩放或分辨率后重建 surface 并保持清晰。
- [ ] 工作区顶部存在系统顶部任务栏时，胶囊自动下移，不与其重叠。

### 原生任务栏与视觉

- [ ] 启动/禁用/重启 NeatPane 后 Windows 原生任务栏位置、自动隐藏、工作区高度均未被修改。
- [ ] 浅色/深色壁纸与系统主题切换后，毛玻璃 Tint、1px 月华高光、可读对比度同步更新；没有拼贴式白底块、齿轮/锈迹/蒸汽朋克元素。
- [ ] 关闭/模拟 backdrop 不可用或开启低功耗模式时，胶囊退化为清晰可读的无模糊表面，功能与点击穿透正常。
- [ ] 设置页「顶部灵动岛（Dynamic Island）」卡片各开关与主题/屏幕选项热重载生效，托盘菜单开关可启停灵动岛。
