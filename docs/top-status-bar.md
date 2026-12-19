# 独立顶部状态栏与轻量监控模块设计（Top Status Bar & Telemetry Strip）

状态：设计稿，未实现。项目按当前 `crates/np-app` 的实际结构编写。

## 0. 范围与分期

| 阶段 | 内容 | 目的 |
| --- | --- | --- |
| **MVP-0（建议先落）** | 悬浮胶囊顶栏 + CPU / 内存 / 时钟 + 开关 + 退出恢复 + 基础多屏/DPI | 先跑通生命周期、渲染、采集与清理闭环 |
| MVP-1 | 贴顶预留（AppBar）+ 全屏避让 + 活动窗口标题 + 网速 | 补齐核心体验 |
| MVP-2 | 三种任务栏联动模式 + GPU + 设置页热更新 | 完整产品化 |

已决定的方向：
- 渲染复用现有 `IDCompositionSurface + D2D1DeviceContext` 路线（与浮动 Dock 一致），不引入 Slint/WebView 窗口；Slint 只继续服务设置页。
- 采集重新做成独立 Provider，不直接把现有 `SystemSnapshotService`（固定 1s 同时采样媒体会话）塞进顶栏；但把可复用的 Win32 采样函数提取到共享模块，避免两套逻辑漂移。
- 默认关闭（`enabled: false`），避免升级后突然改变桌面布局。

---

## 1. 架构与目录拆分

```
┌──────────────────────────────────────────────────────────────┐
│ app/app_top_bar.rs (DesktopApp 集成：启动/退出/消息/定时器)   │
└───────────────┬───────────────────────────────┬──────────────┘
                │                               │
        ┌───────▼────────┐              ┌───────▼──────────────┐
        │ telemetry/     │              │ top_bar/             │
        │ Provider 层    │              │ 配置/状态/主题/渲染   │
        │ 独立线程+快照   │              │ 窗口/几何/动效        │
        └───────┬────────┘              └───────┬──────────────┘
                │ 共享采样原语                    │
        ┌───────▼────────┐              ┌───────▼──────────────┐
        │ system_snapshot│              │ platform/            │
        │ (现有 Lua 组件) │              │ AppBar / Taskbar /   │
        └────────────────┘              │ 全屏与显示器         │
                                        └──────────────────────┘
```

### 目录（全部在 `crates/np-app/src/`）

| 文件 | 职责 |
| --- | --- |
| `telemetry/mod.rs` | `TelemetryHub`、`Provider` trait、`ProviderCell`、后台线程启停、脏标记合并 |
| `telemetry/sample.rs` | 从 `system_snapshot.rs` 提取的纯采样函数：CPU 时间差分、内存、网卡累计流量、格式化公共定义 |
| `telemetry/providers/cpu.rs` | CPU 使用率，1.5~2s，首次采样建基线不显示数值 |
| `telemetry/providers/memory.rs` | 内存占用/总量/百分比，2s |
| `telemetry/providers/network.rs` | `GetIfTable2` 累计字节差分 / 实际 `Instant` 间隔，1s |
| `telemetry/providers/active_window.rs` | 前台窗口标题；事件驱动优先，400ms 轻量轮询兜底 |
| `telemetry/providers/clock.rs` | 本机时间/日期，按下一个整秒/整分边界睡眠，不空转 |
| `telemetry/format.rs` | 数值格式（百分比、GB、速率）、稳定宽度槽位、文本布局缓存键 |
| `top_bar/mod.rs` | 对外门面 `TopBarController`（start/stop/reload/on_display_change/on_foreground） |
| `top_bar/settings.rs` | `TopBarSettings` serde 读写、默认值、热更新 diff |
| `top_bar/state.rs` | 状态机 `TopBarState`、降级项状态 |
| `top_bar/geometry.rs` | 多屏/DPI 坐标、悬浮胶囊与贴顶矩形计算 |
| `top_bar/theme.rs` | 浅/深主题 Token（色、圆角、高度、间距、动效时长 120~240ms） |
| `top_bar/window.rs` | `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP` HWND、DComp 表面、消息处理 |
| `top_bar/render.rs` | 三段式布局、微胶囊、悬停 tint、稳定数字、过渡动画 |
| `top_bar/platform_appbar.rs` | `SHAppBarMessage` 注册/预留/释放，`AppBarGuard` RAII |
| `top_bar/platform_taskbar.rs` | 任务栏联动模式（keep / autoHide / blend）与原始状态恢复标记 |
| `top_bar/platform_monitor.rs` | 显示器枚举/活动屏解析/全屏窗口判定（复用 `SetWinEventHook` 现有前台监控） |
| `app/app_top_bar.rs` | `impl DesktopApp` 集成方法：初始化、定时器、`WM_DISPLAYCHANGE`/`WM_DPICHANGED`/`TaskbarCreated`、清理 |

### 现有基础设施复用点

- 窗口风格/DPI 缩放：`floating_dock_rules.rs` 的 `WINDOW_EX_STYLE`、`scale_edge_swipe_dip`（内部 `MulDiv`）。
- 玻璃/面板绘制：`desktop_backdrop_compositor`、`app_glass_render.rs`、`app_host.rs::draw_widget_panel_background`、`app_render_primitives.rs::cached_brush`。
- 文本：`app_text_render.rs` 的 DWrite 布局/省略；`dwrite_factory` 已存在。
- 定时器：`app_timer_dispatch.rs` 新增 `TOP_BAR_TIMER_ID`（250ms UI tick，仅检查脏标记与全屏状态）；采样不在 UI 线程。
- 前台事件：`app_taskbar_integration.rs` 已安装 `SetWinEventHook(EVENT_SYSTEM_FOREGROUND/…)`，顶栏只订阅其通知，不另开钩子。
- 任务栏自动隐藏：`dock_settings.rs` 的 `is_system_taskbar_auto_hide_enabled` / `set_system_taskbar_auto_hide_enabled`（ABM_GETSTATE/ABM_SETSTATE）。顶栏必须与现有 Dock 的 `system_taskbar_original_auto_hide` 协调，见 §2.5。
- 前台窗口全屏判定：`wallpaper/video_wallpaper_player.rs::foreground_app_state` 思路，改为按当前显示器矩形判定，排除桌面/Shell/自身窗口。
- 配置读写风格：`dock_settings.rs` / `general_settings.rs` + `atomic_file`。

### 配置（`data/NeatPane.topbar.json`）

```json
{
  "schemaVersion": 1,
  "enabled": false,
  "mode": "floatingCapsule",
  "monitor": "activeWindow",
  "heightDip": 34,
  "capsuleWidthDip": 380,
  "itemOrder": ["cpu", "memory", "net", "clock"],
  "providers": {
    "cpu":          { "enabled": true,  "intervalMs": 1500 },
    "memory":       { "enabled": true,  "intervalMs": 2000 },
    "network":      { "enabled": false, "intervalMs": 1000 },
    "activeWindow": { "enabled": false, "intervalMs": 400  },
    "clock":        { "enabled": true,  "intervalMs": 1000 }
  },
  "theme": "followPersonalization",
  "taskbar": { "mode": "keep" },
  "fullscreen": { "policy": "hide" },
  "showActiveWindow": false,
  "showControlEntry": true
}
```

- `mode`: `floatingCapsule`（悬浮胶囊）| `floatingBar`（通栏悬浮）| `appBar`（贴顶预留工作区）。
- `monitor`: `primary` | `activeWindow` | `cursor` | 显示器设备 id。
- `theme`: `followPersonalization` | `system` | `light` | `dark`。
- 所有采样间隔下限钳制到 `MIN_INTERVAL_MS`（CPU/内存 500ms，网络 500ms，活动窗口 150ms，时钟 500ms），防止配置写坏导致热转。

---

## 2. 状态机与降级/恢复时序

### 2.1 顶栏窗口状态机

```
                 enable(settings)
   Disabled ─────────────────────► Initializing
      ▲                               │ create hwnd ok
      │ disable / fatal               ▼
      │                         FloatingActive ◄──────────┐
      │                          │    ▲   │               │
      │              (mode=appBar)│    │   │fullscreen     │ restore
      │                          ▼    │   ▼               │
      │                       AppBarReserved         FullscreenAvoided
      │                          │    ▲                   │
      │       display change ────┘    └─── re-query       │
      └──────────────────────────── MonitorRebinding ◄────┘
```

- 正交维度：每个 Provider 自身状态 `Ok / Stale / Failed`；某项失败只影响该项占位，不改变窗口状态。
- `MonitorRebinding` 是短暂过渡态（去抖 250ms），期间保持旧表面显示，完成后一次重排，不闪烁。
- 失败路径：HWND/DComp 创建失败 → 记录诊断日志，回到 `Disabled` 并把 `enabled` 健康状态记为降级，不弹窗、不影响桌面主体。

### 2.2 启动

1. `app_lifecycle` 创建主窗口完成后调用 `self.top_bar_init()`。
2. 读取配置；`enabled=false` 则直接结束。
3. `platform_taskbar::recover_stale_marker()`：如果上次异常退出留下恢复标记，这里先恢复任务栏原状态（§2.5）。
4. 构建 `TelemetryHub`：只为启用项启动线程；CPU 首次采样只建基线。
5. 确定目标显示器与几何 → 创建 HWND + DComp 表面 → 若 `appBar` 先 `AppBarGuard::register` 再 `reserve`（`ABM_QUERYPOS` → `ABM_SETPOS`）。
6. 渲染第一帧后 `ShowWindow(SW_SHOWNOACTIVATE)`，设置脏标记，启动 250ms UI tick。

### 2.3 多屏切换 / 显示器热插拔

1. `WM_DISPLAYCHANGE`、`WM_DPICHANGED`、`WM_SETTINGCHANGE` 或前台窗口事件触发 `notify_display_dirty()`。
2. 锁存脏标记，250ms 去抖后进入 `MonitorRebinding`。
3. 重新枚举显示器（复用 `utils.rs::enum_grid_page_monitor_proc` 同款 `EnumDisplayMonitors/GetMonitorInfoW/GetDpiForMonitor`）。
4. 若目标屏被拔掉：`monitor` 为指定 id 时回退到主屏；为 `activeWindow` 时回退到当前前台窗口所在屏；总为空时回到 `Disabled`。
5. 新旧 DPI 不同：按新 DPI 重算物理像素尺寸；尺寸变化才重建 DComp 表面，否则只重排。
6. `appBar` 模式先 `ABM_SETPOS` 到新屏，旧屏的预留自动释放（`ABM_QUERYPOS` 以新 `rc` 重新提交）。
7. 更新 `last_monitor_id / last_dpi`，恢复窗口可见并重绘一次。

坐标约定：NeatPane 进程按 Per-Monitor DPI Aware 运行，所有 Win32/显示器矩形都使用物理像素、虚拟桌面坐标系（左上屏可能为负坐标）；不要假设主屏 `(0,0)`。DIP 到像素统一用 `MulDiv(value, dpi.max(96) as i32, 96)`。

### 2.4 全屏避让

1. 触发源：现有 `EVENT_SYSTEM_FOREGROUND` 钩子 + UI tick 内 500ms 轻量兜底检查（防止无事件的无边框切换）。
2. 判定：前台窗口 `IsWindowVisible`、非最小化、非桌面/Shell/`NeatPane*` 自身类、其窗口矩形覆盖当前目标显示器 `rcMonitor`（四边容差 2px，且不是普通最大化——与 `wallpaper/video_wallpaper_player.rs` 规则一致）；可叠加 `SHQueryUserNotificationState == QUNS_RUNNING_D3D_FULL_SCREEN` 作为独占全屏补充。
3. 进入：`floating*` 模式执行 `SetWindowPos(HWND_NOTOPMOST, SWP_NOACTIVATE)` 并可 160ms 淡出隐藏；`appBar` 模式隐藏顶栏但**保留**工作区预留（避免全屏切换时 WorkArea 抖动；全屏窗口本身不依赖 WorkArea）。
4. 退出：前台恢复到非全屏窗口后，按 `fullscreen.policy` 恢复 `HWND_TOPMOST` + 显示，重新 `ABM_SETPOS` 校验一次预留。
5. 多屏：只对顶栏所在的显示器上的全屏窗口响应；另一块屏全屏不影响。

### 2.5 任务栏联动与异常退出恢复

| 模式 | 行为 | 恢复要求 |
| --- | --- | --- |
| `keep` | 不改系统任务栏；顶栏以 `work_area` 为边界避让（任务栏在顶部时顶栏自动下移） | 无需恢复 |
| `autoHide` | 记录原始 `ABS_AUTOHIDE`，调用 `set_system_taskbar_auto_hide_enabled(true)` | 退出/关闭联动时恢复原值 |
| `blend` | 不改任务栏显隐；顶栏通栏、背景取任务栏同色半透，保留 hook-DLL 动态任务栏作为兜底 | 无需恢复 |

实现约束：
- 与 Dock 的 `system_taskbar_original_auto_hide` 合并为一个所有者判断：只有“顶栏把 false 改成 true”时，顶栏才记录 `changed_by_topbar = true`；若 Dock 已要求自动隐藏则顶栏不重复接管，也不覆盖 Dock 的恢复值。
- 不结束/重启 `explorer.exe`，不卸载托盘、不改输入法；`TaskbarCreated` 广播到达时重新 `AppBarGuard::register + reserve` 并重新应用模式。
- 正常退出：`WM_QUERYENDSESSION` / `WM_ENDSESSION` / `WM_CLOSE` / `WM_DESTROY` 顺序执行 `shutdown_top_bar()`：停 Provider 线程（`stop=true` + `Condvar::notify_all` + `join`）→ `AppBarGuard::release()`（`ABM_REMOVE`）→ 恢复任务栏 auto-hide → 删除恢复标记 → 销毁 HWND 与 DComp 资源。
- 异常退出（崩溃/强杀）：进程死亡后 Shell 会自动清理 AppBar 注册，但任务栏 auto-hide 是系统设置不会自动恢复。因此在改成 `autoHide` 前，用 `atomic_file` 写 `data/NeatPane.topbar-recovery.json`：
  ```json
  { "originalAutoHide": false, "changedByTopBar": true, "pid": 1234 }
  ```
  下次启动时 `recover_stale_marker()` 先恢复任务栏并删除标记；正常退出时删除标记。

### 2.6 采集超时 / 异常

- 每个 Provider 独立线程 + `catch_unwind`；UI 通过 `try_lock` 读快照，永不阻塞渲染线程。
- 每次成功采样更新 `updated_at`；UI 判定 `now - updated_at > 3 × interval + 500ms` 即显示 `—` 占位（`Stale`）。
- 采样失败：指数退避重试（`interval × 2^failures`，上限 30s），日志按状态变化节流（首次失败与恢复各一条，避免刷日志），恢复后自动清除占位。
- 耗时保护：worker 记录单次 `sample()` 耗时；超过 `interval / 2` 写 warning 并在 UI 保持上一有效值到超时阈值（不显示半截数据）。

---

## 3. 核心接口与关键代码

以下代码按 windows 0.62 / 当前项目风格编写，省略 D2D 细节处复用现有 `draw_d2d_text_ellipsis`、`cached_brush` 等。

### 3.1 Provider 层：节流、隔离、占位

```rust
// telemetry/mod.rs
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub const MIN_INTERVAL_MS: u64 = 150;

pub struct ProviderCell<T> {
    state: Mutex<SampleState<T>>,
    dirty: AtomicBool,
    on_dirty: Arc<dyn Fn() + Send + Sync>,
}

pub struct SampleState<T> {
    pub value: Option<T>,
    pub updated_at: Option<Instant>,
    pub error: Option<String>,
}

pub trait Provider: Send + 'static {
    type Output: Clone + Send + 'static;
    fn name(&self) -> &'static str;
    fn sample(&mut self) -> Result<Self::Output, String>;
    fn publish(&self, result: Result<Self::Output, String>, now: Instant);
}

pub struct ProviderControl {
    stop: Arc<(Mutex<bool>, Condvar)>,
    interval_ms: Arc<AtomicU64>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl ProviderControl {
    pub fn set_interval_ms(&self, ms: u64) {
        self.interval_ms.store(ms.max(MIN_INTERVAL_MS), Ordering::Relaxed);
    }
    pub fn stop(&mut self) {
        if let Some(join) = self.join.take() {
            let (lock, cvar) = &*self.stop;
            if let Ok(mut stop) = lock.lock() {
                *stop = true;
                cvar.notify_all();
            }
            let _ = join.join();
        }
    }
}

impl Drop for ProviderControl {
    fn drop(&mut self) { self.stop(); }
}

pub fn spawn_provider<P: Provider>(mut provider: P, initial_interval_ms: u64) -> ProviderControl {
    let stop = Arc::new((Mutex::new(false), Condvar::new()));
    let interval_ms = Arc::new(AtomicU64::new(initial_interval_ms.max(MIN_INTERVAL_MS)));
    let stop_thread = Arc::clone(&stop);
    let interval_thread = Arc::clone(&interval_ms);
    let join = std::thread::Builder::new()
        .name(format!("np-telemetry-{}", provider.name()))
        .spawn(move || {
            let mut failures = 0u32;
            let mut next_tick = Instant::now(); // 首次立即建基线
            loop {
                let interval = Duration::from_millis(interval_thread.load(Ordering::Relaxed));
                let now = Instant::now();
                if now < next_tick {
                    // Condvar 等待：stop/间隔变更可立即唤醒，不轮询
                    let (lock, cvar) = &*stop_thread;
                    let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                    if *guard { break; }
                    let wait = (next_tick - now).min(Duration::from_millis(250));
                    let _ = cvar.wait_timeout(guard, wait).unwrap_or_else(|e| e.into_inner());
                    continue;
                }
                let started = Instant::now();
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    provider.sample()
                }));
                let elapsed = started.elapsed();
                let sampled_at = Instant::now();
                match result {
                    Ok(Ok(value)) => {
                        failures = 0;
                        provider.publish(Ok(value), sampled_at);
                        next_tick = sampled_at + interval;
                    }
                    Ok(Err(message)) => {
                        failures = failures.saturating_add(1);
                        provider.publish(Err(message), sampled_at);
                        let backoff = interval * (1u32 << failures.min(4));
                        next_tick = sampled_at + backoff.min(Duration::from_secs(30));
                    }
                    Err(_) => {
                        failures = failures.saturating_add(1);
                        provider.publish(Err("provider panicked".into()), sampled_at);
                        next_tick = sampled_at + Duration::from_secs(5);
                    }
                }
                if elapsed > interval / 2 {
                    crate::utils::write_diagnostic_log_entry(
                        &format!("TopBar provider {} slow: {:?}", provider.name(), elapsed),
                        crate::utils::DiagnosticLogLevel::Warning,
                    );
                }
            }
        })
        .expect("spawn telemetry provider");
    ProviderControl { stop, interval_ms, join: Some(join) }
}

/// UI 读取：TryLock + 过期检测，过期或失败返回 None → 渲染为占位符 `—`。
pub fn read_fresh<T: Clone>(cell: &ProviderCell<T>, interval_ms: u64) -> Option<T> {
    let state = cell.state.try_lock().ok()?;
    let value = state.value.as_ref()?.clone();
    if state.error.is_some() { return None; }
    let updated = state.updated_at?;
    let stale_after = Duration::from_millis(interval_ms.saturating_mul(3).saturating_add(500));
    (updated.elapsed() <= stale_after).then_some(value)
}
```

`publish` 实现（每个 Provider 相同）：

```rust
pub(crate) fn publish_to<T: Clone>(cell: &ProviderCell<T>, result: Result<T, String>, now: Instant) {
    let mut state = cell.state.lock().unwrap_or_else(|e| e.into_inner());
    match result {
        Ok(value) => { state.value = Some(value); state.error = None; }
        Err(message) => { state.error = Some(message); }
    }
    state.updated_at = Some(now);
    drop(state);
    if !cell.dirty.swap(true, Ordering::AcqRel) {
        (cell.on_dirty)(); // 合并 PostMessage，避免采样抖动刷消息
    }
}
```

### 3.2 CPU / 内存 / 网络 / 时钟采样要点

```rust
// CPU：GetSystemTimes（kernel 含 idle）
fn sample_cpu(prev: &mut Option<(u64, u64, u64)>) -> Result<f32, String> {
    let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }
        .map_err(|e| format!("GetSystemTimes: {e}"))?;
    let current = (ft(idle), ft(kernel), ft(user));
    let Some((pidle, pkernel, puser)) = prev.replace(current) else { return Ok(0.0); };
    let total = current.1.wrapping_sub(pkernel).wrapping_add(current.2.wrapping_sub(puser));
    if total == 0 { return Ok(0.0); }
    let idle_delta = current.0.wrapping_sub(pidle);
    Ok((((total.saturating_sub(idle_delta)) as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32)
}

// 内存：GlobalMemoryStatusEx，一次调用，无分配
let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
unsafe { GlobalMemoryStatusEx(&mut status) }.map_err(|e| e.to_string())?;
let used = status.ullTotalPhys - status.ullAvailPhys;

// 网络：GetIfTable2 累计计数，按实际经过时间求速率，排除 loopback / 非 Up / 未连接
let elapsed = now.duration_since(prev_time).as_secs_f64().max(0.001);
let down = (rx.saturating_sub(prev_rx) as f64 / elapsed) as u64;
let up   = (tx.saturating_sub(prev_tx) as f64 / elapsed) as u64;
```

- 时钟 Provider 不每秒固定 `sleep(1000)`，而是计算到下一个显示边界（默认整分；显示秒时整秒）的时长，避免累计漂移；使用 `GetLocalTime` 时区跟随系统。
- 活动窗口 Provider：若已有前台钩子回调，直接推送 HWND，读取 `GetWindowTextW`（先 `GetWindowTextLengthW` 分配）；过滤桌面/Shell/自身类；标题截断交给渲染层按像素宽度省略，Provider 不截断。
- `system_snapshot.rs` 与 `telemetry/sample.rs` 共享 `read_cpu_times/read_memory/read_network_totals` 纯函数，现有 Lua 组件行为不变。

### 3.3 数值格式化与不抖动

```rust
// telemetry/format.rs
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ValueWidth { Percent, Bytes, Rate }

/// 先格式化为右对齐字符串；宽度槽位在样式加载时按模板测一次。
pub fn format_percent(value: f32) -> String {
    format!("{}%", value.clamp(0.0, 100.0).round() as u32)
}

pub fn format_bytes_compact(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1024.0 && unit < UNITS.len() - 1 { v /= 1024.0; unit += 1; }
    if unit == 0 { format!("{bytes} B") }
    else if v >= 100.0 { format!("{v:.0} {}", UNITS[unit]) }
    else if v >= 10.0 { format!("{v:.1} {}", UNITS[unit]) }
    else { format!("{v:.2} {}", UNITS[unit]) }
}
```

- **宽度稳定**：`theme` 加载时用 `IDWriteTextLayout::GetMetrics` 测模板 `["0%", "88%", "100%"]`、`["0 B", "99.9 MB", "100 GB"]`、`["↓ 0 B/s", "↓ 99.9 MB/s", "↑ 100 MB/s"]`，取最大宽度作为每个数值槽位的固定像素宽。值区域用 `DWRITE_TEXT_ALIGNMENT_TRAILING` 右对齐，槽位宽度不随数值变化，周围的胶囊与分隔位置完全稳定。
- **等宽数字**：`render.rs` 对数字用固定字宽绘制 `draw_tabular_text`：首次以 `IDWriteTextLayout` 测量 `'0'..='9'` 的 advance，取最大值作为数字格宽；按字符逐个布局并固定步进，非数字字符用自身宽度。文本布局用 `HashMap<(String, u8/*theme*/, u16/*px*/), IDWriteTextLayout>` 缓存，值变化才重建，帧间零分配。
- 统一数值格式：百分比整数、内存 `used / total` 用紧凑单位并保留一个稳定槽位，网速 `↓/↑` 分别独立槽位，避免上下行位数互相推挤。

### 3.4 多屏坐标与 AppBar 预留

```rust
// top_bar/geometry.rs
#[derive(Clone, Copy, Debug)]
pub struct MonitorRect { pub monitor: RECT, pub work: RECT, pub dpi_x: u32, pub dpi_y: u32 }

pub fn dip_to_px(value: i32, dpi: u32) -> i32 {
    unsafe { MulDiv(value, dpi.max(96) as i32, 96) }.max(1)
}

/// 悬浮胶囊：位于目标屏 work_area 顶部居中（任务栏在顶部时自动让开）。
pub fn floating_capsule_rect(mon: &MonitorRect, height_dip: i32, width_dip: i32, top_gap_dip: i32) -> RECT {
    let height = dip_to_px(height_dip, mon.dpi_y);
    let width = dip_to_px(width_dip, mon.dpi_x).min((mon.work.right - mon.work.left).max(1));
    let gap = dip_to_px(top_gap_dip, mon.dpi_y);
    let left = mon.work.left + ((mon.work.right - mon.work.left) - width) / 2;
    RECT { left, top: mon.work.top + gap, right: left + width, bottom: mon.work.top + gap + height }
}

/// 贴顶 AppBar：ABM_QUERYPOS 询问允许区域，再修正厚度边后 ABM_SETPOS。
pub fn reserve_appbar(hwnd: HWND, mon: &MonitorRect, height_dip: i32, edge: u32) -> Option<RECT> {
    let thickness = dip_to_px(height_dip, mon.dpi_y);
    let mut data = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hwnd, uEdge: edge,
        rc: RECT { left: mon.monitor.left, top: mon.monitor.top, right: mon.monitor.right, bottom: mon.monitor.top + thickness },
        ..Default::default()
    };
    unsafe { SHAppBarMessage(ABM_QUERYPOS, &mut data) };
    match edge {
        ABE_TOP => { data.rc.bottom = data.rc.top + thickness; }
        ABE_BOTTOM => { data.rc.top = data.rc.bottom - thickness; }
        ABE_LEFT => { data.rc.right = data.rc.left + thickness; }
        ABE_RIGHT => { data.rc.left = data.rc.right - thickness; }
        _ => return None,
    }
    unsafe { SHAppBarMessage(ABM_SETPOS, &mut data) };
    Some(data.rc)
}

pub struct AppBarGuard { hwnd: HWND, callback_message: u32, registered: bool }

impl AppBarGuard {
    pub fn register(hwnd: HWND, callback_message: u32) -> Option<Self> {
        let mut data = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hwnd, uCallbackMessage: callback_message, ..Default::default()
        };
        (unsafe { SHAppBarMessage(ABM_NEW, &mut data) } != 0).then_some(
            Self { hwnd, callback_message, registered: true })
    }
    pub fn release(&mut self) {
        if self.registered {
            let mut data = APPBARDATA {
                cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                hwnd: self.hwnd, ..Default::default()
            };
            unsafe { SHAppBarMessage(ABM_REMOVE, &mut data) };
            self.registered = false;
        }
    }
}
impl Drop for AppBarGuard { fn drop(&mut self) { self.release(); } }
```

- 监听 AppBar 回调消息：`wParam == ABN_POSCHANGED` 时延迟 50ms 重新 `reserve_appbar`（避免 Explorer 启动阶段递归抖动）。
- 监听 `TaskbarCreated`（主窗口已 `RegisterWindowMessageW`）：重建 AppBar 注册并重算 `work_area`，不需要重启进程。

### 3.5 渲染与主题 Token

```rust
// top_bar/theme.rs
pub struct ThemeTokens {
    pub surface_rgba: [f32; 4],   // 浅：#F4F7FB/0.72；深：#1C2027/0.78
    pub stroke_rgba: [f32; 4],    // 1px，浅 0.55 白 / 深 0.10 白
    pub text_rgba: [f32; 4],
    pub muted_rgba: [f32; 4],
    pub accent_rgba: [f32; 4],
    pub hover_tint_rgba: [f32; 4],
    pub radius: f32,              // 胶囊 round 高度/2；贴顶 0
    pub shadow_alpha: f32,
    pub hover_ms: f32,            // 140
    pub reveal_ms: f32,           // 180
    pub height_dip: f32,
    pub horizontal_padding: f32,
    pub item_gap: f32,
}
```

- 浅色：低饱和半透微霜底 + 1px 柔和描边 + 8~14px 轻阴影；深色：对应半透明深灰，不使用纯黑 `#000` 与高饱和发光。
- 绘制顺序：阴影（可选 dispatch 层）→ 表面圆角矩形（复用 `draw_d2d_rounded_rectangle` 缓存画刷）→ 1px 描边 → 三段内容。
- 悬停：胶囊项 `tint_alpha = ease_out(now - hover_start, 140ms)`，只改填充 alpha 与边框亮度；非法/占位数值用 muted 色，不闪红。
- 过渡用现有 `UiAnimationScheduler` 驱动：仅在悬停/显隐期间每帧 invalidate；空闲时不重绘。数值变化（每 1~2s）只触发一次 `invalidate_top_bar(false)` 异步重绘。

### 3.6 清理与异常恢复

```rust
// app/app_top_bar.rs
impl DesktopApp {
    pub(crate) fn top_bar_shutdown(&mut self) {
        // 1. 停 UI 定时器与动画 token
        if !self.hwnd.0.is_null() {
            unsafe { let _ = KillTimer(Some(self.hwnd), TOP_BAR_TIMER_ID); }
        }
        // 2. 停所有 Provider（Drop 也会兜底）
        if let Some(hub) = self.top_bar.hub.take() { hub.stop_all(); }
        // 3. 先释放 AppBar 预留，再恢复任务栏，再删恢复标记
        if let Some(mut guard) = self.top_bar.app_bar.take() { guard.release(); }
        crate::top_bar::platform_taskbar::release_and_restore(
            &mut self.top_bar.taskbar_lease,
        );
        // 4. 销毁窗口与 DComp 资源
        if let Some(window) = self.top_bar.window.take() { window.destroy(); }
        self.top_bar.state = TopBarState::Disabled;
    }
}

impl Drop for DesktopApp { /* 或 request_exit / on_destroy 中调用 top_bar_shutdown */ }
```

- 删除 `data/NeatPane.topbar-recovery.json` 必须在 `release_and_restore` 成功后；恢复失败保留文件下次重试。
- 顺序固定：**停线程 → 释放 AppBar → 恢复任务栏 → 删标记 → 销毁窗口**，反过来会在窗口销毁时产生额外的 `ABN_POSCHANGED` 回调。
- 任务栏恢复使用 `system_taskbar_original_auto_hide` 时做所有权判断（`changed_by_topbar`），不覆盖 Dock 已恢复的值。

### 3.7 热更新接入

```rust
// top_bar/controller.rs
pub fn apply_settings_diff(&mut self, next: TopBarSettings) {
    let prev = std::mem::replace(&mut self.settings, next);
    // 只重启开关/间隔变化的 Provider，其余线程保持运行
    self.hub.reconfigure(&self.settings.providers);
    if prev.mode != self.settings.mode || prev.monitor != self.settings.monitor {
        self.rebind_monitor_only(); // 不重建 HWND，除非像素尺寸变化
    }
    self.theme = ThemeTokens::resolve(&self.settings); // 若 token 未变则直接返回
    if prev.item_order != self.settings.item_order || prev.theme != self.settings.theme {
        self.invalidate_once(); // 单次重绘，无白帧
    }
    save_top_bar_settings(&self.settings);
}
```

- 设置页/托盘开关只调 `apply_settings_diff`；主题跟随监听现有 `personalization` 变更回调 + 注册表 `AppsUseLightTheme`（`system` 模式）。
- 字号/DPR 变化走同一 `relayout()`，文本布局缓存按 `(text, style_key)` 键自动失效。

---

## 4. 自检清单

| 项目 | 验收方式 |
| --- | --- |
| **自身 CPU/内存开销** | 顶栏空闲（无悬停、无变化）时进程 `GetProcessTimes` delta 采样 ≤ 0.3% 单核、常驻内存增量 ≤ 15MB；用 Process Explorer 观察 CPU 使用率；确认空闲无持续 `WM_PAINT`（只每 1s 时钟/数值变化重绘一次） |
| **数值不抖动** | 录制 10 秒 CPU 在 `9% ↔ 10% ↔ 100%` 跳变：胶囊宽度、相邻项 x 坐标像素级不变；每个数字格的 advance 相等 |
| **多屏与混合 DPI** | 100% / 125% / 150% / 200% 主副屏；副屏在左侧（负坐标）与上方；`WM_DPICHANGED` 拖屏后无裁切、无 1px 缝隙、胶囊居中正确；拔掉目标屏回到主屏 |
| **全屏让出** | 无边框全屏游戏、F11 浏览器全屏、全屏视频、多屏中另一屏全屏（顶栏不应隐藏）；退出全屏后 240ms 内恢复；确认全屏窗口不再被顶栏 TopMost 覆盖 |
| **AppBar 工作区** | `keep` 模式顶栏位于任务栏下方不重叠；`appBar` 模式 `GetMonitorInfoW.rcWork` 预留高度正确；切换任务栏位置/自动隐藏后 `ABN_POSCHANGED` 重排正确 |
| **退出与异常恢复** | 正常退出、托盘退出、任务管理器结束进程、断点崩溃后：`ABM_GETSTATE` 的 `ABS_AUTOHIDE` 恢复原值，AppBar 不再残留（`SHAppBarMessage(ABM_GETAUTOHIDEBAR)` / 桌面工作区恢复）；重启 Explorer 后顶栏仍能重新注册 |
| **采集降级** | 断网时网络项显示 `—` 且日志仅记一次；注入 Provider panic 时顶栏其余项正常、进程不崩；采样线程 stop 后 250ms 内退出无线程泄漏 |
| **配置热更新** | 改指标顺序、单项开关、采样间隔、浅/深主题：不重建 HWND、无闪白、内存不增长；非法间隔被钳制到下限 |
| **输入法与托盘** | 顶栏窗口永不激活（`WS_EX_NOACTIVATE` + `MA_NOACTIVATE`），点击所有现有托盘/输入法/Win 组合键行为不变；任务栏联动不结束 `explorer.exe` |
| **视觉可读性** | 浅色/深色下 1px 描边可见；无纯黑死块与高饱和霓虹；悬停过渡 120~240ms；长活动窗口标题自然省略，不显示完整路径 |

---

## 5. MVP-0 实现状态（本次落地）

已按最小闭环实现并接入：

- `crates/np-app/src/telemetry/`：Provider 框架（独立线程、`catch_unwind`、失败退避、过期判定 `3×interval+500ms`）、`format.rs`（百分比/紧凑字节）、`hub.rs`（CPU / 内存 / 时钟快照，禁用时输出占位）。
- `crates/np-app/src/top_bar/`：配置 `data/NeatPane.topbar.json`（默认关闭，字段校验与钳制）、多屏/DPI 几何、主题 Token（浅色微霜玻璃 / 深色半透明石板）、固定槽位布局与 Tabular 对齐。
- `crates/np-app/src/app/app_top_bar.rs`：DComp + D2D 悬浮胶囊窗口（`WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST`）、1px 描边与软阴影、悬停 140ms 渐入底色、250ms UI tick、`WM_DISPLAYCHANGE` / `WM_DPICHANGED` 重排、退出/销毁清理（先停线程再销毁窗口）。
- 接入点：`DesktopApp.top_bar` 字段、`TOP_BAR_TIMER_ID` / `TOP_BAR_REFRESH_MESSAGE`、托盘菜单「顶部状态栏」开关（10 种语言）、启动初始化与 `reset_desktop_window_resources` 清理。

尚未实现（后续阶段）：AppBar 预留模式、全屏避让、网络与活动窗口 Provider、任务栏联动、GPU、设置页热更新。

---

## 6. 贴边全宽顶部 Shell Bar（MVP-1，替换悬浮胶囊形态）

### 6.1 架构与目录拆分

```text
crates/np-app/src/
├─ top_bar/
│  ├─ mod.rs         TopBar 运行时状态、文本格式、通知回调、backdrop 句柄
│  ├─ settings.rs    NeatPane.topbar.json（enabled / heightDip / taskbarMode / theme / providers）
│  ├─ appbar.rs      AppBarRegistration：ABM_NEW / ABM_QUERYPOS / ABM_SETPOS / ABM_REMOVE
│  ├─ taskbar.rs     TaskbarLease：接管模式 ABS_AUTOHIDE 租约 + 崩溃恢复标记
│  ├─ geometry.rs    目标显示器与 DPI 解析（primary / activeWindow / cursor）
│  ├─ layout.rs      三段式通栏布局（品牌入口 / 活动窗口标题 / 遥测组）与命中区域
│  ├─ theme.rs       浅色 / 深色 Token 与 resolve_theme（auto / system / light / dark）
│  ├─ wallpaper.rs   顶部壁纸条亮度采样（WIC 64x64 + 顶部 1/6 区域）
│  ├─ backdrop.rs    DWM 材质属性（极性 / 禁用圆角 / 无边框 / 禁用过渡）与弹层材质策略
│  ├─ calendar.rs    时钟日历弹层日期算法与布局（纯函数，可单测）
│  └─ pinned.rs      任务栏固定快捷方式发现（%APPDATA% 固定项文件夹）
├─ telemetry/
│  ├─ mod.rs         Provider 线程框架（隔离、退避、过期占位）
│  ├─ hub.rs         硬件/系统/媒体遥测快照聚合
│  └─ providers/     cpu.rs · memory.rs · gpu.rs · network.rs · volume.rs · battery.rs · ime.rs · media.rs · clock.rs · active_window.rs
└─ app/app_top_bar.rs  DComp+D2D 全宽渲染、backdrop 刷新、WM_NCHITTEST、全屏让出、紧急快捷键、TaskbarCreated 重注册
```

- 生命周期顺序固定为：**停 Provider 线程 → `ABM_REMOVE` 释放工作区 → 恢复原生任务栏 auto-hide → 删除恢复标记 → 释放 backdrop → 销毁窗口**。
- 背景材质：`DesktopBackdropCompositor`（系统 `CompositionBackdropBrush` + `GaussianBlurEffect`，真实模糊窗口后方内容）作为同级 helper 窗口位于顶栏之后，按全宽零圆角区域裁剪；D2D 只在其上叠一层低 Alpha Tint。DWM 侧同步 `DWMWA_USE_IMMERSIVE_DARK_MODE`、`DWMWA_WINDOW_CORNER_PREFERENCE = DONOTROUND`、`DWMWA_BORDER_COLOR = NONE`、`DWMWA_TRANSITIONS_FORCEDISABLED`；若系统 backdrop 不可用，自动提高 tint alpha 兜底（不再出现纯色挡板）。
- 主题联动：`auto` 默认模式在 top tick（250ms）与 `WM_SETTINGCHANGE` 时刷新。Light 需要「顶部壁纸亮度 ≥ 0.52」且 `AppsUseLightTheme = 1`；暗壁纸或深色系统任一成立即 Dark；壁纸采样失败回退系统设置。`system` 仅随系统；`light` / `dark` 手动锁死。采样每 20s 兜底刷新，`WM_SETTINGCHANGE` 立即强刷，切换只改 D2D tint 与 DWM 属性，不重建窗口/表面，无闪烁。
- 配置热更新暂限于主题/数值签名重绘；窗口、AppBar 与任务栏模式在下次启动或托盘开关时生效。

### 6.2 样式 Token 表（旧版参数，已被 §8 像素级规范取代）

| Token | Light（亮壁纸 + 浅色系统） | Dark（暗壁纸 / 深色系统） |
| --- | --- | --- |
| 底色 Tint `surface_rgba` | `#E8ECF2` @ 44%（冷浅灰微霜） | `#161B23` @ 62%（低不透明深蓝炭灰） |
| 模糊 / Backdrop 策略 | `CompositionBackdropBrush` + Gaussian `24 DIP`（随 DPI 缩放，钳制 8–48）；圆角 0 | 同左 |
| 底部分割线 `divider_rgba`（1px） | `rgba(0,0,0,0.08)` | `rgba(255,255,255,0.08)` |
| 主文字 / 时间 `text_rgba` | `rgba(20,26,36,0.96)` | `rgba(237,241,246,0.97)` |
| 次文字 / 日期 / 标题 `muted_rgba` | `rgba(83,94,111,0.92)` | `rgba(162,173,188,0.92)` |
| 图标 `icon_rgba` | `rgba(50,60,78,0.90)` | `rgba(218,226,239,0.90)` |
| 品牌文字 `brand_text_rgba` | `rgba(30,40,56,0.92)` | `rgba(224,230,239,0.92)` |
| 品牌强调色 `accent_rgba` | `rgba(60,105,201,0.95)` | `rgba(115,155,237,0.95)` |
| 悬停底色 `hover_tint_rgba` | `rgba(14,22,39,0.09)` | `rgba(255,255,255,0.10)` |
| 悬停描边 `hover_stroke_rgba` | `rgba(14,22,39,0.10)` | `rgba(255,255,255,0.12)` |
| 圆角 / 外边距 / 阴影 | 0 / 0 / 无 | 0 / 0 / 无 |
| Hover 过渡 `hover_ms` | 140 ms | 140 ms |
| 逻辑高度 / 分割线 | 28–34 DIP（默认 32，随 DPI 缩放）/ 1 px 物理像素 | 同左 |
| 字号（逻辑 px） | 品牌 12.0 SemiBold · 弱标签 9.5 SemiBold · 数值 12.0 SemiBold · 时间 12.5 SemiBold · 日期 10.5 Regular · 窗口标题 11.5 Regular | 同左 |
| 间距 | 左右边距 10 DIP · 品牌图标 15 DIP · 品牌与标题 20 DIP · 数值槽位固定宽 + tabular-nums | 同左 |

弹层材质：`PopupMaterial::from_tokens` 复用同一套 Token（`light` / `surface_rgba` / `divider_rgba` / `text_rgba` / `muted_rgba` / `blur_radius`），`apply_material_attributes` 同步 DWM 极性，避免「顶栏变了、弹层没变」；当前已接入托盘/上下文菜单的明暗极性。

### 6.3 视觉验收标准（旧版，最新 5 条见 §8.7）

1. **亮壁纸不发白**：亮色壁纸/浅色系统下顶栏呈冷灰微霜半透明质感，可透出模糊后的背景色块，底色 alpha ≤ 0.55，不是纯白乳白挡板，深色文字对比清晰。
2. **暗壁纸通透不死黑**：暗色壁纸/深色系统下顶栏为低不透明深蓝炭灰（alpha 0.62，RGB 非纯黑），可透出模糊背景色影，浅色文字/图标锐利。
3. **文字图标对比度稳定**：主文字、弱标签、图标在对应主题下保持高对比（浅色深字 / 深色浅字），切换后极性、1px 底边线、悬停 tint 同步变化，不出现「深底深字」。
4. **顶栏与弹层材质统一**：主题切换时顶栏、DWM 属性、菜单/弹层极性在同一刷新周期内同步；1 秒内完成无闪烁切换，AppBar 工作区预留、零圆角贴边、全屏避让行为保持不变。

### 6.4 已实现与待后续阶段

已实现：贴边全宽无圆角通栏、真实背景模糊 + 低 Alpha Tint、Light/Dark 双套 Token 与自动/系统/手动主题联动、顶部壁纸亮度采样、DWM 材质属性同步与弹层材质策略、紧凑 32 DIP 高度（28–34 可配）、正式 AppBar 工作区预留（`rcWork.top = 高度`）、Click-through 命中测试（仅品牌入口、固定应用与遥测单元可点击）、全屏前台窗口自动隐藏并退出 TopMost、紧急快捷键 `Ctrl+Alt+Shift+F12`、三种任务栏模式（`reserve` / `takeover` / `restore`）、接管模式租约与崩溃恢复标记、`TaskbarCreated` 重注册、活动窗口短标题与媒体播放中段显示、CPU/内存/GPU/网速/音量/电池/输入法/时钟/活动窗口/媒体独立 Provider、左侧固定应用图标带（任务栏固定快捷方式 + 图标缓存 + 点击启动）、右侧遥测单元与点击动作（CPU/内存/GPU 打开任务管理器、网速打开网络设置、音量切换静音、电池打开电源设置、输入法打开语言设置）、时钟日历弹层（6 周月历、今天高亮、前后月切换、材质与主题同步、点击外部关闭）、设置页「通用 → 顶部状态栏」卡片与实时热重载、托盘开关与 10 语言文案、正常退出恢复。

待后续阶段：运行中应用分组/溢出（窗口枚举与最小化/切换）、系统托盘图标桥接、天气/日程清单、多显示器多实例通栏。


## 7. 顶部功能扩展与设置（YASB / Zebar / GlazeWM 风格借鉴）

参考同类开源状态栏的常见形态，本阶段在不改变 AppBar 工作区、零圆角贴边与防遮挡逻辑的前提下补充了以下能力：

### 7.1 设置入口与热重载

- 设置窗口路径：**设置 → 通用 → 顶部状态栏**（与「Dock 栏」同一级卡片）。
- 可配置项：启用顶部状态栏、顶栏主题（自动/跟随系统/浅色/深色）、顶栏高度（28–34 DIP，默认 32）、显示屏幕（主屏/活动窗口所在屏/鼠标所在屏）、原生任务栏联动（预留/接管/恢复默认）、中段窗口标题、中段优先显示媒体播放、左侧固定应用图标带、CPU/内存/GPU/网速/音量/电池/输入法/时钟单元显隐、紧急隐藏快捷键。
- 设置读写通过 `settings.read` / `settings.write` 的 `topbar` 分组直接读写 `data/NeatPane.topbar.json`；保存后回调 `DesktopApp::top_bar_reload_settings()` 立即生效：开关顶栏、重算 AppBar 位置、重启受影响 Provider、刷新主题/热键/命中区域，不重建主窗口。
- 旧版配置文件自动迁移：缺少 `network` / `volume` Provider 时自动加入 `itemOrder` 并启用，升级后即可看到新单元。

### 7.2 遥测单元升级

| 单元 | 数据源 | 显示与行为 |
| --- | --- | --- |
| CPU / MEM | 既有 Provider | 11px 弱标签 + 12px 强数值（`8%` / `8.92G`）；默认显示；点击打开 NeatPane 设置 |
| 网速 `NET` | `GetIfTable2` 累计字节差分 / 实际间隔（1s） | `↑上传 ↓下载` 双数值（6px 间隔），默认显示；点击打开 NeatPane 设置 |
| GPU | PDH 英文计数器 `\GPU Engine(*)\Utilization Percentage`（2s） | 默认隐藏；用户在设置开启后作为遥测单元显示；点击打开 NeatPane 设置 |
| 电池 `BAT` | `GetSystemPowerStatus`（2s） | 默认隐藏；无电池显示 `AC`；用户开启后显示；点击打开 NeatPane 设置 |
| 音量图标 | Core Audio 默认播放端点 `IAudioEndpointVolume` | 18×18 系统状态图标（静音切换图标）；点击直接切换静音；不跳转 Windows 设置 |
| 网络图标 | 与 NET Provider 共用连接状态 | 18×18 系统状态图标（Wi‑Fi / 地球）；点击打开 NeatPane 设置 |
| 输入法徽标 `IME` | 前台线程键盘布局 `GetKeyboardLayout`（500ms） | 22×18 徽标（`中` / `EN` / `あ` / `한`）；点击打开 NeatPane 设置 |
| 托盘折叠 | 托盘入口图标 | 18×18 `⌃` 图标；点击打开 NeatPane 设置 |
| 时钟 | 整分边界唤醒 | 右侧 12px SemiBold 时间 + 6px + 11px 日期；点击展开日历弹层 |

中段媒体播放：SMTC Provider（`GlobalSystemMediaTransportControlsSessionManager`，1s）读取当前会话的播放状态、标题与歌手；当「播放媒体时中段优先显示」开启且会话处于播放/暂停时，中段显示 `▶ 标题 — 歌手` 或 `⏸ 标题 — 歌手`，否则回退到活动窗口标题。

### 7.3 左侧固定应用图标带

- 来源：`%APPDATA%\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar\*.lnk`（与原生任务栏固定项一致，最多 12 个）。
- 图标：`SHGetFileInfoW(SHGFI_ICON | SHGFI_LARGEICON)` → `create_alpha_bitmap_from_icon` → `DesktopApp::create_d2d_bitmap_from_hbitmap` 缓存为 D2D 位图，16 DIP 居中绘制。
- 布局：位于品牌入口右侧、中段标题左侧；窄屏时按可用宽度自动截断，避免与标题/遥测重叠；悬停使用与遥测单元相同的 140ms 微 tint 动画；点击通过 `ShellExecuteW` 启动快捷方式。

### 7.4 时钟日历弹层

- 独立无激活置顶弹窗（`NeatPaneTopBarCalendar`），复用 `DesktopBackdropCompositor` 真实背景模糊与同一套 Light/Dark Token、DWM 材质属性。
- 304×296 DIP（随 DPI 缩放），周一为首列，6 周网格，当天使用强调色圆角块高亮；`‹` / `›` 切换月份，点击标题回到当前月。
- 打开 `TopBar` 时会随主题切换同步重绘；全屏让出、紧急隐藏、退出时自动隐藏/析构；在 tick 中通过 `GetAsyncKeyState` 检测外部点击并自动关闭。


---

## 8. 像素级成品规范（v2，当前实现）

> 重构目标：消除「元素堆叠、挤成一团、发白贴纸感」，所有点击动作留在 NeatPane 内部完成，不再跳转 `ms-settings:*` 或 `taskmgr.exe`。

### 8.1 精确几何与网格（逻辑 DIP，按显示器 DPI 缩放）

| 区域 | 元素 | 尺寸 / 间距（DIP） |
| --- | --- | --- |
| 外框 | 顶栏 | `left=0, top=0, width=100% monitor_width, height=36`，圆角 0、外边距 0、无阴影/调试框 |
| 外框 | 底边分割线 | 贴底 1 px 物理像素，颜色取 `divider_rgba` |
| 外框 | 左右内边距 | 12 |
| 左区 | 启动器按钮 | 24×24（内部图标 16×16），点击打开 NeatPane 设置 |
| 左区 | 竖分隔线 | 1×14，左右各 8 |
| 左区 | 固定应用图标 | 22×22（内部位图 16×16），间距 6，最多 5 个；超出显示 22×22 `⋯` 溢出按钮 |
| 中区 | 单行日期时间 | 例 `Fri, Dec 18  22:13`，12.5px SemiBold，可用宽度不足时整体省略；左右各保留 ≥48 呼吸留白，禁止放窗口/媒体标题 |
| 右区 | 硬件遥测组 | 默认 `CPU` / `MEM` / `NET`；`GPU` / `BAT` 默认隐藏，可在设置中开启；组内间距 12 |
| 右区 | 遥测单元 | 11px 弱标签 + 4 间距 + 12px 强数值（`tabular`）；NET 为 `↑上传` + 6 间距 + `↓下载`；CPU/MEM/NET 固定宽度槽防止抖动 |
| 右区 | 竖分隔线 | 1×14，左右各 10 |
| 右区 | 系统状态组 | 间距 8：托盘折叠 18×18、音量 18×18、网络 18×18、输入法徽标 22×18（`中` / `EN`） |
| 右区 | 竖分隔线 | 1×14，左右各 10 |
| 右区 | 时间日期组 | 时间 12px SemiBold（36 槽）+ 6 + 日期 11px 次级色（32 槽），右对齐至 12 内边距 |

所有数值经 `MulDiv(value, dpi.max(96), 96)` 换算为物理像素；在 125% DPI（120 DPI）下 36 DIP = 45 px，已由 AppBar 工作区 `rcWork.top = 45` 实测验证。

### 8.2 材质与双主题 Token

| Token | Light | Dark |
| --- | --- | --- |
| `surface_rgba` | `rgba(232,236,242,0.72)`（#E8ECF2 @72%） | `rgba(20,24,33,0.74)` |
| 背景合成 | DWM Acrylic/Mica 属性 + `DesktopBackdropCompositor` 真实高斯模糊（24 DIP） | 同左 |
| `hover_tint_rgba` | `rgba(15,23,42,0.06)`，圆角 4，140 ms | `rgba(255,255,255,0.08)`，圆角 4，140 ms |
| `text_rgba` / `icon_rgba` | `#1E293B` | `#F1F5F9` |
| `muted_rgba` | `rgba(30,41,59,0.52)` | `rgba(241,245,249,0.56)` |
| `divider_rgba` | `rgba(15,23,42,0.10)` | `rgba(255,255,255,0.10)` |
| 弹层材质 | `PopupMaterial::from_tokens` 同步顶栏 token 与 DWM 极性 | 同左 |

主题联动：`AppsUseLightTheme` + 顶部壁纸条平均亮度（阈值 0.52）自动判定；支持 `system` / `light` / `dark` 手动锁定；`WM_SETTINGCHANGE` 立即重刷顶栏、分割线、文字极性与日历/菜单等关联弹层。

### 8.3 点击行为（全部在 NeatPane 内完成）

- 启动器 / `⋯` 溢出菜单（列出未显示的运行窗口与固定应用）/ 遥测单元（CPU、MEM、GPU、BAT、NET）→ 打开 NeatPane 自己的设置窗口；**已移除** `taskmgr.exe` 与遥测单元的 `ms-settings:*` 跳转。
- 运行中应用（按可执行文件分组，激活组优先）：左键激活/最小化，中键关闭（`WM_CLOSE`），右键弹出该窗口的系统菜单（最小化/最大化/关闭/移动/大小）。
- 固定应用图标 → 通过 `ShellExecuteW` 启动快捷方式；已运行的应用不再重复显示固定图标，图标取自目标 exe（无快捷方式小角标）。
- 音量图标 → 左键展开/收起自绘轻量滑块弹层（拖动或滚轮调节 0–100%，点击喇叭切换静音）；右键打开系统声音设置（`ms-settings:sound`）。
- 托盘折叠图标 → 在顶栏托盘图标正下方**向下弹出**自绘下拉面板 `NeatPaneTopBarTray`（4 列网格，每格 68×58 DIP：24 DIP 图标 + 11 px 名称标签，面板圆角 8 DIP、背景模糊 + 主题 tint，与日历/音量弹层同一套 DComp + DWM 材质；按条目数自适应宽高并限制在顶栏宽度内）。条目来自 Windows 11 托盘溢出岛 `TopLevelWindowForOverflowXamlIsland`：临时移到屏幕外 (-4000,-4000) 显示约 380 ms 实例化 XAML 按钮，经 UI Automation 枚举 `NotifyItemIcon` 后立即隐藏并恢复，用户看不到系统面板。图标按托盘名称严格匹配运行进程 exe / 窗口 / 固定应用（仅精确、前缀匹配，过滤通用词；`Windows 安全中心` 直接取 `SecurityHealthSystray.exe` 图标），未匹配时使用中性系统托盘 glyph 而不是猜测字母/首字；名称标签取首行基础名称（如 `Tailscale: …` → `Tailscale`、`Windows 安全中心 - …` → `Windows 安全中心`）并带省略号截断。左键通过缓存的 `IUIAutomationInvokePattern::Invoke` 触发真实托盘动作，元素失效时重新离屏枚举后按名称重试；点击后收起，点击面板外或再次点击折叠图标关闭。
- 网络图标 → 在顶栏网络图标正下方弹出自绘 **Wi-Fi 下拉面板** `NeatPaneTopBarNetwork`（328 DIP 宽，圆角 8 DIP + 背景模糊 + 主题 Token）：标题行（`Wi-Fi` + 刷新按钮）、状态行（Wi-Fi glyph + `已连接 · SSID` / `未连接` / `正在连接 SSID…` + `断开` 按钮）、最多 8 行按信号排序的可见网络（4 根自绘信号条、SSID、锁图标、`已连接` 强调色标签，悬停高亮）。后端直接调用原生 WLAN API（`wlanapi.dll`）：`WlanOpenHandle` / `WlanEnumInterfaces` / `WlanQueryInterface(current_connection)` / `WlanGetAvailableNetworkList` 枚举并去重（`WLAN_AVAILABLE_NETWORK` 的 SSID / 信号质量 / 安全标志 / 认证与加密算法 / 已有配置文件 / 已连接标志），打开时与点击刷新时调用 `WlanScan` 后台扫描并在 2.8 s 后刷新列表，每秒轮询连接状态。点击网络行：有配置文件直接 `WlanConnect`；开放网络生成 open 配置文件后连接；未保存配置的 WPA/WPA2/WPA3-PSK 网络切换到自绘**密码输入视图**（`WlanSetProfile` 创建 `WPA2PSK` / `WPAPSK` / `WPA3SAE` 或 open 配置文件再 `WlanConnect`，密码输入走 `WM_CHAR`，少于 8 位提示错误，`Enter` 连接、`Esc`/取消返回、隐藏时清空密码）；企业认证（802.1X）与 OWE 网络给出不支持提示。`断开` 调用 `WlanDisconnect`。全程不调用 `ms-availablenetworks:` 或跳转系统设置页。
- 输入法徽标 → 枚举 `GetKeyboardLayoutList`，向焦点窗口投递 `WM_INPUTLANGCHANGEREQUEST` 切换到下一个键盘布局。
- 时间日期组 → 展开/收起 NeatPane 自绘日历弹层。
- 空白与中区留白 → `WM_NCHITTEST` 返回 `HTTRANSPARENT`，不吞桌面点击；窗口扩展样式不含 `WS_EX_TRANSPARENT`（仅 `NOACTIVATE | TOOLWINDOW | NOREDIRECTIONBITMAP | TOPMOST`）。

### 8.4 核心代码索引

- Token 与主题解析：`crates/np-app/src/top_bar/theme.rs`
- 像素布局与溢出计算：`crates/np-app/src/top_bar/layout.rs`
- AppBar 注册/释放：`crates/np-app/src/top_bar/appbar.rs`
- `WM_NCHITTEST` / 点击分发 / 全屏让出 / 主题重刷：`crates/np-app/src/app/app_top_bar.rs`
- 托盘溢出岛枚举 / 面板网格 / 图标匹配：`crates/np-app/src/top_bar/tray.rs`
- 真实背景模糊：`crates/np-app/src/app/desktop_backdrop_compositor.rs`
- 系统状态图标与徽标文本格式：`crates/np-app/src/top_bar/mod.rs`（`TopBarTextFormats`）

### 8.5 AppBar / 命中测试 / 防护约束（保持）

1. `AppBarRegistration::register` 使用 `SHAppBarMessage(ABM_NEW)`；`reserve_top` 依次 `ABM_QUERYPOS` / `ABM_SETPOS`，采用系统回填矩形，退出必须 `ABM_REMOVE`。
2. 全屏独占、锁屏或系统飞出菜单激活时隐藏并退出 TopMost；恢复后重新置顶；异常退出通过 `data/NeatPane.topbar-recovery.json` 下次自检恢复原生任务栏。
3. `WM_NCHITTEST` 仅对命中控件矩形（`layout.interactive_rects`）返回 `HTCLIENT`，其余 `HTTRANSPARENT`。

### 8.6 设置页同步

- 顶部状态栏卡片移除高度滑块与中段窗口/媒体标题开关；`heightDip` 规范化为固定 36。
- 默认 `itemOrder = ["cpu","memory","network","volume","ime","clock"]`；GPU 与电池 Provider 默认关闭且不进入默认 `itemOrder`，用户主动开启后插入相应顺序并启用 Provider。
- 旧配置迁移仅自动补齐 `network` / `volume` / `ime`，不再自动加入 GPU/电池。

### 8.7 像素级验收项（5 条）

1. **无重叠、无截断**：在 1920×1080@125% 与 100% 下，启动器、固定应用、中区文本、遥测组、系统状态、时间日期各组矩形互不相交；窄屏时中区整行省略而非挤压控件，数值固定槽不跳动。
2. **36 px 贴边无圆角**：顶栏窗口物理高度 = `round(36 × DPI / 96)`（125% 为 45 px），左右贴屏边、无圆角、无外边距；底部仅 1 px 分割线贴底。
3. **最大化不盖标题栏**：AppBar 注册后主屏工作区 `rcWork.top` 等于顶栏物理高度（45 px@125%），普通窗口最大化从分割线下方开始；退出后工作区恢复。
4. **亮壁纸不发白**：亮壁纸 + 浅色系统时底色为 #E8ECF2 @72% 叠加真实模糊，可透出背景色块且非乳白挡板；暗色主题为 rgba(20,24,33,0.74)，文字/图标极性随主题同步。
5. **点击不跳 Windows 设置 + 强杀可恢复**：点击遥测/系统状态/启动器只打开 NeatPane 设置或直接切换静音，日志与源码中无 `ms-settings:` / `taskmgr.exe` 跳转；强杀进程后工作区与任务栏恢复，重新启动时自检清理 AppBar/任务栏租约。


---

## 9. 任务栏级交互与崩溃恢复（v3）

### 9.1 模块拆分

| 模块 | 职责 |
| --- | --- |
| `top_bar/tasks.rs` | `EnumWindows` 枚举可见/未 cloak 的顶层窗口，按可执行文件分组；`active` 组置顶；激活/最小化（`SetForegroundWindow` + `AttachThreadInput` 兜底）、中键 `WM_CLOSE`、右键 `GetSystemMenu` + `TrackPopupMenu` 并回投 `WM_SYSCOMMAND` |
| `top_bar/volume.rs` | 音量弹层纯布局：24×24 静音按钮、滑轨、填充、12 DIP 旋钮、数值槽；`volume_from_track_x` / `stepped_volume(±2%)` |
| `top_bar/tray.rs` | 托盘桥接：离屏实例化 Win11 溢出岛后用 UIA `NotifyItemIcon` 枚举按钮、`IUIAutomationInvokePattern::Invoke` 调用、下拉面板尺寸/网格 `tray_panel_size_px` / `layout_tray_tiles`、进程图标匹配与名称标签 `tray_display_label` |
| `top_bar/network.rs` | 原生 WLAN API 封装：`snapshot`（接口状态/当前连接/可见网络）、`request_scan`、`connect_network`、`connect_with_password`、`disconnect`；配置文件 XML（open / PSK）与纯布局 `layout_network` / `network_panel_size_px` |
| `top_bar/ime.rs` | `GetKeyboardLayoutList` 枚举 + `WM_INPUTLANGCHANGEREQUEST` 循环切换前台线程输入法 |
| `top_bar/pinned.rs` | 固定快捷方式发现 + `IShellLinkW` 解析目标 exe（用于去重与无角标图标） |
| `telemetry/providers/volume.rs` | Core Audio 默认输出端点：`read_default_volume` / `set_default_volume` / `set_default_mute` / `toggle_default_mute` |
| `app/app_top_bar.rs` | 任务条图标与激活态下划线绘制、任务 1 s 轮询、音量弹层窗口（`NeatPaneTopBarVolume`）、托盘下拉窗口（`NeatPaneTopBarTray`）与 Wi-Fi 下拉窗口（`NeatPaneTopBarNetwork`，均为 DComp + 背景模糊 + DWM 材质）、右键/中键/滚轮分发、密码输入键盘处理、全屏与紧急隐藏时一并收起弹层 |

### 9.2 关键交互流程

- **应用条**：`TopBarAppSlot` 列表 = 运行中窗口分组（active 组优先）+ 未运行的固定应用；最多显示 5 个，超出显示 `⋯` 弹出 `TrackPopupMenu` 列表。激活态在图标底部绘制 10×2 DIP 强调色指示条；图标 16 DIP 居中于 22×22 槽位。
- **音量**：左键音量图标创建/定位 `NeatPaneTopBarVolume`（248×56 DIP，圆角 8 DIP，背景模糊 + 当前主题 tint）。弹层可激活以接收滚轮；拖动滑块时 `SetCapture`，释放时 `ReleaseCapture`；滑块/滚轮/静音立即调用 Core Audio 并写 `volume_display`，1.5 s 内不被轮询快照覆盖。右键音量图标打开系统声音设置（规范明确允许）。
- **托盘下拉**：左键托盘折叠图标创建/定位 `NeatPaneTopBarTray` 在顶栏下方（`bar_rect.bottom + 4 DIP`，右缘对齐折叠图标），依赖托盘项目数计算 4 列网格尺寸；`WM_MOUSEMOVE` 高亮格子，`WM_LBUTTONUP` 命中格子后收起面板并 `IUIAutomationInvokePattern::Invoke`；点击面板外 / 顶栏其它控件 / 再次点击折叠图标收起。图标仅做严格名称匹配，其余显示中性 glyph + 名称标签。**系统限制**：Windows 不公开第三方托盘图标位图，也不支持外部任务栏重定位托盘菜单——`Invoke` 后由目标应用自行在原生通知区域附近弹出菜单/窗口（仍在底部原生任务栏处），右键/双击也无法经 UIA 转发；需要可靠右键菜单时可直接使用原生溢出面板。
- **Wi-Fi 下拉（`NeatPaneTopBarNetwork`）**：点击网络图标 toggle；窗口可激活以接收密码键盘输入，打开/刷新时 `WlanScan` 异步扫描 + 2.8 s 后重读列表，每秒轮询连接状态并重排布局；连接中显示 `正在连接 SSID…`，成功清空提示，9 s 超时显示失败；点击面板外/顶栏其它控件/再次点击网络图标收起并清空密码。进度与结果统一写诊断日志。
- **输入法**：IME 徽标点击循环切换键盘布局。
- **遥测**：CPU / MEM / NET 独立 Provider 线程（500 ms 最小间隔、panic 隔离、失败退避、过期显示 `—`），UI 只读快照不阻塞。

### 9.3 原生任务栏接管与恢复

- `reserve`：仅 AppBar 预留 36 DIP 工作区；`takeover`：记录原始 `ABS_AUTOHIDE` 并开启自动隐藏（不杀 explorer、不销毁原生任务栏）；`restore`：恢复默认并关闭顶栏。
- 退出顺序：停 Provider → `ABM_REMOVE` → 恢复任务栏租约 → 删除恢复标记 → 释放 backdrop/弹层 → 销毁顶栏窗口。
- 崩溃恢复：接管前写 `data/NeatPane.topbar-recovery.json`，下次启动自检恢复原生任务栏并删除标记；`TaskbarCreated` 到达时重新注册 AppBar 与任务栏租约。

### 9.4 验收清单

1. **音量可调**：点击音量图标弹出滑块，拖动/滚轮改变系统音量，点击喇叭切换静音，图标与弹层数值同步。
2. **托盘下拉可弹**：点击托盘折叠图标在顶栏下方弹出下拉面板（不占中区、不隐藏日期），格子显示图标 + 名称标签、悬停高亮、左键点击触发真实托盘动作并收起，点击外部收起；图标无匹配时不显示错误首字/乱配图标。
3. **切窗/最小化准确**：点击运行中应用图标切换前台；再次点击当前激活应用最小化；中键关闭；右键弹出窗口系统菜单。
4. **最大化不遮挡**：AppBar 预留后主屏 `rcWork.top` 等于顶栏物理高度（125% DPI 为 45 px），最大化窗口标题栏与关闭按钮位于顶栏下方。
5. **全屏自动让出**：全屏独占应用前台时顶栏与弹层隐藏并退出 TopMost，退出全屏后恢复；紧急快捷键可隐藏顶栏并恢复原生任务栏。
6. **亮壁纸不发白**：Light `#E8ECF2 @72%` + 真实模糊；Dark `rgba(20,24,33,0.74)`；文字/图标/分割线/弹层极性同步切换。
7. **强杀后桌面可点**：任务管理器强杀 `neatpane-next.exe` 后 AppBar 工作区由 Shell 清理，桌面可正常点击；下次启动自检恢复原生任务栏与工作区。
8. **Wi-Fi 面板自绘可连**：点击网络图标在顶栏下方弹出 Wi-Fi 下拉（不打开系统面板/设置页），显示当前连接与可见网络（信号条/锁/已连接标记）；点击已有配置或开放网络直接连接，新加密网络进入密码视图并可输入（<8 位有提示）、连接与断开，点击外部收起。

## 10. 成品级贴边全宽顶部任务栏（v3 落地说明）

- **主题 Token（`top_bar/theme.rs`）**：Light 底板 `rgba(235,239,244,0.72)`、纵向分割线 `rgba(15,23,42,0.12)`、次级文字 `0.54`、active tint `0.10`；Dark 底板 `rgba(18,22,30,0.74)`、纵向分割线白色 `0.12`、active tint `0.12`。底部分割线、纵向分割线与 hover/active 均来自同一 Token 集合，弹层切换主题即时重绘。
- **布局（`top_bar/layout.rs`）**：应用槽 `24×24`（6 个）后接 `22×22` 溢出按钮；系统状态 tray/volume/network `20×24`、IME `22×24`；IME 仅纯文字 `中/EN`，无药丸底色；启动器为单色 16×16 矢量四格图标；中区默认完全留白，可切换为当前窗口标题（最大 280 DIP）或居中日期时间（此时右侧时钟自动隐藏）；时钟支持 `clockShowSeconds` 并自动加宽。
- **配置（`top_bar/settings.rs`）**：新增 `centerMode`（`none`/`activeWindow`/`clock`）、`clockShowSeconds`、`extraPinned`、`hiddenPinned`；旧版配置自动迁移 `network`/`volume`/`ime`。
- **右键菜单与弹层（`top_bar/menu.rs` + `app_top_bar.rs`）**：
  - 启动器左键打开轻量启动器面板（`top_bar/launcher.rs`，搜索应用/最近/快捷命令/电源，`↑↓/PgUp/PgDn/Enter/Esc`，鼠标与滚轮选择）；右键提供设置、主题切换、任务栏模式、重载配置、任务管理器、退出。
  - 应用槽左键切换/启动、中键新建实例、右键菜单（切换/还原、新建窗口、固定/取消固定到顶栏、最小化全部、关闭窗口、关闭所有窗口）；溢出按钮展开折叠应用列表。
  - 空白区域右键菜单（顶栏布局显示/隐藏 CPU/MEM/NET/GPU/BAT、中区内容、设置、显示桌面、任务管理器、恢复原生任务栏）；`WM_NCHITTEST` 仅在控件区域或右键按下时返回 `HTCLIENT`，普通空白点击保持穿透。
  - 遥测左键弹出当前读数 + Top 5 进程 + 任务管理器；右键隐藏该项、调整采样间隔（0.5/1/2/5 秒）、任务管理器。
  - 音量：滚轮 ±2%，中键静音，左键弹层含主滑杆、静音、输出设备列表（Core Audio 枚举 + 切换默认输出）与声音设置入口，右键菜单（静音/取消静音、音量合成器、声音设置）。
  - 网络：自绘 WLAN 弹层，右键菜单（网络和 Internet 设置、复制本机 IP、网络适配器）。
  - 输入法：左键轮换，右键已安装输入法列表（注册表 Layout Text 名称）与语言设置。
  - 托盘：左键下拉网格，右键托盘设置/刷新托盘缓存。
  - 时钟：左键日历，右键复制时间日期、日期时间设置、显示/隐藏秒数。
- **应急热键**：默认 `Ctrl+Alt+Shift+T`，隐藏顶栏并恢复原生任务栏。
- **已知平台限制**：Win11 托盘溢出岛仅通过 UI Automation 暴露 Invoke，无法可靠转发右键/双击到宿主窗口；多窗口悬停缩略图与告警圆点暂无数据源，未包含在本版。

## 11. 弹层材质隔离、启动器 v2 与托盘网格（v4 落地说明）

- **共享 `PopupTheme`（`top_bar/theme.rs`）**：所有弹层（搜索面板、托盘网格、音量、日历、Wi-Fi、遥测）共用 `popup_surface_rgba` / `popup_border_rgba` / `popup_shadow_rgba` 与 8 DIP 圆角、1 DIP 描边：Light `rgba(236,240,245,0.90)`、`rgba(15,23,42,0.14)`；Dark `rgba(18,22,30,0.92)`、`rgba(255,255,255,0.14)`。顶栏底边与弹层间保留 4 DIP 间隙；DComp backdrop 不可用时自动把不透明度提升至 0.98 防止透底重影。
- **独立弹窗生命周期**：日历与托盘改为可激活顶层窗口；日历/音量/网络/托盘/启动器统一处理 `Esc`、`WM_KILLFOCUS` 与 `top_bar_foreground_tick` 前台窗口切换即时关闭；正在拖动音量滑块或打开右键菜单时不会误关。
- **弹层深色磨砂锁定**：`TopBarSettings.popupDarkMaterial`（JSON `popupDarkMaterial`）独立于顶栏主题，可在托盘右键菜单中切换，持久化到 `data/NeatPane.topbar.json`，`TopBar::popup_tokens()` 统一输出弹层 Token。
- **启动器 v2（`top_bar/launcher.rs` + `app_top_bar.rs`）**：固定宽 560 DIP、最大高 440 DIP、内边距 12 DIP；搜索框 38 DIP（搜索图标 + 清空按钮）；结果行 44 DIP、图标 20 DIP、主标题 + 弱化路径尾部省略；底部快捷键提示仅在键盘导航后显示。索引开始菜单快捷方式（解析目标并过滤 `debug`/`temp`/卸载残留/缺失目标）、运行中应用与常用命令，按匹配分 + 启动频次排序；`↑↓/PgUp/PgDn/Enter` 启动、`Ctrl+Enter` 以管理员运行；右键菜单提供 `打开 / 以管理员运行 / 打开文件所在位置 / 固定到顶栏 / 复制路径`。启动频次与最近项目持久化到 `data/NeatPane.launcher.json`。
- **托盘网格 v2（`top_bar/tray.rs` + `app_top_bar.rs`）**：4 列、单格 88×72 DIP、图标 24 DIP、间距 6 DIP、内边距 12 DIP；过滤空标题、占位文本（如“没有正在…”），按 UIA `RuntimeId`（`icon_uid`）与宿主路径/名称严格去重；悬停使用原生 `tooltips_class32` 显示完整名称；左键/双击通过 UIA `Invoke` 触发，右键格子或空白区域弹出菜单（`打开 / 刷新托盘 / 托盘设置 / 弹层深色磨砂`）。
- **托盘右键限制**：Win11 托盘溢出岛仅通过 UIA 暴露 `Invoke`（探针验证无 `BoundingRectangle`、无宿主窗口句柄、无右键 Pattern），无法把原始右键/双击消息精确转发给宿主窗口；当前以“打开（Invoke）+ 弹层菜单 + 刷新托盘/托盘设置”作为平台可行范围内的闭环实现。

## 12. 左起逐段视觉重构（v5 落地说明）

> 本项目顶栏为原生 DirectComposition + Direct2D 渲染，没有 CSS；下表给出与 CSS 变量等价的布局/材质 Token。

| CSS 等价变量 | 原生位置 | Light | Dark |
|---|---|---|---|
| `--bar-surface` | `theme.rs` `surface_rgba` | `rgba(244,247,251,0.58)` | `rgba(18,22,30,0.68)` |
| `--bar-divider` | `divider_rgba` | `rgba(15,23,42,0.09)` | `rgba(255,255,255,0.09)` |
| `--capsule-bg` | `capsule_rgba` | `rgba(255,255,255,0.34)` | `rgba(255,255,255,0.075)` |
| `--capsule-border` | `capsule_border_rgba` | `rgba(15,23,42,0.065)` | `rgba(255,255,255,0.085)` |
| `--badge-bg` / `--badge-border` | `badge_rgba` / `badge_border_rgba` | `rgba(255,255,255,0.46)` / `0.08` | `rgba(255,255,255,0.11)` / `0.12` |
| `--scrim` | `scrim_rgba` | `rgba(255,255,255,0.10)` | `rgba(0,0,0,0.14)` |
| `--fallback-surface` | `fallback_surface_rgba` | `rgba(244,247,251,0.90)` | `rgba(18,22,30,0.90)` |
| `--capsule-radius` / `--capsule-height` | `layout.rs` | `9 DIP` / `28 DIP` | 同左 |
| `--anchor-size` / `--anchor-radius` | `layout.rs` | `24 DIP` / `6 DIP` | 同左 |
| `--left-gap` | `LAUNCHER_GAP_DIP` | `10 DIP` | 同左 |
| `--capsule-pad-x` / `--capsule-pad-y` | `CAPSULE_PAD_X/Y_DIP` | `4 DIP` / `2 DIP` | 同左 |

- **第 1 段 最左锚点**：启动器为独立 `24×24` 微圆角（6 DIP）按钮，仅绘制低饱和单色线框四格 glyph，悬停使用极淡 `hover_tint` 胶囊底色。
- **第 2 段 高频启动区**：常驻/运行中应用装入统一 28 DIP 高毛玻璃胶囊（左右内边距 4、应用间距 4、最多 6 个）；应用图标统一 16 DIP 并做 4 DIP 圆角遮罩 + 20 DIP 圆角底板，避免彩标大小不一。
- **第 3 段 溢出按钮**：去掉文本 `⋯`，改为三圆点矢量 `MoreHorizontal` 图标，位于同一胶囊末尾，与最后一个应用间距 4 DIP。
- **第 4 段 中段留白**：默认完全通透；仅在开启活动窗口标题/居中时钟时显示极淡胶囊底。
- **第 5 段 性能监控**：硬件指标（CPU/MEM/GPU/BAT）和 NET 拆为 1–2 个 28 DIP 高微圆角分段胶囊（内间距 8，段间距 4）；标签弱化为 muted `0.74`，数值使用固定宽度槽位的主色文本，NET 上下行间距收紧为 4 DIP。
- **第 6 段 系统状态与时间**：托盘/音量/网络/IME 装入同一状态胶囊（间距 4）；系统 glyph 统一 0.80 透明度；IME 绘制为小徽章（圆角 5、1 px 边框）；时间/日期保持固定 12 DIP 右边距与 8 DIP 间距，右对齐。
- **壁纸兜底**：`wallpaper.rs` 新增 `WallpaperTone`（亮度/饱和度/对比度），`busyness()` 驱动顶栏底色不透明度提升与极淡 scrim；每 20 s 或主题刷新时重采样。
- **低配降级（关闭模糊/backdrop 不可用）**：改用 `fallback_surface_rgba`（约 0.90 不透明），胶囊底色 +0.20、描边 +0.08，使分组仍然清晰干净。

## 13. 左侧应用启动器原生比例修正（v6 落地说明）

- **图标尺寸**：顶栏 36 DIP 下应用图标提升至 `24 DIP`（66.7%，位于 65%–75% 区间），槽位 `28×28` 与右侧 28 DIP 监控/状态胶囊同高，保持同一行高基线；随 DPI 通过 `MulDiv` 缩放（100%=24px、125%=30px、150%=36px）。
- **高 DPI 一次渲染**：`top_bar_load_icon_bitmap` 改为通过 `SHGetFileInfoW(SHGFI_SYSICONINDEX)` + `SHGetImageList(SHIL_JUMBO / EXTRALARGE / LARGE)` 获取高分辨率图标，并直接 `DrawIconEx` 到当前 DPI 的精确物理像素尺寸；绘制时 1:1 落到同尺寸目标矩形，不再经历旧的 32px→16px 二次缩小。DPI 变化时自动重载固定应用与任务图标。
- **移除发闷底托**：删除左侧应用外层胶囊背景与 20 DIP 圆角底板；应用图标直接叠在顶栏毛玻璃上，仅在 hover 时绘制极淡 `hover_tint` 高亮，active 槽位绘制极淡 `active_tint` 高亮。
- **间距与折叠按钮**：启动器独立命中区 `28×28`，与首个常驻图标间距 `12 DIP`；常驻图标间 `8 DIP`，最多 6 个；折叠按钮 `28×28` 位于尾部，使用 `Segoe MDL2 Assets` `U+E70D`（ChevronDown）标准展开图标替换原三圆点/文本。
- **低配降级**：无 backdrop 模糊时沿用 `fallback_surface_rgba`（约 0.90 不透明）与增强后的胶囊描边；启动器图标仍为 24 DIP 单色线框，仅 hover/active 高亮，分组关系由间距与右对齐边距维持。

## 14. 四段式顶栏、灵动岛与搜索浮层重构（v7 落地说明）

### 14.1 共享设计令牌

| 令牌 | Light | Dark | 用途 |
|---|---|---|---|
| `surface_rgba` | `rgba(244,247,251,0.58)` | `rgba(18,22,30,0.68)` | 顶栏毛玻璃底色 |
| `fallback_surface_rgba` | `rgba(244,247,251,0.90)` | `rgba(18,22,30,0.90)` | 无模糊降级 |
| `divider_rgba` | `rgba(15,23,42,0.09)` | `rgba(255,255,255,0.09)` | 底边 1px 分割线 |
| `hover_tint_rgba` / `active_tint_rgba` | `rgba(15,23,42,0.055)` / `0.09` | `rgba(255,255,255,0.08)` / `0.12` | 极淡 hover/active 反馈 |
| `capsule_border_rgba` | `rgba(15,23,42,0.065)` | `rgba(255,255,255,0.085)` | 灵动岛/浮层 1px 描边 |
| `island_surface_rgba` | `rgba(255,255,255,0.44)` | `rgba(255,255,255,0.10)` | 灵动岛临时胶囊 |
| `popup_surface_rgba` | `rgba(244,247,251,0.90)` | `rgba(18,22,30,0.90)` | 搜索浮层（与顶栏同色相） |
| 圆角 / 高度 | 浮层 `10 DIP`、灵动岛 `14 DIP`、槽位 `8 DIP`；槽位 `28 DIP` | 同左 | 基线对齐 |
| 字号/字重 | 指标标签 `11/600`、值 `12/600`、时间 `12/600`、日期 `11/600`、IME `12/600` | 同左 | `tabular-nums` 固定槽宽 |

### 14.2 四段式布局与灵动岛状态机

- **左段**：28×28 启动器锚点（24 DIP 单色线框 glyph，无底托）+ 12 DIP 间距 + 最多 6 个 28×28 应用槽（24 DIP 高 DPI 图标、8 DIP 间距）+ 28×28 ChevronDown 折叠按钮。前台仅高亮条/微底色，后台微点，多开在右上角显示极简数字角标。
- **中段**：`center_slot_rect`（左右各留 24 DIP 安全边距）为灵动岛弹性中轴，默认完全透明。状态机位于 `top_bar/island.rs`：`DynamicIslandState { kind, title, detail, progress, shown_at_ms, expires_at_ms, revision }`，`show()` 展开同源毛玻璃胶囊（最大宽 360 DIP，最小 120 DIP，高 28 DIP），`expire_if_due()` 自动超时，`dismiss()` 由点击胶囊触发。当前接入事件：媒体切歌（3600 ms 超时）、剪贴板提示（复制路径/IP/时间）、音量静音状态；进度事件支持 `progress` 底部细条。
- **全屏/游戏避让**：全屏覆盖时 `top_bar_check_fullscreen()` 立即 `island.dismiss()`、清空命中区并隐藏顶栏；紧急热键隐藏同样 dismiss。隐藏期间仍更新 `last_media_key`，恢复后不会弹出过期的媒体提示。
- **右段**：移除所有白色/灰色右区底块；遥测与状态 glyph 直接叠在顶栏毛玻璃上，仅保留单控件 hover 微底色。系统图标统一 24×24 容器、6 DIP 间距、居中基线；IME 改为纯文本 `中/EN` 无背景框；时间/日期使用相同 600 字重与固定宽度右对齐，时间 `text@0.94`、日期 `text@0.60`。
- **搜索浮层**：与顶栏同色相毛玻璃、10 DIP 圆角、1 px 淡边框、距顶栏 6 DIP；搜索框去边框，仅保留底部极淡分割线；结果按“最近使用 / 应用 / 命令”分组（分组头 24 DIP），行高 44 DIP、图标 24 DIP、单行标题 + 右侧来源标签（应用/窗口/远程/命令/电源）；完整路径默认隐藏，仅选中/hover 行显示弱化路径。
- **低配降级**：无 backdrop 时使用 `fallback_surface_rgba`，灵动岛填充加强、取消右侧白底；灵动岛可降级为居中极简 toast 胶囊（仍保留 28 DIP 高度与 1 px 描边），分组与焦点指示不依赖模糊。
