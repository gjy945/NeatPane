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

灵动岛只承担“顶部居中的轻量瞬态浮窗 + 眼部表情”职责：不接管原生任务栏、不生成整条替代型顶栏、不做桌宠。常态尺寸相对 v1（主胶囊 60×20）**宽度 +26.7%、高度 +20%**，眼部绝对尺寸与占比同步放大，描边收细到 `0.95 + 0.28·flow` DIP，外发光收柔到 2 层、主透明度 `0.10`。

### 2.1 各状态目标尺寸（DIP）

| 状态 | 主舱宽 | 主舱高 | 圆角 | 舱间距 | 右舱宽 | 内边距 X/Y | 眼部缩放 | 说明 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `Idle` 常态 | 76 | 24 | 12 | 0 | 0 | 0 / 0 | 1.00 | 放大的圆润胶囊，明显双圆点待机眼；`alpha = 0.94`，`content_alpha = 0`（眼部独立绘制、不乘 `content_alpha`） |
| `Compact` 紧凑单舱 | 164–320（自适应，且 ≤ 安全宽度） | 40 | 20 | 0 | 0 | 16 / 9 | 1.00 | `wanted = 60 + title_w + (10 + detail_w)`；`clamp(164, min(320, max_width))`。眼 + 标题/详情 |
| `Split` 紧凑双舱 | ≥ 180（≤ `max_width - gap - second`） | 48 | 24 | 10 | Media 104 / Progress 108 / Alert 96 / TaskComplete 96 / 其他 92（≤ `max(72, 0.36·max_width)`） | 16 / 9 | 1.00 | 左舱眼 + 文本，右舱波形/进度/图标，永不空舱 |
| `Expanded-Single` 单舱展开 | 376（≤ `max_width`） | 60 | 30 | 0 | 0 | 18 / 10 | 1.10 | 短提示/状态反馈（Clipboard / Screenshot / Status）：横向弹簧伸展 + 轻微纵向回弹；单行文本 + 右侧 `62×28` 按钮（间距 6、右距 16，垂直居中） |
| `Expanded-Dual` 双舱展开（对齐 06 形态） | `total - 10 - second`（≥ 96，`total = min(380, max_width)`） | 92 | 26 | 10 | `min(124, max(72, 0.36·total), max(64, total - gap - 96))` | 16 / 12 | 1.10 | 保留舱间距；左舱眼 + 标题/详情 + 底部动作按钮（高 26、底距 12、左右距 16、间距 8），右舱按事件补齐：Media=波形 + 播放中/已暂停，Progress=百分比 + “任务进度” + 液态进度条，Alert=告警图标 + “系统告警”，TaskComplete=完成图标 + “任务完成”，Hotkey=键盘图标 + 快捷键徽章（`detail` 或“快捷键”） |

- **事件到展开形态的映射**：`Media` / `Progress` / `Alert` / `TaskComplete` 使用 Split，展开后为 `Expanded-Dual`；`Hotkey` 胶囊态为 Compact（`uses_split = false`），展开后为 `Expanded-Dual` 以便把快捷键徽标放进专用右舱；`Clipboard` / `Screenshot` / `Status` 展开后为 `Expanded-Single`。
- **右舱禁止留空**：`Expanded-Dual` 的 `match event.kind` 含兜底分支（绘制 `event.kind.glyph()`），任何事件展开都不会出现空白右舱。
- **眼部占比**：Idle 眼对总宽 `2·(spacing + width) = 15.6 DIP`，占 76 DIP 的 **20.5%**（v1 为 12.0/60 = 20.0%）；眼对总高 `2·height = 4.7 DIP`，占 24 DIP 的 **19.6%**（v1 为 3.7/20 = 18.5%）。展开态在共享弹簧之上再乘 `eye_scale = 1 + 0.10·expanded_mix`。

### 2.2 DPI 缩放公式与上下限

- **缩放因子**：`scale = max(dpi, 96) / 96`，其中 `dpi` 为目标显示器 `GetDpiForMonitor(MDT_EFFECTIVE_DPI)`（失败回退 96；窗口创建后若 `GetDpiForWindow` 不同则以其为准）。**DPI 下限钳制为 96**，即低于 100% 的逻辑 DPI 不再缩小，避免小屏/低 DPI 下眼睛退化；`scale ≥ 1.0`。
- **DIP → 物理像素**：`px = round(dip × scale)`（GDI 路径用 `MulDiv(dip, max(dpi, 96), 96)`），所有绘制值 `px ≥ 1`；圆角、描边宽度、外发光扩散（1.4 / 2.9 DIP，线宽 3.6 / 1.6 DIP）、眼部路径、`tnum` 字号、按钮与命中矩形统一走同一 `scale`。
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
| 2 | 青蓝渐变描边 | `draw_island_shell` 第 2 层 | 5 段渐变 `#33CCFF → #BDF7FF → #4280FF → #4CE0FF` 循环，线宽 `(0.95 + 0.28·flow)·max(scale, 0.75)` DIP，比 v1 更细；低功耗固定静态方向 |
| 3 | 斜向高光 | `draw_island_shell` 第 3 层 | 6 段线性渐变斜向反光，正常 alpha 0.072、低功耗 0.035 |
| — | 触发边缘回波（瞬态） | `draw_island_content` | 560ms `(1-t)²` 衰减，低功耗/关闭 `edgeEcho` 时跳过 |
| 4 | 内容文本/按钮/波形/进度 | `draw_island_capsule` / `draw_island_expanded` | 文本不覆盖眼部槽位；展开态用 `expanded_mix` 在胶囊内容与展开内容之间交叉淡入淡出 |
| 5 | **眼部表情层（顶层实体）** | `draw_island_eyes` | 在文本/按钮之后绘制；`alpha = springs.alpha × springs.eye_alpha`，**绝不乘 `content_alpha`**；初始 `eye_alpha = 1.0`（Sleep 为 0.34）非零；详见 3.3 |
| 6 | 外缘柔光 | `draw_island_outer_glow` | 最后绘制但只画在壳体轮廓**外侧**（扩散 1.4 / 2.9 DIP，线宽 3.6 / 1.6 DIP，主 alpha 0.10 / 0.05），不覆盖眼部填充；低功耗/无模糊跳过 |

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
| 眨眼 | 仅 `Idle` 调用 `blink_at()`；`Happy / Focus / Surprised` 恒为 `blink = 0` | 保证情绪表情全程可见 |
| 睁开度下限 | `open = clamp(1 - blink·0.55, 0.45, 1.0)`，半高下限 `0.32·scale` | Idle 眨眼也不会把眼压没 |
| 眼部不透明度 | `eye_alpha = springs.alpha · springs.eye_alpha`（不乘 `content_alpha`）；Idle/Happy/Focus/Surprised `eye_alpha = 1.0`，Sleep 0.34 | 首帧即非零 alpha，展开/胶囊切换期间眼睛不被内容淡入淡出吃掉 |
| 遮罩/裁剪/混合 | 不使用 `PushLayer` 蒙版、几何裁剪、`ID2D1BitmapMaskBrush` 或特殊混合模式；正常 `FillGeometry` 源覆盖（premultiplied surface），仅目标空白处预先 `Clear(alpha=0)` | Happy / Media-Happy / Focus / Surprised 不会被裁剪清零 |
| 眼部路径 | 参数化闭合三次 Bézier `build_eye_path()` + 8 顶点四角星 `build_sparkle_path()`；每帧按弹簧参数重建 | 任意两态连续形状插值 |

### 3.4 眼部矢量参数（DIP，乘 DPI 与 `eye_scale`）

所有表情共用同一个闭合路径生成器 `build_eye_path()`：每只眼由左右端点 `L/R` 与上下两条三次 Bézier 曲线围成；星芒由 `build_sparkle_path()` 生成。路径每帧按弹簧后的参数重建。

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
| 悬停展开 / 离开回缩延迟 | 240ms / 180ms | 悬停展开；离开/超时回缩 |
| 展开超时 | 6000ms | 点击固定展开也受超时、失焦、外部点击约束 |
| 最大宽度 / 安全边距 | 380 DIP（可配 240–380）/ 左右各 24 DIP | `island_allowed_width_dip` + `clamp_width_for_work_area` 按工作区再钳制 |

## 4. 渲染/合成、降级、命中与全屏避让

- **窗口**：`NeatPaneIsland`，`WS_POPUP`，扩展样式 `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST`；`WM_MOUSEACTIVATE` 返回 `MA_NOACTIVATE`，任何点击都不激活窗口、不抢占前台焦点。
- **合成**：固定尺寸宿主窗口（宽度 `clamp(allowed + 48, 240, 440)` DIP、高度 160 DIP，随 DPI 缩放，不逐帧改 HWND 尺寸）；`IDCompositionDesktopDevice` 创建 premultiplied DComp surface/visual；Direct2D 以物理像素为单位、透明清屏后按第 3.1 节固定图层栈绘制。
- **背景模糊**：非降级且非 Idle/免打扰时调用 `DesktopBackdropCompositor`（WinComp `CompositionBackdropBrush` + Gaussian blur，模糊半径 `clamp(blur·scale, 8, 48)` 像素），面板矩形与圆角同步主/右舱；Idle、免打扰、低功耗时隐藏 backdrop helper，避免小窗口形成拖动死区或透出桌面文字。
- **流体细节**：媒体频谱 7 根柱随播放相位起伏并叠加 1900ms 流光；进度液态条由弹簧 `progress` 驱动，前缘高光 + 脉冲；百分比等数字启用 OpenType `tnum` 等宽数字。
- **低功耗 / 无模糊 / 静态边框降级**：
  - 触发条件：设置 `lowPowerMode`，或 `DesktopBackdropCompositor` 不可用（`!backdrop_available`）。
  - 表现为壳体底 alpha 提升到 0.96 保证可读；隐藏真实模糊面板；描边改为静态斜向青蓝渐变（不再按 2600/6800ms 旋转）；跳过外缘柔光（第 6 层）；跳过触发回波；斜向高光降到 0.035；动画间隔 33ms（≈30fps）；低功耗下关闭悬停自动展开；眼部 Morph、Idle 呼吸/眨眼与命中/穿透行为保持不变。
- **局部命中 / 点击穿透**：
  - `SetWindowRgn` 把宿主窗口裁剪为当前可见岛体（主舱 + 分体/右舱，圆角半径 + 3 DIP）的 GDI Region，仅外扩 **3 DIP** 作为最小容错；Region 之外系统级命中不存在，顶部空白/阴影区可正常点击、拖动下方窗口标题栏。
  - 岛体内部 `WM_NCHITTEST` 返回 `HTCLIENT`（`point_hits_island` 精确检查主/右舱矩形），点击拖动不穿透；`WM_MOUSEACTIVATE` 返回 `MA_NOACTIVATE`。
  - 状态切换/展开/回缩时 `island_sync_input_region` 仅在可见矩形变化时重建 Region；命中测试纯函数 `point_hits_island` + `client_island_rects` 覆盖 96/144 DPI、双舱、右舱、Idle 本体可交互与岛体外穿透。
- **输入**：左键单击胶囊展开/收起；展开后点击按钮执行（媒体走 SMTC `TryTogglePlayPauseAsync` / `TrySkipNextAsync`，打开目录走 `ShellExecuteW`，复制走 `CF_UNICODETEXT`）；右键切换展开；轮询外部左键与前景窗口变化自动收起；动作按钮命中矩形按形态区分（`expanded_action_rects_for`：Dual 底部行 / Single 右侧行）。
- **免打扰与静默**：`mute = true` 时清空当前与队列事件、停止投递新提示（轮询仍推进基线，避免解除后补弹旧事件），只保留低亮度 `Sleep` 微光；关闭后恢复 `Idle`。
- **全屏 / 独占避让**：每 500ms 检查前台窗口是否覆盖目标显示器（排除最大化窗口、桌面/任务栏类、自身进程，以及 Remote Desktop 容器 `TscShellContainerClass`，避免远程会话误判）；命中时清空事件与队列、表达式进入 `Sleep`（dormant），窗口 `HWND_NOTOPMOST` + `SW_HIDE`、隐藏 backdrop、停止新事件入队与剪贴板/截图/媒体键轮询；退出全屏后恢复 `HWND_TOPMOST`、`ShowWindow(SW_SHOWNOACTIVATE)`、重新锚定并从 `Idle` 呼吸眼恢复。
- **多屏与 DPI**：`monitor` 策略支持 `primary` / `activeWindow`（默认）/ `cursor`，每 500ms 重新解析目标显示器并按工作区重新居中；显示器、work area、DPI 或缩放变化时重建 surface、文本格式与 Region；同屏不移动跨屏，锚点始终为工作区顶部居中（支持顶部任务栏自动下移与负坐标副屏）。
- **测试覆盖**：`cargo test -p np-app --lib` 共 **500** 项通过，其中灵动岛测试覆盖事件状态机、优先级抢占、同级合并、瞬态驻留回落、表情映射、高频节流防闪烁、Sleep/唤醒、Idle/Happy/Focus/Surprised/Sleep Morph 与眼部占比、Idle 眨眼下限与非 Idle 不遮罩、弹簧过冲/收敛、Idle/Single/Dual 布局与安全宽度钳制、命中穿透与点击区域、高 DPI 居中、动作按钮布局、剪贴板预览、负坐标副屏窗口矩形、免打扰配置与旧配置迁移。

## 5. 眼部/图层排障清单与自测用例

### 5.1 眼部不可见 / 被裁切 / 状态错误排障

| 排查项 | 检查点 | 正确表现 / 修复方向 |
| --- | --- | --- |
| **Z 序** | 是否在 `draw_island_capsule` / `draw_island_expanded` 文本与按钮之后调用 `draw_island_eyes`；外发光是否只画在轮廓外侧 | 眼部位于壳体内部最高实体 Z 序；外发光扩散仅 1.4 / 2.9 DIP，不覆盖眼睛填充 |
| **遮罩/裁剪** | 是否对眼部使用 `PushLayer` 蒙版、`CreateLayer`、`ID2D1Geometry::Combine` 裁剪或按状态切换的闭眼遮罩；`blink_at()` 是否仅对 Idle 调用 | Happy / Media-Happy / Focus / Surprised `blink = 0`、`open = 1.0`；Idle 眨眼下限 `open ≥ 0.45`、`half_h ≥ 0.32·scale`；无任何裁剪层 |
| **Alpha 乘积** | 眼部 alpha 是否误乘了 `content_alpha`；初始 `eye_alpha` 是否为 0；Sleep 是否为 0 | 应为 `springs.alpha × springs.eye_alpha`；Idle/Happy/Focus/Surprised 的 `eye_alpha = 1.0`，Sleep = 0.34；`content_alpha = 0` 的 Idle 仍要画出眼睛 |
| **混合模式/表面** | surface 是否为 `DXGI_ALPHA_MODE_PREMULTIPLIED`；是否误用加色/擦除混合；`Clear` 是否只在每帧清成全透明 | 正常源覆盖 `FillGeometry`；颜色用预乘兼容的普通 alpha 笔刷；`glow_color` 与 `bright` 分离绘制，不依赖特殊混合 |
| **路径退化** | `eye_width` / `eye_height` 是否被弹簧或 clamp 压到 0；DPI 是否 < 96 导致缩小；`size_scale` 是否在展开时生效 | `width ≥ 0.08`、`height ≥ 0.04`、`half_h ≥ 0.32·scale`；`scale = max(dpi, 96)/96`；展开 `eye_scale = 1 + 0.10·expanded_mix` |
| **状态机卡死** | 休眠标志是否残留；`transient_consumed` 是否阻止新事件；切换节流是否误挡更高优先级；事件身份是否未更新导致新事件被当成旧事件 | 清空事件复位身份；新事件 140ms / 高优先级 60ms 后切换；Sleep 唤醒立即；mute/全屏退出后 `dormant = false` 且 `sync` 回到 Idle 或存活事件表情 |
| **命中穿透** | Region 是否覆盖 Idle 76×24 本体；`point_hits_island` 是否使用主/右舱实际矩形；Region 是否只在可见岛体 + 3 DIP 内 | 岛体返回 `HTCLIENT` 不穿透；Region 外 `HTTRANSPARENT` 穿透到下层窗口；双舱时 `CombineRgn(RGN_OR)` 同时覆盖左右舱且不填满舱间距（间距处可穿透） |
| **全屏误判/漏判** | 是否把最大化窗口、桌面/任务栏、自身进程或 `TscShellContainerClass` 误判为全屏；全屏退出后 `fullscreen_hidden` 是否复位并使窗口重新 `ShowWindow(SW_SHOWNOACTIVATE)` + TopMost | 远程桌面容器不触发误隐藏；真正全屏 ≤ 0.5s 隐藏且清空事件/队列；退出全屏恢复锚定与 Idle 眼；全屏期间不残留 backdrop 或事件 |
| **低功耗降级** | 是否仍尝试外发光、旋转描边或回波；底部玻璃是否半透明到露出桌面文字 | 低功耗/无模糊时底 alpha 0.96、静态渐变描边、跳过外发光与回波、33ms 刷新；眼色与形态 Morph 正常 |

### 5.2 多显示器 / 高 DPI 自测用例

| 编号 | 场景 | 步骤 | 期望 |
| --- | --- | --- | --- |
| MM-1 | 主副屏左右拼接（副屏负坐标/右侧） | 在副屏激活窗口（策略 `activeWindow`），分别触发 Idle/Compact/Split/Expanded-Single/Expanded-Dual | ≤0.5s 重新锚定到副屏工作区顶部居中；无跨屏残影；右舱与按钮完整；Region 与岛体一致 |
| MM-2 | 策略切换 `primary` / `activeWindow` / `cursor` | 设置页逐一切换后把鼠标/前台窗口移到另一屏 | 岛在 1 个轮询周期（≤0.5s）内移动到策略目标屏顶部居中 |
| MM-3 | 顶部任务栏 / 自动隐藏任务栏 | 把 Windows 任务栏停靠到顶部，再切回底部 | 岛基于 `rcWork` 自动下移，不遮挡顶部任务栏；不改任务栏自动隐藏设置与工作区高度 |
| DPI-1 | 100% / 125% / 150% / 200% 单屏 | 在各缩放下依次查看所有状态与 5 种表情 | 壳体、描边（随 scale 变细但清晰）、眼部路径、星芒、`tnum` 数字与按钮均锐利居中；Idle 眼对宽 ≥20.5% 胶囊宽；无 1px 错位 |
| DPI-2 | 混合 DPI 双屏（如主屏 100% + 副屏 150%，或反向） | 把活动窗口在两屏间来回拖动，并点击展开按钮 | 跨屏后 ≤0.5s 重建 surface/文本格式/Region；按钮命中矩形随 DPI 正确缩放；眼睛与胶囊比例一致 |
| DPI-3 | 运行时修改缩放或分辨率 | 在 Windows 设置中把当前屏从 100% 改到 150%，再改回 | 不崩溃；surface 尺寸与 DirectWrite 格式重建；岛重新居中且不发生一次性的拉伸/模糊帧 |
| DPI-4 | 低逻辑 DPI（<96，如 75%） | 强制/模拟 `dpi = 72` | `scale` 下限钳制为 1.0，尺寸与眼占比不缩小；文字与眼部仍清晰 |
| MM-4 | 全屏游戏/视频在另一屏 | 主屏显示岛，副屏全屏播放视频（`activeWindow` 聚焦副屏） | 目标屏被全屏覆盖时隐藏并清空事件，退出后恢复；不因最大化浏览器/远程桌面误隐藏 |
| MM-5 | 展开态跨屏 / 失焦收起 | 展开 Dual 卡片后把前台窗口切到另一屏或点击外部 | 6000ms 超时/失焦/外部点击任一路径均回缩，Region 同步收缩，不留下可点击的旧胶囊区域 |

## 6. 逐项验收清单

### 视觉、尺寸与动效

- [ ] Idle 为放大的圆润胶囊（76×24 DIP、圆角 12、alpha 0.94），双圆点眼清晰可见，呼吸、自然眨眼（≥45% 睁开）与视线微偏正常。
- [ ] 相比 v1，常态宽 +26.7%、高 +20%，眼部绝对尺寸与占比提升（眼对宽 20.5%、高 19.6%）；描边更细、外发光更柔。
- [ ] 固定图层顺序为：壳体玻璃底 → 青蓝渐变描边 → 斜向高光 →（文本/控件）→ 眼部表情层 → 外缘柔光；眼部内部最高 Z 序、初始 alpha 非零。
- [ ] Happy / Media-Happy / Focus / Surprised 全程无裁切、无蒙版清零、无切换闭眼帧；Idle 眨眼也不归零。
- [ ] Compact / Split / Expanded-Single / Expanded-Dual 之间的宽高、圆角、间距、内边距、内容交叉淡入与眼部槽位均连续弹簧过渡，无硬跳。
- [ ] Expanded-Single 为单舱横向延展 + 轻微纵向回弹，右侧动作按钮可点击；Expanded-Dual 保留 10 DIP 舱间距，右舱始终有波形/进度/告警/完成图标/快捷键徽章，绝不空白。
- [ ] 媒体频谱随节奏起伏并带流光；进度液态条平滑推进，百分比数字不横向抖动（`tnum`）；触发回波 560ms 内衰减完毕。

### 不抢焦点与命中

- [ ] 悬停、左键/右键点击胶囊与动作按钮时，当前前台应用焦点不变（Alt-Tab 目标不变）。
- [ ] 岛体（含 Idle 微胶囊与 Dual 右舱）自身可命中不穿透；岛体 3 DIP 之外与双舱间距处完全穿透，可正常点击/拖动下方窗口与标题栏。
- [ ] 展开卡在点击外部、切到其他应用窗口或 6s 超时后自动回缩；回缩后 Region 同步收缩。

### 队列、免打扰与全屏

- [ ] 低优先级提示期间触发高优先级任务完成/系统告警会立即抢占；旧提示不会在高优先级之后重复弹出。
- [ ] 连续复制/媒体更新/进度刷新不会逐帧闪烁或硬切；同 `source_key` 合并为一条。
- [ ] 开启「免打扰（收拢为低亮度微光）」后清空队列并只保留 Sleep 闭眼微光（alpha 0.34 > 0），关闭后恢复 Idle 且不补弹旧事件。
- [ ] 全屏/独占窗口覆盖目标屏时 ≤0.5s 隐藏且清空事件/队列/backdrop、零残留；退出后恢复 TopMost 与 Idle 眼；远程桌面容器 `TscShellContainerClass` 不误判。

### 原生任务栏与降级

- [ ] 启动/禁用/重启 NeatPane 后 Windows 原生任务栏位置、自动隐藏、工作区高度均未被修改。
- [ ] 开启低功耗或 backdrop 不可用/无模糊时：底 alpha 0.96、静态渐变描边、无外缘柔光/回波、33ms 刷新；眼部 Morph、命中穿透、全屏避让保持正常。
- [ ] 浅色/深色壁纸与系统主题切换后，冷色玻璃、青蓝描边与文字对比度保持可读，无白底拼贴块。
- [ ] 设置页「顶部灵动岛（Dynamic Island）」卡片各开关（含免打扰、低功耗、主题/屏幕/最大宽度）热重载生效，托盘菜单可启停灵动岛。
