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

### 2.1 各状态目标尺寸（DIP）

| 状态 | 主舱宽 | 主舱高 | 圆角 | 舱间距 | 右舱宽 | 内边距 X/Y | 眼部总缩放* | 说明 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `Idle` 常态 | 76 | 24 | 12 | 0 | 0 | 0 / 0 | 1.24 | 放大的圆润胶囊，明显双圆点待机眼；`alpha = 0.94`，`content_alpha = 0`（眼部独立绘制、不乘 `content_alpha`）；悬停/按压见第 7.3 节 |
| `Compact` 紧凑单舱 | 164–320（自适应，且 ≤ 安全宽度） | 40 | 20 | 0 | 0 | 16 / 9 | 1.24 | `wanted = 60 + title_w + (10 + detail_w)`；`clamp(164, min(320, max_width))`。眼 + 标题/详情 |
| `Split` 紧凑双舱 | ≥ 180（≤ `max_width - gap - second`） | 48 | 24 | 10 | Media 104 / Progress 108 / Alert 96 / TaskComplete 96 / 其他 92（≤ `max(72, 0.36·max_width)`） | 16 / 9 | 1.24 | 左舱眼 + 文本，右舱波形/进度/图标，永不空舱 |
| `Expanded-Single` 单舱展开 | 376（≤ `max_width`） | 60 | 30 | 0 | 0 | 18 / 10 | 1.364 | 短提示/状态反馈（Clipboard / Screenshot / Status）：横向弹簧伸展 + 轻微纵向回弹；单行文本 + 右侧 `62×28` 按钮（间距 6、右距 16，垂直居中）；`detail` 过滤自描述测试副标题，为空时标题垂直居中且不绘制副标题 |
| `Expanded-Dual` 双舱展开（对齐 06 形态） | `total - 10 - second`（≥ 96，`total = min(380, max_width)`） | 84 | 24 | 10 | `min(124, max(72, 0.36·total), max(64, total - gap - 96))` | 16 / 8 | 1.364 | 保留舱间距；较 v2 压扁纵向留白；左舱眼 + 标题/详情 + 底部上下文动作按钮（高 24、底距 8、左右距 16、间距 6，无常驻“收起”按钮），右舱按事件补齐：Media=波形 + 播放中/已暂停，Progress=百分比 + “任务进度” + 液态进度条，Alert=告警图标 + “系统告警”，TaskComplete=完成图标 + “任务完成”，Hotkey=键盘图标 + 快捷键徽章（`detail` 或“快捷键”） |

\* 眼部总缩放 = `eye_scale × EYE_VECTOR_SCALE`（不含显示器 DPI；`eye_scale = 1 + 0.10·expanded_mix`，`EYE_VECTOR_SCALE = 1.24`），作用于 `draw_island_eyes` 中的眼形、眼距、眼高与星芒；DPI 在其上再乘 `max(dpi, 96)/96`。

- **事件到展开形态的映射**：`Media` / `Progress` / `Alert` / `TaskComplete` 使用 Split，展开后为 `Expanded-Dual`；`Hotkey` 胶囊态为 Compact（`uses_split = false`），展开后为 `Expanded-Dual` 以便把快捷键徽标放进专用右舱；`Clipboard` / `Screenshot` / `Status` 展开后为 `Expanded-Single`。
- **右舱禁止留空**：`Expanded-Dual` 的 `match event.kind` 含兜底分支（绘制 `event.kind.glyph()`），任何事件展开都不会出现空白右舱。
- **眼部占比**：乘 `EYE_VECTOR_SCALE = 1.24` 后，Idle 眼对总宽 `2·(spacing + width)·1.24 = 19.34 DIP`，占 76 DIP 的 **25.5%**（v1 为 12.0/60 = 20.0%）；眼对总高 `2·height·1.24 = 5.83 DIP`，占 24 DIP 的 **24.3%**（v1 为 3.7/20 = 18.5%）。展开态在共享弹簧之上再乘 `eye_scale = 1 + 0.10·expanded_mix`，并统一叠加 `EYE_VECTOR_SCALE`。
- **展开态动作与降噪**：`event_actions` 不再包含常驻 `Collapse`。`Expanded-Single` / `Expanded-Dual` 只显示上下文动作：Media 固定为「暂停/播放」+「下一首」两个按钮；Clipboard 为「复制」；带 `open_path` 的 Screenshot / TaskComplete 等为「打开目录」；Alert / Progress 若无上下文动作则不显示按钮。收起仍由再次点击胶囊、右键、点击外部、失焦或 6000ms 超时完成。自描述/演示副标题（含“青蓝发光胶囊 / 眼部表情 / 眼部精修 / 动态岛 / 发光胶囊”）由 `island_visible_detail` 过滤为空，真实上下文（复制的文本、艺术家、同步百分比、快捷键等）保留。

### 2.2 DPI 缩放公式与上下限

- **缩放因子**：`scale = max(dpi, 96) / 96`，其中 `dpi` 为目标显示器 `GetDpiForMonitor(MDT_EFFECTIVE_DPI)`（失败回退 96；窗口创建后若 `GetDpiForWindow` 不同则以其为准）。**DPI 下限钳制为 96**，即低于 100% 的逻辑 DPI 不再缩小，避免小屏/低 DPI 下眼睛退化；`scale ≥ 1.0`。
- **DIP → 物理像素**：`px = round(dip × scale)`（GDI 路径用 `MulDiv(dip, max(dpi, 96), 96)`），所有绘制值 `px ≥ 1`；圆角、描边宽度、外发光扩散（1.2 / 2.5 DIP，线宽 3.4 / 1.5 DIP）、眼部路径、`tnum` 字号、按钮与命中矩形统一走同一 `scale`。Idle 视线跟随偏移按 DIP 定义，只乘显示器 DPI `scale`，不再乘眼部矢量 `1.24×`。
- **宽度上下限**：
  1. 设置项 `maxWidthDip` 钳制到 **240–380 DIP**（默认 380）；
  2. 显示器安全宽度：`allowed = max(160, min(maxWidthDip, work_width_dip - 48))`（左右各留 24 DIP 安全边距）；
  3. 各状态再按上表 `min(…, allowed)` 钳制；`allowed` 的下限为 160 DIP，`layout_for` 内部再以 `max_width = max(allowed, 160)` 兜底；
  4. 宿主窗口宽度（含阴影/过渡留白）`= round(clamp(allowed + 48, 240, 440) × scale)`，并 `min(work_width_px)`。
- **高度上下限**：胶囊高度不随 DPI 反向压缩，`px = round(height_dip × scale)` 且 `≥ 1`；宿主窗口高度 `= min(work_height_px, round(160 × scale))`，为展开/回弹/阴影留出固定画布，不逐帧改 HWND 尺寸。
- **DPI 上限**：不设人为的固定 DPI 上限，但物理像素尺寸最终受 `work_width_px` / `work_height_px` 与宿主窗口最大 440 DIP 宽度钳制；表面的实际尺寸取自 `GetClientRect`，因此超高 DPI 下不会创建超出工作区的 surface。DPI 变化时重建 DComp surface、DirectWrite 文本格式（`formats_dpi`）与 GDI 命中区域。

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

### 3.2 表情状态机

| 表情状态 | 触发条件（事件映射） | 驻留时长 | 打断优先级 | 眼部与描边表现 |
| --- | --- | --- | --- | --- |
| `Idle` 待机/呼吸 | 无事件、事件被收起/过期，或瞬态表情驻留结束后 | 持续到下一个事件 | 0（最低） | 双圆点眼（半宽 2.05 / 半高 2.35 / 眼心半距 5.75 DIP）；2800ms 呼吸缩放 ±5.5%、5200ms 视线偏移 ±0.65 DIP；每 4800ms 周期自然眨眼 150ms，起始偏移 1250 + (cycle·37 mod 4)·350 ms，眨眼仅把睁开度压到 **≥45%**，绝不归零；青蓝描边 6800ms 缓慢流转 |
| `Happy` 愉悦 | `Media`（切歌/播放变化）、`TaskComplete`、`Clipboard`、`Screenshot`、`Status` 且 `source_key = island-copy` 或标题含“复制” | 1500ms 后自动平滑回落 `Idle`（胶囊仍可显示剩余事件） | 1 | 上弯笑眼（半宽 2.85 / 半高 1.15 / `arch = +2.95` / 半距 5.90），触发后 `-2.2·e^(-5.5t)·sin(15t)` 阻尼上扬回弹；眼部 alpha 恒为 1.0，**无任何遮罩/裁剪/切换闭眼**；边框高光略增 |
| `Focus` 专注 | `Progress`（下载/同步）、其他 `Status` 后台状态 | 随事件存活（事件过期/收起回 `Idle`） | 2 | 微眯聚光眼（半宽 2.40 / 半高 1.20 / 内倾 `slant = 0.95` / 半距 5.20）；眼部 alpha 恒为 1.0；描边渐变端点 2600ms 周期环绕扫光 |
| `Surprised` 惊讶/告警 | `Alert`（系统告警/失败）、`Hotkey`（媒体键/组合键触发） | 1100ms 后平滑回落 `Idle` | 3（可打断 Happy/Focus） | 放大椭圆眼（半宽 2.20 / 半高 3.60 / 半距 6.40）+ 外侧四角星芒（强度 1.0，0.009 rad/ms 相位微闪）；眼部 alpha 恒为 1.0；描边高光提亮 |
| `Sleep` 睡眠/免打扰 | 全屏避让命中，或设置 `mute = true` | 休眠期间持续 | 4（宿主驱动，最高） | 闭眼弧线（半宽 2.20 / 半高 0.36 / `arch = -0.40` / `alpha = 0.34` > 0），壳体压暗到 50%，低亮度微光；全屏时窗口直接 `SW_HIDE` 零残留 |

- **优先级**：`Sleep(4) > Surprised(3) > Focus(2) > Happy(1) > Idle(0)`。高优先级事件可抢占低优先级；`Sleep` 仅由全屏/免打扰开关驱动，唤醒时立即按仍存活事件平滑回选，不受最小切换间隔阻塞。
- **队列与抢占**：`High = Alert / TaskComplete`，`Normal = Media / Progress`，`Low = Clipboard / Screenshot / Hotkey / Status`；高优先级抢占低优先级，同级 FIFO 最多 8 条，溢出丢弃最低优先级最旧事件。
- **事件合并**：同一 `source_key` 原地合并；事件身份按 `kind / source_key / title / detail / created_at` 比对，未变化的事件（例如进度只刷新百分比但标题/详情不变）不会重复触发表情；清空事件总是复位事件身份与 `transient_consumed`。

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

### 3.4 眼部矢量参数（DIP，渲染时乘 DPI、`eye_scale` 与 `EYE_VECTOR_SCALE = 1.24`）

所有表情共用同一个闭合路径生成器 `build_eye_path()`：每只眼由左右端点 `L/R` 与上下两条三次 Bézier 曲线围成；星芒由 `build_sparkle_path()` 生成。路径每帧按弹簧后的参数重建。下表为基础 DIP 参数，最终像素尺寸 `= 参数 × (max(dpi,96)/96) × eye_scale × EYE_VECTOR_SCALE`（Idle/Compact/Split 总倍率 1.24，Expanded 1.364）；Idle 指针视线跟随偏移是独立加性平移，只乘 DPI，不乘 1.24。

| 参数（DIP） | Idle | Happy | Focus | Surprised | Sleep | 说明 |
| --- | --- | --- | --- | --- | --- | --- |
| `width`（半宽） | 2.05 | 2.85 | 2.40 | 2.20 | 2.20 | 眼睛横向尺寸 |
| `height`（半高） | 2.35 | 1.15 | 1.20 | 3.60 | 0.36 | 睁眼程度；Idle 眨眼乘 `open ≥ 0.45` |
| `arch` | 0.0 | +2.95 | 0.0 | 0.0 | -0.40 | 上弓量：笑眼 / 闭眼弧 |
| `slant` | 0.0 | 0.0 | 0.95 | 0.0 | 0.0 | 内倾量：微眯聚光眼 |
| `spacing`（眼心半距） | 5.75 | 5.90 | 5.20 | 6.40 | 5.00 | 两眼中心间距 |
| `y_offset` | 0.0 | -0.28 + 回弹 | +0.12 | -0.45 | +0.45 | 眼对整体垂直偏移 |
| `gaze_x` | ±0.65（5200ms） | 0.0 | 0.0 | 0.0 | 0.0 | 待机视线微偏 |
| `glow` | 0.72 | 1.00 | 0.86 | 1.00 | 0.12 | 眼部外发光强度 |
| `sparkle` | 0.0 | 0.0 | 0.0 | 1.00 | 0.0 | 侧角星芒强度 |
| `alpha` | 1.0 | 1.0 | 1.0 | 1.0 | 0.34 | 眼部不透明度（恒 > 0） |
| `border_flow` | 0.12 | 0.35 | 1.00 | 0.45 | 0.0 | 描边流光强度（Focus 最快扫光） |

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
- **输入**：空载 Idle 左键按下压缩、松开回弹并触发一次 180ms 眨眼反馈（不展开大卡片）；有事件时左键单击胶囊展开/收起，展开后点击动作按钮执行（媒体走 SMTC `TryTogglePlayPauseAsync` / `TrySkipNextAsync`，打开目录走 `ShellExecuteW`，复制走 `CF_UNICODETEXT`）；右键切换展开；轮询外部左键与前景窗口变化自动收起；动作按钮命中矩形按形态区分（`expanded_action_rects_for`：Dual 底部行 `24 DIP` 高 / Single 右侧行 `62×28`）。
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
| **路径退化** | `eye_width` / `eye_height` 是否被弹簧或 clamp 压到 0；DPI 是否 < 96 导致缩小；`size_scale` 是否在展开时生效 | `width ≥ 0.08`、`height ≥ 0.04`、`half_h ≥ 0.32·scale`；`scale = max(dpi, 96)/96 × eye_scale × 1.24`；展开 `eye_scale = 1 + 0.10·expanded_mix`；Idle 指针跟随偏移仅乘 `max(dpi,96)/96` |
| **状态机卡死** | 休眠标志是否残留；`transient_consumed` 是否阻止新事件；切换节流是否误挡更高优先级；事件身份是否未更新导致新事件被当成旧事件 | 清空事件复位身份；新事件 140ms / 高优先级 60ms 后切换；Sleep 唤醒立即；mute/全屏退出后 `dormant = false` 且 `sync` 回到 Idle 或存活事件表情 |
| **命中穿透** | Region 是否覆盖 Idle 76×24 本体；`point_hits_island` 是否使用主/右舱实际矩形；Region 是否只在可见岛体 + 3 DIP 内 | 岛体返回 `HTCLIENT` 不穿透；Region 外 `HTTRANSPARENT` 穿透到下层窗口；悬停判定用基准 Idle 矩形外扩 3 DIP，但不扩大可点击本体、不阻塞浏览器标签栏/标题栏；双舱时 `CombineRgn(RGN_OR)` 同时覆盖左右舱且不填满舱间距（间距处可穿透） |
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
| **Media**（播放/音频） | `Media` | 起播、切歌、暂停/继续 | 双舱控制卡（4600ms；暂停 3200ms） | 116×28 DIP：呼吸眼 + 5 根迷你频谱 | 播放中每轮询 `touch_session(+, 30000ms)` 持续续期，等效不停播不回收；暂停/停止后 **25000ms** 回收 | 点击驻留胶囊；切歌/暂停再播触发 key 变化；主窗口 `expanded` 重新置真 | — |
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

### 9.2 收口驻留态精修（参数表与自检）

**驻留态全表情宽度 / 指示器表（水平顶/底边）**

| 表情 / 场景 | 驻留宽度 (DIP) | 高度 | 右侧指示器 | 眼部位置 |
|---|---:|---:|---|---|
| Idle / Sleep | 80（Idle 常量） | 28 | 无 | 居中 |
| Media（含 Happy 叠加） | 104 | 28 | 7 根等距细圆角频谱（对称边缘淡出） | 左内边距 6~10 DIP |
| Progress / Focus / Loading | 96 | 28 | 液体进度条 / 低饱和图标 | 左内边距 6~10 DIP |
| Hotkey / Listening | 80 | 28 | 图标 | 左内边距 6~10 DIP |
| TaskComplete / Done | 96 | 28 | 完成图标 | 左内边距 6~10 DIP |
| Warning | 80 | 28 | 低饱和警示图标 | 左内边距 6~10 DIP |
| Happy / Surprised / Sleep / Peek / Dizzy / Pocket（情绪叠加） | 80 | 28 | 无（不再留单侧空白） | 居中 |

Side（Left/Right）竖向驻留：宽度 = 水平宽度 × 0.62（48~72 DIP），高度 = 水平高度 × 2.6
（52~96 DIP），圆角 `min(width, 26)`，指示器移到眼睛下方。

**材质与描边克制参数**

| 参数 | v4 | v5 |
|---|---:|---:|
| 外框渐变描边 alpha（主/高光/弱） | 0.86 / 0.92 / 0.72 | 0.62 / 0.72 / 0.50 |
| 描边宽度 (DIP) | 0.82 + 0.22·flow | 0.78 + 0.14·flow |
| 斜向玻璃高光 alpha | 0.072（静态） | 0.048 × (0.80 + 0.20·sin(now/4200)) 弱呼吸 |
| 外发光 alpha | 0.085 | 0.055 |
| 驻留频谱柱数 / 最小柱高 / 暂停幅度 | 5 根 / 2.0 DIP / 0.20 | 7 根 / 2.6 DIP / 0.30+0.05·sin |
| 副标题不透明度 | 0.78 | 0.70 |

**视觉自检清单（驻留态）**

- [x] 无大空胶囊：纯情绪表情宽 80 DIP 且双眼居中，无单侧空白。
- [x] 眼睛左内边距与右侧指示器右边距均在 6~10 DIP（pad 10 + 图标半径）。
- [x] 媒体驻留为 7 根等距细圆角条，对称边缘淡出，暂停时仍是短线而非圆点。
- [x] Focus/Loading/Listening/Warning/Done 复用同一紧凑骨架，仅换指示器/颜色。
- [x] 青色外描边与高光收敛，深色弹幕/浅色页面上不刺眼。

### 9.3 展开态精修（参数表、宽度规范与防遮挡自检）

**样式 / 绘制参数调整表**

| 参数 | v4 | v5 |
|---|---:|---:|
| 双舱总宽 / 高 (DIP) | 380 / 84 | 380 / 84 |
| 右舱宽 (DIP) | 124 | 76（原宽度 61%，规范 55~65%） |
| 双舱间距 SPLIT_GAP_DIP | 10 | 8（规范 6~10） |
| 右舱内边距 | 14 DIP | 11 DIP（9 柱频谱约占内宽 79%） |
| 外圆角 / 按钮圆角 | 24 / pill | 24 / pill（外大内小阶梯统一） |
| 主标题字号（title_large） | 15 | 14 |
| 副标题字号（detail） | 11 | 10，alpha 0.70 |
| 左舱标题行 | title 顶内侧 -2~+21 | inner.top-1 ~ +21，与眼睛中心线齐平 |
| 按钮填充 alpha（悬停/常态） | 0.34 / 0.26 | 0.26 / 0.18 |
| 按钮描边 alpha（悬停/常态） | 0.68 / 0.38 | 0.50 / 0.26 |

**各表情展开态骨架**

| 场景 | 左舱 | 右舱（宽 76 DIP） | 总宽 |
|---|---|---:|---:|
| Media（含情绪叠加） | `^^` + 标题/副标题 + 2 按钮 | 9 柱全高细频谱 | 380 |
| Progress（Focus/Loading） | `^^` + 标题/副标题 + 按钮 | 百分比 + 液体进度条 | 380 |
| Hotkey（Listening） | `^^` + 标题/副标题 | 图标 + 快捷键徽章 | 380 |
| Alert（Surprised）/ TaskComplete（Done） | `^^` + 标题/副标题 | 警示/完成图标 + 文案 | 380 |
| Happy/Surprised/Sleep/Peek/Dizzy/Pocket 单舱 | 居中双眼 + 标题/副标题 + 按钮 | 无 | 单舱宽 |

**全屏 / 弹幕防遮挡自检清单**

- [x] 展开态只在主动唤起或悬停/`expanded_pinned` 时维持完整双舱。
- [x] 指针移出灵动岛 ≥ 900ms 自动 `collapse()` 回到三段式 Stage 1 结束后的驻留态。
- [x] 全屏/免打扰仍走既有 `expression_dormant` 休眠路径，不新增遮挡。
- [x] 右舱 76 DIP 且频谱 79% 内宽，双舱间距 8 DIP，整体不溢出 max_width。
- [x] 按钮为柔和半透明填充，命中区域不缩小（高度 24 DIP、间距 6 DIP）。
- [x] 未改动四边磁吸几何、三段式生命周期与状态机核心。

### 9.4 v5.1：驻留态跨明暗背景适配与紧凑收敛

只调整驻留态宽度/指示器/材质参数，不改四边磁吸、三段式生命周期、核心状态机与展开态双舱比例。

**最小改动绘制参数 / 样式表**

| 参数 | v5 | v5.1 |
|---|---:|---:|
| 驻留宽度 Media / Progress / Alert / 默认 | 104 / 96 / 80 / 80 DIP | 72 / 76 / 68 / 68 DIP |
| 驻留左右内边距 pad_x | 10 DIP | 12 DIP（左眼槽与右指示器对称，眼睛避开 14 DIP 圆角帽） |
| 眼睛与指示器中间间隙 | 34 DIP（空心过长） | 约 13~16 DIP（保留呼吸间隙，不抹平） |
| 指示器槽宽 Media / Progress / 图标 | 38 DIP | 26 / 28 / 20 DIP（按内容收缩） |
| 驻留频谱柱数 | 7（竖向 5） | 7（横竖统一） |
| 频谱间距 / 最大柱宽 | 2.2 / 2.8 DIP | 1.8 / 2.8 DIP（占满内容槽） |
| 边缘淡出规则 | `sin(πt)^0.75` 同时压高度与 alpha | alpha 仅 `0.78+0.22·sin^0.5`，不压高度 |
| 柱高下限（播放 / 暂停） | wave 0.14 / 0.30 | wave 0.32 / 0.42，最低 `0.30·max_h` |
| 暂停呼吸幅度 | 0.30 + 0.05·sin | 0.42 + 0.06·sin |
| 玻璃底不透明度（模糊可用 / 不可用） | 0.82 / 0.96 | 0.80 / 0.94 |
| 顶部内高光 | 无 | 0.085α → 0.022α → 0（顶部 62% 高度） |
| 内边缘柔光 rim | 无 | 内缩 1 DIP，0.075α，1px |
| 外描边（主/高光/弱） | 0.62 / 0.72 / 0.50 | 保持（低饱和不抢戏） |

**明暗背景对比度钳制阈值**

- 驻留前景（频谱柱、图标、进度液面、告警点）相对亮度下限：
  `RESIDENT_FG_MIN_LUMINANCE = 0.68`（sRGB 线性化后按 0.2126/0.7152/0.0722 加权）。
- 不透明度下限：`RESIDENT_FG_MIN_ALPHA_FRACTION = 0.82`（频谱柱相对胶囊 alpha；
  告警点同样抬到 ≥ 0.82α；整体淡入淡出仍由 capsule alpha 统一控制）。
- 对比度验收：以驻留态最亮玻璃底（顶部 0.075/0.125/0.20，有效不透明度
  0.80×0.90=0.72）分别叠在纯白与纯黑背景上，全部驻留前景对比度 ≥ **4.5:1**。
- 实现：`clamp_resident_foreground(rgb, alpha)` 逐步向白色抬升直至亮度达标，
  亮度与 alpha 分别钳制；新增单测 `resident_foreground_clamp_meets_contrast_floor_on_light_and_dark_backdrops` 验证 4.5:1。

**跨背景自检清单（驻留态）**

- [x] 驻留态两侧对称内收：宽度 68~76 DIP，左右内边距均 12 DIP，眼睛不贴近左侧圆角，保留约 13~16 DIP 中间间隙。
- [x] 媒体驻留恒为 7 根等距细圆角柱，柱宽随槽自适应（26 DIP 槽内约 2.2 DIP），边缘仍有完整柱高。
- [x] 侧边竖向驻留态眼睛水平居中、指示器位于下方，不偏贴左边。
- [x] 浅色樱花 / 插画背景：玻璃底 0.80 有效不透明度 + 顶部弱内高光 + 1px 柔光 rim，边角不再像硬贴黑条；外描边保持低饱和。
- [x] 深色背景：柱状/图标/进度/告警亮度 ≥ 0.68，暂停与低波峰时仍清晰可读。
- [x] 全表情（Focus / Loading / Listening / Warning / Done / Happy / Surprised / Sleep / Peek / Dizzy / Pocket）共享同一套收缩宽度、指示器槽与亮度钳制；纯情绪表情 68 DIP 且双眼居中。
- [x] 展开态双舱比例（右舱 76 DIP、间距 8 DIP）与四边磁吸/三段式逻辑零改动。

### 9.5 v5.2：展开态单岛分栏重排与材质克制

仅调整视觉布局/绘制参数，四边磁吸、三段式生命周期、表情状态机与重唤逻辑保持不变。

**最小布局参数表（展开态双区）**

| 参数 | v5.1 | v5.2 |
|---|---:|---:|
| 总宽 / 高 (DIP) | 380 / 84 | **380 / 76** |
| 左区 / 右区宽 (DIP) | 296 / 76 | **266 / 112**（≈ 2.4 : 1） |
| 中间缝 | 8 DIP 双壳割裂 | **2 DIP 缝 + 1px 弱分隔线**（统一外轮廓） |
| 外圆角 / 分段胶囊圆角 / 悬停段圆角 | 24 / pill / pill | **22 / 14 / 12** |
| 内边距 pad_x / pad_y | 16 / 8 | **14 / 8** |
| 左区第一行 | 眼睛 + 标题 + 副标题（两行字） | **24 DIP：表情眼 + 标题 + 轻量状态点/文字** |
| 左区第二行 | 两个独立大药丸按钮（高 24） | **28 DIP 分段式紧凑胶囊**（单段最宽 68 DIP，半透底 + 1px 分隔） |
| 右区内边距 | 11 DIP | 11 DIP（安全宽 90 DIP） |
| 右区媒体频谱 | 9 根 | **7 根细圆角律动柱** |
| 右区其他类型 | 百分比/图标+标签/快捷键徽章 | 保持互补指示并按 76 DIP 高度收紧 |

**核心绘制 / 样式改动**

- **统一外轮廓**：`draw_island_content` 在存在右区时合并 `main + seam + second` 为一个
  `shell_rect`，只调用一次 `draw_island_shell`、`draw_island_outer_glow`、事件回声描边；
  分隔线位于 `(main.right + second.left) / 2`，1px、强调色 0.16α，上下各缩进 11 DIP。
- **左区两行**：`draw_island_expanded_dual` 第一行标题行 `inner.top .. inner.top+24 DIP`，
  眼部中心线与行中心对齐（`inner.top + 12 DIP`）；状态文案由 `dual_status_text` 生成
  （Media：播放中/已暂停；Progress：百分比；Alert/TaskComplete：系统告警/任务完成；
  Hotkey：快捷键），小圆点 + 10 DIP 文字右对齐。
- **分段胶囊**：`expanded_action_rects` 改为紧贴分段命中矩形（高 28 DIP、左锚点
  `main.left + 42 DIP` 与标题列对齐、每段 ≤ 68 DIP，窄屏自动压缩）；渲染由
  `draw_island_segmented_actions` 完成：轨道 0.30α 半透底、0.18α 描边、段间 1px 0.18α
  分隔、悬停段 0.18α 柔光（无独立描边药丸）。
- **右区频谱**：`draw_island_waveform_with_bars` 统一 7 柱；宽槽（>52 DIP）采用
  gap 4.4 DIP / 最大柱宽 5.6 DIP / 目标占安全宽 78%，居中对称；播放态柱高 0.32~1.0、
  亮度 [0.62,0.94,1.0]、alpha 下限 0.82。`paused_dim=true` 时暂停态切为
  [0.50,0.70,0.86]、柱高 0.24±0.03 的近静止弱呼吸、alpha 下限 0.55、慢相位 0.0012。
- **材质克制**：外描边 alpha 从 0.62/0.72/0.50 再降至 0.44/0.52/0.34，线宽
  0.74+0.10·flow；玻璃斜向高光 0.038α；外发光 0.042；单舱按钮也降为半透底
  0.14/0.22、描边 0.20/0.42、线宽 0.8，消除“大药丸按钮感”。
- **驻留态**：沿用 9.4 的收缩宽度、对称边距与亮度/对比度钳制，本版未改动其宽度逻辑。

**跨状态自检清单**

- [x] 展开态为单一外轮廓，中间 2 DIP 缝 + 1px 弱分隔，无两块分离圆角贴片。
- [x] 主副区宽度比 266:112 ≈ 2.38:1（约 2.4:1），右区 112×76 不再接近空心正方形。
- [x] 左区两行：表情眼/标题/状态同一行，第二行为 28 DIP 分段胶囊（播放/暂停 | 下一首）。
- [x] 右区媒体仅 7 根细圆角柱；播放态律动明显，暂停态低亮、近静止、慢呼吸。
- [x] 外圈青蓝描边更低亮，圆角阶梯 22/14/12 统一，无大药丸按钮。
- [x] 驻留态明暗背景可读性钳制与收缩宽度保持不变。

### 9.6 v5.3：展开态最终收敛（单岛合并 + 去冗余）

| 参数 | v5.2 | v5.3 |
|---|---:|---:|
| 外轮廓 | main+second 统一圆角壳 + 1px 分隔线 | **单一完整圆角岛体，无独立右舱外壳、无分隔线**（DComp 壳、原生 backdrop 面板、窗口圆角 Region 三处同步合并为单一轮廓） |
| 左区 / 右侧频谱条宽 (DIP) | 266 / 112 | **316 / 64（频谱条占总宽 16.8% ≤ 18%）** |
| 列间距 | 2 DIP 缝 | **0 DIP** |
| 顶行内容 | 眼 + 标题 + “• 已暂停”状态 | **仅眼部原语 + 标题**（状态文案删除） |
| 底行分段胶囊 | 左对齐紧凑宽 68/段 | **横向撑满左区安全宽（左/右各 14 DIP 内边距，两段均分）** |
| 外投影 | 两层较厚扩散阴影 | **单层极轻接触阴影（alpha 约 0.18 系数），去掉厚重外投影** |
| 玻璃底不透明度（模糊可用/不可用） | 0.80 / 0.94 | **0.70 / 0.88（通透深玻璃，浅色背景友好）** |
| 内高光 / 内 rim | 顶部渐变 + 全周内 rim 描边 | **仅顶部极细内高光（0→18% 高度快速衰减），无内 rim/双接缝边线** |
| 外描边 alpha（主/高光/弱） | 0.44 / 0.52 / 0.34 | **0.34 / 0.40 / 0.26**；外发光 0.028 |
| 暂停态频谱 | 等高细柱（条形码感） | **固定不等高轮廓 [0.22,0.34,0.27,0.44,0.30,0.37,0.23] + 微弱呼吸，低亮度 [0.50,0.70,0.86]** |
| 播放态频谱 | — | 7 柱动态波峰 0.24~1.0、亮度 [0.62,0.94,1.0] |

### 9.7 媒体播放/暂停防抖与展开锁壳

- **事件拦截**：`island_poll_media` 的会话 key 改为 `title|artist`（不含 `playing`）。播放/暂停变化只做本地 `media_playing` 微更新，不再入队 Media 事件，因此不会触发 `start_stage1`、收口动画或卡片重建。
- **状态去抖**：轮询观察到的 `playing` 与本地不一致时，必须连续稳定 `MEDIA_STATE_DEBOUNCE_MS = 1200ms` 才提交；窗口内回弹则丢弃。用户刚点击后的 1.2s 内忽略轮询覆盖（`last_media_toggle_ms`）。
- **跨源合并**：标题/歌手 key 变化需稳定 `MEDIA_KEY_DEBOUNCE_MS = 1200ms` 才提交新会话；在多个源间乒乓切换时不会反复新建/折叠卡片；会话消失时只本地降为暂停，交由既有 TTL 退出。
- **按钮动作**：`TogglePlayPause` 只翻转本地状态与按钮文案/频谱，不调用 `collapse()`；`NextTrack` 同样不再即时收起。两者在展开态调用 `IslandModel::defer_stage1_collapse(now, 1600ms)`，保持外轮廓稳定。
- **平滑退场**：`defer_stage1_collapse` 只把 Stage 1 截止时间推后到 `now + 1600ms`（不重启动画、不增加 revision）；移出自动收起也受同一 1.6s 冷却保护。操作停止且冷却结束后，由既有 Stage 1 超时平滑收口到驻留态，再由驻留 TTL 退出。

### 9.8 v5.4：微表情原语库（数据驱动）

- 新增 `island/face.rs`：`EyeKind`（dot / pill / arc_up / arc_down / slash / ring / spiral / wink_bar / star_spark）、`BrowKind`（none / flat / arch / furrow / slant_in）、`CheekKind`（none / soft_glow / double_dash）、`AccentKind`（none / scan_dot / orbit_ring / pulse_wave / check_tick / warn_pip / pocket_badge / sleep_zzz）。
- `FACE_SPECS` 表定义全部 16 个表情 ID（`idle_scan`、`drowsy_nap`、`peek_edge`、`smug_vibe`、`daydream_drift`、`squint_grip`、`dizzy_overload`、`focus_lock`、`surprised_ping`、`happy_chime`、`listen_capture`、`loading_wait`、`done_tick`、`warning_amber`、`pocket_catch`、`spark_celebrate`）的眼/眉/腮红/微标、`ttl_ms`、`priority`、`allow_during_drag`、`easter_egg`。
- 绘制层 `draw_island_eyes` 只走一套原语逻辑：按 spec 绘制左右眼（含 Ring 描边、Spiral 旋转线、WinkBar 横线、StarSpark 星芒）、眉形折线、腮红柔光/双短杠、微符号（前导点、环绕弧、侧涟漪、勾选、琥珀点、 Pocket 徽标、睡眠 z）；颜色统一走 `clamp_resident_foreground` 亮度钳制。
- 互斥与降级：`resolve_visual_face` 在拖拽/按下时强制 `squint_grip`（最高视觉优先级，屏蔽 dizzy 等）；静默媒体驻留播放映射 `daydream_drift`；关闭“性格彩蛋”时 `peek_edge / smug_vibe / dizzy_overload / pocket_catch / spark_celebrate` 回退 Idle。核心 `EyeExpression` 状态机与三段式生命周期零改动。

**边界自检用例**

- 拖拽/按下：`drag_active` 或 `idle_pressed` 时始终显示 squint_grip（挤眼 + 皱眉），松手回弹原表情；竖向贴边仍只绘制堆叠眼部，不叠加眉/腮红，避免拥挤。
- 全屏/DND：`Sleep` 走 dormant 路径显示 `drowsy_nap`（闭眼横线 + 极淡柔和 z），不抢频谱与描边；媒体暂停防抖在后台仍生效。
- 连击：1s 内连点由既有 Dizzy 冷却锁控制；拖拽期间 `resolve_visual_face` 屏蔽 dizzy；`dizzy_overload` 结束进入冷却，不出现抽搐式切换。
- 高频播放/暂停：连续点击按钮 10 次仅本地切换文案/频谱，展开态保持 `expanded=true` 且 `revision` 不变；停止 1.6s 后 Stage 1 到期平滑收口。

### 9.9 v5.5：频谱柱接入真实音频节拍

- 新增 `island/spectrum.rs`：后台线程 `np-audio-spectrum` 在 `island_start` 启动，使用 WASAPI 共享模式 **loopback**（默认渲染端点 `eRender/eConsole`）抓取系统输出；支持 32-bit float（常见混音格式）与 16-bit PCM，混为单声道。
- DSP：Hann 窗 1024 点 FFT（纯 Rust radix-2，无额外依赖），7 个对数频段 60 Hz ~ 12 kHz（约 60/128/273/581/1238/2637/5620/11975 Hz 边界）；每频段取峰值幅度，-55 dB ~ -8 dB 归一化到 0~1，高频轻微 tilt。
- 节奏手感：线程内快攻慢放（attack 0.62 / release 0.84+0.16），约 125 Hz 更新；静音连续 6 帧后收敛到 0.02 底噪；无音频设备/端点失败时每 1.5s 静默重试并回退到原有程序化律动。
- 渲染：`draw_island_waveform_with_bars` 播放态优先读取 `SpectrumTap::snapshot()` 的 7 频段能量映射到柱高（0.10 + 0.90·energy，最低 6% 高度）；暂停态仍使用低亮度不等高静态轮廓，不读取实时频谱。驻留态与展开态共用同一套实时数据。
- 测试：`island::spectrum` 单测覆盖 FFT 频段边界、静音底噪、1 kHz 正弦落在第 4 频段、低频/高频激励及快攻慢放包络。

### 9.10 v5.6：表情视觉审美收敛（冷青白调 + 张力分组 + 安全框）

**统一调色板**（`expression_accent_rgb`，冷青白为主；琥珀仅告警/惊讶；柔粉仅 Happy 峰值）

| 表情 | RGB | 说明 |
|---|---|---|
| Idle | 0.60, 0.82, 0.98 | 冰蓝双点 |
| Loading | 0.58, 0.76, 0.92 | 低饱和银青 |
| Focus | 0.66, 0.86, 1.00 | 冷青锁定 |
| Happy | 0.95, 0.80, 0.88 | 唯一柔粉（短促峰值） |
| Done | 0.80, 0.93, 1.00 | 冰白确认 |
| Surprised | 1.00, 0.72, 0.34 | 琥珀（短弹 + 300ms 星光） |
| Sleep | 0.50, 0.62, 0.78 | 灰蓝 |
| Listening | 0.62, 0.86, 0.98 | 冷青 |
| Warning | 1.00, 0.74, 0.36 | 琥珀 |
| Peek / Dizzy / Smug / Pocket | 0.70/0.66/0.74/0.68, 0.84/0.78/0.84/0.84, 0.96/0.92/0.95/0.98 | 低饱和青银 |

**EyeMorph 张力分组关键值（旧 → 新）**

| 组 | 表情 | width | height | arch | slant | spacing | y | glow | 其他 |
|---|---|---:|---:|---:|---:|---:|---:|---:|---|
| calm | Idle | 2.05→2.10 | 2.35→2.20 | 0 | 0 | 5.75→6.00 | 0 | 0.72→0.60 | flow 0.10 |
| joy | Happy | 2.85→3.15 | 1.15→0.82 | 2.95→3.35 | 0 | 5.90→6.15 | -0.35 | 1.0→0.95 | 大幅上弯笑眼 |
| focus | Focus | 2.40→2.65 | 1.20→0.92 | 0 | 0.95→1.35 | 5.20→4.55 | 0.05 | 0.82 | flow 1.0，双眉内收 |
| alert | Surprised | 2.20→2.75 | 3.60→4.15 | 0 | 0 | 6.40→6.75 | -0.55 | 1.0 | base sparkle 1.0→0；仅前 300ms 峰值 0.85 |
| sleep | Sleep | 2.20→2.80 | 0.36→0.22 | -0.40→-0.25 | 0 | 5.10 | 0.52 | 0.12→0.08 | alpha 0.30，无高光 |
| focus | Listening | 2.35→2.20 | 2.05→1.95 | 0.15 | 0.65 | 5.05 | -0.10 | 0.85 | gaze 0.95 |
| focus | Loading | 2.55→2.45 | 1.65→1.55 | 0.25 | 0.50 | 5.45→5.15 | 0.08 | 0.78 | — |
| joy | Done | — | 0.95 | 2.90 | 0 | 5.95 | -0.22 | 0.95 | base sparkle 0 |
| alert | Warning | — | 0.72 | 0.20 | 0.55 | 5.35 | 0.18 | 0.80 | height < Idle/2，半眯琥珀 |
| egg | Dizzy | 2.05 | 2.05 | 0.55 | 0.50 | 5.35 | — | 0.78 | 单层微旋（gaze 0.70·sin 5.5s / y 0.45·cos 4.2s），移除 OrbitRing |
| egg | Peek/Smug/Pocket | 2.05/2.50/2.35 | 2.45/1.15/1.85 | 0.35/1.05/0.45 | — | 6.15/6.00/4.15 | — | 0.85/0.74/0.84 | Pocket 间距 4.15 内收 |

**FaceSpec 精简**：DrowsyNap / SmugVibe / DaydreamDrift / DizzyOverload / PocketCatch / SparkCelebrate 腮红全部 `None`（`DoubleDash` 不再绘制）；HappyChime / DoneTick 移除冗余 CheckTick 微标，仅保留极弱暖边光；驻留态只允许 `ScanDot | WarnPip | PocketBadge` 三类极小结构锚点，`OrbitRing / SleepZzz / PulseWave / CheckTick` 仅在展开态出现。

**渲染细节**
- 展开态眼缩放 `eye_scale = 1.0 - 0.06 * expanded_mix`（不再额外放大），与标题基线对齐；驻留态保持 1.0。
- `draw_island_eyes` 局部安全框：`safe_x = (compact ? 11.0 : 46.0) * scale`、`safe_y = (compact ? 9.0 : 15.0) * scale`；所有微标与星光坐标经 `clamp_point` 钳制，杜绝触边/裁切圆角。
- Ring 统一线宽 `(1.25*scale).max(1.0)` 圆帽；Spiral 圈数降到 0.90、低速 0.0016、alpha 0.62；腮红仅在展开态 `HappyChime/DoneTick` 且 `alpha > 0.70` 时以 0.09 不透明度绘制。
- **自检**：浅色插画背景 IdleScan/DaydreamDrift 无眉/腮红/外环噪音，仅眼部 + 呼吸；深色背景 WarningAmber/FocusLock 琥珀与冷青对比清晰；关闭性格彩蛋后 Peek/Dizzy/Smug/Pocket 回退 IdleScan，SquintGrip 拖拽结构优先级不受开关影响。

### 9.11 v5.7：交互表情时序、驻留（Dwell）与退场衔接

**常量（`expression.rs`）**

| 常量 | 值 | 用途 |
|---|---:|---|
| `EXPRESSION_CLICK_MIN_HOLD_MS` | 1300 | 点击 Idle 问候 HappyChime 最短保持（≥1.1s） |
| `EXPRESSION_ACTION_HOLD_MS` | 1200 | 动作按钮反馈叠加层最短保持（已复制 / 下一首） |
| `EXPRESSION_RIGHT_CLICK_GLOW_MS` | 600 | 驻留态右键清除确认微光 |
| `EXPRESSION_DIZZY_HOLD_MS` | 900 | 连击过载 Dizzy 最短保持后平滑退出 |
| `EXPRESSION_SQUINT_RELEASE_BUFFER_MS` | 350 | 按下/拖拽松手后 SquintGrip 缓冲 |
| `EXPRESSION_HOVER_ENTER_MS` | 80 | Hover 进入去抖 |
| `IDLE_DAYDREAM_AFTER_MS` / `IDLE_DROWSY_AFTER_MS` | 15000 / 60000 | 待机 15s 漂移 / 60s 困倦降档 |

**Overlay 与 Base 解耦（防一帧消失）**
- `trigger_overlay`：Happy 强制下限 1300ms、Dizzy 900ms；同表情未过期或在 1s 窗口内只把 `expires_at_ms = max(existing, now + dwell)` 续期，**不重置 `started_at_ms`**；不同表情且旧叠加层未过期时，同/低优先级直接忽略，只有更高优先级（如 Surprised P0）可抢占。
- `sync`：先按 `now_ms >= expires_at_ms` 判定过期（唯一清除路径），再计算 base；base 的 `transient_consumed` 翻转不会清除/覆盖未过期叠加层，且 `effective_new` 在叠加层活跃时只认叠加层自身起始帧，避免重启动画。
- 统一时钟：`trigger_overlay` / `sync` / `eye_target` / `blink_at` / `island_signature` 均使用同一 `IslandHost::now_ms()`（tick 传入 `now`）。
- `island_signature` 新增 `overlay`（`expression_overlay(now)`）与 `idle_standby` 字段，叠加层启停/待机降档必触发重绘，不会漏帧或多余重启。

**交互片段**
- Hover（`island_poll_pointer`）：进入时记录 `hover_enter_ms`，`hover_greeting_ready()` 连续 80ms 才 `set_idle_hover(true)`；离开立即 `set_idle_hover(false)`、`hover_enter_ms = 0`，模型弹簧平滑回到当前基础表情。模型 `update` 中 Idle 悬停眼高 ×`1.08`（`1 + 0.08·hover`），前导点来自 IdleScan `ScanDot`；不强制展开大卡片（`hover_expand` 不再阻断问候，仅保留既有设置语义）。
- Click（`WM_LBUTTONUP` → `model.trigger_idle_click(now)`）：眨眼 + `note_trigger`（1s 内 4 次触发 Dizzy 900ms + 输入节流）+ `trigger_click_overlay`（Happy 1300ms 叠加层）。叠加层持续期间 `update/sync` 不会清空；连点只续期 `expires_at_ms`；不拖动才会触发 Dizzy，拖拽中由 SquintGrip 屏蔽。
- 动作按钮（`island_perform_action`）：Copy 不再入队 Status 事件，改为叠加 DoneTick ≥1300ms（"已复制"反馈不重建壳体）；NextTrack 叠加 Happy ≥1500ms；展开态由既有 `defer_stage1_collapse` 保持不抖动。
- 拖拽/按压：`IslandModel::squint_locked(now, dragging_or_pressed)` 在拖拽中锁定 SquintGrip，`end_drag` / 点击松手写入 `squint_until_ms = now + 350`，松手 350ms 后才恢复常规表情。
- 右键驻留态：`dismiss_current` 清除会话并叠加 Done 600ms 轻确认光。
- 待机降档：`idle_stage_for(now - last_interaction_ms)` → `0..15s Active(IdleScan)`、`15..60s Drift(DaydreamDrift，媒体播放时保留)`、`>=60s Drowsy(DrowsyNap，眼亮 ×0.78，无持续高光)`；`last_interaction_ms` 在 tick 初始化，Hover/点击/拖拽/按键交互时刷新；DND/全屏仍走 `Sleep` 休眠路径。

**4 条自检用例**
1. 待机 60s 降档：`face::tests::standby_downgrades_active_drift_drowsy_at_15s_and_60s`（14.999s Active → 15s Drift → 59.999s Drift → 60s Drowsy）。
2. Hover 进出不抖动：`expression::tests::hover_greeting_is_debounced_80ms_and_releases_immediately`（79ms 不触发、80ms 触发、离开立即释放，弹簧平滑）。
3. 单次点击保持 ≥1.1s：`expression::tests::click_greeting_holds_at_least_1_1s_through_sync_and_event_refresh` + `model::tests::idle_click_greeting_never_flashes_for_one_frame`（1000..2100ms 逐帧 update 均为 Happy，事件刷新注入不清除）。
4. 1s 内连点 3 次续命不闪退：`expression::tests::three_clicks_within_one_second_renew_without_restarting` + model 同逻辑断言（`started_at_ms` 保持首次，`expires_at_ms` 递增到第 3 次 +1300ms）。
