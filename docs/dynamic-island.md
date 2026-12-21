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

## 2. 形态、尺寸、圆角、舱间距与 DPI 缩放

灵动岛只承担“顶部居中的轻量瞬态浮窗 + 眼部表情”职责：不接管原生任务栏、不生成整条替代型顶栏、不做桌宠。常态尺寸相对 v1（主胶囊 60×20）**宽度 +26.7%、高度 +20%**；眼部矢量在渲染层再统一乘 `EYE_VECTOR_SCALE = 1.24`（Idle 与各展开态顶部眼部同比放大 1.24×），描边收细到 `0.82 + 0.22·flow` DIP，外发光降饱和并收柔到 2 层、主透明度 `0.085`。空载（Idle）新增零遮挡视线跟随、悬停微扩（不展开大卡片）与点击按压回弹 + 眨眼反馈，详见第 7 节。

### 2.1 当前生效尺寸规格（DIP，SSOT，v5.8）

> 尺寸、圆角、内边距唯一定义在 `crates/np-app/src/island/model.rs` 常量，并由 `layout_for` 输出；本节与第 10 节一致，历史版本数值表已折叠到 9.4 变更记录。

| 状态 | 主宽 | 高 | 圆角 | 右区/频谱宽 | 间距 | 内边距 X/Y | 眼部总缩放* | 说明 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `Idle` 常态 | 88 | 28 | 14 | 0 | 0 | 0 / 0 | 1.24 | 双圆点呼吸眼；`alpha=0.94`，`content_alpha=0`；悬停 1.08×、按压 0.94×；头顶不再绘制单颗移动小白点（方案 A，默认关闭），巡航反馈仅保留双眼低幅微偏 |
| `Resident` 驻留（Stage 2） | **分层**：纯 Idle/情绪叠加 **88**（=Idle）；Progress/TaskComplete(Done)/表达式指示器 **100**；Alert **92**（独立档位，区别于 100 与 Idle 88）；Media **116**（侧边竖向为顶部胶囊顺时针旋转 90°：宽 28、长 = 水平档位宽 88/92/100/116） | 28 | 14 | 0（右指示槽：Media 42 / Progress 32 / Alert·图标 20） | 0 | 12 / 4 | 1.24 | 高统一 28 DIP（与 Idle 一致，无 26/28 跳动）、圆角 14、`alpha=0.90`；左眼槽固定 22 DIP（中心距左 23），与右指示槽保留 ≥20–24 DIP 呼吸间隙；纯情绪表情双眼居中 |
| `Expanded-Single` | 376（≤ 安全宽） | 60 | 30 | 0 | 0 | 18 / 10 | 1.0→0.94 | 短提示/状态；右侧 62×28 按钮（间距 6、右距 16、垂直居中） |
| `Expanded-Dual`（单岛合并） | `380 - 64 = 316`（`total=min(380, allowed)`；右宽 `min(64, max(72, .36·total), max(64, total-96))`） | 76 | 22 | **64（占总宽 16.8% ≤ 18%）** | 0 | 14 / 8 | 1.0→0.94 | 单一圆角岛体：DComp 壳、backdrop 面板、GDI Region、命中检测全部使用 `unified_island_body` + `island_shell_geometry`；右区无独立外壳 |

\* 眼部总缩放 = `max(dpi,96)/96 × eye_scale × EYE_VECTOR_SCALE(1.24)`；`eye_scale` 驻留态 1.0，展开态随 `expanded_mix` 线性降到 `EXPANDED_EYE_SCALE_DIP=0.94`（`1.0 - 0.06·expanded_mix`），不再额外放大。
\* 宿主窗口：宽 `clamp(allowed + 120, 300, 520) × scale`，高 `160 × scale`；`allowed = max(160, min(maxWidthDip, work_width_dip - 48))`。Region/命中矩形 = `visual_body` 外扩 `ISLAND_REGION_PAD_DIP=3`（按 DPI），圆角半径 = `radius·scale + pad`，由 `island_shell_geometry` 单函数同时喂给 `SetWindowRgn`、backdrop、壳体和 `WM_NCHITTEST`/点击命中。

### 2.2 DPI 缩放公式与上下限

- **缩放因子**：`scale = max(dpi, 96) / 96`，其中 `dpi` 为目标显示器 `GetDpiForMonitor(MDT_EFFECTIVE_DPI)`（失败回退 96；窗口创建后若 `GetDpiForWindow` 不同则以其为准）。**DPI 下限钳制为 96**，即低于 100% 的逻辑 DPI 不再缩小，避免小屏/低 DPI 下眼睛退化；`scale ≥ 1.0`。
- **DIP → 物理像素**：`px = round(dip × scale)`（GDI 路径用 `MulDiv(dip, max(dpi, 96), 96)`），所有绘制值 `px ≥ 1`；圆角、描边宽度、外发光扩散（1.2 / 2.5 DIP，线宽 3.4 / 1.5 DIP）、眼部路径、`tnum` 字号、按钮与命中矩形统一走同一 `scale`。Idle 视线跟随偏移按 DIP 定义，只乘显示器 DPI `scale`，不再乘眼部矢量 `1.24×`。
- **宽度上下限**：
  1. 设置项 `maxWidthDip` 钳制到 **240–380 DIP**（默认 380）；
  2. 显示器安全宽度：`allowed = max(160, min(maxWidthDip, work_width_dip - 48))`（左右各留 24 DIP 安全边距）；
  3. 各状态再按上表 `min(…, allowed)` 钳制；`allowed` 的下限为 160 DIP，`layout_for` 内部再以 `max_width = max(allowed, 160)` 兜底；
  4. 宿主窗口宽度（含阴影/过渡留白）`= round(clamp(allowed + 120, 300, 520) × scale)`，并受工作区宽度约束（见 2.1）。
- **高度上下限**：胶囊高度不随 DPI 反向压缩，`px = round(height_dip × scale)` 且 `≥ 1`；宿主窗口高度 `= min(work_height_px, round(160 × scale))`，为展开/回弹/阴影留出固定画布，不逐帧改 HWND 尺寸。
- **DPI 上限**：不设人为的固定 DPI 上限，但物理像素尺寸最终受 `work_width_px` / `work_height_px` 与宿主窗口最大 520 DIP 宽度钳制；表面的实际尺寸取自 `GetClientRect`，因此超高 DPI 下不会创建超出工作区的 surface。DPI 变化时重建 DComp surface、DirectWrite 文本格式（`formats_dpi`）与 GDI 命中区域。

## 3. 眼部表情状态机、层级与弹簧参数

### 3.1 固定图层栈（自底向顶）

| 顺序 | 图层 | 实现位置 | 约束 |
| --- | --- | --- | --- |
| 0 | 低饱和冷色软阴影 | `draw_island_content` | 仅视觉衬托，不参与命中 |
| 1 | 壳体玻璃底 | `draw_island_shell` 第 1 层 | 深色玻璃垂直渐变（顶部 `#132033` → 中 `#0D1626` → 底 `#070B15` 近似色）；真实模糊可用时 alpha 0.82，Idle/免打扰/无模糊降级 0.96 |
| 2 | 青蓝渐变描边 | `draw_island_shell` 第 2 层 | 5 段渐变 `#33CCFF → #BDF7FF → #4280FF → #4CE0FF` 循环，线宽 `(0.82 + 0.22·flow)·max(scale, 0.75)` DIP（Idle `flow=0.12` 时约 0.846 DIP），比 v2 再收细；`border_strength = 0.72 + 0.28·glow`、`highlight = 0.42 + 0.50·flow + 0.18·glow`，悬停时随 `glow` 提亮；低功耗固定静态方向 |
| 3 | 斜向高光 | `draw_island_shell` 第 3 层 | 6 段线性渐变斜向反光，正常 alpha 0.072、低功耗 0.035 |
| — | 触发边缘回波（瞬态） | `draw_island_content` | 560ms `(1-t)²` 衰减，低功耗/关闭 `edgeEcho` 时跳过 |
| 4 | 内容文本/按钮/波形/进度 | `draw_island_capsule` / `draw_island_expanded` | 文本不覆盖眼部槽位；展开态用 `expanded_mix` 在胶囊内容与展开内容之间交叉淡入淡出 |
| 5 | **眼部表情层（顶层实体）** | `draw_island_eyes` | 在文本/按钮之后绘制；`alpha = springs.alpha × springs.eye_alpha`，**绝不乘 `content_alpha`**；初始 `eye_alpha = 1.0`（Sleep 为 0.34）非零；详见 3.3 |
| 6 | 外缘柔光 | `draw_island_outer_glow` | 最后绘制但只画在壳体轮廓**外侧**（扩散 1.2 / 2.5 DIP，线宽 3.4 / 1.5 DIP，主 alpha `0.085·glow`，低饱和冷蓝 `(0.36,0.74,0.94)` / `(0.44,0.64,0.86)` / `(0.34,0.74,0.92)`），不覆盖眼部填充，让放大的眼睛保持对比度；低功耗/无模糊跳过 |

> 结论：壳体玻璃底 → 青蓝渐变描边 → 斜向高光 →（文本/控件）→ 眼部表情层 → 外缘柔光。眼部是壳体内部最高 Z 序的实体图层，外发光位于最顶但只作用于轮廓外缘，不会遮挡或裁剪眼睛。

### 3.2 表情状态机（当前 13 态）

状态机位于 `island/expression.rs`（`EyeExpression` 13 态 + 独立 overlay 叠加层），视觉映射位于 `island/face.rs`（16 个 FaceId）。当前生效的优先级、驻留、EyeMorph 数值与配色以第 10 节及 9.2 记录为准：Idle 0 / Peek·Smug 1 / Happy·Pocket 2 / Done·Listening·Loading 3 / Focus·Warning 4 / Dizzy 5 / Surprised 6 / Sleep 7；基础驻留 Happy 1500ms、Surprised 1100ms、Warning 2400ms、Done 1300ms、Dizzy 900ms，点击问候叠加层强制 ≥1300ms。

### 3.3 防抖窗口与高 Z 序可见性约束

| 规则 | 数值/实现 | 目的 |
| --- | --- | --- |
| 普通切换最小间隔 `EXPRESSION_MIN_SWITCH_MS` | 140ms | 吸收低/中优先级事件连发，防止逐帧闪变 |
| 高优先级打断保护窗 `EXPRESSION_HIGH_PRIORITY_GUARD_MS` | 60ms | 告警可快速打断低优先级，但吸收同帧/极短连发 |
| 同表情新触发节流 | 同一瞬时表情（Happy/Surprised）重复新事件间隔 ≥ 140ms 才重启回弹 | 连续复制/切歌不抖眼 |
| 瞬态驻留 `dwell_ms` | Happy 1500ms、Surprised 1100ms；结束后 `transient_consumed = true` | 驻留结束平滑回 Idle，同一事件不会每帧重触发 |
| Sleep 唤醒 | 立即切换，无保护窗等待 | 退出全屏/关闭免打扰后无延迟恢复 |
| 切换过渡 | 仅改弹簧目标，11 个眼部通道 + 壳体通道同曲线连续 Morph，无硬切、无“切换眨眼遮罩” | 不出现裁切/闭眼帧 |
| 眨眼 | 仅 `Idle` 调用 `blink_at()`：自然周期 150ms（4800ms 周期）+ 点击手动眨眼 180ms，取 `max(periodic, manual)`；`Happy / Focus / Surprised` 恒为 `blink = 0` | 保证情绪表情全程可见；点击反馈与自然眨眼平滑叠加 |
| 睁开度下限 | `open = clamp(1 - blink·0.55, 0.45, 1.0)`，半高下限 `0.32·scale`（`scale` 为含 `EYE_VECTOR_SCALE` 的最终眼部缩放） | Idle 眨眼也不会把眼压没 |
| 眼部不透明度 | `eye_alpha = springs.alpha · springs.eye_alpha`（不乘 `content_alpha`）；Idle/Happy/Focus/Surprised `eye_alpha = 1.0`，Sleep 0.34 | 首帧即非零 alpha，展开/胶囊切换期间眼睛不被内容淡入淡出吃掉 |
| 遮罩/裁剪/混合 | 不使用 `PushLayer` 蒙版、几何裁剪、`ID2D1BitmapMaskBrush` 或特殊混合模式；正常 `FillGeometry` 源覆盖（premultiplied surface），仅目标空白处预先 `Clear(alpha=0)` | Happy / Media-Happy / Focus / Surprised 不会被裁剪清零 |
| 眼部路径 | 参数化闭合三次 Bézier `build_eye_path()` + 8 顶点四角星 `build_sparkle_path()`；每帧按弹簧参数重建 | 任意两态连续形状插值 |

### 3.4 眼部矢量参数（当前生效，DIP）

所有表情共用闭合 Bézier 路径生成器 `build_eye_path()`；最终像素尺寸 `= 参数 × (max(dpi,96)/96) × eye_scale × EYE_VECTOR_SCALE(1.24)`（驻留/胶囊 `eye_scale=1.0`，展开态线性降到 0.94；顶部展开眼与标题基线对齐）。

| 表情 | width | height | arch | slant | spacing | y_offset | gaze_x | glow | sparkle | alpha | border_flow |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Idle | 2.10 | 2.20 | 0.0 | 0.0 | 6.00 | 0.0 | 0.0 | 0.60 | 0.0 | 1.0 | 0.10 |
| Happy | 3.15 | 0.82 | 3.35 | 0.0 | 6.15 | -0.35 | 0.0 | 0.95 | 0.0 | 1.0 | 0.32 |
| Focus | 2.65 | 0.92 | 0.0 | 1.35 | 4.55 | 0.05 | 0.0 | 0.82 | 0.0 | 1.0 | 1.00 |
| Surprised | 2.75 | 4.15 | 0.0 | 0.0 | 6.75 | -0.55 | 0.0 | 1.00 | 0.0（前 300ms 峰值 0.85） | 1.0 | 0.40 |
| Sleep | 2.80 | 0.22 | -0.25 | 0.0 | 5.10 | 0.52 | 0.0 | 0.08 | 0.0 | 0.30 | 0.0 |
| Listening | 2.20 | 1.95 | 0.15 | 0.65 | 5.05 | -0.10 | 0.95 | 0.85 | 0.0 | 1.0 | 0.55 |
| Loading | 2.45 | 1.55 | 0.25 | 0.50 | 5.15 | 0.08 | 1.35 | 0.78 | 0.0 | 1.0 | 0.70 |
| Done | 3.00 | 0.95 | 2.90 | 0.0 | 5.95 | -0.22 | 0.0 | 0.95 | 0.0 | 1.0 | 0.50 |
| Warning | 2.80 | 0.72 | 0.20 | 0.55 | 5.35 | 0.18 | 0.0 | 0.80 | 0.0 | 1.0 | 0.45 |
| Peek | 2.05 | 2.45 | 0.35 | 0.0 | 6.15 | -0.35 | 2.35 | 0.85 | 0.0 | 1.0 | 0.18 |
| Dizzy | 2.05 | 2.05 | 0.55 | 0.50 | 5.35 | 0.0 | 0.0 | 0.78 | 0.0 | 1.0 | 0.45 |
| Smug | 2.50 | 1.15 | 1.05 | 0.40 | 6.00 | -0.05 | 0.50 | 0.74 | 0.0 | 1.0 | 0.22 |
| Pocket | 2.35 | 1.85 | 0.45 | 0.0 | 4.15 | 0.22 | 0.0 | 0.84 | 0.0 | 1.0 | 0.28 |

动态修饰：Idle 呼吸 ±5.5%（2800ms）、gaze ±0.65（5200ms）、自然眨眼 4800ms 周期；Happy 阻尼上扬回弹；Surprised 前 300ms 放大 +14% 且 sparkle 0.85 衰减；Dizzy 单层微旋（gaze 0.70·sin(5.5s) / y 0.45·cos(4.2s) / slant 0.50±0.22 / arch 0.55±0.18）。

路径控制点公式（单眼中心 `(cx, cy)`、`side = ±1`）：

- 端点：`L = (cx - width, cy + side·slant)`，`R = (cx + width, cy - side·slant)`；
- 上曲线控制点：`(cx ∓ 0.62·width, cy - 1.34·height - 1.25·arch ± 0.5·side·slant)`；
- 下曲线控制点：`(cx ± 0.62·width, cy + 1.34·height - 1.25·arch ∓ 0.5·side·slant)`；
- `Happy` 回弹：`y_offset += -2.2·exp(-5.5·t)·sin(15·t)`，`t` 为触发后秒数（上限 26s），阻尼衰减无持续振荡；
- 眼部位置：胶囊态位于左侧图标槽（`height·0.42` 的 12–24 DIP 槽），展开态滑向卡片头部槽位（Dual 22 DIP / Single 20 DIP），位置随 `expanded_mix` 弹簧插值；Idle 居中。

### 3.5 弹簧参数表

| 参数 | 值 | 说明 |
| --- | --- | --- |
| 刚度 `SPRING_STIFFNESS` | 320 | 壳体宽高、圆角、间距、内边距、透明度、边框与全部眼部参数共用同一弹簧曲线 |
| 阻尼比 `SPRING_DAMPING_RATIO` | 0.82 | 轻微过冲，柔和但有“灵动感”，无持续振荡 |
| 质量 `SPRING_MASS` | 1.0 | 归一化 |
| 积分步长 `SPRING_SUBSTEP_SECONDS` | 1/120 s | 半隐式欧拉；单帧 `dt` 先钳到 ≤ 0.1s，再拆固定子步 |
| 收敛阈值 | `|x - target| < 0.01` 且 `|v| < 0.05` | 达到后吸附目标并清零速度；可进入静态刷新 |
| 动画定时器 | 活动 16ms（≈60fps）；Idle 33ms；低功耗 33ms（≈30fps）；Sleep/静态 200ms | 仅动画期间提升刷新率 |
| 壳体弹簧通道（11） | `main_width`、`second_width`、`gap`、`height`、`radius`、`pad_x`、`pad_y`、`alpha`、`content_alpha`、`glow`、`progress` | 宽高/圆角/内边距/透明度/高光/液态进度统一弹簧 |
| 眼部弹簧通道（11） | `eye_width`、`eye_height`、`eye_arch`、`eye_slant`、`eye_spacing`、`eye_y`、`eye_gaze`、`eye_glow`、`eye_sparkle`、`eye_alpha`、`border_flow` | 与壳体同曲线同步插值 |
| 展开混合通道 | `expanded_mix`（0=胶囊内容，1=展开内容） | 同弹簧交叉淡入淡出，文本/按钮不硬切 |
| 触发回波 `ECHO_DURATION_MS` | 560ms | 二次衰减 `(1-t)²`；低功耗或关闭 `edgeEcho` 时不渲染 |
| 空载悬停/按压混合通道 | `hover_mix`、`press_mix`（默认 0，目标 0/1，走同一 `ISLAND_SPRING`） | 仅 Idle 生效；`hover_mix` 驱动 1.08× 微扩、提亮与眼睛上抬，`press_mix` 驱动 0.94× 压缩（按压优先于悬停） |
| 空载悬停容错 | `IDLE_HOVER_TOLERANCE_DIP = 3.0` DIP（随 DPI 缩放） | 只有光标进入胶囊外缘 +3 DIP 内才算悬停；绝不由悬停自动展开大卡片 |
| 视线跟随弹簧 `GAZE_SPRING` | 刚度 `80`、阻尼比 `0.62`、质量 `1.0`、步长 1/120s；收敛阈值同 `0.01 / 0.05` | 独立于壳体弹簧的低阻尼顺滑跟随/回中；感应半径 `192 DIP`、最大偏移 `2.6 DIP`、纵向系数 `0.55`、静止超时 `1200ms` |
| 展开超时 | 6000ms | 点击固定展开也受超时、失焦、外部点击约束 |
| 最大宽度 / 安全边距 | 380 DIP（可配 240–380）/ 左右各 24 DIP | `island_allowed_width_dip` + `clamp_width_for_work_area` 按工作区再钳制 |

## 4. 渲染/合成、降级、命中与全屏避让

- **窗口**：`NeatPaneIsland`，`WS_POPUP`，扩展样式 `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST`；`WM_MOUSEACTIVATE` 返回 `MA_NOACTIVATE`，任何点击都不激活窗口、不抢占前台焦点。
- **合成**：固定尺寸宿主窗口（宽度 `clamp(allowed + 48, 240, 440)` DIP、高度 160 DIP，随 DPI 缩放，不逐帧改 HWND 尺寸）；`IDCompositionDesktopDevice` 创建 premultiplied DComp surface/visual；Direct2D 以物理像素为单位、透明清屏后按第 3.1 节固定图层栈绘制。
- **背景模糊**：非降级且非 Idle/免打扰时调用 `DesktopBackdropCompositor`（WinComp `CompositionBackdropBrush` + Gaussian blur，模糊半径 `clamp(blur·scale, 8, 48)` 像素），面板矩形与圆角同步主/右舱；Idle、免打扰、低功耗时隐藏 backdrop helper，避免小窗口形成拖动死区或透出桌面文字。
- **流体细节**：媒体频谱 7 根柱随播放相位起伏并叠加 1900ms 流光；进度液态条由弹簧 `progress` 驱动，前缘高光 + 脉冲；百分比等数字启用 OpenType `tnum` 等宽数字。
- **低功耗 / 无模糊 / 静态边框降级**：
  - 触发条件：设置 `lowPowerMode`，或 `DesktopBackdropCompositor` 不可用（`!backdrop_available`）。
  - 表现为壳体底 alpha 提升到 0.96 保证可读；隐藏真实模糊面板；描边改为静态斜向青蓝渐变（不再按 2600/6800ms 旋转）；跳过外缘柔光（第 6 层）；跳过触发回波；斜向高光降到 0.035；动画间隔 33ms（≈30fps）。低功耗不再触发任何大卡片展开；眼部 Morph、Idle 呼吸/眨眼/视线跟随、悬停/按压微交互与命中/穿透行为保持不变（仅全屏避让、免打扰或关闭设置项时停用微交互）。
- **局部命中 / 点击穿透**：
  - `SetWindowRgn` 把宿主窗口裁剪为当前可见岛体（主舱 + 分体/右舱，圆角半径 + 3 DIP）的 GDI Region，仅外扩 **3 DIP** 作为最小容错；Region 之外系统级命中不存在，顶部空白/阴影区可正常点击、拖动下方窗口标题栏。
  - 岛体内部 `WM_NCHITTEST` 返回 `HTCLIENT`（`point_hits_island` 精确检查主/右舱矩形），点击拖动不穿透；`WM_MOUSEACTIVATE` 返回 `MA_NOACTIVATE`。
  - 状态切换/展开/回缩时 `island_sync_input_region` 仅在可见矩形变化时重建 Region；命中测试纯函数 `point_hits_island` + `client_island_rects` 覆盖 96/144 DPI、双舱、右舱、Idle 本体可交互与岛体外穿透。
- **输入**：空载 Idle 左键按下压缩、松开回弹并触发一次 180ms 眨眼反馈（不展开大卡片）；有事件时左键单击胶囊展开/收起，展开后点击动作按钮执行（媒体走 SMTC `TryTogglePlayPauseAsync` / `TrySkipNextAsync`，打开目录走 `ShellExecuteW`，复制走 `CF_UNICODETEXT`）；**右键语义**：展开态右键优先收口回驻留态（不丢会话），驻留态右键清除当前会话（媒体登记 dismissal / 告警标记已读）并弹 600ms Done 微光确认，仅队列与挂起底盘都为空时才落回 Idle；轮询外部左键与前景窗口变化自动收起；动作按钮命中矩形按形态区分（`expanded_action_rects_for`：Dual 底部行 `24 DIP` 高 / Single 右侧行 `62×28`）。
- **免打扰与静默**：`mute = true` 时清空当前与队列事件、停止投递新提示（轮询仍推进基线，避免解除后补弹旧事件），只保留低亮度 `Sleep` 微光；关闭后恢复 `Idle`。
- **全屏 / 独占避让**：每 500ms 检查前台窗口是否覆盖目标显示器（排除最大化窗口、桌面/任务栏类、自身进程，以及 Remote Desktop 容器 `TscShellContainerClass`，避免远程会话误判）；命中时清空事件与队列、表达式进入 `Sleep`（dormant），窗口 `HWND_NOTOPMOST` + `SW_HIDE`、隐藏 backdrop、停止新事件入队与剪贴板/截图/媒体键轮询；同时调用 `reset_pointer_interaction()` 立即清零悬停/按压/视线跟随，`island_tick` 在调用 `island_poll_pointer` 之前直接返回，`WM_MOUSEMOVE` 直接返回，全屏期间不再执行 `GetCursorPos` 轮询或悬停计算；退出全屏后恢复 `HWND_TOPMOST`、`ShowWindow(SW_SHOWNOACTIVATE)`、重新锚定并从 `Idle` 呼吸眼恢复。
- **多屏与 DPI**：`monitor` 策略支持 `primary` / `activeWindow`（默认）/ `cursor`，每 500ms 重新解析目标显示器并按工作区重新居中；显示器、work area、DPI 或缩放变化时重建 surface、文本格式与 Region；同屏不移动跨屏，锚点始终为工作区顶部居中（支持顶部任务栏自动下移与负坐标副屏）。
- **测试覆盖**：`cargo test -p np-app --lib` 共 **507** 项通过，其中灵动岛测试覆盖事件状态机、优先级抢占、同级合并、瞬态驻留回落、表情映射、高频节流防闪烁、Sleep/唤醒、Idle/Happy/Focus/Surprised/Sleep Morph 与眼部占比、Idle 眨眼下限与非 Idle 不遮罩、点击眨眼与自然眨眼叠加、`EYE_VECTOR_SCALE` 范围、弹簧过冲/收敛、Idle/Single/Dual 布局（含 Dual 84 DIP 瘦身）与安全宽度钳制、悬停不自动展开且只微扩、按压压缩/回弹与按压优先、视线偏移公式/静止超时/回中弹簧、命中穿透与 3 DIP 容错点击区域、自描述副标题过滤、上下文动作按钮布局（媒体仅 2 键且无收起键）、高 DPI 居中、剪贴板预览、负坐标副屏窗口矩形、免打扰配置与旧配置迁移。

## 5. 眼部/图层排障清单与自测用例

### 5.1 眼部不可见 / 被裁切 / 状态错误排障

| 排查项 | 检查点 | 正确表现 / 修复方向 |
| --- | --- | --- |
| **Z 序** | 是否在 `draw_island_capsule` / `draw_island_expanded` 文本与按钮之后调用 `draw_island_eyes`；外发光是否只画在轮廓外侧 | 眼部位于壳体内部最高实体 Z 序；外发光扩散仅 1.2 / 2.5 DIP，不覆盖眼睛填充 |
| **眼部辨识度** | 是否在 `draw_island_eyes` 中乘了 `EYE_VECTOR_SCALE = 1.24`（Idle 与展开态同比放大）；描边是否收细到 `0.82 + 0.22·flow`；外发光是否降饱和且主 alpha ≤ `0.085` | Idle/Happy/Focus/Surprised/Sleep 在真实 DPI 下轮廓清晰可分；眼睛高亮色 `(0.97,1.0,1.0)`、青色微光 `(0.23,0.86,1.0)`；外发光不盖过眼形 |
| **Idle 指针微交互** | `island_poll_pointer` 是否只在 Idle 且未隐藏/未免打扰/未休眠时调用；是否把**客户区局部坐标**与客户区中心同时传给 `GazeFollow`；`hover_mix` / `press_mix` 是否只改 Idle；悬停是否永远不会把 `expanded` 置真 | 光标在 192 DIP 半径内跟随（最大 2.6 DIP、纵向 ×0.55），静止 1200ms 或越界平滑回中；悬停只 1.08× 微扩 + 提亮，不弹大卡片；按压 0.94× 并释放后回弹 + 180ms 眨眼 |
| **遮罩/裁剪** | 是否对眼部使用 `PushLayer` 蒙版、`CreateLayer`、`ID2D1Geometry::Combine` 裁剪或按状态切换的闭眼遮罩；`blink_at()` 是否仅对 Idle 调用 | Happy / Media-Happy / Focus / Surprised `blink = 0`、`open = 1.0`；Idle 眨眼下限 `open ≥ 0.45`、`half_h ≥ 0.32·scale`；无任何裁剪层 |
| **Alpha 乘积** | 眼部 alpha 是否误乘了 `content_alpha`；初始 `eye_alpha` 是否为 0；Sleep 是否为 0 | 应为 `springs.alpha × springs.eye_alpha`；Idle/Happy/Focus/Surprised 的 `eye_alpha = 1.0`，Sleep = 0.34；`content_alpha = 0` 的 Idle 仍要画出眼睛 |
| **混合模式/表面** | surface 是否为 `DXGI_ALPHA_MODE_PREMULTIPLIED`；是否误用加色/擦除混合；`Clear` 是否只在每帧清成全透明 | 正常源覆盖 `FillGeometry`；颜色用预乘兼容的普通 alpha 笔刷；`glow_color` 与 `bright` 分离绘制，不依赖特殊混合 |
| **路径退化** | `eye_width` / `eye_height` 是否被弹簧或 clamp 压到 0；DPI 是否 < 96 导致缩小；`size_scale` 是否在展开时生效 | `width ≥ 0.08`、`height ≥ 0.04`、`half_h ≥ 0.32·scale`；`scale = max(dpi, 96)/96 × eye_scale × 1.24`；展开 `eye_scale = 1.0 - 0.06·expanded_mix`（最低 0.94）；Idle 指针跟随偏移仅乘 `max(dpi,96)/96` |
| **状态机卡死** | 休眠标志是否残留；`transient_consumed` 是否阻止新事件；切换节流是否误挡更高优先级；事件身份是否未更新导致新事件被当成旧事件 | 清空事件复位身份；新事件 140ms / 高优先级 60ms 后切换；Sleep 唤醒立即；mute/全屏退出后 `dormant = false` 且 `sync` 回到 Idle 或存活事件表情 |
| **命中穿透** | Region 是否覆盖 Idle 76×24 本体；`point_hits_island` 是否使用主/右舱实际矩形；Region 是否只在可见岛体 + 3 DIP 内 | 岛体返回 `HTCLIENT` 不穿透；Region 外 `HTTRANSPARENT` 穿透到下层窗口；悬停判定用基准 Idle 矩形外扩 3 DIP，但不扩大可点击本体、不阻塞浏览器标签栏/标题栏；单岛合并后 Region、backdrop、壳体和 `WM_NCHITTEST`/点击命中统一使用 `island_shell_geometry`（`visual_body` 外扩 3 DIP 圆角矩形），无分舱缺口 |
| **全屏停用微交互** | 全屏/独占命中时是否调用 `reset_pointer_interaction()`；`island_tick` 是否在 `fullscreen_hidden` 早退后才调用 `island_poll_pointer`；`WM_MOUSEMOVE`/`WM_LBUTTONDOWN` 是否在隐藏时早退；是否存在隐藏期间的 `GetCursorPos` 调用 | 全屏期间不执行视线跟随/悬停/按压计算，不残留悬停高亮或压缩状态；退出全屏后从 Idle 中心恢复，不补跳旧目标 |
| **全屏误判/漏判** | 是否把最大化窗口、桌面/任务栏、自身进程或 `TscShellContainerClass` 误判为全屏；全屏退出后 `fullscreen_hidden` 是否复位并使窗口重新 `ShowWindow(SW_SHOWNOACTIVATE)` + TopMost | 远程桌面容器不触发误隐藏；真正全屏 ≤ 0.5s 隐藏且清空事件/队列；退出全屏恢复锚定与 Idle 眼；全屏期间不残留 backdrop 或事件 |
| **低功耗降级** | 是否仍尝试外发光、旋转描边或回波；底部玻璃是否半透明到露出桌面文字 | 低功耗/无模糊时底 alpha 0.96、静态渐变描边、跳过外发光与回波、33ms 刷新；眼色与形态 Morph 正常 |

### 5.2 多显示器 / 高 DPI 自测用例

| 编号 | 场景 | 步骤 | 期望 |
| --- | --- | --- | --- |
| MM-1 | 主副屏左右拼接（副屏负坐标/右侧） | 在副屏激活窗口（策略 `activeWindow`），分别触发 Idle/Compact/Split/Expanded-Single/Expanded-Dual | ≤0.5s 重新锚定到副屏工作区顶部居中；无跨屏残影；右舱与按钮完整；Region 与岛体一致 |
| MM-2 | 策略切换 `primary` / `activeWindow` / `cursor` | 设置页逐一切换后把鼠标/前台窗口移到另一屏 | 岛在 1 个轮询周期（≤0.5s）内移动到策略目标屏顶部居中 |
| MM-3 | 顶部任务栏 / 自动隐藏任务栏 | 把 Windows 任务栏停靠到顶部，再切回底部 | 岛基于 `rcWork` 自动下移，不遮挡顶部任务栏；不改任务栏自动隐藏设置与工作区高度 |
| DPI-1 | 100% / 125% / 150% / 200% 单屏 | 在各缩放下依次查看所有状态与 5 种表情 | 壳体、描边（随 scale 变细但清晰）、眼部路径、星芒、`tnum` 数字与按钮均锐利居中；Idle 眼对宽 ≥25.5% 胶囊宽（眼高 ≥24.3%）；无 1px 错位 |
| DPI-2 | 混合 DPI 双屏（如主屏 100% + 副屏 150%，或反向） | 把活动窗口在两屏间来回拖动，并点击展开按钮 | 跨屏后 ≤0.5s 重建 surface/文本格式/Region；按钮命中矩形随 DPI 正确缩放；眼睛与胶囊比例一致 |
| DPI-3 | 运行时修改缩放或分辨率 | 在 Windows 设置中把当前屏从 100% 改到 150%，再改回 | 不崩溃；surface 尺寸与 DirectWrite 格式重建；岛重新居中且不发生一次性的拉伸/模糊帧 |
| DPI-4 | 低逻辑 DPI（<96，如 75%） | 强制/模拟 `dpi = 72` | `scale` 下限钳制为 1.0，尺寸与眼占比不缩小；文字与眼部仍清晰 |
| MM-4 | 全屏游戏/视频在另一屏 | 主屏显示岛，副屏全屏播放视频（`activeWindow` 聚焦副屏） | 目标屏被全屏覆盖时隐藏并清空事件，退出后恢复；不因最大化浏览器/远程桌面误隐藏 |
| MM-5 | 展开态跨屏 / 失焦收起 | 展开 Dual 卡片后把前台窗口切到另一屏或点击外部 | 6000ms 超时/失焦/外部点击任一路径均回缩，Region 同步收缩，不留下可点击的旧胶囊区域 |

## 6. 逐项验收清单

### 视觉、尺寸与动效

- [ ] Idle 为放大的圆润胶囊（76×24 DIP、圆角 12、alpha 0.94），双圆点眼清晰可见（眼部总缩放 1.24×），呼吸、自然眨眼（≥45% 睁开）、视线跟随与点击眨眼正常。
- [ ] 相比 v1，常态宽 +26.7%、高 +20%，眼部绝对尺寸与占比提升（眼对宽 25.5%、高 24.3%）；描边收细到 `0.82 + 0.22·flow`、外发光降饱和且更柔，Idle/Happy/Focus/Surprised/Sleep 在真实 DPI 下可区分。
- [ ] 固定图层顺序为：壳体玻璃底 → 青蓝渐变描边 → 斜向高光 →（文本/控件）→ 眼部表情层 → 外缘柔光；眼部内部最高 Z 序、初始 alpha 非零。
- [ ] Happy / Media-Happy / Focus / Surprised 全程无裁切、无蒙版清零、无切换闭眼帧；Idle 眨眼也不归零。
- [ ] Compact / Split / Expanded-Single / Expanded-Dual 之间的宽高、圆角、间距、内边距、内容交叉淡入与眼部槽位均连续弹簧过渡，无硬跳。
- [ ] Expanded-Single 为单舱横向延展 + 轻微纵向回弹，自描述测试副标题被过滤、为空时标题居中，右侧上下文动作按钮可点击；Expanded-Dual 保留 10 DIP 舱间距、高 84 DIP、内边距 16/8，仅有上下文按钮（媒体仅暂停/播放 + 下一首，无常驻收起键），右舱始终有波形/进度/告警/完成图标/快捷键徽章，绝不空白。
- [ ] Idle 悬停仅在光标进入胶囊外缘 +3 DIP 内触发 1.08× 微扩、描边提亮与眼睛轻抬，绝不自动弹开大卡片；按下压缩到 0.94×，松开回弹并眨眼一次；离开/失焦/全屏后无残留状态。
- [ ] 媒体频谱随节奏起伏并带流光；进度液态条平滑推进，百分比数字不横向抖动（`tnum`）；触发回波 560ms 内衰减完毕。

### 不抢焦点与命中

- [ ] 悬停、左键/右键点击胶囊与动作按钮时，当前前台应用焦点不变（Alt-Tab 目标不变）。
- [ ] 岛体（含 Idle 微胶囊与 Dual 右舱）自身可命中不穿透；岛体 3 DIP 之外与双舱间距处完全穿透，可正常点击/拖动下方窗口、浏览器标签栏与窗口标题栏。
- [ ] 展开卡在点击外部、切到其他应用窗口或 6s 超时后自动回缩；回缩后 Region 同步收缩。

### 队列、免打扰与全屏

- [ ] 低优先级提示期间触发高优先级任务完成/系统告警会立即抢占；旧提示不会在高优先级之后重复弹出。
- [ ] 连续复制/媒体更新/进度刷新不会逐帧闪烁或硬切；同 `source_key` 合并为一条。
- [ ] 开启「免打扰（收拢为低亮度微光）」后清空队列并只保留 Sleep 闭眼微光（alpha 0.34 > 0），关闭后恢复 Idle 且不补弹旧事件。
- [ ] 全屏/独占窗口覆盖目标屏时 ≤0.5s 隐藏且清空事件/队列/backdrop、零残留；同时停用视线跟随与悬停计算并清零指针状态；退出后恢复 TopMost 与 Idle 眼（从中心平滑恢复）；远程桌面容器 `TscShellContainerClass` 不误判。

### 原生任务栏与降级

- [ ] 启动/禁用/重启 NeatPane 后 Windows 原生任务栏位置、自动隐藏、工作区高度均未被修改。
- [ ] 开启低功耗或 backdrop 不可用/无模糊时：底 alpha 0.96、静态渐变描边、无外缘柔光/回波、33ms 刷新；眼部 Morph、命中穿透、全屏避让保持正常。
- [ ] 浅色/深色壁纸与系统主题切换后，冷色玻璃、青蓝描边与文字对比度保持可读，无白底拼贴块。
- [ ] 设置页「顶部灵动岛（Dynamic Island）」卡片各开关（含免打扰、低功耗、主题/屏幕/最大宽度、空载悬停微扩与视线跟随）热重载生效，托盘菜单可启停灵动岛。

## 7. 空载鼠标微交互与 v3 精修交付明细

### 7.1 视线跟随：公式、参数与眨眼叠加

**感应与偏移公式**（实现：`island::model::gaze_offset_dip`、`GazeFollow`；调用：`island_poll_pointer`）：

1. 只在 `Idle` 且无事件、未展开、未免打扰/休眠、未全屏隐藏、设置项 `hoverExpand = true` 时，每个 Idle tick（33ms）调用一次 `GetCursorPos`，再用 `ScreenToClient` 转成客户区局部物理像素；感应中心为目标 Idle 基准胶囊中心 `center = ((left+right)/2, top + IDLE_HEIGHT_DIP·scale/2)`，与 `GazeFollow` 使用同一坐标系。
2. 转换为 DIP：`scale = max(dpi, 96)/96`，`dx = (cursor.x - center.x)/scale`，`dy = (cursor.y - center.y)/scale`。
3. 感应半径 `R = GAZE_RADIUS_DIP = 192 DIP`（随 DPI 缩放；对应 100% 约 192px、125% 约 240px，落在 160–240px 推荐区间）。距离 `d = √(dx² + dy²)`；当 `d ≤ 0.001`（位于中心）或 `d ≥ R`（离开感应圈）时目标偏移为 `(0, 0)`。
4. 圈内连续包络：`s = d / R`，`amp = 4·s·(1 - s)`（中心与边界均为 0，`s = 0.5` 时达到峰值 1，不会在边界跳变）；单位方向 `ux = dx/d`、`uy = dy/d`。
5. 目标眼偏移（DIP）：
   - `offset_x = GAZE_MAX_OFFSET_DIP · ux · amp`，`GAZE_MAX_OFFSET_DIP = 2.6`；
   - `offset_y = GAZE_MAX_OFFSET_DIP · uy · amp · GAZE_VERTICAL_FACTOR`，`GAZE_VERTICAL_FACTOR = 0.55`（纵向峰值 `2.6 × 0.55 = 1.43 DIP`）。
   - 峰值物理像素：100% 2.6px、125% 3.25px、150% 3.9px、200% 5.2px（均为 `2.6 × max(dpi,96)/96`）。

**静止超时与回中**：

- 每次采样比较上一次光标的物理像素位置；位置变化即刷新 `last_moved_ms`。连续静止 `GAZE_STILL_TIMEOUT_MS = 1200ms` 后目标置 `(0, 0)`；光标离开感应半径或 `GetCursorPos` 失败同样目标置 `(0, 0)`，由弹簧平滑回中而非瞬跳。
- 回中/跟随共用 `GAZE_SPRING`：刚度 `k = 80`、阻尼比 `ζ = 0.62`、质量 `m = 1.0`，阻尼系数 `c = 2ζ√(km) = 2 × 0.62 × √80 ≈ 11.09`，自然频率 `√80 ≈ 8.94 rad/s`（低阻尼、轻微过冲后柔和收敛）；固定子步 `1/120s` 半隐式欧拉，单帧 `dt` 钳制 ≤ 0.1s；收敛条件 `|x - target| < 0.01 && |v| < 0.05`，与壳体主弹簧 `ISLAND_SPRING`（320 / 0.82）相互独立，因此视线跟随不会拖慢胶囊形变。
- 事件入队/抢占、事件推进、悬停/按压之外的展开状态会 `clear_target()`（目标归零但弹簧继续回滑）；全屏避让、免打扰/休眠调用 `reset_pointer_interaction()` -> `gaze.reset()` 立即吸附到 0 并清空光标记忆；退出全屏后从中心恢复。

**与眨眼/呼吸的叠加逻辑**（实现：`ExpressionMachine::blink_at` + `draw_island_eyes`）：

- 自然眨眼：周期 `4800ms`，持续时间 `150ms`，起始偏移 `1250 + (cycle·37 mod 4)·350 ms`，曲线 `blink_periodic = sin(π·t)^0.65`。
- 点击眨眼：Idle 左键释放命中后 `trigger_blink(now)`，`EXPRESSION_CLICK_BLINK_MS = 180ms`，`blink_manual = sin(π·t)^0.65`；有效眨眼 `blink = max(blink_periodic, blink_manual)`（自然眨眼与点击眨眼重叠时取较大值，不叠加翻倍）；`Happy / Focus / Surprised` 恒为 0，`Sleep` 恒为 1（闭眼弧线，不参与 Idle 跟随）。
- 睁开度 `open = clamp(1 - 0.55·blink, 0.45, 1.0)`；眼半高 `half_h = max(height · scale_total · open, 0.32 · scale_total)`；上弓量乘 `0.35 + 0.65·open`，内倾量乘 `open`；下限保证眨眼也保持 ≥45% 睁开，无蒙版/裁剪。
- 视线跟随是**独立加性平移**，不乘 `open`，与眨眼正交叠加：眨眼改变眼高/弓度，跟随只改变眼对中心，两者同时生效时眼睛一边轻眨一边继续注视光标。
- 最终眼部中心：`scale_total = (max(dpi,96)/96) · eye_scale · 1.24`（`eye_scale = 1 + 0.10·expanded_mix`，Idle 为 1.0）；`cx = center_x + eye_gaze·scale_total + follow_x·dpi_scale`，`cy = center_y + eye_y_offset·scale_total + follow_y·dpi_scale`，其中 `dpi_scale = max(dpi,96)/96`，`follow_x/follow_y` 只乘 `dpi_scale`、不乘 1.24；Idle 自主视线微偏 `eye_gaze`（±0.65 DIP，5200ms）仍保留并与指针跟随相加。

### 7.2 Idle / Hover / Pressed 三态尺寸、描边与透明度变化表

以下为**目标值**（由 `ISLAND_SPRING` 弹簧过渡，可能短暂轻微过冲后收敛）；描边宽度按 DPI 缩放且与形态缩放无关，亮度随 `glow` 变化（`border_strength = 0.72 + 0.28·glow`，`highlight = 0.42 + 0.50·flow + 0.18·glow`，Idle `flow = 0.12`）。

| 项目 | `Idle` | `Hover`（悬停微扩） | `Pressed`（左键按住） |
| --- | --- | --- | --- |
| 触发 | 无事件、非全屏/休眠、光标在基准胶囊 +3 DIP 之外 | Idle 且光标进入基准胶囊矩形外扩 `IDLE_HOVER_TOLERANCE_DIP = 3 DIP` 内（轮询命中，不扩大可点击主体） | Idle 且左键在胶囊 +3 DIP 容错内按下；`press_mix` 优先于 `hover_mix` 决定缩放 |
| 胶囊尺寸（DIP） | 76 × 24 | 76×1.08 = **82.08** × 24×1.08 = **25.92**（+8%，位于 6%–10%） | 76×0.94 = **71.44** × 24×0.94 = **22.56**（-6%） |
| 圆角（DIP） | 12 | 12 × 1.08 = **12.96** | 12 × 0.94 = **11.28** |
| 描边线宽 | `(0.82 + 0.22·flow)·max(scale, 0.75)` DIP，Idle 约 **0.846 DIP**（125% 约 1.06px） | 同公式、同宽度（不随 1.08× 变粗），靠 `glow` 提亮 | 同公式、同宽度 |
| 描边/外发光强度 | `glow = 0.42`；`border_strength = 0.8376`，`highlight = 0.5556`；外发光主 alpha `0.085 × 0.42 ≈ 0.036` | `glow = 0.62`；`border_strength = 0.8936`（+6.7%），`highlight = 0.5916`；外发光主 alpha `≈ 0.053`（明显更亮但已降饱和） | 纯按压 `glow = 0.37`（`border_strength = 0.8236`，`highlight = 0.5466`）；典型“悬停中按下” `glow = 0.57`（`0.8796 / 0.5826`） |
| 胶囊布局透明度 `alpha` | 0.94 | 0.94 + 0.04 = **0.98** | 纯按压 0.94 + 0.02 = **0.96**；悬停中按下 0.94 + 0.04 + 0.02 = **1.00**（钳制到 1） |
| 壳体玻璃底 | Idle 无模糊，底 alpha 0.96 × 布局 alpha | 同 Idle（仍无 backdrop，避免小窗拖动死区） | 同 Idle |
| 眼部变化（×1.24 放大后） | 半宽 2.05 / 半高 2.35 / 半距 5.75，`y_offset = 0`；呼吸 ±5.5%、眨眼、视线跟随 | 眼半宽 ×1.02、半高 ×1.05、`y_offset -= 0.62 DIP`（眼睛轻抬）；继续视线跟随/呼吸/眨眼 | 半高 ×0.90（轻眯）；若仍悬停则半宽 ×1.02、半高 ×1.05×0.90 = 0.945、`y_offset -0.62`；释放后回弹 |
| 弹簧/反馈 | 呼吸 2800ms、自然眨眼 4800ms 周期；自主微偏 ±0.65 DIP | `hover_mix` 0→1（`ISLAND_SPRING` 320 / 0.82），离开后 1→0；**不会自动展开大卡片** | `press_mix` 0→1；释放时 1→0 弹性回弹并触发一次 180ms 手动眨眼；按下期间 `SetCapture` 仅捕获鼠标、不激活窗口 |
| 展开/点击语义 | 单击释放触发按压回弹 + 眨眼，不展开大卡片 | 仅视觉微扩，不改变可点击区域，不阻塞下层窗口 | 压缩反馈；若光标移出后释放，松开不触发眨眼并恢复 Idle |

### 7.3 穿透与全屏停用排查清单

**点击穿透（只透传非岛体区域）**：

- [ ] 窗口样式确认为 `WS_POPUP` + `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST`，`WM_MOUSEACTIVATE` 返回 `MA_NOACTIVATE`。
- [ ] `island_sync_input_region` 仅用 `CreateRoundRectRgn` 圈出主舱/右舱（各自外扩 `dip_to_px(3, dpi)`，圆角 = 弹簧圆角 × scale + pad），双舱用 `CombineRgn(RGN_OR)` 合并且不填充舱间距；尺寸变化（悬停 1.08× / 按压 0.94×）时 Region 同步更新。
- [ ] `WM_NCHITTEST` 经 `ScreenToClient` 后用 `point_hits_island` 精确判定主/右舱矩形：舱体返回 `HTCLIENT`（自身可点击、不穿透），其余返回 `HTTRANSPARENT`；悬停的 3 DIP 容错只用于轮询视觉反馈，不扩大可点击本体。
- [ ] 宿主窗口透明留白、阴影与双舱间距处完全穿透：可在岛体周围拖动浏览器标签栏/窗口标题栏、在浏览器标签栏上点击与拖拽标签页、双舱间距处点击下层窗口验证。
- [ ] 全屏游戏/视频（或最大化以外的覆盖式独占窗口）期间：`island_tick` 在 `fullscreen_hidden` 分支早于 `island_poll_pointer` 返回；`island_poll_pointer` 自身也检查 `fullscreen_hidden` 并 `reset_pointer_interaction()`；`WM_MOUSEMOVE` / `WM_LBUTTONDOWN` 在隐藏状态直接返回；隐藏期间不得执行 `GetCursorPos`、悬停命中或视线弹簧推进，不残留 backdrop。
- [ ] 退出全屏/关闭免打扰后：`fullscreen_hidden = false`，窗口恢复 `HWND_TOPMOST` + `ShowWindow(SW_SHOWNOACTIVATE)` 并重新锚定；指针状态已清零，Idle 眼从中心平滑恢复，不跳向旧光标。
- [ ] 设置项「空载悬停微扩与视线跟随（不展开大卡片）」（`hoverExpand`）关闭、`mute = true`、有事件卡片或展开状态时：`idle_hover` / `idle_pressed` / 视线目标立即清零，不执行悬停与跟随计算；重新进入 Idle 后恢复。
- [ ] 多显示器/混合 DPI：光标客户区局部坐标与 Idle 中心在同一坐标系（已修正屏幕坐标/客户坐标混用）；125% / 150% / 200% 下悬停容错、Region、跟随峰值像素（`2.6 DIP × DPI scale`）均随 DPI 正确缩放；跨屏或 DPI 变更后 Region 与中心重新计算。
- [ ] 自测回归：单元测试 `hover_never_auto_expands_and_only_micro_inflates_idle`、`idle_press_compresses_and_release_rebounds_toward_base`、`gaze_offset_is_zero_at_center_and_boundary_and_soft_inside`、`gaze_follow_tracks_cursor_still_timeout_and_returns_smoothly`、`click_blink_is_an_idle_accent_and_composes_with_natural_blink`、`tolerance_hit_only_covers_a_small_edge_margin`、`detail_filter_removes_self_descriptive_demo_subtitles`、`expanded_dual_is_slimmer_with_tighter_vertical_padding` 全部通过；`cargo test -p np-app --lib` 共 507 项通过。

## 8. v4：全表情三段式“先展开后收口驻留”与动效精修

### 8.1 解耦架构与状态转移伪代码

实现位置：`crates/np-app/src/island/model.rs`（会话/阶段/队列/弹簧）、`expression.rs`（眼型与 `expression_overlay`）、`app/app_island.rs`（渲染、命中、轮询、碰撞让路）。核心规则：

- `base_session ∈ {None, Media, Task, Pocket}` 决定底层会话与壳体容量；
- `expression_overlay` 只决定眼型、微光色与角标，可由事件或独立彩蛋触发，不拥有会话生命周期；
- `expanded` 只控制是否显示展开卡，与会话存活彻底分离；
- 超时只把 `expanded` 置为 `false` 进入 Resident（收口驻留），**绝不直接写回 Idle**；
- 不存在 `shownForCurrentTrack` / `isDismissed` 之类的永久锁死字段。

```text
update(now, dt):
  # 0) 阶段 3 兜底：会话宽容期耗尽才回收
  if current != None and now >= current.resident_until_ms:
      advance(now)                     # 队列/挂起底盘或回到 Idle

  # 1) 阶段 1 -> 阶段 2：只收口，不结束会话
  if expanded and now >= stage1_until_ms:
      expanded = false; expanded_pinned = false
      if suspended_base != None:       # P0 短插队结束
          inserted_kind = current.kind
          current = suspended_base.event
          expanded = suspended_base.was_expanded
          stage1_until_ms = now + max(suspended_base.remaining_stage1_ms, 1200)
          if inserted_kind == Alert: unread_alert_until_ms = now + 45_000
      # 否：current 保留；阶段 2 Resident 只显示微型波形/角标/呼吸眼

  # 2) 表情叠加 sync（与 base_session 解耦）
  if overlay != None and now >= overlay.expires_at_ms:
      overlay = None                   # 掉回 base 表情（Focus 仍是 Focus）
  base_expr = persistent_or_transient_base(current, now)
  desired = overlay if overlay != None else base_expr
  # 无 current 且无 overlay 时 desired = Idle
  expression.request(desired)

  # 3) 壳体目标：Idle / Resident(28 DIP 高) / Expanded(阶段 1)
  layout = layout_for(current, expanded)
  springs.step(dt)
```

```text
enqueue(event, now):
  prepare(event): lifetime = T; expires_at = now + T
                  resident_until = expires_at + kind.resident_ttl_ms()
  if current == None:
      current = event; start_stage1(now)          # expanded = true, stage1_until = now + T
  elif event.priority > current.priority:
      if incoming == High and current.kind in {Media, Progress}:
          suspended_base = { current, was_expanded, remaining_stage1_ms }
      else if current 仍有效且非 Low: queue.insert(0, current)
      current = event; start_stage1(now)          # 短插队也先展开 T
  elif same coalesce_key:
      merge fields; if title/detail changed:     # 切歌 / 切集 / 进度步进
          start_stage1(now)                       # 重新拉出阶段 1（可重唤）
  else: queue.push(event)

expand(now, pinned):                              # 驻留态点击唤回
  require current != None and !expanded
  expanded = true; stage1_until = now + T
  resident_until = max(resident_until, stage1_until + resident_ttl)
  unread_alert_until = 0
  expression.retrigger_event_accent(now)          # 笑眼/告警眼重新亮起
  return true

collapse():                                       # 自动超时或手动收口共用
  expanded = false; expanded_pinned = false       # 仅清 expanded，保留 current
```

### 8.2 表情/场景生命周期配置表（T、TTL、重唤、开关归属）

`T` = 阶段 1 展开/亮起时长；`TTL` = 阶段 2 驻留宽容期（从阶段 1 结束起算，可被会话源续期）；`resident_until = now + T + TTL`。

| 表情 / 场景 | 基础会话 `base_session` | 触发 | 阶段 1（T） | 阶段 2 驻留态（非 Idle） | 回收条件 / TTL | 重唤条件 | 彩蛋开关归属 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| **Media**（播放/音频） | `Media` | 起播、切歌、暂停/继续 | 双舱控制卡（4600ms；暂停 3200ms） | 116×28 DIP：呼吸眼 + 5 根迷你频谱 | 播放中每轮询 `touch_session(+, 30000ms)` 持续续期，等效不停播不回收；暂停/停止后 **25000ms** 回收 | 点击驻留胶囊；切歌 / 右键清除后暂停再播（同曲）经 `MediaGate` 重新晋升；静音/隐藏恢复后同 key 也可重晋升 | — |
| **Focus**（专注/任务） | `Task` | 进度事件（有 progress） | 进度双舱 + 微眯聚光眼（5000ms） | 108×28 DIP：边框微光 + 进度微条 | 任务完成/取消或 TTL **60000ms**（可由进度更新续期） | 点击驻留胶囊 / 新进度步进 | — |
| **Happy**（正向反馈） | 随宿主（`None/Task`） | 复制、截图、切歌、唤醒反馈 | 弯弧笑眼 + 轻盈单舱（Clipboard 2400 / Screenshot 3600 / Status 2600ms） | 96×28 DIP：弯弧微笑短驻留后回底盘 Idle 眼 | TTL **1800ms** | 1s 内连发合并为一次饱满笑眼（不重启弹跳）；新事件重新展开 | — |
| **Surprised**（告警/打断） | 插队 `Task`，原底盘挂起 `suspended_base` | 报错、Shell 文件操作失败、关键通知 | 扩眼/星芒 + 单舱告警摘要（**5000ms**，显式 lifetime 优先） | 阶段 1 结束即切回原 `Media/Task` 底盘；未读显示琥珀角标（Alert 驻留 92×28 DIP / 呼吸警示点） | 未读角标 **45000ms**；已读（唤回/点击）或右键盘驻留手动清除 | 点击驻留胶囊重新展开；新一轮 Alert 重新触发 | — |
| **Sleep**（休眠/免打扰） | 保留/按既有 mute 策略清空 | 免打扰、全屏避让、久置 | 闭眼低亮度过渡（无独立 T） | 低亮度闭眼微光 / 全屏隐藏贴边避让 | 键鼠活动/关闭免打扰/退出全屏 | 退出休眠后按存活事件恢复 | — |
| **Listening**（监听/取景） | `Task` | `Win+Shift+S`、截图/录屏/OCR 唤起 | 眼微前倾 + 极细取景框微光（Hotkey 2200ms，眼驻留 2200ms） | 96×28 DIP：取景角标待结果 | TTL **4000ms** | 再次触发 Hotkey/截图 | — |
| **Loading**（等待/缓冲） | `Task` | Progress 无进度值、状态含“缓冲/加载/等待” | 斜眼 + 耐心等待态（5000ms） | 点阵/等待角标 | 恢复完成/超时；TTL **60000ms**（Progress） | 新状态/进度更新 | — |
| **Done**（任务完成） | `Task` | 打包/下载/构建/Shell 文件操作完成 | 短促眨眼 + 亮边确认（4000ms，眼型 1300ms） | 96×28 DIP：完成勾点短驻留 | TTL **3000ms** | 新任务触发 | — |
| **Warning**（指标预警） | 叠加当前底盘/`None` | 电量 ≤20% 且未充电未插电、内存 ≥92% | 半眯眼 + 琥珀呼吸边（2400ms，直接叠加不改写会话） | 柔和琥珀预警角标/微光 | 指标恢复或 **60s 冷却**后再评估 | 指标再次越线且冷却结束 | 系统工具，不受彩蛋开关限制 |
| **Peek**（性格彩蛋） | 叠加当前状态 | 前台窗口切换（非展开、未静音、距上次 ≥1200ms） | 侧瞄一眼确认动向（1100ms） | 极低亮度侧瞄微光后回底盘 | TTL **1100ms** | 下一次切窗口（冷却后） | `easterEggs` + `dodgePointer` |
| **Dizzy**（性格彩蛋） | 叠加当前状态 | 1s 内 ≥4 次触发（连点/快速切歌/通知过载） | 螺旋晃动眼（900ms）+ 300ms 输入节流 | 短冷却微光（不抽搐） | 冷却 **2500ms** | 冷却结束后再触发 | `easterEggs` |
| **Smug**（性格彩蛋） | 叠加当前状态 | 23:00–05:00 切到新媒体（深夜模式） | 挑眉松弛眼（1600ms） | 极低亮度挑眉后回底盘 | TTL **1600ms** | 深夜再次切歌/新媒体 | `easterEggs` |
| **Pocket**（性格彩蛋） | `Pocket` / 叠加 | 文件/条目拖拽成功存入（`finish_drop_pipeline` 成功） | 眼距微收 + 柔和吸力光（1200ms） | 带计数角标的小口袋后恢复原相位 | TTL **1200ms** | 下次拖放存入 | `easterEggs` |

设置项（`NeatPane.topbar.json` 与设置页热重载一致）：`easterEggs`（“性格彩蛋（Peek / Dizzy / Smug / Pocket）”，默认 `true`，关闭立即清除当前彩蛋 overlay 并停用全部彩蛋触发）、`dodgePointer`（“空载微闪避”，默认 `true`）、`lowPowerMode`（低功耗/无模糊降级）、`mute`（免打扰/Sleep）。

### 8.3 右侧音频动效绘制参数与降噪

实现：`app_island.rs::draw_island_waveform_with_bars`（9 根，双舱/紧凑）与 `draw_island_resident`（5 根迷你）。已移除粗柱中心大圆点、灰色竖向分隔条、底部“播放中/已暂停”文字与流光扫块；右舱全高度只保留频谱。

| 参数 | 值（DIP，随 DPI 缩放） |
| --- | --- |
| 柱数 | 展开/双舱 **9**；驻留迷你 **5** |
| 柱宽 | `clamp((可用宽 - 间距·(n-1))/n, 1px, 2.8·scale)` |
| 间距 | `max(2.2·scale, 1px)`；整组在可用区水平居中 |
| 圆角 / 描边 | 圆角 `bar_w × 0.5`；纯填充无描边（内外圆角一致） |
| 高度范围 | 最大 `rect_height × 0.88`；最小 `2·scale` |
| 边缘淡出 | `edge = sin(π·t)^0.75`（t∈[0,1]，两端 0、中心 1），同时衰减振幅与透明度 |
| 播放振幅 | `wave = clamp(0.18 + 0.62·primary·secondary + 0.16·edge, 0.14, 1.0)`；`primary=sin(phase+i·0.86)`，`secondary=cos(phase·0.61+i·1.63)`，`phase=now_ms·0.006` |
| 暂停振幅 | `0.20 + 0.04·sin(phase·0.5 + i·0.5)`（低幅呼吸线） |
| 颜色 / 透明度 | 填充 `RGBA(0.52, 0.90, 1.0, 0.95)`；`alpha = alpha · (0.26 + 0.68·edge) · (0.72 + 0.28·wave)` |

防“再也点不出播放态”自检清单：

- [ ] 自动收口路径只执行 `expanded = false`，不清空 `current` / `base_session`，不写 `shownForCurrentTrack` / `isDismissed`。
- [ ] 驻留态左键点击胶囊调用 `expand(now, true)`：重新置 `expanded=true`、重置 `stage1_until = now + T`、延长 `resident_until` 并清除未读角标。
- [ ] 同一 `source_key="media"` 的切歌/切集/暂停→播放使 title/detail 变化时走 `start_stage1(now)` 重新展开，且不会因上次自动收口被拦截。
- [ ] 播放中每轮询调用 `touch_session(now, 30000ms)`，长时间播放不会掉回 Idle；暂停/停止后 25s 宽容期内仍可点击唤回。
- [ ] 播放/暂停按钮执行后只 `collapse()` 到驻留；外部托盘切歌/媒体键或 SystemMediaTransportControls 变化能再次触发事件。
- [ ] 全屏避让/静音/重置资源后不残留锁死标志；`reset_pointer_interaction` 与 `clear_events` 清空 overlay、挂起底盘与未读角标。
- [ ] 回归测试：`stage1_timeout_enters_resident_never_idle_and_can_be_recalled`、`media_keepalive_extends_resident_while_playing`、`p0_alert_short_insert_restores_base_session_not_idle`、`overlay_returns_to_live_base_session_not_idle`、`happy_has_dwell_then_falls_back_without_retrigger` 全部通过。

### 8.4 调皮微闪避（dodge）冷却与边界钳制

实现：`model::{request_dodge, update_dodge, dodge_target_dip}` + `app_island.rs::{island_poll_pointer, client_island_rects}`。

| 常量 / 逻辑 | 值 / 规则 |
| --- | --- |
| 触发距离 `DODGE_TRIGGER_DISTANCE_DIP` | 胶囊电流矩形外扩 18 DIP（上侧半倍、下侧 1 倍） |
| 侧滑位移 `DODGE_SHIFT_DIP` | ±46 DIP（`dodge_x` 走同一 `ISLAND_SPRING` 320/0.82 弹簧，带轻微过冲） |
| 方向 | 光标在胶囊中心左侧则向右滑（+），否则向左滑（−），让出光标下方点击路径 |
| 驻留保持 `DODGE_HOLD_MS` | 1400ms 后自动回中 |
| 冷却 `DODGE_COOLDOWN_MS` | 回中后 1800ms 内不再触发，避免光标抖动造成抽搐 |
| 触发前置条件 | 仅空载（`current=None`、`!expanded`、非休眠/静音/全屏）、`dodgePointer=true`、左键未按下；有会话/展开/强交互立即停用并在 `update_dodge` 清 hold |
| 工作区边界钳制（请求时） | 把胶囊矩形 `ClientToScreen` 转屏幕坐标，若滑动方向剩余工作区空间 `< shift_px + trigger_px` 则拒绝本次躲避 |
| Surface 边界钳制（渲染时） | `client_island_rects` 将 `dodge_x·scale` 钳制在 `±((surface_width − total_w)/2 − 2·scale)` 内；宿主窗口宽度为 `clamp(max_width + 120, 300, 520) DIP`，留出 60 DIP 双侧余量 |
| 让路效果 | 胶囊滑开后窗口 Region 随 `main/second` 实时重算并同步，原光标位置不再命中岛体，可点击下层标签页/关闭按钮；冷却结束后平滑回中 |
| 穿透边界 | Region 仅覆盖岛体矩形 + 3 DIP 阴影余量；双舱用 `RGN_OR` 不填间隙；空白缝隙、host 留白与外扩发光均不产生命中 |

### 8.5 v4 验证记录

- `cargo test -p np-app --lib`：**515 项通过，0 失败**（新增三段式生命周期、驻留/重唤、P0 插队回原底盘、媒体续期、彩蛋开关与 Dizzy 节流/冷却、dodge 冷却与渲染钳制、13 种表情 morph 区分度等测试）。
- 真机调试运行（125% DPI）截图确认：剪贴板触发 0.4s 展开 Happy 单舱 → 2.9s 自动收口为 28 DIP 驻留胶囊（呼吸眼 + 小图标）→ 4.6s TTL 结束回到 Idle；阶段 2 驻留态以 `WM_LBUTTONDOWN/UP` 点击后重新拉出完整卡片；媒体暂停态初始展开为双舱 + 9 根细频谱（无“播放中”文字），阶段 1 超时后收口为 5 根迷你频谱驻留胶囊。
- 设置页新增“性格彩蛋…”与“空载微闪避…”开关并写入 `NeatPane.topbar.json`（`easterEggs` / `dodgePointer`）。

## 9. v5：四边磁吸拖拽、驻留态与展开态精修

本节只描述增量改动；第 8 节的三段式生命周期、表情状态机与四边磁吸几何保持不变。

### 9.1 四边磁吸拖拽（最小改动方案与核心代码）

**最小改动方案**

1. 新增纯几何模块 `island/dock.rs`：`DockEdge { Top, Bottom, Left, Right }`、
   `snap_edge(monitor, point)`（总是取工作区最近的一条边，不存在自由坐标）、
   `edge_offset(...)`（0.0~1.0 归一化偏移）、`docked_window_rect(...)`（多屏/高 DPI
   钳制在显示器工作区内）、`monitor_key(monitor)`（`L,T,R,B` 工作区键）。
2. `IslandSettings` 增加 `dockEdge / dockOffset / dockMonitor / dockDpi`，`normalize()`
   校验边缘枚举并钳制偏移；`island_reposition` 优先按 `dockMonitor` 找回原显示器，
   重启/状态切换时沿用持久化的边缘与偏移，不会弹回顶边居中。
3. 命中窗口只增加拖拽待定态：`WM_LBUTTONDOWN` 记录起点并捕获鼠标（按钮区除外）；
   `WM_MOUSEMOVE` 位移超过 `5 DIP`（`island_drag_threshold_dip()`，位于 4~6px 规范内）
   才进入贴边拖拽；`WM_LBUTTONUP` 区分“轻点走原点击/按钮逻辑”与“结束拖拽”。
4. 拖拽开始时 `IslandModel::begin_drag(now)` 冻结 Stage 1 剩余时长；`end_drag(now)`
   以剩余时长恢复 `stage1_until_ms`（不是重新计时），避免拖拽期间卡片自动收起。
5. 吸附到 `Left / Right` 时 `model.set_dock_vertical(true)`，Idle/驻留态改用
   `layout_for_docked(..., vertical=true)` 的紧凑竖向胶囊；宽度/高度/圆角仍走既有
   弹簧通道平滑过渡，展开态自动回到横向双舱。眼部矢量在竖向壳体中改为上下堆叠。
6. 托盘菜单新增「灵动岛回正到顶边居中」（命令 `40018`），调用
   `island_reset_position()`：`edge=top, offset=0.5`，清空 `dockMonitor/dockDpi` 后保存并重排。
7. “不做自动闪避/逃跑”：`dodgePointer` 默认改为 `false`（保留为显式可选项），
   且竖向贴边驻留与拖拽过程中均不触发闪避。

**核心磁吸代码（`crates/np-app/src/island/dock.rs`）**

```rust
pub fn snap_edge(monitor: &MonitorRect, point: POINT) -> DockEdge {
    let w = &monitor.work;
    let d = [
        (DockEdge::Top, (point.y - w.top).abs()),
        (DockEdge::Bottom, (w.bottom - point.y).abs()),
        (DockEdge::Left, (point.x - w.left).abs()),
        (DockEdge::Right, (w.right - point.x).abs()),
    ];
    d.into_iter().min_by_key(|(_, v)| *v).map(|(e, _)| e).unwrap_or(DockEdge::Top)
}
```

```rust
// 归一化偏移后，窗口矩形始终钳制在工作区内（多屏 / 125% / 150% DPI 安全）
let edge = dock::snap_edge(&monitor, cursor);
let offset = dock::edge_offset(&monitor, edge, cursor, half_span);
self.island.settings.dock_edge = edge.as_str().to_string();
self.island.settings.dock_offset = offset;
self.island.settings.dock_monitor = dock::monitor_key(&monitor);
self.island.settings.dock_dpi = monitor.dpi;
let rect = island_window_rect_docked(&monitor, max_width, edge, offset);
```

**边界自检清单（四边磁吸）**

- [x] 任意拖拽位置只落在 Top/Bottom/Left/Right 之一，无法停在屏幕中央。
- [x] 轻点（< 5 DIP）仍触发原有点击/展开/按钮逻辑；超过阈值才进入拖拽。
- [x] 拖拽中 Stage 1 倒计时冻结，松手后按剩余时间恢复；拖拽中跳过外部点击收起。
- [x] 多显示器负坐标、混合 DPI 下窗口始终钳制在工作区内，不越界。
- [x] Left/Right 吸附后为竖向紧凑形态，展开/唤回平滑回横向；上下堆叠眼睛。
- [x] 持久化 `(monitor_id, dpi_scale, edge, offset)`，重启与状态切换不弹回。
- [x] 托盘「一键回正到顶边居中」清除持久化并回到顶边居中。
- [x] 默认不做自动闪避/逃跑（`dodgePointer` 默认关闭）。

### 9.2–9.11 历史迭代变更记录（折叠）

早期 v5.0～v5.7 的详细参数表已被第 10 节当前生效规格取代，仅保留简明变更脉络：

- **v5.0**：四边磁吸拖拽与持久化（`dock.rs`）、三段式生命周期（BaseSession / overlay / Resident TTL）、跨明暗驻留亮度钳制初版。
- **v5.1**：驻留态宽度收口到 68–76 DIP、左右 12 DIP 内边距、玻璃底 0.80/0.94。
- **v5.2–v5.3**：展开态合并为单一外轮廓（DComp/backdrop/Region 三处统一），右区频谱条 64 DIP（≤18%），去掉状态文案、厚重投影与双接缝。
- **v5.4**：`face.rs` 微表情原语库（16 个 FaceId、EyeKind/BrowKind/CheekKind/AccentKind、`resolve_visual_face` 互斥与彩蛋回退）。
- **v5.5**：WASAPI loopback + 1024 点 Hann FFT 实时 7 频段频谱（`spectrum.rs`）。
- **v5.6**：冷青白统一调色板；EyeMorph 按 calm/focus/joy/alert/sleep/egg 张力分组；驻留态降噪与安全框钳制；展开眼缩放改 0.94；琥珀仅 Warning/Surprised、柔粉仅 Happy。
- **v5.7**：交互时序（Hover 80ms 去抖、点击 Happy 1300ms 强制保持与连点续期、动作按钮独立叠加层、拖拽松手 350ms 缓冲、待机 15s/60s 降档、右键 600ms 微光）。

## 10. v5.8 收口：当前生效规格（SSOT）与变更记录

### 10.1 尺寸 / 几何 / 图层唯一真源

| 项目 | 当前生效值 | 代码真源 |
| --- | --- | --- |
| Idle | 88×28，r14，pad 0/0，alpha 0.94（高度/圆角与 Resident 统一，避免 26/28 跳动） | `IDLE_*_DIP` |
| Resident 水平（分层） | 纯 Idle/情绪叠加 **88**；常规指示器 Progress / TaskComplete(Done) / 表达式指示器 **100**；Alert **92**（独立档位）；Media **116**；h28（统一），r14，pad 12/4，alpha 0.90 | `RESIDENT_MEDIA/TASK/ALERT/DONE/DEFAULT_WIDTH_DIP`, `RESIDENT_PAD_*` |
| Resident 指示槽与眼槽 | 左眼槽 `RESIDENT_EYE_SLOT_DIP=22`（眼中心 = 左 12 + 11 DIP）；右槽 Media `42` / Progress `32` / Alert·图标 `20`；眼-指示器净间距 Media≈30 / Progress≈24 / Alert≈32 DIP；Media 7 柱 gap 随槽宽 26→42 DIP 由 1.8 拉到 ≈2.68 DIP（柱宽 ≤3.0） | `resident_indicator_slot_dip`, `draw_island_waveform_with_bars` |
| Resident 竖向（侧边磁吸） | 顶部胶囊精确旋转 90°：`w = 水平高 = 28`，`h = 水平宽档位`（Media 116 / Progress·Done 100 / Alert 92 / Default 88），`r = 14`，`pad_x = 水平 pad_y`、`pad_y = 水平 pad_x`；Idle 竖向 28×88（r14） | `layout_for_docked`, `IDLE_VERTICAL_*` |
| Expanded-Dual | 380×76（主 316 + 频谱 64，0 缝），r22，pad 14/8 | `EXPANDED_DUAL_*` |
| Expanded-Single | 376×60，r30，pad 18/10 | `EXPANDED_SINGLE_*` |
| 眼部缩放 | `scale = max(dpi,96)/96 × eye_scale × 1.24`；`eye_scale = 1.0 - (1-0.94)·expanded_mix` | `EYE_VECTOR_SCALE`, `EXPANDED_EYE_SCALE_DIP` |
| 宿主窗口 | 宽 `clamp(allowed+120, 300, 520)·scale`，高 `160·scale` | `island_host_size_dip` |
| 安全宽度 | `max(160, min(maxWidthDip, work_width_dip - 48))`；maxWidthDip 240–380 | `island_allowed_width_dip`, `IslandSettings::normalize` |
| 统一轮廓 | `unified_island_body(main, second)` → `visual_body` | `island/geometry.rs` |
| Region/命中几何 | `island_shell_geometry(main, second, radius_dip, dpi)`：`region_rect = visual_body ± pad(3 DIP)`，`corner_radius_px = radius·scale + pad`；DComp 壳、backdrop `add_panel`、GDI `CreateRoundRectRgn`、`WM_NCHITTEST`/点击命中/悬停统一使用同一结果；DPI 下限 96 | `island_shell_geometry`, `island_sync_input_region`, `island_hit_test_client` |

### 10.2 配置与迁移

- `data/NeatPane.topbar.json` 为唯一配置文件名（`IslandSettings::load_from`）；`taskbarMode` 等旧接管字段永不读取/写回，原生任务栏零接管。
- 兼容别名仅在当前键缺失时生效：`showMediaCenter > showMedia`、`lowPowerMode > lowPower`；旧主题 `followPersonalization` 归一为 `auto`；`normalize()` 钳制 monitor/theme/maxWidthDip(240–380)/dockEdge/dockOffset。
- `telemetry_config_for_island` 收敛为 `TelemetryConfig::island_media(show_media, 300ms)`：仅启用媒体采样（300ms），关闭其余全部 provider，无重复字段覆盖。

### 10.3 交互与状态机仲裁

| 项目 | 当前生效规则 |
| --- | --- |
| 点击保持 | `EXPRESSION_CLICK_MIN_HOLD_MS=1300ms`；`trigger_overlay` 对 Happy 强制下限，`expires_at_ms >= now+1300`；叠加层活跃时 base 刷新/`transient_consumed` 不清除 |
| 连点续命 | 同表情 1s 内只续期 `expires_at_ms=max(旧, now+dwell)`，不重置 `started_at_ms` |
| Dizzy 降敏 | `DIZZY_BURST_COUNT=6` / `DIZZY_BURST_WINDOW_MS=1000` / `DIZZY_COOLDOWN_MS=5000` / 输入节流 250ms；3 次连点不触发，只续命 Happy |
| 收口仲裁 | 所有收起路径统一走 `IslandModel::arbitrate_collapse(now, reason)`（`Stage1Timeout / Manual / OutsideClick / FocusLoss / HoverLeave`）；共享同一时间源 `now_ms` 与 `collapse_guard_until_ms`；`defer_stage1_collapse` 同时延长 `stage1_until_ms` 与 guard；`Manual` 始终生效；拖拽中冻结全部非手动收起；`HoverLeave` 仅对 pinned 卡生效；失焦/外部点击在 guard 内被忽略 |
| Hover 离开收口 | 指针离开 pinned 展开卡满 `EXPANDED_AWAY_COLLAPSE_MS=900ms` 后提交 `HoverLeave`，再由仲裁器按 guard 决定 |
| 媒体去抖与晋升（`island/media.rs::MediaGate` 纯状态机） | 媒体轮询 300ms（UI 侧评估节流 80ms）；外部播放态去抖 `MEDIA_STATE_DEBOUNCE_MS=450ms`；切歌 key 去抖 `MEDIA_KEY_DEBOUNCE_MS=500ms`（首次会话立即晋升）；本地点击保护 `MEDIA_LOCAL_TOGGLE_GUARD_MS=700ms`（`last_toggle_ms` 阻断回读）；SMTC 短暂丢失宽限 `MEDIA_VANISH_GRACE_MS=900ms`；空标题/歌手回退 `MEDIA_FALLBACK_TITLE="媒体播放"`；同 key 且不在 dismissed 时 `allow_re_promote`（过期/静音/隐藏恢复/右键清除后暂停再播均可重新晋升，不需新 key 去抖）；动作/切歌锁壳 `MEDIA_TOGGLE_STABILITY_MS=1400ms`。`MediaSampler` 对 SMTC 的播放信息/媒体属性分别容错，单项失败仍保留 `has_session=true` 采样 |
| 右键语义（`IslandModel::handle_right_click`） | 展开态右键 → `CollapseReason::Manual` 收口回驻留态，会话/队列/底盘保留；驻留态右键 → 清除当前会话（`RightClickOutcome::Cleared`）：Media 调用 `MediaGate::on_dismissed`（同 key 同播放态抑制，暂停或切歌即解除），告警标记已读/清未读角标，600ms Done 轻确认；队列或 `suspended_base` 非空时由 `advance` 接续，只有两者都空才回 Idle。窗口侧统一经 `island_arbitrate_collapse` 记录 `right_click_action / collapse_reason / guard_until_ms / landed_phase` |
| 驻留亮度钳制 | `clamp_resident_foreground`：先线性光等比提亮（保留色相/饱和比）至剪裁边界，再做最小白混直至 `RESIDENT_FG_MIN_LUMINANCE=0.68`；冷青/琥珀/柔粉两两分离度 ≥0.12、通道差保留 ≥45%，明暗背景对比度 ≥4.5:1 |

### 10.4 v5.8 回归自检

- `island::model::tests::three_rapid_clicks_only_renew_happy_and_never_trip_dizzy`：连点不误抽搐、不节流。
- `island::model::tests::easter_egg_switch_and_dizzy_burst_cooldown`：6 连击触发 Dizzy，5s 冷却内不复发。
- `island::model::tests::collapse_arbitration_shares_one_guard_and_time_source`：guard 内外部点击/失焦/悬停离开不收起，手动优先，拖拽冻结，Stage1 截止精确收口。
- `app::app_island::tests::region_backdrop_shell_and_hittest_share_one_geometry` / `shell_geometry_stays_clamped_for_wide_dpi_and_docked_edges`：96–192 DPI 下 Region/backdrop/壳/命中同几何，多边停靠与 DPI 下限钳制。
- `app::app_island::tests::resident_clamp_keeps_cool_amber_and_pink_distinguishable`：保留冷青/琥珀/柔粉辨识度。
- `island::settings::tests::legacy_aliases_load_without_reintroducing_removed_fields` / `app::app_island::tests::island_telemetry_config_only_enables_media`：配置迁移与遥测单源。

### 10.5 v5.9 流畅度与边缘抗锯齿治理

**根因结论**
1. 展开/收口期间每帧弹簧数值变化导致 `island_sync_input_region` 每帧 `SetWindowRgn(..., true)` 重建（并触发同步重绘），同时 backdrop `add_panel` 按精确矩形匹配，动画期间每帧新建/销毁 SpriteVisual 并重复 `SetWindowPos`；点击展开首帧因此叠加了多次 HWND/Composition 重建。
2. 低功耗/Idle 档位（33ms/200ms）在 overlay 活跃或弹簧未收敛时仍被使用，造成“顿一拍”；媒体 `snapshot` 每 16ms tick 都克隆字符串。
3. backdrop helper 窗口 Region 使用 `right/bottom + 1` 比 D2D 壳体多出 1px，圆角处形成残影/白边；非 Idle 表情仍叠加残余 gaze follow 偏移。

**帧时序诊断指标（`IslandHost.frame_metrics`，debug/测试可读，展开首帧诊断日志受 `island_diag_log_enabled()` 控制：debug 构建默认开启，release 构建需 `NEATPANE_ISLAND_DIAG=1`）**

| 字段 | 含义 |
| --- | --- |
| `draw_ms` | D2D `BeginDraw..EndDraw` CPU 耗时 |
| `present_ms` | backdrop 面板同步 + DComp `Commit` 耗时 |
| `frame_gap_ms` | `now_ms - last_present_ms`（并记录 `max_frame_gap_ms`） |
| `expand_first_frame_ms` | 点击展开请求（`note_expand_request`）到首帧完成耗时 |
| `signature_rebuilds` | `island_signature` 变化触发重绘次数 |
| `region_rebuilds` | 宿主窗口 `SetWindowRgn` 实际调用次数 |
| `backdrop_panel_reuses` / `backdrop_placement_syncs` | backdrop SpriteVisual 原地复用次数 / helper 窗口 `SetWindowPos` 实际次数 |

**治理措施**
- **统一刷新档位**：`IslandModel::needs_high_rate(now)` = overlay 活跃 ∪ 壳体/悬停/expand 过渡弹簧（`IslandSprings::shell_is_settled`，不含 Idle 呼吸的 eye_* 通道）未收敛 ∪ gaze 移动 ∪ echo 存活 ∪ 拖拽；为真强制 16ms，否则按低功耗 33ms / Idle 33ms / 静止 200ms 回落（`island_target_interval_ms`，单测覆盖）。点击 Idle 问候与点击展开入口立即切 16ms。
- **展开/收口去抖**：`arbitrate_collapse` 继续作为唯一收口仲裁；媒体/动作 `defer_stage1_collapse` 只续期不重置不增 revision；同一时间窗内重复 defer/update 不抖动（单测 `expand_and_defer_in_same_window_do_not_rebuild_or_flap`）。
- **首帧减负**：展开首帧不再重建 DirectWrite 格式（DPI 不变时复用）或同步重绘 Region；`interval` 立即切 16ms；backdrop 单面板原地 `sync_single_panel` 复用 SpriteVisual/clip/brush，`sync_window_placement` 位置/尺寸/可见性未变时跳过 `SetWindowPos`。
- **Region 过渡包络**：`island_shell_geometry` 仍为 SSOT；`next_applied_region` 在弹簧未收敛时按 8px 网格向外取包络、只扩不缩且始终包含可见壳体，收敛后一次性对齐精确几何；`SetWindowRgn(..., false)` 去掉冗余同步重绘。视觉轮廓（D2D 抗锯齿圆角）与 Region 容错（3 DIP pad + 过渡包络）明确分离。
- **Backdrop/DComp 同步**：同帧顺序为“D2D surface 绘完 → backdrop 面板原地同步（end_frame 同步 helper region 栅栏 + RequestCommitAsync）→ DComp Commit”，避免先出框后出模糊；helper Region 去掉 `+1`，圆角裁剪与 D2D 壳体共享 `unified_island_body` 与同一 radius。
- **抗锯齿**：`SetAntialiasMode(PER_PRIMITIVE)` + 新增 `SetTextAntialiasMode(GRAYSCALE)`，无彩色文字边；外壳/描边保持整数边界一次性舍入，眼球/视线坐标用连续 `dip_to_px_f32`（DPI 下限 96），减少小幅移动跳格。
- **眼部降抖**：非 Idle 表情不再叠加 gaze follow 位移（模型清目标 + 绘制层仅 Idle 叠加），Surprised/Happy/Focus/驻留过渡眼位稳定。
- **媒体轮询节流**：`island_poll_media` 的 UI 侧 snapshot 评估节流到 80ms（遥测源仍 300ms），避免 16ms tick 每帧格式化媒体 key。

**回归测试**：`refresh_cadence_prefers_high_rate_while_animating`、`frame_metrics_track_gap_draw_present_and_expand_first_frame`、`transition_region_envelope_never_shrinks_mid_animation`、`dip_to_px_f32_matches_integer_rounding_baseline`、`needs_high_rate_covers_overlay_springs_gaze_and_echo`、`non_idle_expression_clears_gaze_follow_target`、`expand_and_defer_in_same_window_do_not_rebuild_or_flap`、`panel_slot_selection_prefers_exact_frame_then_in_place_reuse`。

**真机帧指标（125% DPI，点击展开首帧，`Island perf ...` 日志）**：`expand_first_frame_ms=1.54 draw_ms=0.72 present_ms=0.54 gap_ms=0 sig_rebuilds=394 region_rebuilds=15 backdrop_reuse=26 interval_ms=16`（对比此前中间态 `2.43 / 1.27 / 0.93`）。

### 10.6 v5.9 媒体链路 / 右键语义 / Idle 小白点治理

**根因结论**
1. `MediaSampler::sample()` 对 `GetPlaybackInfo` / `PlaybackStatus` / `TryGetMediaPropertiesAsync().join()` 任一项失败即返回 `Err`，provider 变 stale/None；同时 `island_poll_media` 丢弃 `title.trim().is_empty()` 的会话，浏览器/视频类应用 SMTC 信息不完整时直接回落 Idle。
2. 旧轮询以 `key == last_media_key` 提前返回，一个 key 只晋升一次：事件过期、静音/隐藏恢复、右键清除后再播同一媒体都不会重新晋升，被锁死在 Idle；短暂 SMTC 丢失时立即清 key，切歌/焦点切换闪回 Idle。
3. 右键没有独立语义/模型出口：展开态与驻留态共用路径，驻留清理后 dismissal 状态缺失；状态机无纯函数可测的晋升/清除恢复链路。
4. Idle 驻留态在双眼正上方绘制一颗随 6.5s 正弦左右扫动的单点 `AccentKind::ScanDot`（IdleScan 与 FocusLock 共用该 accent），视觉上抢眼部主视觉。

**治理措施**
- **纯状态机 `MediaGate`**（`crates/np-app/src/island/media.rs`）：`observe(now, Option<MediaObservation>, allowed)` 返回 `MediaPlan { decision, block, promotion, allow_re_promote, playing_changed, keep_alive }`；覆盖首次会话（不完整元数据回退标题）立即晋升、播放态 450ms 去抖、本地 `last_toggle_ms` 700ms 阻断、key 500ms 去抖、900ms SMTC 丢失宽限、右键 dismissal（`on_dismissed`，暂停/切歌立即解除，同 key 继续播放时不闪烁）、同 key `allow_re_promote` 与 `re_promotion()`。host 在无 Media 当前会话且 `allowed`（`show_media && !mute && !fullscreen_hidden`）时补晋升并 `touch_session(now, 30000ms)`。
- **MediaSampler 容错**（`telemetry/providers/media.rs`）：播放信息与媒体属性分别 match 降级，属性失败时仍返回 `has_session=true`、空标题/歌手由 `MediaGate` 回退 `媒体播放 / 正在播放|已暂停`。
- **右键模型出口**：`IslandModel::handle_right_click(now) -> RightClickOutcome { Ignored, Collapsed{reason, remaining}, Cleared{cleared, landed_phase, landed_base} }`；窗口 `island_handle_click` 仅在 `Cleared` 且原会话为 Media 时调用 `media.on_dismissed()`，随后触发 600ms Done 叠层；所有收口走 `island_arbitrate_collapse` 并写诊断字段/日志。
- **Idle 头顶小白点（方案 A 默认隐藏）**：`IDLE_SCAN_DOT_DEBUG=false`，`should_draw_scan_dot(face_id)` 仅对特定态 `FaceId::FocusLock` 或显式调试开关绘制 `AccentKind::ScanDot`；IdleScan / DaydreamDrift 不再绘制头顶单点，Idle 巡航反馈保留眼睛低幅自主微偏（`eye_gaze`）且受既有亮度钳制。每帧 `context.Clear` 全表面重绘，`island_signature` 已包含 `expression / overlay / idle_standby / tokens.light`，待机 15s/60s 档位变化会触发重绘，无旧帧白点残留。
- **诊断指标**：`IslandInteractionDiag`（`media_poll_ticks`, `media_smtc_valid`, `media_smtc_playing`, `media_last_decision`, `media_last_block`, `media_last_toggle_ms`, `media_promotions`, `media_re_promotions`, `media_toggle_guard_blocks`, `media_base_session`, `media_resident_until_ms`, `right_click_action`, `collapse_reason`, `collapse_guard_until_ms`, `collapse_landed_expanded`, `collapse_landed_phase`），`summary()` 输出单行快照；这些高频明细日志统一由 `island_diag_log_enabled()` 开关（debug 构建默认开启，release 构建设置 `NEATPANE_ISLAND_DIAG=1` 才开启），开启时在媒体决策/阻断/base_session 变化时写 `Island media tick ...`，展开首帧写 `Island perf ...`，右键结果与收口仲裁写 `Island right-click outcome ...` / `Island collapse arbitration ...`；稀疏状态变化（`Island media promoted/re-promoted ...`、右键动作 `Island right-click action ...`、停靠持久化 `Island docked ...`）始终记录。

**回归测试（`cargo test -p np-app --lib` 共 577 项通过）**
- 媒体链路：`idle_to_media_promotion_and_right_click_replay_recovery_end_to_end`、`first_session_promotes_immediately_even_with_incomplete_metadata`、`local_toggle_guard_suppresses_readback_then_debounces`、`right_click_dismiss_clears_on_pause_or_track_change_not_stuck`、`paused_dismiss_promotes_on_play_and_new_track_promotes_after_debounce`、`mute_or_hidden_recovery_repromotes_same_key`、`short_smtc_dropout_uses_grace_window`、`key_ping_pong_before_debounce_is_discarded`。
- 右键边界与尺寸：`right_click_expanded_collapses_to_resident_without_dismissing`、`right_click_resident_clears_and_only_falls_back_when_empty`（空队列→Idle / 队列接续 / 挂起底盘恢复）、`resident_widths_are_tiered_and_keep_idle_length`、`resident_tiers_keep_generous_eye_indicator_gap`、`resident_tier_region_and_hit_follow_width_tiers_across_dpi`（96/120/144/192 DPI + 96 下限）。
- Idle 小白点：`idle_scan_dot_is_hidden_by_default_but_focus_lock_keeps_its_accent`（Idle/Drift 隐藏、FocusLock 保留、待机档位阈值 15s 触发重绘）。
- DPI 命中容差：`idle_hit_tolerance_scales_across_dpi_with_96_floor`、`tolerance_hit_only_covers_a_small_edge_margin`。
- 16ms 升级/回落：`refresh_cadence_prefers_high_rate_while_animating`、`needs_high_rate_covers_overlay_springs_gaze_and_echo`、`frame_metrics_track_gap_draw_present_and_expand_first_frame`。

### 10.7 v5.9 展开态浅色柔化与侧边磁吸精修

**浅色背景展开态视觉柔化**
- 展开态（`expandedness=expanded_mix`）外描边随展开度收敛：`rim_scale = 1 - 0.48·soft`、线宽 `(0.74+0.10·flow)·(1-0.26·soft)`，深色中间停靠点向浅青高光混合 `40%·soft`，避免浅壁纸/亮色网页上的过暗厚实边与“贴片感”。
- 新增展开态 1px 内高光细线（`0.11·soft·alpha`、内缩 1px、半径 `r-1`），叠加顶部极淡渐变高光；接触阴影改为按展开度分层的柔和堆叠（展开 3 层，总透明度约 0.13，最大外扩 ≤2.2 DIP 且始终落在 `ISLAND_REGION_PAD_DIP=3` 内），底部圆角向白底柔和过渡。
- 外缘回波 `expand = (0.7+1.3·echo)` 与外发光 `spread 1.1/2.0 DIP`（第二层线宽 1.3）全部钳制在 3 DIP Region 容差内，`SetWindowRgn` 不再裁出 1px 硬边/残影。
- `island_visual_radius_px(radius_dip, dpi)` 统一将圆角量化到整像素，D2D 壳描边、backdrop `sync_single_panel` 的 GDI 圆角 Region 与 `corner_key` 使用同一曲线；提交顺序保持 `BeginDraw → D2D 绘制 → EndDraw → backdrop sync → DComp Commit`。

**侧边磁吸展开与竖向驻留**
- `client_island_rects_docked` 在 Left/Right 边按 `ISLAND_SIDE_DOCK_EXPAND_INSET_DIP=18 DIP × expanded_mix` 平滑内收（顶/底边不变）：侧边展开时卡片右侧/左侧距屏幕边保持 `gap+margin+inset ≈ 26 DIP`，视觉重心不再挤向屏幕边，右侧频谱不贴死圆角边缘；驻留竖向胶囊（`expanded_mix=0`）仍贴边。
- 竖向判定改为权威 `dock_vertical && expanded_mix < 0.5`（不再依赖宽高比，旧 68×72.8 侧边胶囊误走水平布局导致双眼与 7 根频谱叠在一起）。
- 侧边驻留/Idle 锚点即顶部胶囊顺时针旋转 90°：细轴 28 DIP、圆角 14、长轴等于水平宽度档位（Idle 88 / Media 116 / Progress·Done 100 / Alert 92 / Default 88）。槽位沿长轴映射：顶部 `12 DIP pad + 22 DIP 眼槽`（双眼沿纵向堆叠），底部 `12 DIP end pad + 42/32/20 DIP 指示槽`（横向边距 5 DIP，净宽 18 DIP），与顶部水平槽位间距完全一致且不重叠。
- 旋转内容：Media 频谱 7 根柱改为横向条沿纵向排布（由同一 `draw_island_waveform_with_bars(vertical=true)` 交换长/短轴，柱长=短轴 18 DIP×0.88、间隔/宽度沿用 42 DIP 槽公式）；Progress 液态条由左→右改为上→下填充并同步纵向 shimmer；Alert 圆点对称；Done 字形保持正向可读。
- 展开态眼部槽位/标题/频谱间距抽为 `geometry.rs::expanded_dual_slots`：20 DIP 眼槽 + 8 DIP 间隙 + 标题，右舱频谱 10/8 DIP 内边距；`draw_island_expanded_dual` 与渲染层共用同一结果，所有停靠边与 96–192 DPI 保持一致。
- 从侧边驻留态（Idle 呼吸眼）展开到媒体卡片时出现的 `^^` 经核对为**预期的媒体→Happy 瞬时表情映射**（`IslandModel::expand` 调 `retrigger_event_accent`，保持 1500ms 后回落到持久 Idle 眼），不是过渡帧残留；`media_recall_retriggers_happy_accent_then_settles_to_idle` 锁定该行为与回落时序。

**回归测试（`cargo test -p np-app --lib` 共 580 项通过）**
- `side_docked_expanded_slots_stay_clear_of_edges_across_dpi`：96/120/144/192 DPI 下 Left/Right 展开内收对称、Region 不越界、眼槽 20 DIP + 8 DIP 标题间隙、频谱 10 DIP 右内边距、Top/Bottom 居中。
- `side_docked_resident_pill_keeps_eye_and_indicator_bands_separate_across_dpi`：Media/Progress/Alert/Done 侧边竖向胶囊恒为 28 DIP 宽、长度等于水平宽度档位、圆角 14，`h ≥ 3w`；旋转眼槽中心与底部指示槽净间距 ≥8 DIP、槽宽净 18 DIP（96–192 DPI）。
- `docked_client_rects_hug_each_edge_and_stay_inside_the_surface`（更新）：125% DPI 真实宿主物理尺寸下侧边展开按 18 DIP inset 对称内收。
- `media_recall_retriggers_happy_accent_then_settles_to_idle`、`side_docked_layout_switches_resident_to_vertical_pill`（更新）：表达式映射与侧边布局常量回归。
- **顶部↔侧边拖拽过渡（v5.9 修复）**：旧实现切边瞬间 `dock_vertical` 变真而壳体弹簧仍为水平宽高，渲染器立即按竖向摆放内容；且 `island_sync_input_region` 在过渡包络跨锚点时把 `corner_radius_px + extra` 作为圆角直径，巨大的圆角 Region 把移动胶囊裁成楔形/椭圆残片。现新增 `IslandSprings::vertical_mix` 弹簧（与宽高同一曲线，`expanded` 时目标 0，侧边驻留目标 1），顶部↔侧边拖拽时宽高与眼对朝向同步平滑旋转 90°，过渡中段内容按 `orientation_clarity = |2v-1|` 淡出再以旋转布局淡入；切边时清空 `applied_region_rect` 缓存，`region_corner_diameter_px` 始终取 `island_shell_geometry.corner_radius_px × 2`，不再随包络外扩。侧边长度恒等于对应顶部档位宽度（Idle 88 / Media 116 / Progress·Done 100 / Alert 92），不会变长。

### 10.8 v5.9 拖拽切边滞回与诊断日志开关

- **切边滞回**：`dock::snap_edge_hysteretic(monitor, point, current, hysteresis_px)` 在角部不再用裸最近边判定——新边必须比当前边近超过 `hysteresis_px` 才允许切换，否则保持当前 `DockEdge`。`island_update_drag` 以当前 `settings.dock_edge` 为基准，滞回量 `ISLAND_EDGE_SNAP_HYSTERESIS_DIP=24 DIP × max(dpi,96)/96`，光标在顶边/侧边角部来回抖动时不会逐帧翻转 `dock_vertical`、`vertical_mix` 与展开内收方向；明确拖入另一条边后才切边并重置 Region 缓存。零/负滞回等价于原 `snap_edge`。
- **高频诊断日志可开关**：`island_diag_log_enabled()` 用 `OnceLock` 缓存判定，debug 构建默认开启；release 构建默认关闭，设置环境变量 `NEATPANE_ISLAND_DIAG=1`（或 `true/on/yes`，大小写不敏感）后启用 `Island perf ...`、`Island media tick ...`、`Island right-click outcome ...`、`Island collapse arbitration ...` 等逐帧/逐次明细。`Island media promoted/re-promoted ...`、右键动作、拖拽开始/停靠落盘等稀疏状态日志保持常开，正式版默认日志量受控。
- **回归测试**：`drag_hysteresis_keeps_current_edge_near_corners_until_clearly_closer`、`hysteresis_works_on_bottom_left_corner_and_negative_margins`、`island_diag_flag_accepts_explicit_boolean_values`（`cargo test -p np-app --lib` 585 项通过）。


### 10.9 帧时钟、紧凑组件、贴边形变、通知历史与整理器吸附

**时间与帧节奏**
- 统一时间源改为 QPC：`IslandHost::now_ms()` 复用 `dock_launch_animation::monotonic_time_milliseconds()`（不可用时回落 `GetTickCount64`），所有 Stage 1 截止、悬浮/按压、表情叠层与历史时间戳共用一个单调毫秒时钟。
- 按显示器 VBlank 帧时钟 `island/frame_clock.rs::FrameClock`：后台线程按 `DXGI_OUTPUT_DESC.Monitor` 匹配当前显示器 `IDXGIOutput`，在 `WaitForVBlank()` 上等待并 `PostMessage(ISLAND_FRAME_MESSAGE)` 唤醒宿主；虚拟显示等无法解析输出时依次回落 `DwmFlush()`、`Sleep(8)`。无动画时线程停在 Condvar 上零轮询；`pending` 闩锁合并重复帧；UI 侧 200ms 定时器作为看门狗，帧消息超过 120ms 未到自动回到 16ms 定时器。拖拽、全屏避让、低功耗、reduced motion 均停用帧时钟。
- Reduced motion：设置项 `reducedMotion` 或系统关闭动画（`system_animations_enabled()`）时，`IslandModel::set_reduced_motion` 立即将所有壳体/眼部/姿态/附件弹簧与视线吸附到目标并清零速度，禁用回波、闪避与视线跟随，`needs_high_rate` 返回 false，帧时钟停用；关闭后恢复平滑动画。

**Idle 左右紧凑组件**
- 稳定组件 ID 与本地化标签集中在 `island/widgets.rs::COMPACT_WIDGETS`：`none / clock / date / weekday / dayProgress / weekProgress / monthProgress / quarterProgress / yearProgress / weather / temperature / condition / city / feelsLike / humidity / wind / uv / pressure / sunriseSunset / battery / cpu / memory / disk / network`；兼容旧别名（`time`、`batteryPercent`、`ram` 等）并归一化。
- 设置项 `leftCompactWidget` / `rightCompactWidget`（默认 `none` / `weather`）；旧配置缺少右侧字段时继续由 `showWeather` 映射到 `weather` 或 `none`，右侧显式选择优先于旧开关。`showWeather` 与右侧是否为天气保持一致。Idle 胶囊宽度由 `idle_compact_layout` 按内容实际宽度计算：仅天气时完全保留旧几何（眼心 21 DIP、分隔线/图标/温度坐标不变），同时选择左右组件时左侧让位并保持组件、分隔线与眼部槽位不重叠；侧边停靠竖向胶囊只显示眼睛，组件随 `orientation_clarity` 淡出。
- 按需资源采集：`telemetry_config_for_island` 仅在选中 CPU/内存/电池/网络组件时启用对应 provider（1500/2000/2000/1000ms），媒体 provider 仍由 `showMediaCenter` 控制；磁盘占用仅在选中磁盘组件时按需调用 `GetDiskFreeSpaceExW`；天气轮询只在任一侧选中天气类组件时运行，取消后释放。时钟/进度类组件零后台线程；遥测尚未产生首帧时显示 `—` 占位，避免胶囊宽度跳动。
- 天气解析补充体感温度、湿度、风速、UV、气压、日出/日落字段（`IslandWeather` 可选字段），供对应紧凑组件显示。

**通知合并、历史与自动弹出**
- 既有同源 key 合并逻辑保留；`IslandEvent::is_immediate` 将 Alert/TaskComplete 或显式 `with_immediate(true)` 标记为即时事件，可抢占同级非即时会话。
- 有界历史 `history`（最多 32 条，按 coalesce key 合并刷新时间与未读）随事件完整字段 JSON 持久化到 `data/NeatPane.island-history.json`（`history_to_json/history_from_json/load_history_file/save_history_file`），宿主在 revision 变化及退出时原子写入；`clear_events` 只清当前/队列，不清历史；会话被推进、清除或右键关闭时对应历史标记已读。设置页新增只读“灵动岛通知历史（最近 8 条）”卡片并显示未读圆点。
- `autoPopup` 默认开启：关闭后非即时事件不再进入 Stage 1 展开，而是停留在 Resident 胶囊并写入历史；即时事件仍照常弹出。恢复挂起底盘时由 `autoPopup` 决定是否展开，旧测试语义保留。

**整理器拖动弹性与组件吸附**
- 新增 `island/motion.rs` 解析弹簧工具：`spring_step_axis` 覆盖欠阻尼/临界/过阻尼闭式解，无子步积分误差；`SpringVec2` 支持任意时刻采样和保速重定向。拖入归位图标滑行由 140ms ease-out-cubic 改为闭式弹簧（`SETTLE_OMEGA=30`、`SETTLE_ZETA=0.78`、总时长 180ms），同一组件重复投放时保留当前位置/速度重定向。
- 分组拖动在宿主图标外绘制最多 2 个拖尾伴随图标（偏移 8/4 与 6/-4 DIP，随 `cell_scale` 缩放）；整理器目标亮灯按到目标中心的 150 DIP smoothstep 距离衰减（`hover_influence_smoothstep`），`WidgetDropFeedbackState::set_target_with_influence` 将影响系数乘入目标强度，接近过程连续渐亮；系统关闭动画时同样走 reduced motion 立即落位/跳过悬停轨道。脏区计算覆盖落点、目标槽与伴随图标包围盒。
- `widgets/snap_geometry.rs::SnapResolver` 实现 8 种对齐关系（左/右/上/下同边对齐与 8 DIP 间距相邻吸附），吸附半径 8 DIP、脱离滞回 12 DIP、每轴独立粘滞关系，并进行视口钳制；已接入 Lua 浮动面板 `get_lua_widget_panel_rect`：以其它可见组件 frame 为目标、工作区 12 DIP 内缩为视口、按窗口 DPI 缩放，面板打开/关闭时重置粘滞状态。

**回归测试**：`island::frame_clock::tests`、`island::motion::tests`、`island::widgets::tests`、`island::settings::tests::compact_widgets_reduced_motion_and_auto_popup_roundtrip`、`island::model::tests::auto_popup_off_keeps_non_immediate_resident_but_immediate_still_pops`、`island::model::tests::history_is_bounded_and_roundtrips_json`、`island::model::tests::reduced_motion_snaps_springs_and_disables_echo`、`widgets::snap_geometry::tests`、`widgets::widget_drop_feedback::tests`（闭式弹簧重定向、邻近影响、reduced motion、伴随脏区）。

### 10.10 游戏模式 HUD 与居中布局

**前台游戏识别**
- `island/game_mode.rs::detect_foreground_game(monitor)` 只读取前台窗口句柄、窗口类名、窗口矩形与进程镜像路径（`OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` + `QueryFullProcessImageNameW`，不注入、不 Hook 游戏进程）。
- 识别优先级：已知游戏窗口类（Unity/Unreal/SDL/GLFW/Riot 等）或已知游戏安装路径（Steam/Epic/Battle.net/Xbox/EA/Ubisoft/GOG/WeGame 等）或已知游戏可执行名，需覆盖显示器 60% 以上；未知可执行仅在接受真正铺满显示器的全屏窗口时启用（`IsZoomed` 的桌面最大化窗口排除）。浏览器、媒体播放器、文档/办公、IDE/终端、聊天、OBS、资源管理器及 Snipaste/PixPin/ShareX/截图工具类全屏遮罩明确排除，避免截图/录屏误触发。
- 设置项 `gameMode` 默认开启（JSON `gameMode`，设置页“游戏模式”开关）。进入游戏模式时清空瞬态事件、唤醒/保持灵动岛可见、重启遥测租约；退出时恢复常规租约。游戏期间全屏避让让位于游戏（`avoid = fullscreen_cover && !game_active`），非游戏全屏仍按原逻辑隐藏。

**HUD 与遥测**
- 游戏模式隐藏天气、时钟与常驻媒体事件，不轮询天气/剪贴板/媒体/按键，自动隐藏关闭；常态胶囊固定绘制 `眼睛 | 内存 / GPU / CPU 温度 / GPU 温度 / 帧率` 五列指标（不再显示 CPU 占用率）。
- 遥测租约：内存 1500ms、GPU 1000ms、温度 1000ms、帧率 600ms；CPU 占用率与媒体禁用。温度由 `telemetry/providers/temperature.rs` 采集：CPU 读取 PDH `\Thermal Zone Information(*)\Temperature`（筛选合理开尔文值并取最热温区后换算摄氏度），GPU 动态加载 `nvml.dll` 调用 `nvmlDeviceGetTemperature`；任一来源不可用时对应指标显示 `—`。帧率由 `telemetry/providers/fps.rs` 的 DXGI Desktop Duplication 采样：按前台窗口所在显示器创建 `IDXGIOutput1::DuplicateOutput`；每个 250ms 采样窗开始前先丢弃空闲间隔里合并的待取帧，避免把 600ms 周期内累计的桌面合成帧都算进 250ms 窗口而虚高；窗内只统计位于灵动岛排除矩形之外、且面积达到前台游戏窗口 1/32（至少 64×64）并与之相交的脏矩形帧，过滤任务栏/托盘/光标等小范围系统动画；`GetFrameDirtyRects` 以 `TotalMetadataBufferSize` 预分配（零长度探测在部分 Windows 版本返回 `E_INVALIDARG`）。独占全屏/捕获被占用导致复制不可用时帧率显示 `—` 并自动退避重试，不注入游戏。
- 游戏模式拖拽：全屏游戏常持有鼠标捕获或吞掉顶层窗口的旧式鼠标消息，`island_tick` 在游戏模式下额外轮询全局左键与光标位置，复用同一套 `drag_pending -> island_begin_drag -> island_update_drag -> island_finish_drag` 状态机；点击隐藏条同样可由轮询唤醒。

**固定宽度、居中与内边距**
- `GameHudLayout` 五列宽度固定：占比数值列（内存、GPU）34 DIP、温度数值列（CPU、GPU）38 DIP、帧率数值列 26 DIP、标签列 22 DIP、数值-标签间距 4.5 DIP、列间距 6 DIP、左起 42 DIP、右边距 6.5 DIP，总宽 375 DIP（小于默认 380 DIP 上限）。数值使用等宽数字右对齐到固定数值列，标签（`内存`、`GPU`、`CPU`、`GPU`、`帧率`）左对齐固定列；胶囊宽度只由 `game_hud_layout().total_width_dip` 决定，数值变化不会引起长度抖动，也不会产生省略号。
- 左缘眼睛中心 21 DIP、分隔线 36 DIP，右侧标签视觉外缘与左侧眼点墨迹留白对称（实测约 12–13 px @125% DPI）；整个 HUD 在外层固定宿主窗口内水平居中，屏幕锚点保持不动。
- 拖拽改为相对起点偏移：`IslandHost.drag_start_offset` 记录开始拖拽时的 `dockOffset`，同边拖动以光标位移/宿主可移动跨度累加，向外拖拽折叠隐藏时若光标没有水平位移则 `dockOffset` 保持不变，避免拖上隐藏把居中位置带偏；默认与“重置到顶部居中”均为 `dockOffset=0.5`。

**回归测试**：`island::game_mode::tests`（浏览器/媒体/截图工具排除、已知游戏与引擎、未知全屏与最大化桌面区分）、`island::widgets::tests::game_hud_formats_values_placeholders_and_fits_capsule`（占位符/格式化/固定列宽/总宽约束）、`telemetry::providers::fps::tests`（岛外/任务栏小矩形过滤、前台游戏窗口显著脏矩形判定）、`telemetry::providers::temperature::tests`（CPU 温区筛选与开尔文换算）、`app::app_island::tests::drag_threshold_requires_press_travel_at_current_dpi`、`app::app_island::tests::island_telemetry_config_only_enables_media`（游戏租约与常规租约）。真机验证：前台 60 FPS 游戏触发 `Island game mode active`，HUD 显示 `60 帧率`，胶囊中心与屏幕中心一致（1920×1080，中心 960），关闭后恢复常规胶囊并写 `Island game mode exited`。
