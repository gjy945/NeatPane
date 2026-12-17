# NeatPane 剩余占位分支核对清单

> 核对日期：2026-12-18  
> 核对基线：`rewrite/1to1`（`eb4ad83`，版本 `1.3.12.0`）  
> 对照实现：旧版 C++ 源码（只读参考）

## 1. 核对方法

1. 在 `crates/np-app/src` 全量检索占位/待移植标记：`lands with`、`not yet`、`ported separately`、`follow-up batches`、`currently never`、`remaining timers`、`wired once/when` 等。
2. 对每一条标记读取 Rust 上下文，并与旧版 C++ 同名函数/同位置逻辑逐项比对。
3. 额外检查“没有占位注释但实际为空实现/固定返回值”的 trait 桥接函数，以及相关常量是否真正接线。
4. 只记录现状与结论，本清单不修改产品代码。

> **修复状态（2026-12-18 后续改动）**：本清单第 3–5 节保留了核对时的基线记录。随后已完成 H1–H5 与 M1–M12 的修复
> 及过期注释清理；当前仅剩 M13（拖拽静态渲染缓存，性能优化）未接入。详见第 9 节。

## 2. 结论速览

当前项目主体功能（桌面接管、网格分页、Dock / 浮动 Dock、集合 / 分类组件、Lua 组件、壁纸、设置窗口、备份与迁移等）已经可用，但仍不是完全 1:1 完成态。剩余问题集中在四类：

| 级别 | 问题 | 状态 |
| --- | --- | --- |
| 高 | Dock 文件夹弹窗（Dock folder popup）整套未移植 | 已修复（H1） |
| 高 | 分组组件拖放回调为空实现 | 已修复（H2） |
| 高 | `DesktopHost` / `DockHost` 多个桥接函数为空 | 已修复（H3/H4） |
| 中 | 若干状态刷新/保留元素/计时器小分支缺失 | M1–M12 已修复 |
| 低 | Lua 组件编辑器与 `imgui.*` 表为空 | 已修复（H5） |
| 清理 | 一批注释已经过期 | 已清理 |

## 3. 核心缺口逐项核对

### H1. Dock 文件夹弹窗（Dock folder popup）未移植

旧版通过 `OpenDockFolderPopupAt`、`RefreshDockFolderPopup`、`RefreshDockFolderPopupGeometry`、`ShowDockFolderPopupSortMenu`、`SortDockFolderPopupContents` 等函数实现 Dock 文件夹项的弹出列表。当前 Rust 只有少量骨架字段与 `get_dock_folder_popup_sort_button_rect` 几何函数，整体未接通：

| 位置 | 当前状态 | 结论 |
| --- | --- | --- |
| `app/app_popup_geometry.rs:249` | `is_dock_folder_popup_open()` 固定返回 `false` | 真实缺口 |
| `app/app_popup_geometry.rs:110` | `popup_anchored_to_dock` 定位分支存在，但打开弹窗时始终被置 `false`，实际不可达 | 真实缺口（Dock 锚定定位未接线） |
| `app/app_popup_transition.rs:17` | `preserve_dock_folder_popup_drag_source_for_transition()` 固定返回 `false` | 真实缺口 |
| `app/app_popup_transition.rs:65` | `open_collection_popup_at_ex()` 无条件 `popup_anchored_to_dock = false` | 真实缺口 |
| `app/app_popup_transition.rs:73` | 注释标记 Dock 锚定定位待 Dock 套件 | 真实缺口，同上 |
| `app/app_popup_lifecycle.rs` | 无 Dock 文件夹弹窗打开、关闭、合成动画流程 | 真实缺口 |
| `app/app_popup_render.rs:228` | 渲染弹窗时遇到 `FolderMapping` 直接 `continue`，Dock 文件夹条目被跳过 | 真实缺口 |
| `app/app_popup_dwell_interaction.rs:4` | 模块头注明 Dock-folder-popup 右键菜单尚未移植；集合/文件组停留逻辑正常 | 真实缺口 |
| `app/app_pointer_release.rs:462` | 点击 Dock 文件夹项只记录双击待定状态，未调用打开弹窗；集合项点击已实现 | 真实缺口 |
| `app/app_floating_dock_interaction.rs:905` | 菜单按下激活 Dock 弹窗：集合项可用，文件夹项分支占位 | 真实缺口 |
| `app/app_floating_dock_interaction.rs:947` | `folder_entry && !collection_entry` 直接返回 `false` | 真实缺口 |
| `app/app_drag_target_update.rs:181` | 拖拽命中测试跳过 Dock 文件夹弹窗分支 | 真实缺口 |
| `app/app_drop_execution.rs:1074` | 放置完成后缺少 Dock 文件夹弹窗刷新 | 真实缺口 |
| `app/app_drop_execution.rs:1101` | 同上 | 真实缺口 |
| `app/app_drop_execution.rs:1178` | 同上 | 真实缺口 |
| `app/app_ole_drop_session.rs:604` | Shell 操作完成后缺少 `RefreshDockFolderPopup` 等价刷新 | 真实缺口 |
| `app/app_ole_drop_session.rs:934` | 外部拖放的 Dock 文件夹弹窗分支占位 | 真实缺口 |
| `app/app_pointer_move.rs:719` | OLE 自拖结束时缺少 Dock 文件夹弹窗刷新 | 真实缺口 |
| `app/app_clipboard_interaction.rs:202` | `get_selected_folder_entry_paths` 未读取 Dock 文件夹弹窗自己的选中条目 | 真实缺口 |
| `app/app_item_sorting.rs:363` | 刷新剪贴板剪切状态时未同步 Dock 文件夹弹窗条目 | 真实缺口 |
| `app/app_rename_begin.rs:27` | 重命名目标选择未覆盖 Dock 文件夹弹窗条目 | 真实缺口 |
| `app/app_rename_commit.rs:91` | Dock 文件夹弹窗条目重命名提交直接 `return` | 真实缺口 |
| `app/app_settings_apply.rs:710` | `is_retained_container` 未处理 `dock_folder_popup_container` | 真实缺口 |
| `app/app_ole_drop_session.rs:4` | 模块头注释包含“dock mapping branches land with the Dock suite”；主体 OLE 流程已实现，Dock 文件夹弹窗相关片段仍缺 | 部分过期，缺口同上 |
| `app/app_pointer_release.rs` / `app/app_popup_transition.rs:3` | 含 Dock folder popup 的模块头说明 | 对应缺口同上 |

补充：`app_popup_lifecycle.rs` 中集合弹窗的打开/关闭/动画已实现，但旧版在 `CloseDockFolderPopup` 中与浮动 Dock 联动、拖拽源快照清理、最小化/关闭回调等都没有对应实现。

### H2. 分组组件拖放回调为空实现

`WidgetApp` trait 的三个拖放执行函数在 `impl WidgetApp for DesktopApp` 中均为空函数，且没有同名固有方法兜底：

| 位置 | 调用方 | 当前状态 | 结论 |
| --- | --- | --- | --- |
| `app/app_host.rs:426` `execute_file_group_drop` | `widgets/file_group.rs:1730`（全部来源为 `FileGroupEntry` 时重排/移动分组条目） | 空实现（注释“Lands with `app_drop_execution.rs`.”） | 真实缺口 |
| `app/app_host.rs:439` `execute_file_group_hosted_drop` | `widgets/file_group.rs:1758`（拖入文件组宿主源/搜索结果） | 空实现（同上注释） | 真实缺口 |
| `app/app_host.rs:483` `execute_collection_group_drop` | `widgets/collection_group.rs:1393`（任意内容拖到集合分组上） | 空实现（同上注释） | 真实缺口 |

旧版对应 `CollectionGroup::OnItemsDropped` / `FileGroup::OnItemsDropped`：构建拖拽源列表与放置预览后调用 `ExecuteDropPipeline`。Rust 中 `execute_drop_pipeline_full` 已存在，且集合组件本身的 `execute_widget_drop`（`app_host.rs:303` 起）也已实现，因此这三个回调属于“实现了管线但没接线”的缺口。

### H3. `DesktopHost` 桥接函数未转发

`app/app_host.rs` 的 `impl DesktopHost for DesktopApp` 中有多个函数仍为空或固定返回空值，但同名实现或等价能力在其他模块已经存在：

| 位置 | 当前实现 | 已有能力 / 旧版行为 | 结论 |
| --- | --- | --- | --- |
| `app/app_host.rs:530` `move_dock_items_to_desktop` | 空实现（注释“Lands with `app_dock_drop.rs`.”） | 固有方法 `app_dock_drop.rs:425` 已实现；`core/desktop.rs:603` 通过 trait 调用 | 接线缺口：经由 `DesktopGrid::handle_items_dropped` 的 Dock→桌面路径无效 |
| `app/app_host.rs:613` `drop_selected_items_on_target` | 空实现（注释“Lands with `app_drop_execution.rs`.”） | 固有方法 `app_data_object.rs:167` 已实现；`core/desktop.rs:643` 通过 trait 调用 | 接线缺口：桌面图标 Handoff 路径无效 |
| `app/app_host.rs:554` `dock_entry_info` | 固定返回 `None` | `core/desktop.rs:678/716` 依赖它绘制 Dock 条目拖到桌面时的落点预览 | 真实缺口：Dock 项拖到桌面缺少正确占位预览信息 |

### H4. DockHost 悬停交接（Handoff Dwell）与桥接未接线

| 位置 | 当前状态 | 结论 |
| --- | --- | --- |
| `core/dock.rs:306-328` | `DockHost` 的 `dock_folder_popup_source_id`、`begin_dock_handoff_dwell`、`reset_dock_handoff_dwell`、`dock_handoff_dwell_index`、`dock_handoff_dwell_ready`、`dock_handoff_dwell_elapsed_ms`、`mark_dock_handoff_dwell_ready` 默认实现均为空/固定值 | 真实缺口 |
| `app/app_host.rs:800` 起 `impl DockHost for DesktopApp` | 未覆写上述任何方法 | 悬停交接计时永远不成立：非文件夹 Dock 项无法在悬停 520ms 后进入 Handoff 区域 |
| `app/app_host.rs:1044` `mouse_down_widget_index` | 固定返回 `None` | `core/dock.rs:1099` 的 `has_only_folder_drag_source` 无法识别正在移动的 FolderMapping 组件 |
| `app/app_timer_dispatch.rs:282` | 注释“Remaining timers (dock handoff) land with their owning subsystems.”，Timer 11 未分发 | 与悬停交接 / Dock 文件夹弹窗停留开启共用的计时器未接线 |

### H5. Lua 组件宿主缺口

| 位置 | 当前状态 | 结论 |
| --- | --- | --- |
| `app/app_widget_context_menu.rs:75` `show_widget_editor_host` | 空实现；被 `app/app_lua_bridge.rs:313` 与右键菜单 `app_widget_context_menu.rs:943` 调用 | 真实缺口：Lua 组件编辑器入口无响应 |
| `widget_engine/runtime.rs:4661` | 向 Lua 暴露的 `imgui` 全局是空表 | 真实缺口：依赖 `imgui.*` 的脚本组件无法使用内联编辑能力 |
| `widget_engine.rs:5` / `widget_engine/runtime.rs:6` | 模块头称 `ui.*`、`desktop.*`、`media.*`、`http.*`、`calendar.*`、`everything.*` 等仍待后续批次移植 | 大部分已过期：除 `imgui` 外这些全局表均已注册；仅注释需要更新 |

## 4. 小型行为缺口

| 编号 | 位置 | 缺失内容 | 结论 / 影响 |
| --- | --- | --- | --- |
| M1 | `app/app_container_navigation.rs:279` | 退出组件时缺少旧版 `if (popupWidgetIndex_ == wi) CloseCollectionPopup()`（注释称弹窗套件待移植，但 `close_collection_popup` 已存在） | 退出组件后集合弹窗可能仍停留在屏幕上 |
| M2 | `app/app_dock_layout.rs:266` | `invalidate_drag_static_scene()` 只调用 `drag_session.invalidate_static_scene()`，缺少 `drag_render_cache.reset()` 和 `desktop_backdrop_full_collection_pending = true` | 拖拽/页面切换时玻璃背景可能保留旧面板；拖拽静态缓存实际未接入场景渲染（另见 M13） |
| M3 | `app/app_drag_target_update.rs:99` | `refresh_drag_target_at()` 未先取 `get_dock_drag_out_removal_hint()`，旧版在 `OnMouseMove` 的拖拽分支中优先显示移除提示 | 把 Dock 项拖出时，拖动过程中的提示文字缺失（松手删除逻辑已实现，见 `app_pointer_release.rs:874`） |
| M4 | `app/app_drag_target_update.rs:529` | 拖拽中翻页后未清空 `cached_drop_preview` | 翻页后落点预览可能短暂使用旧页面缓存；`DropPreviewCache` 重置能力已存在 |
| M5 | `app/app_keyboard_navigation.rs:131` | 传输拖拽刷新提示时 `on_paint(None)` 后缺少 `invalidate_floating_dock_window(true)`（旧版在同一分支还会刷新浮动 Dock） | 浮动 Dock 上的拖拽提示/拖拽状态刷新滞后 |
| M6 | `app/app_ole_drop_routing.rs:79` | `is_desktop_interaction_surface_window()` 只认桌面表层与 `desktop_backdrop_compositor`，缺少 `floating_dock_hwnd`、Dock 窗口预览窗口和 `floating_dock_backdrop_compositor`；旧版的 Quick Navigation 已在 `2c699f6` 移除，不需要再补 | 指针位于浮动 Dock / 预览窗口时可能被判定为不在桌面交互表面，导致桌面悬停状态被清空 |
| M7 | `app/app_settings_apply.rs:707` | `is_retained_container()` 对 Dock 容器只返回 `keep_when_desktop_hidden`，缺少旧版 `(floatingDockVisible_ && container == floatingDockContainer_)`；`is_point_on_retained_element()` 的 Dock 命中同样缺少浮动 Dock 判断 | 桌面图标隐藏时，可见的浮动 Dock 可能不被视为保留元素 |
| M8 | `app/app_settings_apply.rs:757` | `is_point_on_retained_element()` 在 `is_open_popup_retained()` 为真时直接 `return false`，旧版应先检查 `IsPointInsideOpenPopup(pt)` 再返回 `true`；且 `is_open_popup_retained()` 缺少 `popup_anchored_to_dock` / 浮动 Dock 分支 | 隐藏桌面时点击保留的开启弹窗可能被误判为桌面空白区域 |
| M9 | `app/app_timer_dispatch.rs:277` | OLE 拖拽 UI 泵计时器只 `dispatch_due()`，缺少 `flush_pending_composition_commit()`（函数已在 `app_composition_animation_overlay.rs:301` 实现并被其他路径调用） | OLE 嵌套消息循环内 DComp 动画/提交可能延迟 |
| M10 | `app/app_pointer_release.rs:842` | 正常 Lua 组件点击释放已在 `app_pointer_release.rs:640` 附近实现，但 `!drag_session.is_active()` 释放块中仍有空占位；旧版是在 `HandleDockClickRelease` 后的同一位置处理 | 部分边界（`mouse_down` 已提前清零等）可能跳过 host-input pointer-up；建议合并为旧版单一位置 |
| M11 | `app/app_selection_interaction.rs:385` | `DockRunningSelection` 是“not yet ported”的标记类型；`clear_selection()` 传入空切片，没有清空 `dock_unpinned_running_apps[*].selected`，而 `DockRunningAppInfo.selected` 字段与设置接口均已存在 | 清除选择时 Dock 运行中应用的选中状态可能残留 |
| M12 | `main.rs:174` | `resolve_existing_instance()` 简化为通知已有实例后退出；旧版在版本/数据目录不一致时弹出版本冲突提示并支持切换 | 多版本/多数据目录并存时缺少冲突选择交互 |
| M13 | `app/app_scene_render.rs`（无占位注释） | 旧版场景渲染使用 `dragRenderCache_` 缓存拖拽期间静态位图；Rust 只在弹窗/页面通知动画中复用了 `DragRenderCache`，主场景拖拽缓存未接入 | 性能优化缺口：拖拽时每帧重绘静态场景，功能仍可用 |

## 5. 已过期的注释（代码已实现，只需清理注释）

| 位置 | 注释内容 | 实际情况 |
| --- | --- | --- |
| `app/app_animation_scheduler.rs:3` | “Only the popup track exists… Lua panel, Dock bounce, page notify, pointer-recovery tracks land with their own modules.” | 五条帧轨均已在 `ensure_ui_animation_frame()` 及对应 `ensure_*` 方法实现 |
| `app/app_background_menu.rs:5` | “Lua runtime preview engine is wired once the Lua runtime port lands.” | 组件预览已通过 `component_preview.rs`、`widget_preview_scene.rs` 及 `preview_apply_handler` 接入 |
| `app/app_bitmap_cache.rs:4` | “beautification pixel pipeline is ported separately.” | `app_icon_beautify::beautify_icon_pixels` 已接线（`app_bitmap_cache.rs:210`） |
| `app/app_composition_animation_overlay.rs:6` | “The Lua panel and its isolated device land with their own suite.” | Lua 面板合成动画已在同文件（`update_lua_widget_panel_composition_animation` 等）及 `app_lua_panel*.rs` 实现；Quick Navigation 已整体移除 |
| `app/app_desktop_layout.rs:4` | “The runtime container/object tree rebuild is ported with the core widget modules.” | `rebuild_containers_and_items` 已在 `app_desktop_layout.rs:223` 实现 |
| `app/app_drag_hint_window.rs:80` | “The owner only becomes the floating dock window, which lands with the floating-dock suite.” | `sync_drag_hint_window_owner()` 已实际使用 `floating_dock_hwnd` 作为 owner |
| `app/app_glass_render.rs:4` | “backend status text needs the desktop backdrop compositor and lands with that suite.” | `get_glass_backend_status_text()` 已在 `app_glass_render.rs:61` 实现 |
| `app/app_grid_drag.rs:4` | “The drag planning half is ported alongside the drag session modules.” | 拖拽规划逻辑已在拖拽会话/指针模块中实现 |
| `app/app_host.rs:1202` | “Keeps the unused imports referenced while the dock renderer lands.” | Dock 渲染已实现；`const _: Option<...>` 仅剩清理价值 |
| `app/app_pointer_context.rs:2` | “the context-menu half lands with the menu modules” | 右键菜单分发（873 行）及 `app_widget_context_menu.rs` 均已实现 |
| `app/app_pointer_down.rs:2` | “popup/Lua layers land with their subsystems” | 桌面/组件/Dock 按下、集合弹窗、Lua 面板等按下逻辑已实现（Dock 文件夹弹窗另见 H1） |
| `app/app_pointer_move.rs:2` | “popup and OLE branches land with their subsystems” | 集合弹窗与 OLE 自拖分支已实现（Dock 文件夹弹窗另见 H1） |
| `app/app_render_primitives.rs:337` | “until the native glass compositor is ported, the themed stroke is the faithful visual fallback.” | 原生玻璃绘制已在 `app_glass_render.rs:79` 实现并经 `app_host.rs:1132` 调用；保留的 fallback 注释已过时 |
| `app/app_render_primitives.rs:363` | “Keeps the brush key function referenced by future render modules.” | 仅剩 dead code 清理价值 |
| `dock_settings.rs:4` | “The Win32 taskbar controller is ported separately below once its hook protocol is in place.” | 任务栏钩子协议 v5 与 `app_taskbar_integration.rs`、`crates/hook-dll` 均已接入 |
| `settings_window.rs:5` | “the ImGui/D3D11 window rendering is added as the remaining file is translated.” | 设置界面已改为原生 Slint（`crates/np-app/ui` + `settings_slint/`）；该文件保留数据/回调/备份迁移服务 |
| `widget_engine.rs:5`、`widget_engine/runtime.rs:6` | 称 `ui.*`、`desktop.*`、`media.*`、`http.*`、`calendar.*`、`everything.*`、定时器、面板等仍待后续批次 | 这些主机服务表均已注册；仅 `imgui.*` 仍为空表（见 H5） |
| `app/app_popup_transition.rs:3`、`app/app_ole_drop_session.rs:4`、`app/app_drag_target_update.rs:5`、`app/app_popup_dwell_interaction.rs:4` | 模块头把整套 Dock 分支都标为待移植 | 仅 Dock 文件夹弹窗相关分支仍缺（H1），其余已实现，注释范围过宽 |

## 6. 非缺口说明

以下命中关键词但不是占位分支，核对后无需处理：

- `app/app_floating_dock_interaction.rs:122`：“successfully returned paint is necessary but not yet sufficient…”是对绘制返回值的条件说明。
- `wallpaper/wallpaper_thumbnail_presenter.rs:107`：“when not yet loaded / failed”是缩略图未加载/失败状态的函数文档。
- `wallpaper/wallpaper_engine_rules.rs:22`：`is_video_placeholder` 是 Wallpaper Engine 工程字段的保留解析标志。
- 各组件/图标渲染中的 `draw_placeholder_icon`、`draw_privacy_placeholder`、`prepare_placeholder_models`、搜索框 placeholder 等均为正常 UI 功能，不是未移植代码。

## 7. 建议修复顺序

1. **接入三个分组拖放回调**（H2）：复用已存在的 `build_drag_source_list_full` / `build_drop_preview_list_full` / `execute_drop_pipeline_full`，改动范围小、用户可见度高。
2. **补齐 `DesktopHost` / `DockHost` 桥接**（H3、H4、M11）：转发已有实现，补上悬停交接计时器与 Timer 11 分发。
3. **移植 Dock 文件夹弹窗**（H1）：建议按旧版函数拆分逐块移植（几何/开关/渲染/拖拽/刷新/菜单/重命名/剪贴），并补充针对 `FolderMapping` 弹窗的单元测试。
4. **修复小型行为缺口**（M1–M10、M12）：多为数行到数十行改动，可集中提交一次“行为对齐修复”。
5. **清理过期注释**（第 5 节）：避免后续维护者把已实现功能误判为缺失。
6. **评估拖拽静态缓存性能优化**（M13）：在不改变行为的前提下接入 `DragRenderCache`，需单独做性能验证。

## 8. 相关文档

- 逐文件移植进度：[docs/parity-port.md](parity-port.md)（部分状态较旧，以本清单的代码核对结果为准）。
- 项目说明与使用方式：[README.md](../README.md)。


## 9. 修复状态（2026-12-18）

- **H1 Dock 文件夹弹窗**：在 `app_dock_folder_popup.rs` 及生命周期/过渡/几何/渲染/指针/拖拽命中/放置执行/OLE/剪贴板/
  重命名/键盘/图标加载/保留容器等模块完成接线；`FolderMapping` 条目按图标网格渲染，支持排序菜单、右键菜单、
  选择框、滚动、拖拽重排与文件投放，以及浮动 Dock 表面上的锚定显示。
- **H2 分组组件拖放**：补齐 `execute_file_group_drop`、`execute_file_group_hosted_drop`、`execute_collection_group_drop`
  的管线调用。
- **H3/H4 `DesktopHost`/`DockHost` 桥接**：接通 Dock→桌面移动、桌面 Handoff、Dock 条目落点预览、Dock 文件夹弹窗源 ID、
  悬停交接（Handoff dwell）计时器与 Timer 11 分发、`mouse_down_widget_index`。
- **H5 Lua 组件编辑器与 `imgui.*`**：实现 `show_widget_editor_host`（右键“详细设置”/`widget.openSettings()` 触发设置窗口
  组件编辑页）、脚本设置/预设/`useCustomStyle` 外观编辑、`imgui.*` 全部旧版函数与 `imguiRender()` 控件回放；
  Slint 设置窗口新增组件编辑页（`ui/pages/widget_editor.slint`）与命令 `widgets.editor` / `widgets.editorAction`。
- **M1–M12**：逐项修复（退出组件关闭弹窗、拖拽场景失效、拖出 Dock 提示、翻页清缓存、浮动 Dock 刷新、桌面交互表面判定、
  浮动 Dock 保留/命中、弹窗保留判定、OLE 泵合成提交、Lua 指针释放、清除运行中应用选中状态、多版本单实例冲突提示）。
- **M13（未处理）**：主场景的 `DragRenderCache` 性能优化仍未接入；功能不受影响。
- **过期注释**：第 5 节列出的注释已清理，占位/待移植关键词检索仅剩非缺口的语义说明。
