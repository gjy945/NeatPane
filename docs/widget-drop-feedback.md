# 拖入亮灯归位（Drop-to-Settle & Target Glow）

面向桌面列表类组件的一组克制、跟手的拖拽反馈。命中测试与落点解析仍由
`core::drag_target_resolver` 与各组件 `Container::hit_test_drag` 决定，本机制只
响应已解析出的候选集合与当前目标，不改变任何投放规则或布局。

当前接入的组件（共用 `WidgetContainer::draw_chrome`）：

- `Collection`
- `CollectionGroup`
- `FileGroup`
- `FileCategories`
- `FolderMapping`

`Guide` 的契约拒绝拖入，`LuaScript` 不是 `Container`，因此两者不参与候选亮灯。
Dock 与集合弹窗属于独立交互面，继续使用各自的投放提示；弹窗内的文件夹映射不会
在宿主桌面组件上误触发归位动画。

## 1. 交互状态与参数

### 状态机

| 阶段 | 触发 | 视觉 |
| --- | --- | --- |
| Idle | 无内部/外部拖拽 | 组件保持原样，无额外描边或缩放 |
| Candidate | 拖拽传输激活，且 `DragTargetResolver::accepts_*` 判定该组件可接收 | 1.5px accent 描边，alpha 0.42；不改变尺寸、布局或内容透明度 |
| Target | 会话解析到该组件且 `target_region` 不是 `None` / `Blocked` | 2px accent 描边 alpha 0.86（120ms ease-out 渐入）；组件内 6–10% 低饱和 tint；原有槽位指示线/占位槽继续由 `draw_drop_preview` 绘制 |
| Settle | 目标组件投放执行成功（含外部文件、壳层文件操作完成） | 210ms 确认光晕向内收拢；180ms 闭式弹簧（ω=30、ζ=0.78）将新条目图标从落点滑向目标槽，同组件重复投放保速重定向；320ms `+N` 数量变更徽标淡入淡出；多条目投放最多 2 个拖尾伴随图标（8/4、6/-4 DIP） |
| Cancel / Leave | 拖出目标、拖到空白、OLE Leave/取消、投放失败 | 目标 100ms 淡出回候选态；拖拽结束后所有候选描边立即消失，调度器最终按受影响区域重绘清除，无残留边框或脏区 |

### 视觉参数

| 参数 | 值 |
| --- | --- |
| 候选描边宽度 / alpha | `1.5px` / `0.42` |
| 其他组件成为目标时，候选描边 alpha | `0.28` |
| 目标描边宽度 / alpha | `2.0px` / `0.86 × hover_influence`；影响系数按到目标中心 150 DIP 的 smoothstep 距离连续渐入 |
| 目标 tint alpha（浅色 / 深色） | `0.075` / `0.10`（上限 0.12） |
| Accent RGB（浅色 / 深色） | `(0.20, 0.47, 0.96)` / `(0.47, 0.68, 1.0)` |
| 目标渐入 / 淡出 | `120ms` / `100ms`，ease-out cubic |
| 落点图标滑行 | `180ms` 闭式欠阻尼弹簧（`SETTLE_OMEGA=30`、`SETTLE_ZETA=0.78`），可保速重定向；尺寸 36cu（24–64px），末段 36% 淡出；最多 2 个伴随图标偏移 `(8,4)/(6,-4)` DIP |
| 确认光晕收拢 | `210ms`，smoothstep 淡出；内环从 3cu 内缩至 0，alpha 0.32 |
| 数量徽标 | `320ms`；0–18% 淡入，18–62% 保持，62–100% 淡出；scale 0.92→1.0 |
| 紧凑组件接收区 | `grid_span <= 1x1` 时内层接收垫从 4cu 向外展开到 1cu，随目标强度渐显 |

统一约束：

- 不改变组件 geometry 或布局，不触发候选阶段缩放/抖动。
- 高 DPI 与多显示器沿用现有客户端像素坐标、`cell_scale` / `scale_widget_cu`；
  落点、槽位矩形和组件 frame 始终处于同一坐标空间。
- 所有反馈限制在受影响组件 bounds（加 2–8px overdraw）与落点—槽位包围盒内，
  动画帧通过 `UiAnimationScheduler` 按组件 id 做局部 `InvalidateRect`。

## 2. 命中测试、状态同步与数据结构

### 命中测试层与视觉层分离

1. 原有拖拽流程不变：`refresh_drag_target_at` / OLE Enter/Over 使用
   `DragTargetResolver::resolve_internal|resolve_external` 与
   `Container::hit_test_drag` 得到 `target_container`、`target_slot`、
   `target_region`。
2. 每帧静态绘制开始时调用
   `DesktopApp::sync_widget_drop_feedback_target()`，把当前拖拽目标的稳定
   `widget.id` 写入 `WidgetDropFeedbackState`。目标变化时为旧目标启动淡出轨道、
   为新目标启动渐入轨道；快速划过多个目标时每个旧目标各自衰减，不共用一个布尔值。
3. `WidgetContainer::draw_chrome` 通过 `WidgetApp::widget_drop_visual(data_ptr)`
   读取该组件的只读 `WidgetDropVisual`（候选、是否被压暗、目标强度、归位光晕），
   然后按层绘制：面板背景 → 目标 tint/紧凑接收垫 → 内容与底栏 → 描边与确认内环。
4. 候选判定直接复用拖拽契约的 `accepts_internal` / `accepts_external`，与真实
   投放目标判定同源，不维护第二套"可接收"规则。
5. 投放执行成功后在 `finish_drop_pipeline` 里消费落点前捕获的
   `WidgetDropSettleSeed`，启动光晕/图标/徽标轨道；外部拖拽与异步壳层文件操作
   在完成回调中才启动，避免文件尚未落地就播放图标归位。

### 关键数据结构

`widgets/widget_drop_feedback.rs`：

- `WidgetDropVisual`：传给 `draw_chrome` 的渲染视图。
- `WidgetDropFeedbackState`：以稳定 widget id 为键的悬停轨道与归位动画集合；
  负责 `set_target`、`start_settle`、按时间采样、动画结束清理与脏区查询。
- `WidgetDropSettleSeed` / `WidgetSettleFrame` / `WidgetSettleSnapshot`：
  落点、目标槽/主体矩形、图标句柄、数量增量与各阶段进度。
- 纯函数 `ease_out_cubic` / `smoothstep` 与统一时间常量；滑行/邻近影响/伴随偏移来自 `island/motion.rs`（闭式弹簧、`hover_influence_smoothstep`、`drag_companion_offsets`）。
- `set_reduced_motion(true)`（系统关闭动画）时滑行与悬停轨道立即落位、跳过过渡，仅保留确认光晕/徽标静态状态。

浮动 Lua 面板的定位另由 `widgets/snap_geometry.rs::SnapResolver` 做 8 种边关系吸附：8 DIP 间距、8 DIP 吸附半径、12 px 脱离滞回，视口保持工作区内缩 12 DIP，面板打开/关闭时清空粘滞状态。

`app/app_widget_drop_feedback.rs`：

- 目标同步、候选/目标视觉合成、落点种子捕获、完成回调启动归位。
- `ensure_widget_drop_feedback_animation_frame()` 接入统一 UI 动画调度器；
  每帧只失效相关组件 frame 与落点/槽位包围盒，最后一帧再清一次后退出。
- `draw_widget_drop_settle_overlays()` 在动态叠加层绘制滑行图标与 `+N` 徽标。

### 边界处理

- **空集合**：`WidgetContainer::draw_drop_preview` 在没有槽位时绘制低 alpha 圆角
  占位槽；落点种子使用 body 中心作为目标槽。
- **重复/已存在条目**：`widget_drop_entries_already_present` 统计已存在于目标
  组件中的源条目，纯重排或重复项不显示 `+N`，但保留确认光晕。
- **集合/文件分组代理目标**：视觉目标和落点种子绑定实际被投放的桌面组件
  （例如 `CollectionGroup` 容器本身），数量统计针对其活动子集合/文件源。
- **连续快速投放**：同一组件的新归位动画替换旧归位动画，避免动画叠加。
- **取消/离开**：`end_drag_session` 后下一次同步清空目标，过渡轨道用完即裁剪；
  调度器保证最后一次局部失效清除像素。
