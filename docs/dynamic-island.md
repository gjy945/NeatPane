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
| `Idle` | 无事件且队列为空；事件超时/被收起后回到此态 | 主胶囊 60×20，圆角 10，透明度 0.94，内容透明度 0 | 深色玻璃微胶囊 + 青蓝渐变细描边，内部为双圆点待机眼（呼吸/眨眼/视线微偏）；不占视觉中心；岛体自身可命中不穿透，周围透明穿透 |
| `Compact` | 低优先级短状态：剪贴板、截图、热键、短状态 | 高 34、圆角 17、内边距 14/7，宽 136–280 且 ≤ `CompactMax(300)` / 安全宽度 | 深色玻璃胶囊，左侧眼部表情（替代旧图标），右侧保留事件标题/次要文本；点击/右键/悬停展开 |
| `Split` | 媒体、进度、系统告警、长任务完成 | 高 40、圆角 20、内边距 14/8、兄弟胶囊间距 8；总宽 ≤ 设置上限 ≤ 380 与 `工作区宽 - 48` | 主胶囊承载眼部表情与标题/详情，兄弟胶囊承载动态频谱（播放中）/进度百分比与液态条/状态图标；点击展开 |
| `Expanded` | 点击（固定展开）、右键或悬停停留 240ms | 340×116、圆角 22、内边距 16/14 | 深色玻璃卡片 + 青蓝渐变描边；眼部表情从胶囊位置平滑滑入卡片头部；大标题 + 说明 + 中排频谱或液态进度 + 快捷动作按钮（暂停/播放、下一首、打开目录、复制、收起）；点击收起/超时 6000ms/失焦/外部点击自动回缩 |

> 视觉不新增文字徽章或贴纸：所有情绪由两只参数化矢量眼睛表达，原有事件标题/详情仅作为信息文本保留。

### 眼部表情状态机与事件映射

| 表情状态 | 触发条件（事件映射） | 驻留时长 | 打断优先级 | 眼部与边框表现 |
| --- | --- | --- | --- | --- |
| `Idle` 待机/呼吸 | 当前无事件或事件被收起后 | 持续，直到下一个事件 | 0（最低） | 双圆点眼，2800ms 周期呼吸缩放 ±5.5%，5200ms 周期视线偏移 ±0.65 DIP；每约 4.8s 自然眨眼 150ms；青蓝描边缓慢微光流转 |
| `Happy` 愉悦 | `Media`（切歌/播放状态变化）、`TaskComplete`（任务完成）、`Clipboard`（复制成功）、`Screenshot`（截图保存）、`Status` 且 `source_key = island-copy`（快捷复制成功） | 1500ms 后自动平滑回落 `Idle`（胶囊仍可显示剩余事件） | 1 | 上弯弯弧笑眼（`arch = +2.6`、高度压扁至 1.0），触发后 2.2 DIP 阻尼上扬回弹；边框高光略增强 |
| `Focus` 专注 | `Progress`（下载/进度同步）、其他 `Status` 后台状态 | 随事件存活（事件过期/被收起回 `Idle`） | 2 | 微眯聚光眼（高度 1.05、内倾 `slant = 0.85`）；边框渐变端点以 2600ms 周期缓慢环绕扫光 |
| `Surprised` 惊讶/告警 | `Alert`（系统告警/失败）、`Hotkey`（媒体键/组合键触发） | 1100ms 后平滑回落 `Idle` | 3（可打断 Happy/Focus） | 放大椭圆眼（高度 3.2），外侧 4 角星芒以 0.009 rad/ms 相位微闪；描边高光提亮 |
| `Sleep` 睡眠/免打扰 | 全屏避让命中，或设置 `mute=true`（免打扰） | 休眠期间持续 | 4（宿主驱动，最高） | 眼睛闭合为低亮度弧线（`alpha 0.34`），壳体压暗至 50%，亮度很低；全屏时窗口直接 `SW_HIDE` 零残留 |

- **状态机优先级**：`Sleep(4) > Surprised(3) > Focus(2) > Happy(1) > Idle(0)`。高优先级告警事件可打断低优先级提示；`Sleep` 只由全屏避让 / 免打扰开关驱动，唤醒后按当前仍存活事件平滑回选表情。
- **队列与抢占**沿用事件模型：`High` = `Alert` / `TaskComplete`，`Normal` = `Media` / `Progress`，`Low` = `Clipboard` / `Screenshot` / `Hotkey` / `Status`；高优先级抢占低优先级，同级 FIFO 最多 8 条，溢出丢弃最低优先级最旧事件。
- **高频防抖/合并**：事件按 `source_key` 原地合并（`media`、`clipboard`、`export`、`shell-file-op` 等），标题/详情未变化的进度刷新不会重复触发表情；表达式自身再做一层节流（见下节）。
- **免打扰与静默**：`mute` 开启时清空当前与队列事件，停止投递新提示（轮询仍推进剪贴板序列/截图时间/媒体键基线，避免解除后补弹旧事件），只保留低亮度 `Sleep` 微光；全屏隐藏时清空所有事件，退出全屏后从 `Idle` 恢复。

### 眼部矢量路径与变形参数

所有表情共用同一个闭合路径生成器 `build_eye_path()`：每只眼由左右端点 `L/R` 与上下两条三次 Bézier 曲线围成（`top1/top2`、`bottom1/bottom2` 控制点由参数计算），星芒由 `build_sparkle_path()` 生成 8 顶点四角星。路径每帧按弹簧后的参数重建，天然支持任意两态之间的形状插值（点/圆 → 椭圆 → 弯弧 → 眯眼 → 闭合），不依赖位图或贴纸切换。

| 参数（DIP） | Idle | Happy | Focus | Surprised | Sleep | 说明 |
| --- | --- | --- | --- | --- | --- | --- |
| `width`（半宽） | 1.60 | 2.55 | 2.15 | 1.95 | 2.00 | 眼睛横向尺寸 |
| `height`（半高） | 1.85 | 1.00 | 1.05 | 3.20 | 0.32 | 睁眼程度；眨眼遮罩会把有效半高乘 `1 - 0.94*blink` |
| `arch` | 0.0 | +2.60 | 0.0 | 0.0 | -0.35 | 向上弓起量，形成弯弧笑眼 / 闭眼弧 |
| `slant` | 0.0 | 0.0 | 0.85 | 0.0 | 0.0 | 内倾量，形成微眯聚光眼 |
| `spacing`（眼心半距） | 4.40 | 5.20 | 4.60 | 5.80 | 4.50 | 两眼中心间距 |
| `y_offset` | 0.0 | -0.25 + 回弹 | +0.10 | -0.40 | +0.40 | 眼对整体垂直偏移 |
| `gaze_x` | 呼吸内 `±0.65` | 0.0 | 0.0 | 0.0 | 0.0 | 待机视线微偏 |
| `glow` | 0.72 | 1.00 | 0.86 | 1.00 | 0.12 | 眼部外发光强度 |
| `sparkle` | 0.0 | 0.0 | 0.0 | 1.00 | 0.0 | 侧角星芒强度 |
| `alpha` | 1.0 | 1.0 | 1.0 | 1.0 | 0.34 | 眼部整体不透明度 |
| `border_flow` | 0.12 | 0.35 | 1.00 | 0.45 | 0.0 | 边框流光强度（Focus 最快扫光） |

路径控制点公式（以单眼中心 `(cx, cy)`、`side = ±1`）：

- 端点：`L = (cx - width, cy + side·slant)`，`R = (cx + width, cy - side·slant)`；
- 上曲线控制点：`(cx ∓ 0.62·width, cy - 1.34·height - 1.25·arch ± 0.5·side·slant)`；
- 下曲线控制点：`(cx ± 0.62·width, cy + 1.34·height - 1.25·arch ∓ 0.5·side·slant)`；
- `Happy` 回弹：`y_offset += -2.2·exp(-5.5·t)·sin(15·t)`（`t` 为触发后秒数，阻尼衰减无持续振荡）；
- 眨眼遮罩：`blink = sin(π·u)^0.65`（Idle 每周期 150ms）+ 表情切换后 80ms 内最高 0.78 的短暂闭眼遮罩，用于遮住路径插值交叉帧。

### 弹簧参数表

| 参数 | 值 | 说明 |
| --- | --- | --- |
| 刚度 `SPRING_STIFFNESS` | 320 | 壳体宽高、圆角、亮度、边框与全部眼部参数共用同一弹簧曲线 |
| 阻尼比 `SPRING_DAMPING_RATIO` | 0.82 | 轻微过冲（约 0.32%），柔和但有“灵动感”，无抖动振荡 |
| 质量 `SPRING_MASS` | 1.0 | 归一化 |
| 积分步长 `SPRING_SUBSTEP_SECONDS` | 1/120 s | 半隐式欧拉；固定子步避免 16–50ms 帧抖动 |
| 收敛阈值 | 位移 < 0.01 DIP 且速度 < 0.05 DIP/s | 达到后吸附目标值；Sleep 静态时停止动画刷新 |
| 动画定时器 | 活动 16ms（约 60fps）；Idle 33ms；低功耗 33ms；Sleep/静态 200ms | 仅动画期间提升刷新率 |
| 壳体弹簧通道 | `main_width`、`second_width`、`gap`、`height`、`radius`、`pad_x`、`pad_y`、`alpha`、`content_alpha`、`glow`、`progress` | 宽高/圆角/内边距/透明度/高光/液态进度统一弹簧 |
| 眼部弹簧通道 | `eye_width`、`eye_height`、`eye_arch`、`eye_slant`、`eye_spacing`、`eye_y`、`eye_gaze`、`eye_glow`、`eye_sparkle`、`eye_alpha`、`border_flow` | 与壳体同曲线同步插值，避免壳与眼睛不同步 |
| 触发回波 `ECHO_DURATION_MS` | 560ms | 二次衰减 `(1-t)^2`；低功耗或关闭 `edgeEcho` 时不渲染 |
| 悬停展开延迟 / 离开回缩延迟 | 240ms / 180ms | 悬停展开不固定；离开/超时回缩 |
| 展开超时 | 6000ms | 点击固定展开也受超时与失焦约束 |
| 最大宽度 / 安全边距 | 380 DIP（可配 240–380）/ 左右各 24 DIP | 由 `clamp_width_for_work_area` 再按显示器工作区钳制 |

### 避免高频切态闪烁

1. **事件合并**：同一 `source_key` 的重复事件原地合并，不生成多条提示；未变化的事件不会重复触发表情。
2. **驻留与消费标记**：`Happy`（1500ms）/`Surprised`（1100ms）为瞬态表情，驻留结束后 `transient_consumed = true`，即使事件胶囊还在也不会每帧重新触发。
3. **最小切换间隔**：非更高优先级切换至少间隔 `140ms`（`EXPRESSION_MIN_SWITCH_MS`）；更高优先级（如告警）可在 `60ms` 保护窗（`EXPRESSION_HIGH_PRIORITY_GUARD_MS`）后打断，既保证告警及时又吸收同帧连发。
4. **路径 Morph 而非硬切**：表情变化只改变弹簧目标，所有眼部通道与壳体同曲线连续插值；`80ms` 切换眨眼遮罩仅在必要时遮住路径交叉。
5. **确定性眨眼**：Idle 眨眼按周期+伪随机偏移计算，不引入随机数或额外定时器；不会与事件切换叠加成连续闪动。

## 3. 渲染 / 合成实现、降级与命中穿透

- **窗口**：`NeatPaneIsland`，样式 `WS_POPUP`，扩展样式 `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST`；`WM_MOUSEACTIVATE` 返回 `MA_NOACTIVATE`，任何点击都不激活窗口、不抢占前台焦点。
- **合成**：固定尺寸宿主窗口（约 `maxWidth + 48` × 160 DIP，随显示器 DPI 缩放，不逐帧改 HWND 尺寸）；`IDCompositionDesktopDevice` 创建 DComp surface/visual；每帧 Direct2D 绘制透明背景、低饱和冷色软阴影、深色玻璃壳体、青蓝渐变描边与眼部矢量。
- **壳体与发光**：`draw_island_shell()` 绘制深色玻璃垂直渐变底（真实模糊可用时 alpha 0.82，Idle/免打扰/无模糊降级 0.96，避免桌面文字透出）→ 斜向玻璃反光带（线性渐变 6 段）→ 2 层青蓝外缘柔光 → 5 段青蓝渐变描边（`#33CCFF → #BDF7FF → #4280FF → #4CE0FF` 循环）。`Focus` 时线性渐变端点以 2600ms 周期环绕边框扫光，其他状态 6800ms 缓慢流转，形成克制的“流光”而不闪烁。
- **眼部渲染**：`draw_island_eyes()` 从弹簧读取 11 个眼部参数，按 DPI 缩放生成每只眼的闭合 Bézier 路径与外侧发光路径，再叠加 `Surprised` 四角星芒；`blink_at()` 控制 Idle 自然眨眼与切换眨眼遮罩。Idle 眼对居中，活动态位于原图标槽，展开时随 `height` 弹簧插值滑入卡片头部，避免位置硬跳。文字使用冷白/浅蓝高对比色，在深色玻璃上保持可读性。
- **背景模糊**：非降级模式调用 `DesktopBackdropCompositor`（WinComp `CompositionBackdropBrush` + Gaussian blur），每帧将主胶囊与分体胶囊矩形及圆角同步为面板范围；Idle、免打扰与低功耗时隐藏 backdrop helper，避免其小窗口留下拖动死区。
- **流体细节**：媒体胶囊 7 根柱状频谱随播放相位起伏，并叠加 1900ms 周期流光扫过；进度兄弟胶囊/展开卡使用弹簧驱动的液态填充、前缘高光与呼吸脉冲；数字（百分比等）显式启用 OpenType `tnum` 等宽数字。
- **无模糊 / 低功耗降级**：`lowPowerMode` 或 `DesktopBackdropCompositor` 初始化失败时，隐藏 backdrop helper；低功耗时关闭外缘柔光与边框扫光（改为静态斜向青蓝渐变描边）、关闭触发回波、降低斜向反光强度，动画定时器 33ms、悬停自动展开关闭，眼部仍保留弹簧 Morph 与基础呼吸/眨眼；无模糊 fallback 使用 0.96 不透明深色玻璃底与相同渐变描边，文字对比度与命中行为不变。
- **局部命中 / 点击穿透**：采用跨进程可靠的窗口级裁剪而非仅靠 `HTTRANSPARENT`：
  - 用 GDI `SetWindowRgn` 把宿主窗口裁剪为当前可见灵动岛本体（活动态为主胶囊 + 分体胶囊，Idle 为 60×20 DIP 微光胶囊，统一外扩 3 DIP 圆角）的区域，Region 之外宿主窗口在系统命中测试中根本不存在，因此胶囊/Padding/阴影/周围顶部区域可正常点击、拖动下方窗口标题栏；岛体内部由 `WM_NCHITTEST` 返回 `HTCLIENT`，点击与拖动不会穿透到下层窗口，`WM_MOUSEACTIVATE` 返回 `MA_NOACTIVATE` 不抢焦点。
  - Idle 隐藏 backdrop helper，保留微胶囊本体交互区域，避免其小窗口或整窗透明导致拖动死区/岛体穿透。
  - 状态切换时由 `island_sync_input_region` 同步 Region，仅在可见岛体矩形变化时重建。命中测试纯函数 `point_hits_island` + `client_island_rects` 单测覆盖 96/144 DPI、分体兄弟胶囊、窗口内边距、Idle 岛体可交互与岛体外穿透。
- **输入**：左键单击在胶囊内展开/收起；展开后点击动作按钮执行（媒体控制走 SMTC `TryTogglePlayPauseAsync` / `TrySkipNextAsync`，打开目录走 `ShellExecuteW`，复制走 `CF_UNICODETEXT`）；右键切换展开；全局轮询检测外部左键、前景窗口变化自动收起。
- **全屏 / 独占避让**：每 500ms 检查前台窗口是否覆盖当前目标显示器（排除最大化窗口、桌面/任务栏类、自身进程，以及 Remote Desktop 容器 `TscShellContainerClass`，避免远程桌面会话中误判为独占全屏而永久隐藏）；命中时清空当前事件与队列、表达式进入 `Sleep`，将窗口 `HWND_NOTOPMOST` + `SW_HIDE`、隐藏 backdrop、停止新事件入队与媒体/截图/热键轮询（`Sleep`/全屏期间零残留）；离开全屏后恢复 `HWND_TOPMOST`、显示、重新锚定并从 `Idle` 恢复。
- **多屏与 DPI**：默认 `monitor = activeWindow`，每 500ms 按策略重新解析目标显示器（主屏 / 活动窗口所在屏 / 鼠标所在屏），重新计算居中宿主矩形与工作区安全宽度；显示器变化或 DPI 变化时重建 DComp surface 与 DirectWrite 文本格式（按 DPI 缩放字号与眼部几何），同屏不移动跨屏；`geometry` 单测覆盖负坐标副屏与 144 DPI。
- **测试覆盖**：`cargo test -p np-app --lib` 共 498 项通过，其中新增/迁移的灵动岛测试覆盖事件状态机、优先级抢占、同级合并、瞬态驻留回落、表情事件映射、高频节流防闪烁、Sleep/唤醒与眨眼/Morph 参数、弹簧过冲/收敛、悬停展开回缩、展开超时、安全宽度钳制、命中穿透、高 DPI 居中、动作按钮布局、剪贴板预览、负坐标副屏窗口矩形、免打扰配置与旧配置迁移。

## 4. 逐项验收清单

### 动效顺滑度与眼部表情

- [ ] 任意两态切换（Idle→Compact→Split→Expanded→Split/Idle）宽度、高度、圆角、内边距、内容透明度均连续弹簧过渡，无整块闪现或硬跳。
- [ ] 壳体为深色玻璃底 + 青蓝渐变发光描边 + 斜向微反光 + 外缘柔光，无齿轮/锈迹/蒸汽朋克元素，也不新增文字贴纸。
- [ ] Idle 双圆点眼可见呼吸、偶发自然眨眼与轻微视线偏移；点击/悬停胶囊本身不穿透，周围顶部区域穿透。
- [ ] 媒体切歌、任务完成、复制成功触发 `Happy`（弯弧笑眼 + 上扬回弹，约 1.5s 后回落 Idle）；进度/后台任务显示 `Focus`（微眯聚光眼 + 边框流光扫过）；告警/新消息/触发显示 `Surprised`（放大椭圆眼 + 侧角星芒，约 1.1s 后回落）。
- [ ] 高频连续复制/媒体更新/进度刷新不会导致表情逐帧闪烁或硬切；告警可打断低优先级提示。
- [ ] 触发瞬间可见短促青蓝边缘回波；回波 560ms 内衰减完毕。
- [ ] 媒体播放时频谱随节奏起伏且有柔和流光扫过；暂停时频谱回落为静态低柱。
- [ ] 进度卡片/展开卡液态填充平滑推进，百分比数字不横向抖动（`tnum`）。

### 不抢焦点与零侵入

- [ ] 悬停、左键/右键点击胶囊与动作按钮时，当前前台应用标题栏焦点保持不变（Alt-Tab 目标不变）。
- [ ] 胶囊区域外点击完全穿透到下方窗口/桌面；岛体（含 Idle 微胶囊）自身可命中不穿透。
- [ ] 展开卡在点击外部、切到其他应用窗口或 6s 超时后自动回缩。
- [ ] 拖拽/滚动经过胶囊边缘不产生拦截或拖影。

### 队列、抢占与免打扰

- [ ] 低优先级复制提示显示期间触发高优先级文件任务完成/系统告警，立即显示高优先级内容，且旧复制提示不会在高优先级之后重复弹出。
- [ ] 连续多次复制/媒体键事件只保留一条合并提示，不出现弹窗连锁。
- [ ] 媒体进度更新原地刷新，不叠加队列条目。
- [ ] 开启设置页「免打扰（收拢为低亮度微光）」后清空当前队列、停止新提示，只保留低亮度闭眼微光；关闭后恢复 Idle 呼吸眼，不补弹静默期间的事件。

### 全屏避让与多屏 DPI

- [ ] 全屏游戏、全屏视频或独占窗口覆盖灵动岛所在屏幕时，胶囊在 ≤0.5s 内隐藏（Sleep/零残留）且不再弹出新提示；退出全屏后恢复显示并回到 TopMost，以 Idle 呼吸眼重新出现。
- [ ] 多屏下切换活动窗口到另一台显示器时，胶囊在 ≤0.5s 内重新锚定到该显示器顶部居中，无跨屏残影或撕裂。
- [ ] 100% / 150% / 200% DPI 下壳体、渐变描边、眼部路径、星芒与文字锐利、居中一致；更改缩放或分辨率后重建 surface 并保持清晰。
- [ ] 工作区顶部存在系统顶部任务栏时，胶囊自动下移，不与其重叠。

### 原生任务栏与降级

- [ ] 启动/禁用/重启 NeatPane 后 Windows 原生任务栏位置、自动隐藏、工作区高度均未被修改。
- [ ] 浅色/深色壁纸与系统主题切换后，壳体冷色玻璃、青蓝描边与文字对比度保持可读；没有拼贴式白底块。
- [ ] 关闭/模拟 backdrop 不可用或开启低功耗模式时，胶囊退化为清晰可读的深色无模糊表面，关闭外缘柔光/扫光/回波，眼部 Morph 与点击穿透/命中仍正常。
- [ ] 设置页「顶部灵动岛（Dynamic Island）」卡片各开关（含免打扰、低功耗、主题/屏幕选项）热重载生效，托盘菜单开关可启停灵动岛。
