# 旧版 C++ → Rust 逐文件移植清单

目标：按旧版 `src/` 源码树一个文件一个文件翻译，行为、常量、几何、菜单文字和交互保持一致。
新代码在 `crates/np-app`，模块路径与旧文件一一对应；旧 `td-*` 实现只作为对照，完成后删除。

状态：`[x]` 已翻译并编译，`[~]` 进行中，`[ ]` 未开始。

## 基础文件

- [x] `src/types.h` → `crates/np-app/src/types.rs`
- [x] `src/constants.h` → `crates/np-app/src/constants.rs`

## 建议顺序

1. `core/`：slot → item → container → desktop → dock → widget
2. 存储与设置：`layout_storage`、`personalization`、`general_settings`、`data_paths`、`atomic_file`
3. 外壳与窗口：`main.cpp`、`app_lifecycle`、`app_message_dispatch`、`app_desktop_*`、图标与 PIDL
4. 网格、渲染、菜单：`app_layout`、`app_scene_render`、`modern_menu` 等
5. `widgets/`：collection → fileCategories → folderMapping → collectionGroup → fileGroup → Lua/guide
6. 外围：`wallpaper/`、快捷导航、Dock、任务栏钩子、备份迁移

## app（111 个文件）

- [~] `src/app/app.h`（声明，并入对应 `.rs`）
- [~] `src/app/app_animation_scheduler.cpp` → `crates/np-app/src/app/app_animation_scheduler.rs`（弹窗/Dock 弹跳/指针恢复/翻页提示帧轨已移；Lua 面板/快速导航轨待对应套件）
- [~] `src/app/app_background_menu.cpp` → `crates/np-app/src/app/app_background_menu.rs`（背景右键菜单/显示设置/字符与间距/添加组件子菜单/网格调整/分页已移；组件预览浮窗待 component_preview 窗口套件）
- [~] `src/app/app_bitmap_cache.cpp` → `crates/np-app/src/app/app_bitmap_cache.rs`（HBITMAP→D2D 位图缓存与美化入口已移）
- [~] `src/app/app_clipboard_interaction.cpp` → `crates/np-app/src/app/app_clipboard_interaction.rs`（剪贴板复制/剪切/粘贴/删除完成；dock 弹窗与浮动 dock 分支待对应套件）
- [~] `src/app/app_composition_animation_overlay.cpp` → `crates/np-app/src/app/app_composition_animation_overlay.rs`（集合弹窗离屏缓存与 DComp 快照叠加、批提交/呈现等待、玻璃背景整帧清理、原生菜单刷新完成；Lua 面板快照与 Quick Navigation 独立设备待对应套件）
- [~] `src/app/app_container_navigation.cpp` → `crates/np-app/src/app/app_container_navigation.rs`（进入/退出组件、打开成员与选中项、紧凑集合弹窗已移；Dock 弹窗分支待 Dock 套件）
- [x] `src/app/app_data_object.cpp` → `crates/np-app/src/app/app_data_object.rs`（收集键缓存、拖拽目标点与 IDataObject 构造完成）
- [~] `src/app/app_desktop_enumeration.cpp` → `crates/np-app/src/app/app_desktop_enumeration.rs`（枚举与显示拓扑已移，背包扫描待移）
- [x] `src/app/app_desktop_layout.cpp` → `crates/np-app/src/app/app_desktop_layout.rs`（布局与运行时容器树重建完成）
- [~] `src/app/app_desktop_reload.cpp` → `crates/np-app/src/app/app_desktop_reload.rs`（重载/Shell 通知/图标完成/回收站状态轮询与目录监听/控制窗口分发已移；ApplyShortcutArrowToBitmap 为遗留未调用静态辅助）
- [x] `src/app/app_dock_drop.cpp` → `crates/np-app/src/app/app_dock_drop.rs`（Dock 排序提交、外部分组落地、外部映射执行、Dock 项目拖回桌面；文件夹弹窗交接待弹窗套件）
- [x] `src/app/app_dock_launch.cpp` → `crates/np-app/src/app/app_dock_launch.rs`
- [~] `src/app/app_dock_layout.cpp` → `crates/np-app/src/app/app_dock_layout.rs`（工作区预留、Dock 容器查找/失效、拖拽背景整帧收集标记、背景合成器 BeginFrame/EndFrame 已移）
- [x] `src/app/app_dock_menu.cpp` → `crates/np-app/src/app/app_dock_menu.rs`
- [x] `src/app/app_dock_model.cpp` → `crates/np-app/src/app/app_dock_model.rs`
- [x] `src/app/app_dock_render.cpp` → `crates/np-app/src/app/app_dock_render.rs`（Dock 控件背景、选中指示、桌面项/文件夹映射/集合/运行应用绘制与运行指示点完成）
- [~] `src/app/app_dock_window_control.cpp` → `crates/np-app/src/app/app_dock_window_control.rs`（关闭跟踪/预览悬停/DockForegroundWinEventProc 已移，其余窗口控制分支待对应套件）
- [x] `src/app/app_dock_window_tracking.cpp` → `crates/np-app/src/app/app_dock_window_tracking.rs`
- [x] `src/app/app_drag_hint_window.cpp` → `crates/np-app/src/app/app_drag_hint_window.rs`
- [~] `src/app/app_drag_lifecycle.cpp` → `crates/np-app/src/app/app_drag_lifecycle.rs`（指针呈现/拖拽结束/视觉提交/DWM 刷新完成；浮动 Dock 悬停尾段完成）
- [~] `src/app/app_drag_target_update.cpp` → `crates/np-app/src/app/app_drag_target_update.rs`（拖拽目标解析/集合弹窗命中/翻页停留/重建重绑/拖拽提示完成；Dock 文件夹弹窗待弹窗套件）
- [x] `src/app/app_drop_data_extraction.cpp` → `crates/np-app/src/app/app_drop_data_extraction.rs`（IDataObject 文件/URL/图片/文本提取、URL 下载与 .lnk 生成完成；FileNameFromPath/MatchPendingName 已在执行与渲染模块）
- [x] `src/app/app_drop_execution.cpp` → `crates/np-app/src/app/app_drop_execution.rs`（内部拖放计划、文件落地、pending landing 与 Dock 消费项清理完成；Dock 文件夹弹窗刷新待 Dock 套件）
- [x] `src/app/app_drop_preview.cpp` → `crates/np-app/src/app/app_drop_preview.rs`
- [x] `src/app/app_drop_render.cpp` → `crates/np-app/src/app/app_drop_render.rs`（预览绘制/缓存/挂起落地完成；OLE 外拖数量由 OLE 会话写入）
- [x] `src/app/app_floating_dock_interaction.cpp` → `crates/np-app/src/app/app_floating_dock_interaction.rs`（显示/关闭/交接/切换/指针映射/合成表面/故障恢复完成；Dock 文件夹弹窗按压缩放待 Dock 文件夹弹窗套件）
- [x] `src/app/app_floating_dock_lifecycle.cpp` → `crates/np-app/src/app/app_floating_dock_lifecycle.rs`（热键/边缘滑动采样/外点关闭/关闭后动作完成；快速导航交互区待其套件）
- [x] `src/app/app_floating_dock_render.cpp` → `crates/np-app/src/app/app_floating_dock_render.rs`
- [x] `src/app/app_floating_dock_window.cpp` → `crates/np-app/src/app/app_floating_dock_window.rs`
- [x] `src/app/app_glass_render.cpp` → `crates/np-app/src/app/app_glass_render.rs`（径向渐变玻璃描边与原生毛玻璃状态文本完成）
- [~] `src/app/app_graphics_device.cpp` → `crates/np-app/src/app/app_graphics_device.rs`
- [~] `src/app/app_grid_drag.cpp` → `crates/np-app/src/app/app_grid_drag.rs`（工作区/图标间距/网格拖拽规划已移）
- [~] `src/app/app_grid_placement.cpp` → `crates/np-app/src/app/app_grid_placement.rs`（占位重排已移，按名称排序待移）
- [~] `src/app/app_hit_testing.cpp` → `crates/np-app/src/app/app_hit_testing.rs`（图标命中与独立组件几何已移）
- [~] `src/app/app_icon_loader.cpp` → `crates/np-app/src/app/app_icon_loader.rs`（异步图标线程已移）
- [x] `src/app/app_icon_render.cpp` → `crates/np-app/src/app/app_icon_render.rs`（占位图/快捷箭头/美化图标/隐私图标与快捷导航系统图标完成）
- [x] `src/app/app_item_menu.cpp` → `crates/np-app/src/app/app_item_menu.rs`（项目右键菜单/复制路径/管理员运行/属性/删除/剪切复制/Dock 关闭完成）
- [~] `src/app/app_item_sorting.cpp` → `crates/np-app/src/app/app_item_sorting.rs`（桌面/组件排序与剪切状态完成；dock 弹窗条目剪切态待弹窗移植）
- [~] `src/app/app_keyboard_input.cpp` → `crates/np-app/src/app/app_keyboard_input.rs`（按键/搜索框/IME/选择与打开/重命名/剪贴板/删除与 Dock 选中项回桌面完成；浮动 Dock 层级恢复待对应套件）
- [~] `src/app/app_keyboard_navigation.cpp` → `crates/np-app/src/app/app_keyboard_navigation.rs`（桌面 2D 导航、组件成员与滚动、集合弹窗自动开合/滚动跟随已移）
- [~] `src/app/app_layout.cpp` → `crates/np-app/src/app/app_layout.rs`
- [~] `src/app/app_lifecycle.cpp` → `crates/np-app/src/app/app_lifecycle.rs`
- [x] `src/app/app_lua_bridge.cpp` → `crates/np-app/src/app/app_lua_bridge.rs`（宿主侧快照/搜索/打开/内联编辑已移植，脚本回调随引擎接入）
- [x] `src/app/app_lua_panel.cpp` → `crates/np-app/src/app/app_lua_panel.rs`（生命周期/动画/指针与滚轮路由；脚本内容渲染经 `WidgetEngine` 抽象，待 `widget_engine.cpp` 运行时接入）
- [x] `src/app/app_lua_panel_render.cpp` → `crates/np-app/src/app/app_lua_panel_render.rs`（几何/缓存/DComp 动画/面板绘制）
- [~] `src/app/app_menu_icons.cpp` → `crates/np-app/src/app/app_menu_icons.rs`（改用 MenuItem 直建与现代菜单选项，HMENU 桥待移）
- [~] `src/app/app_message_dispatch.cpp` → 并入 `desktop_app.rs` 的 `handle_message`（指针/键盘/滚轮/右键与快捷导航分支已移，Dock/Lua 分支待移）
- [x] `src/app/app_navigation_render.cpp` → `crates/np-app/src/app/app_navigation_render.rs`（翻页按钮、换页通知、离屏快照与合成叠加动画完成）
- [~] `src/app/app_ole_drop_routing.cpp` → `crates/np-app/src/app/app_ole_drop_routing.rs`（桌面表层/外部窗口判定、悬停点、效果选择与坐标转换完成；浮动 Dock/快捷导航/背景合成窗口归属待对应套件）
- [~] `src/app/app_ole_drop_session.cpp` → `crates/np-app/src/app/app_ole_drop_session.rs`（自拖与外拖的进入/悬停/离开/放置、回收站与文件夹落地、Shell 交接完成、Dock 文件夹交接、外部 Dock 映射、Dock 拖出移除；Dock 文件夹弹窗刷新待弹窗套件）
- [x] `src/app/app_overlay_render.cpp` → 并入 `app_navigation_render.rs`（换页通知文本测量缓存、动画/淡出帧轨、隐藏图标与新增组件提示完成）
- [~] `src/app/app_page_grid.cpp` → `crates/np-app/src/app/app_page_grid.rs`（页面映射/翻页/网格尺寸/首末屏锁定/引导组件/图标间距与字号字重设置已移）
- [~] `src/app/app_paint.cpp` → 并入 `crates/np-app/src/app/app_graphics_device.rs`（合成表面绘制事务、局部更新裁剪、强制整帧收集、背景合成器 BeginFrame/AddPanel/EndFrame 与玻璃就绪日志完成；浮动 Dock 交接保留面板待浮动 Dock 套件）
- [~] `src/app/app_pointer_context.cpp` → `crates/np-app/src/app/app_pointer_context.rs`（翻页点击、Dock 命中、组件右键与集合弹窗右键分发已移；Dock 菜单与文件组标签分支待移）
- [~] `src/app/app_pointer_down.cpp` → `crates/np-app/src/app/app_pointer_down.rs`（桌面/Dock 运行项/常用项/入口按下与点击动作捕获完成；组件内容/页签/搜索框/Lua/快速导航分支待对应套件）
- [~] `src/app/app_pointer_move.cpp` → `crates/np-app/src/app/app_pointer_move.rs`（拖拽/组件移动缩放/集合与文件组目标/Dock 投放目标/框选/翻页悬停/OLE 自拖外移已移；浮动 Dock 悬停尾段待对应套件）
- [x] `src/app/app_pointer_release.cpp` → `crates/np-app/src/app/app_pointer_release.rs`（离开/悬停协调/Dock 点击释放/按钮释放/drop 执行/清理完成；Lua 面板与搜索选择释放分支待组件引擎套件）
- [~] `src/app/app_popup_dwell_interaction.cpp` → `crates/np-app/src/app/app_popup_dwell_interaction.rs`（集合弹窗悬停开启、集合/文件组标签停留切换完成；Dock 文件夹弹窗右键菜单待 Dock 套件）
- [~] `src/app/app_popup_geometry.cpp` → `crates/np-app/src/app/app_popup_geometry.rs`（集合弹窗模型/几何/命中、离屏动画缓存与合成叠加层完成；Dock 文件夹弹窗模型与选中项待对应套件）
- [~] `src/app/app_popup_lifecycle.cpp` → `crates/np-app/src/app/app_popup_lifecycle.rs`（集合弹窗开/关/动画/双击与 Esc 完成；浮动 Dock 重定位完成；Dock 文件夹弹窗打开与合成动画待对应套件）
- [~] `src/app/app_popup_render.cpp` → `crates/np-app/src/app/app_popup_render.rs`（集合弹窗绘制/缩放动画/滚动条完成；Dock 文件夹弹窗条目与离屏缓存分支待对应套件）
- [~] `src/app/app_popup_transition.cpp` → `crates/np-app/src/app/app_popup_transition.rs`（集合弹窗打开/几何刷新完成；Dock 文件夹弹窗排序菜单/刷新/提交/拖拽源快照待 Dock/拖拽套件）
- [x] `src/app/app_quick_navigation_interaction.cpp` → `crates/np-app/src/app/app_quick_navigation_interaction.rs`
- [x] `src/app/app_quick_navigation_layout.cpp` → `crates/np-app/src/app/app_quick_navigation_layout.rs`
- [x] `src/app/app_quick_navigation_messages.cpp` → `crates/np-app/src/app/app_quick_navigation_messages.rs`
- [x] `src/app/app_quick_navigation_model.cpp` → `crates/np-app/src/app/app_quick_navigation_model.rs`
- [x] `src/app/app_quick_navigation_render.cpp` → `crates/np-app/src/app/app_quick_navigation_render.rs`
- [x] `src/app/app_quick_navigation_window.cpp` → `crates/np-app/src/app/app_quick_navigation_window.rs`
- [~] `src/app/app_rename_begin.cpp` → `crates/np-app/src/app/app_rename_begin.rs`（桌面项/组件/文件夹条目与 dock 锚定重命名完成；dock 弹窗分支待弹窗移植）
- [~] `src/app/app_rename_commit.cpp` → `crates/np-app/src/app/app_rename_commit.rs`（组件/文件夹条目/桌面项提交与布局键迁移完成；dock 弹窗条目待弹窗移植）
- [~] `src/app/app_rename_editor.cpp` → `crates/np-app/src/app/app_rename_editor.rs`（编辑框创建/字体/子类与 dock 锚定布局完成；dock 弹窗条目编辑框待弹窗移植）
- [~] `src/app/app_rename_target.cpp` → `crates/np-app/src/app/app_rename_target.rs`（桌面/组件/文件夹条目与集合弹窗可见项边界已移；Dock 文件夹弹窗分支待 Dock 套件）
- [~] `src/app/app_render_geometry.cpp` → `crates/np-app/src/app/app_render_geometry.rs`（图标/文字/选中框几何已移）
- [~] `src/app/app_render_primitives.cpp` → `crates/np-app/src/app/app_render_primitives.rs`
- [~] `src/app/app_run.cpp` → `crates/np-app/src/app/app_run.rs`
- [~] `src/app/app_scene_render.cpp` → `crates/np-app/src/app/app_scene_render.rs`（图标/组件/Dock/拖拽/框选/集合弹窗/组件移动预览与拖放预览层已移；Lua 面板、弹窗内框选动画、页面导航待移）
- [~] `src/app/app_scroll_interaction.cpp` → `crates/np-app/src/app/app_scroll_interaction.rs`（Dock/组件/集合弹窗/快捷导航面板滚轮已移，Lua 面板待移）
- [~] `src/app/app_selection_interaction.cpp` → `crates/np-app/src/app/app_selection_interaction.rs`（选择/框选/键盘导航上下文已移，组件内框选选择细节待移）
- [~] `src/app/app_settings_apply.cpp` → `crates/np-app/src/app/app_settings_apply.rs`（设置应用/保留元素/隐藏提示已移，Lua 面板联动待移）
- [~] `src/app/app_shell_context_menu.cpp` → `crates/np-app/src/app/app_shell_context_menu.rs`（Shell 右键菜单/重命名删除识别已移，文件夹条目菜单待移）
- [~] `src/app/app_shell_file_operation.cpp` → `crates/np-app/src/app/app_shell_file_operation.rs`（异步 Shell 文件操作队列与完成消息已移）
- [~] `src/app/app_shell_menu.cpp` → `crates/np-app/src/app/app_shell_menu.rs`（背景/路径 Shell 菜单、新建菜单与受保护图标已移，浮 Dock 层级待移）
- [x] `src/app/app_taskbar_integration.cpp` → `crates/np-app/src/app/app_taskbar_integration.rs`
- [~] `src/app/app_text_render.cpp` → `crates/np-app/src/app/app_text_render.rs`（文字布局缓存/双行截断已移，高斯阴影简化为偏移阴影）
- [~] `src/app/app_timer_dispatch.cpp` → `crates/np-app/src/app/app_timer_dispatch.rs`（提示/Shell/拓扑/宿主监视与任务栏外观、组件刷新中的拓扑与 Dock 运行窗口、任务栏揭示守卫、OLE 拖拽泵与 Dock 预览悬停分支已移；弹窗与其余 Dock/浮动 Dock 计时器待对应套件）
- [x] `src/app/app_tray.cpp` → `crates/np-app/src/app/app_tray.rs`（图标/气泡/托盘右键菜单/桌面图标显隐/壁纸开关/桌面模式/设置/重启/退出完成；壁纸轮换下一张待轮换器套件）
- [~] `src/app/app_widget_context_menu.cpp` → `crates/np-app/src/app/app_widget_context_menu.rs`（菜单构建/开关/排序/删除/集合弹窗打开完成；Lua 脚本菜单与设置页编辑器待对应套件，成员槽位右键待 right_click_contract）
- [~] `src/app/app_widget_grouping.cpp` → `crates/np-app/src/app/app_widget_grouping.rs`（组件创建/分组增删/释放/集合弹窗关闭完成；Lua 引擎加载待对应套件）
- [~] `src/app/app_widget_placement.cpp` → `crates/np-app/src/app/app_widget_placement.rs`（占位与挤出已移）
- [~] `src/app/app_widget_refresh.cpp` → `crates/np-app/src/app/app_widget_refresh.rs`（文件夹枚举已移，自动收集待移）
- [~] `src/app/app_window_dispatch.cpp` → `desktop_app.rs` + `app_window_dispatch.rs`（主窗口/输入窗口/控制窗口过程与消息、IME/按键/字符/热键捕获与销毁清理、快捷导航/浮动 Dock 热键切换与快捷导航窗口过程完成；Lua 宿主输入待对应套件）
- [x] `src/app/desktop_backdrop_compositor.cpp` → `crates/np-app/src/app/desktop_backdrop_compositor.rs`
- [x] `src/app/desktop_backdrop_compositor.h`（声明，并入对应 `.rs`）
- [x] `src/app/desktop_backdrop_update_rules.h`（声明，并入对应 `.rs`）
- [x] `src/app/dock_platform_helpers.h` → `crates/np-app/src/app/dock_platform_helpers.rs`
- [x] `src/app/drag_drop_controller.cpp` → `crates/np-app/src/app/drag_drop_controller.rs`
- [x] `src/app/drag_drop_controller.h`（声明，并入对应 `.rs`）
- [x] `src/app/drag_render_cache.cpp` → `crates/np-app/src/app/drag_render_cache.rs`
- [x] `src/app/grid_geometry.h`（声明，并入对应 `.rs`）
- [x] `src/app/native_menu_presentation_rules.h`（声明，并入对应 `.rs`）
- [x] `src/app/ole_drag_drop_adapter.cpp` → `crates/np-app/src/app/ole_drag_drop_adapter.rs`
- [x] `src/app/ole_drag_drop_adapter.h`（声明，并入对应 `.rs`）
- [x] `src/app/popup_dwell_controller.h`（声明，并入对应 `.rs`）
- [x] `src/app/quick_navigation_helpers.h`（声明，并入对应 `.rs`）
- [x] `src/app/quick_navigation_theme.h`（声明，并入对应 `.rs`）
- [x] `src/app/rename_controller.h`（声明，并入对应 `.rs`）
- [x] `src/app/selection_controller.h`（声明，并入对应 `.rs`）
- [x] `src/app/shell_item_action_rules.h`（声明，并入对应 `.rs`）
- [x] `src/app/tray_icon_controller.cpp` → `crates/np-app/src/app/tray_icon_controller.rs`
- [x] `src/app/tray_icon_controller.h`（声明，并入对应 `.rs`）

## core（17 个文件）

- [x] `src/core/container.cpp` → `crates/np-app/src/core/container.rs`
- [x] `src/core/container.h`（声明，并入对应 `.rs`）
- [x] `src/core/desktop.cpp` → `crates/np-app/src/core/desktop.rs`
- [x] `src/core/desktop.h`（声明，并入对应 `.rs`）
- [x] `src/core/dock.cpp` → `crates/np-app/src/core/dock.rs`
- [x] `src/core/dock.h`（声明，并入对应 `.rs`）
- [x] `src/core/drag_session.h`（声明，并入对应 `.rs`）
- [x] `src/core/drag_source_rebind.h`（声明，并入对应 `.rs`）
- [x] `src/core/drag_target_resolver.cpp` → `crates/np-app/src/core/drag_target_resolver.rs`
- [x] `src/core/drag_target_resolver.h`（声明，并入对应 `.rs`）
- [x] `src/core/drop_model.h`（声明，并入对应 `.rs`）
- [x] `src/core/item.cpp` → `crates/np-app/src/core/item.rs`
- [x] `src/core/item.h`（声明，并入对应 `.rs`）
- [x] `src/core/slot.cpp` → `crates/np-app/src/core/slot.rs`
- [x] `src/core/slot.h`（声明，并入对应 `.rs`）
- [x] `src/core/slot_contract.h` → `crates/np-app/src/core/slot_contract.rs`
- [x] `src/core/widget.h`（声明，并入对应 `.rs`）

## widgets（11 个文件）

- [x] `src/widgets/collection.cpp` → `crates/np-app/src/widgets/collection.rs`
- [x] `src/widgets/collection_group.cpp` → `crates/np-app/src/widgets/collection_group.rs`
- [x] `src/widgets/collection_group_rules.h`（声明，并入对应 `.rs`）
- [x] `src/widgets/file_categories.cpp` → `crates/np-app/src/widgets/file_categories.rs`
- [x] `src/widgets/file_group.cpp` → `crates/np-app/src/widgets/file_group.rs`
- [x] `src/widgets/folder_mapping.cpp` → `crates/np-app/src/widgets/folder_mapping.rs`
- [x] `src/widgets/guide_widget.cpp` → `crates/np-app/src/widgets/guide_widget.rs`
- [x] `src/widgets/guide_widget_rules.h`（声明，并入对应 `.rs`）
- [x] `src/widgets/lua_script.cpp` → `crates/np-app/src/widgets/lua_script.rs`（引擎调用经 `LuaWidgetEngine` 抽象，具体引擎随 `widget_engine` 移植）
- [x] `src/widgets/widget_base.cpp` → `crates/np-app/src/widgets/widget_base.rs`（含 `CreateWidget` 工厂）
- [x] `src/widgets/widget_chrome_rules.h`（声明，并入对应 `.rs`）

## wallpaper（29 个文件）

- [x] `src/wallpaper/dynamic_wallpaper_host.cpp` → `crates/np-app/src/wallpaper/dynamic_wallpaper_host.rs`
- [x] `src/wallpaper/dynamic_wallpaper_host.h`（声明，并入对应 `.rs`）
- [x] `src/wallpaper/folder_scan_rules.cpp` → `crates/np-app/src/wallpaper/folder_scan_rules.rs`
- [x] `src/wallpaper/folder_scan_rules.h`（声明，并入对应 `.rs`）
- [x] `src/wallpaper/local_folder_wallpaper_source.cpp` → `crates/np-app/src/wallpaper/local_folder_wallpaper_source.rs`
- [x] `src/wallpaper/local_folder_wallpaper_source.h`（声明，并入对应 `.rs`）
- [x] `src/wallpaper/set_desktop_wallpaper.cpp` → `crates/np-app/src/wallpaper/set_desktop_wallpaper.rs`
- [x] `src/wallpaper/set_desktop_wallpaper.h`（声明，并入对应 `.rs`）
- [x] `src/wallpaper/sucrose_store_wallpaper_source.cpp` → `crates/np-app/src/wallpaper/sucrose_store_wallpaper_source.rs`
- [x] `src/wallpaper/sucrose_store_wallpaper_source.h`（声明，并入对应 `.rs`）
- [x] `src/wallpaper/thumbnail_cache_service.cpp` → `crates/np-app/src/wallpaper/thumbnail_cache_service.rs`
- [x] `src/wallpaper/thumbnail_cache_service.h`（声明，并入对应 `.rs`）
- [x] `src/wallpaper/video_wallpaper_player.cpp` → `crates/np-app/src/wallpaper/video_wallpaper_player.rs`
- [x] `src/wallpaper/video_wallpaper_player.h`（声明，并入对应 `.rs`）
- [x] `src/wallpaper/wallpaper_engine_rules.cpp` → `crates/np-app/src/wallpaper/wallpaper_engine_rules.rs`
- [x] `src/wallpaper/wallpaper_engine_rules.h`（声明，并入对应 `.rs`）
- [x] `src/wallpaper/wallpaper_engine_source.cpp` → `crates/np-app/src/wallpaper/wallpaper_engine_source.rs`
- [x] `src/wallpaper/wallpaper_engine_source.h`（声明，并入对应 `.rs`）
- [x] `src/wallpaper/wallpaper_folder_settings.cpp` → `crates/np-app/src/wallpaper/wallpaper_folder_settings.rs`
- [x] `src/wallpaper/wallpaper_folder_settings.h`（声明，并入对应 `.rs`）
- [x] `src/wallpaper/wallpaper_playback_settings.cpp` → `crates/np-app/src/wallpaper/wallpaper_playback_settings.rs`
- [x] `src/wallpaper/wallpaper_playback_settings.h`（声明，并入对应 `.rs`）
- [x] `src/wallpaper/wallpaper_rotator.cpp` → `crates/np-app/src/wallpaper/wallpaper_rotator.rs`
- [x] `src/wallpaper/wallpaper_rotator.h`（声明，并入对应 `.rs`）
- [x] `src/wallpaper/wallpaper_source.h`（声明，并入对应 `.rs`）
- [x] `src/wallpaper/wallpaper_thumbnail_presenter.cpp` → `crates/np-app/src/wallpaper/wallpaper_thumbnail_presenter.rs`
- [x] `src/wallpaper/wallpaper_thumbnail_presenter.h`（声明，并入对应 `.rs`）
- [x] `src/wallpaper/web_wallpaper_host.cpp` → `crates/np-app/src/wallpaper/web_wallpaper_host.rs`
- [x] `src/wallpaper/web_wallpaper_host.h`（声明，并入对应 `.rs`）

## settings（3 个文件）

- [x] `src/settings/web_settings_bridge.cpp` → `crates/np-app/src/settings/web_settings_bridge.rs`
- [x] `src/settings/web_settings_bridge.h`（声明，并入对应 `.rs`）
- [x] `src/settings/web_settings_commands.cpp` → `crates/np-app/src/settings/web_settings_commands.rs`

## taskbar_hook（3 个文件）

- [x] `src/taskbar_hook/taskbar_hook.cpp` → `crates/hook-dll/cpp/taskbar_hook.cpp`（C++/WinRT TAP 原样编入 Rust cdylib；windows-rs 无 XAML 投影且不支持 `XamlCompositionBrushBase` 运行时类。入口 `DllMain` 在 `crates/hook-dll/src/lib.rs`，宿主/协议/注入为 Rust，静态 CRT）
- [x] `src/taskbar_hook/taskbar_hook_protocol.h`（声明，并入对应 `.rs`）
- [x] `src/taskbar_hook/taskview_visibility.h`（声明，并入对应 `.rs`）

## taskbar_dynamic（2 个文件）

- [x] `src/taskbar_dynamic/search_visibility_detector.cpp` → `crates/np-app/src/taskbar_dynamic/search_visibility_detector.rs`
- [x] `src/taskbar_dynamic/search_visibility_detector.h`（声明，并入对应 `.rs`）

## src 根目录（116 个文件）

- [x] `src/atomic_file.cpp` → `crates/np-app/src/atomic_file.rs`
- [x] `src/atomic_file.h`（声明，并入对应 `.rs`）
- [x] `src/autostart_task.cpp` → `crates/np-app/src/autostart_task.rs`
- [x] `src/autostart_task.h`（声明，并入对应 `.rs`）
- [x] `src/calendar_service.cpp` → `crates/np-app/src/calendar_service.rs`
- [x] `src/calendar_service.h`（声明，并入对应 `.rs`）
- [x] `src/category_settings.cpp` → `crates/np-app/src/category_settings.rs`
- [x] `src/category_settings.h`（声明，并入对应 `.rs`）
- [x] `src/collection_popup_layout.h`（声明，并入对应 `.rs`）
- [x] `src/component_preview.cpp` → `crates/np-app/src/component_preview.rs`
- [x] `src/component_preview.h`（声明，并入对应 `.rs`）
- [x] `src/constants.h`（声明，并入对应 `.rs`）
- [x] `src/crashlog.h`（声明，并入对应 `.rs`）
- [x] `src/data_paths.cpp` → `crates/np-app/src/data_paths.rs`
- [x] `src/data_paths.h`（声明，并入对应 `.rs`）
- [x] `src/deployment_context.cpp` → `crates/np-app/src/deployment_context.rs`
- [x] `src/deployment_context.h`（声明，并入对应 `.rs`）
- [x] `src/desktop_hover_rules.h`（声明，并入对应 `.rs`）
- [x] `src/desktop_item_reference_migration.h`（声明，并入对应 `.rs`）
- [x] `src/desktop_window_discovery_rules.h`（声明，并入对应 `.rs`）
- [x] `src/display_topology_refresh.h`（声明，并入对应 `.rs`）
- [x] `src/dock_collection_icon_rules.h`（声明，并入对应 `.rs`）
- [x] `src/dock_drop_rules.h`（声明，并入对应 `.rs`）
- [x] `src/dock_folder_rules.h`（声明，并入对应 `.rs`）
- [x] `src/dock_launch_animation.h`（声明，并入对应 `.rs`）
- [x] `src/dock_magnification.h`（声明，并入对应 `.rs`）
- [x] `src/dock_rename_layout.h`（声明，并入对应 `.rs`）
- [x] `src/dock_settings.cpp` → `crates/np-app/src/dock_settings.rs`
- [x] `src/dock_settings.h`（声明，并入对应 `.rs`）
- [x] `src/dock_settings_rules.h`（声明，并入对应 `.rs`）
- [x] `src/dock_window_preview.cpp` → `crates/np-app/src/dock_window_preview.rs`
- [x] `src/dock_window_preview.h`（声明，并入对应 `.rs`）
- [x] `src/dock_window_rules.h`（声明，并入对应 `.rs`）
- [x] `src/dock_window_transition.cpp` → `crates/np-app/src/dock_window_transition.rs`
- [x] `src/dock_window_transition.h`（声明，并入对应 `.rs`）
- [x] `src/everything_search.cpp` → `crates/np-app/src/everything_search.rs`
- [x] `src/everything_search.h`（声明，并入对应 `.rs`）
- [x] `src/floating_dock_rules.h`（声明，并入对应 `.rs`）
- [x] `src/folder_self_drop_rules.h`（声明，并入对应 `.rs`）
- [x] `src/folder_sort_rules.h` → `crates/np-app/src/folder_sort_rules.rs`
- [x] `src/full_data_backup.cpp` → `crates/np-app/src/full_data_backup.rs`
- [x] `src/full_data_backup.h`（声明，并入对应 `.rs`）
- [x] `src/general_settings.cpp` → `crates/np-app/src/general_settings.rs`
- [x] `src/general_settings.h`（声明，并入对应 `.rs`）
- [x] `src/hotkey_utils.cpp` → `crates/np-app/src/hotkey_utils.rs`
- [x] `src/hotkey_utils.h`（声明，并入对应 `.rs`）
- [x] `src/http_runtime.cpp` → `crates/np-app/src/http_runtime.rs`
- [x] `src/http_runtime.h`（声明，并入对应 `.rs`）
- [x] `src/item_layout_rules.h` → `crates/np-app/src/item_layout_rules.rs`
- [x] `src/item_location.cpp` → `crates/np-app/src/item_location.rs`
- [x] `src/item_location.h`（声明，并入对应 `.rs`）
- [x] `src/json_value.h`（声明，并入对应 `.rs`）
- [x] `src/l10n.cpp` → `crates/np-app/src/l10n.rs`
- [x] `src/l10n.h`（并入 `l10n.rs`）
- [x] `src/language_fallback.h` → `crates/np-app/src/language_fallback.rs`
- [x] `src/layout_storage.cpp` → `crates/np-app/src/layout_storage.rs`
- [x] `src/layout_storage.h`（声明，并入对应 `.rs`）
- [~] `src/main.cpp` → `crates/np-app/src/main.rs`
- [x] `src/menu_fluent_glyphs.h`（声明，并入对应 `.rs`）
- [x] `src/menu_icon_render.cpp` → `crates/np-app/src/menu_icon_render.rs`
- [x] `src/menu_icon_render.h`（声明，并入对应 `.rs`）
- [x] `src/menu_quick_icon.h`（声明，并入对应 `.rs`）
- [x] `src/modern_menu.cpp` → `crates/np-app/src/modern_menu.rs`
- [x] `src/modern_menu.h`（声明，并入对应 `.rs`）
- [x] `src/modern_menu_appearance_rules.h`（声明，并入对应 `.rs`）
- [x] `src/name_pinyin.h`（声明，并入对应 `.rs`）
- [x] `src/navigation_settings.cpp` → `crates/np-app/src/navigation_settings.rs`
- [x] `src/navigation_settings.h`（声明，并入对应 `.rs`）
- [x] `src/personalization.cpp` → `crates/np-app/src/personalization.rs`
- [x] `src/personalization.h`（声明，并入对应 `.rs`）
- [x] `src/popup_animation_rules.h`（声明，并入对应 `.rs`）
- [x] `src/popup_drag_rules.h`（声明，并入对应 `.rs`）
- [x] `src/portable_data_migration.cpp` → `crates/np-app/src/portable_data_migration.rs`
- [x] `src/portable_data_migration.h`（声明，并入对应 `.rs`）
- [x] `src/quick_navigation_animation_rules.h`（声明，并入对应 `.rs`）
- [x] `src/quick_navigation_rules.h`（声明，并入对应 `.rs`）
- [x] `src/resource.h`（声明，并入对应 `.rs`）
- [x] `src/right_click_contract.h`（声明，并入对应 `.rs`）
- [x] `src/search_match.cpp` → `crates/np-app/src/search_match.rs`
- [x] `src/search_match.h`（声明，并入对应 `.rs`）
- [x] `src/settings_window.cpp` → `crates/np-app/src/settings_window.rs` + `settings_window_host.rs` + `settings/wallpaper_settings_commands.rs`（窗口生命周期/回调/持久化；界面按新版权限使用 WebView2，`assets/web-settings` 与 `lang/` 随包分发；壁纸/商店/轮换 WebView 命令、延迟文件夹选择、轮换应用消息与托盘联动已移植）
- [x] `src/settings_window.h`（声明，并入对应 `.rs`）
- [x] `src/shell_context_menu_invoke.h`（声明，并入对应 `.rs`）
- [x] `src/shell_context_menu_site.cpp` → `crates/np-app/src/shell_context_menu_site.rs`
- [x] `src/shell_context_menu_site.h`（声明，并入对应 `.rs`）
- [x] `src/shell_file_operation_worker.cpp` → `crates/np-app/src/shell_file_operation_worker.rs`
- [x] `src/shell_file_operation_worker.h`（声明，并入对应 `.rs`）
- [x] `src/shell_item_visibility.h`（声明，并入对应 `.rs`）
- [x] `src/shortcut_application_rules.h`（声明，并入对应 `.rs`）
- [x] `src/single_instance.cpp` → `crates/np-app/src/single_instance.rs`
- [x] `src/single_instance.h`（声明，并入对应 `.rs`）
- [x] `src/steam_workshop_source.cpp` → `crates/np-app/src/steam_workshop_source.rs`
- [x] `src/steam_workshop_source.h`（声明，并入对应 `.rs`）
- [x] `src/steam_workshop_sync.cpp` → `crates/np-app/src/steam_workshop_sync.rs`
- [x] `src/steam_workshop_sync.h`（声明，并入对应 `.rs`）
- [x] `src/system_snapshot.cpp` → `crates/np-app/src/system_snapshot.rs`
- [x] `src/system_snapshot.h`（声明，并入对应 `.rs`）
- [x] `src/types.h`（声明，并入对应 `.rs`）
- [x] `src/ui_animation_scheduler.cpp` → `crates/np-app/src/ui_animation_scheduler.rs`
- [x] `src/ui_animation_scheduler.h`（声明，并入对应 `.rs`）
- [x] `src/ui_animation_scheduler_rules.h`（声明，并入对应 `.rs`）
- [x] `src/ui_theme.cpp` → `crates/np-app/src/ui_theme.rs`
- [x] `src/ui_theme.h`（声明，并入对应 `.rs`）
- [x] `src/utils.cpp` → `crates/np-app/src/utils.rs`
- [x] `src/utils.h`（声明，并入对应 `.rs`）
- [x] `src/widget_engine.cpp` → `crates/np-app/src/widget_engine.rs`（核心 Lua 运行时已接入：沙箱/配额、draw/layout/storage/widget/sys 基础 API、D2D 回放、实例存储与热重载；`ui.button/toggle/progress/scrollArea/virtualList` 与指针/滚轮路由已接入，文本框绘制/聚焦、键盘与 IME 编辑、选区高亮/组合文本下划线/光标内联绘制与多行滚动跟随均已接入；`widget.setTimer/cancelTimer` 与宿主调度器、manifest 刷新定时器、`onTimer`/`onHidden` 失效重绘、`draw.fa`/`draw.fluent` 内嵌字体图标已接入；`widget.openPanel/closePanel` 与 `renderPanel` 面板绘制、宿主回调已接入（面板指针/滚轮路由此前已就绪）；`TickRuntime` 已接入 2.5 秒可见性超时与系统/媒体快照变更失效；`desktop.*`（items/selection/find/findApplications/open/reveal/refresh）、`everything.search`、`sys.*` 快照与通知配额、`media.*`、`widget.setTitle/openSettings/invalidate/editText`、`http.request/cancel`（异步服务、每组件并发上限与缓存、`onHttpResponse` 回调）已接入；`calendar.*`（选中日期/日期信息/事件增删改查、提醒通知、`onCalendarChanged`）已接入；`draw.image/icon`（包内资源安全解析、WIC 解码与 128/512 缓存及设备切换失效、异步 Shell 图标加载线程、失败集与预览模拟图标）已接入；`ui.focusInput` 宿主焦点桥（搜索框失焦/IME 位置）、`onSelected`/`onOpen`/`onLanguageChanged`、脚本上下文菜单（`getContextMenu`/`onMenu`）、实例删除存储清理（`DeleteWidgetInstance`）与语言切换重载已接入；manifest 与脚本声明的 `settings`/`presets` 默认值（`FindDeclaredDefaultValue`，JSON + Lua 解析、`storage.get` 与宿主输入回退）已接入；`NotifyDesktopChanged`（桌面重载/应用索引通知、图标缓存清空）、`GetWidgetErrors/ClearWidgetErrors/GetWidgetDiagnostics/GetSystemSnapshotError` 已接入；`imgui.*`（text/textWrapped/separator/sameLine/settingRow/spacing/collapsingHeader/treeNode/treePop/button/input/inputText/checkbox/colorEdit3/sliderFloat/sliderInt/combo/selectable/radio/beginDisabled/endDisabled）由设置窗口的 Slint 组件编辑器回放 `imguiRender()` 驱动）
- [x] `src/widget_engine.h`（声明，并入对应 `.rs`；`crates/np-app/src/widget_engine/runtime.rs`）
- [x] `src/widget_package.cpp` → `crates/np-app/src/widget_package.rs`
- [x] `src/widget_package.h`（声明，并入对应 `.rs`）
- [x] `src/widget_package_paths.cpp` → 并入 `crates/np-app/src/widget_package.rs`
- [x] `src/widget_preview_scene.cpp` → `crates/np-app/src/widget_preview_scene.rs`
- [x] `src/widget_preview_scene.h`（声明，并入对应 `.rs`）
- [x] `src/widget_preview_scene_model.cpp` → `crates/np-app/src/widget_preview_scene_model.rs`
- [x] `src/widget_scroll_rules.h`（声明，并入对应 `.rs`）
- [x] `src/widget_spacing_rules.h`（声明，并入对应 `.rs`）
- [x] `src/widget_visibility_rules.h`（声明，并入对应 `.rs`）
