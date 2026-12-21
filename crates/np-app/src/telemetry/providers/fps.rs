//! Foreground game frame-rate provider backed by DXGI Desktop Duplication.
//!
//! No game process is injected or hooked. Desktop Duplication delivers each
//! composed monitor frame; we count frames that change pixels outside the
//! NeatPane island's own window rectangle (so the island's idle eye animation
//! never inflates the reading). Acquisitions are confined to short sampling
//! windows on the provider thread.

use std::time::{Duration, Instant};

use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput, IDXGIOutput1,
    IDXGIOutputDuplication, IDXGIResource, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
};
use windows::Win32::Graphics::Gdi::{
    MonitorFromPoint, MonitorFromWindow, HMONITOR, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetForegroundWindow, GetWindowRect};

/// Sampling window per provider tick (kept under half the configured
/// interval so the provider never logs a slow-sample warning).
const FPS_SAMPLE_WINDOW: Duration = Duration::from_millis(250);
/// A dirty rect must cover at least this share of the foreground game area
/// (or the minimum pixel floor below) to count as a game frame. Taskbar
/// clocks, cursors and other small shell animations are much smaller.
const GAME_DIRTY_AREA_DIVISOR: i64 = 32;
const GAME_DIRTY_MIN_AREA_PX: i64 = 64 * 64;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FpsSample {
    pub fps: f32,
}

struct DuplicationState {
    _device: ID3D11Device,
    duplication: IDXGIOutputDuplication,
    origin: POINT,
    output: RECT,
}

// SAFETY: the D3D11 device and duplication interface are created on and only
// used by the provider thread; the sampler owns them exclusively.
unsafe impl Send for DuplicationState {}

pub struct FpsSampler {
    state: Option<DuplicationState>,
}

fn waitable(err: &windows::core::Error) -> bool {
    err.code() == DXGI_ERROR_WAIT_TIMEOUT
}

fn resolve_duplication_for_monitor(monitor: HMONITOR) -> Result<DuplicationState, String> {
    // SAFETY: plain DXGI factory creation.
    let factory: IDXGIFactory1 =
        unsafe { CreateDXGIFactory1() }.map_err(|error| format!("CreateDXGIFactory1: {error}"))?;
    let mut adapter_index = 0u32;
    loop {
        // SAFETY: enumerating adapters on the live factory.
        let adapter: IDXGIAdapter1 = match unsafe { factory.EnumAdapters1(adapter_index) } {
            Ok(adapter) => adapter,
            Err(_) => break,
        };
        let mut output_index = 0u32;
        loop {
            // SAFETY: enumerating outputs on the live adapter.
            let output: IDXGIOutput = match unsafe { adapter.EnumOutputs(output_index) } {
                Ok(output) => output,
                Err(_) => break,
            };
            output_index += 1;
            // SAFETY: plain descriptor query.
            let Ok(desc) = (unsafe { output.GetDesc() }) else {
                continue;
            };
            if !desc.AttachedToDesktop.as_bool() || desc.Monitor != monitor {
                continue;
            }
            let output1: IDXGIOutput1 = output
                .cast()
                .map_err(|error| format!("IDXGIOutput1: {error}"))?;
            let mut device: Option<ID3D11Device> = None;
            let levels = [
                D3D_FEATURE_LEVEL_11_0,
                D3D_FEATURE_LEVEL_10_1,
                D3D_FEATURE_LEVEL_10_0,
            ];
            let adapter_base: IDXGIAdapter = adapter
                .cast()
                .map_err(|error| format!("IDXGIAdapter: {error}"))?;
            // SAFETY: creates a D3D11 device on the adapter driving the output.
            unsafe {
                D3D11CreateDevice(
                    Some(&adapter_base),
                    D3D_DRIVER_TYPE_UNKNOWN,
                    windows::Win32::Foundation::HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    Some(&levels),
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    None,
                )
            }
            .map_err(|error| format!("D3D11CreateDevice: {error}"))?;
            let Some(device) = device else {
                return Err("D3D11CreateDevice returned no device".to_owned());
            };
            // SAFETY: duplication is created on the same adapter's device.
            let duplication = unsafe { output1.DuplicateOutput(&device) }
                .map_err(|error| format!("DuplicateOutput: {error}"))?;
            return Ok(DuplicationState {
                _device: device,
                duplication,
                origin: POINT {
                    x: desc.DesktopCoordinates.left,
                    y: desc.DesktopCoordinates.top,
                },
                output: desc.DesktopCoordinates,
            });
        }
        adapter_index += 1;
    }
    Err("matching DXGI output unavailable".to_owned())
}

fn island_exclusion_rects(origin: POINT) -> Vec<RECT> {
    // SAFETY: class lookup for our own overlay window.
    let Ok(hwnd) = (unsafe { FindWindowW(w!("NeatPaneIsland"), PCWSTR::null()) }) else {
        return Vec::new();
    };
    if hwnd.0.is_null() {
        return Vec::new();
    }
    let mut rect = RECT::default();
    // SAFETY: rect output is writable.
    if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
        return Vec::new();
    }
    // DWM dirties include a small padding around antialiased edges.
    let pad = 8;
    let desktop = RECT {
        left: rect.left - pad,
        top: rect.top - pad,
        right: rect.right + pad,
        bottom: rect.bottom + pad,
    };
    let local = RECT {
        left: desktop.left - origin.x,
        top: desktop.top - origin.y,
        right: desktop.right - origin.x,
        bottom: desktop.bottom - origin.y,
    };
    vec![desktop, local]
}

fn containment(rect: RECT, outer: RECT) -> bool {
    rect.left >= outer.left
        && rect.top >= outer.top
        && rect.right <= outer.right
        && rect.bottom <= outer.bottom
}

fn rect_intersects(a: RECT, b: RECT) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

fn rect_area(rect: RECT) -> i64 {
    let width = (rect.right - rect.left).max(0) as i64;
    let height = (rect.bottom - rect.top).max(0) as i64;
    width * height
}

fn intersect_rect(a: RECT, b: RECT) -> RECT {
    RECT {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    }
}

fn translate_rect(rect: RECT, dx: i32, dy: i32) -> RECT {
    RECT {
        left: rect.left + dx,
        top: rect.top + dy,
        right: rect.right + dx,
        bottom: rect.bottom + dy,
    }
}

/// The foreground window's rectangle clipped to the captured output. Falls
/// back to the whole output if it cannot be resolved.
fn foreground_game_rect(output: RECT) -> RECT {
    // SAFETY: plain foreground/window-rect queries.
    let foreground = unsafe { GetForegroundWindow() };
    if foreground.0.is_null() {
        return output;
    }
    let mut rect = RECT::default();
    // SAFETY: `rect` is writable and the handle is live.
    if unsafe { GetWindowRect(foreground, &mut rect) }.is_err() {
        return output;
    }
    let clipped = intersect_rect(rect, output);
    if rect_area(clipped) > 0 {
        clipped
    } else {
        output
    }
}

/// True when at least one dirty rect outside the island's exclusion zone is a
/// substantial update overlapping the foreground game window. DXGI reports
/// dirty rects in the captured output's local coordinates; `game_rect` must
/// use the same coordinate space.
fn frame_updates_foreground_game(rects: &[RECT], exclusions: &[RECT], game_rect: RECT) -> bool {
    let game_area = rect_area(game_rect);
    let min_area = (game_area / GAME_DIRTY_AREA_DIVISOR).max(GAME_DIRTY_MIN_AREA_PX);
    rects.iter().any(|rect| {
        rect_area(*rect) >= min_area
            && !exclusions.iter().any(|outer| containment(*rect, *outer))
            && rect_intersects(*rect, game_rect)
    })
}

/// Drops the coalesced frame that accumulated while the provider was idle
/// between sample windows. Without this the first acquired frame carries the
/// entire gap's `AccumulatedFrames` and is divided by only the sample window,
/// inflating the reading by the interval/window ratio.
fn drain_pending_frame(duplication: &IDXGIOutputDuplication) -> Result<(), String> {
    let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
    let mut resource: Option<IDXGIResource> = None;
    // SAFETY: live duplication handle and stack outputs; timeout 0 returns the
    // pending coalesced frame immediately or WAIT_TIMEOUT when none exists.
    match unsafe { duplication.AcquireNextFrame(0, &mut info, &mut resource) } {
        Ok(()) => {
            // SAFETY: release the acquired frame before returning.
            let _ = unsafe { duplication.ReleaseFrame() };
            drop(resource);
            Ok(())
        }
        Err(error) if waitable(&error) => Ok(()),
        Err(error) => Err(format!("AcquireNextFrame: {error}")),
    }
}

fn dirty_rects(duplication: &IDXGIOutputDuplication, metadata_bytes: u32) -> Vec<RECT> {
    let rect_bytes = std::mem::size_of::<RECT>() as u32;
    // Size the buffer from TotalMetadataBufferSize: a zero-size probe returns
    // E_INVALIDARG on some Windows builds instead of reporting the requirement.
    let capacity = metadata_bytes.clamp(rect_bytes, 16 * 1024 * 1024);
    let count = (capacity as usize).div_ceil(std::mem::size_of::<RECT>());
    let mut buffer = vec![RECT::default(); count];
    let mut size = 0u32;
    // SAFETY: buffer holds `capacity` bytes and `size` is writable.
    let mut result =
        unsafe { duplication.GetFrameDirtyRects(capacity, buffer.as_mut_ptr(), &mut size) };
    if result.is_err() && size > capacity {
        let capacity = size.min(16 * 1024 * 1024);
        let count = (capacity as usize).div_ceil(std::mem::size_of::<RECT>());
        buffer = vec![RECT::default(); count];
        size = 0;
        // SAFETY: buffer was resized to the reported requirement.
        result =
            unsafe { duplication.GetFrameDirtyRects(capacity, buffer.as_mut_ptr(), &mut size) };
    }
    if result.is_err() {
        return Vec::new();
    }
    let count = (size as usize) / std::mem::size_of::<RECT>();
    buffer.truncate(count.min(buffer.len()));
    buffer
}

impl FpsSampler {
    pub fn new() -> Self {
        Self { state: None }
    }

    fn reset(&mut self) {
        self.state = None;
    }

    pub fn sample(&mut self) -> Result<FpsSample, String> {
        if self.state.is_none() {
            // SAFETY: foreground query and monitor lookup.
            let foreground = unsafe { GetForegroundWindow() };
            let monitor = if foreground.0.is_null() {
                // SAFETY: plain point lookup for the primary monitor.
                unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) }
            } else {
                // SAFETY: plain monitor lookup for the foreground window.
                unsafe { MonitorFromWindow(foreground, MONITOR_DEFAULTTONEAREST) }
            };
            self.state = Some(resolve_duplication_for_monitor(monitor)?);
        }
        let state = self.state.as_ref().expect("duplication initialized");
        let origin = state.origin;
        let output = state.output;
        let exclusions = island_exclusion_rects(origin);
        if let Err(error) = drain_pending_frame(&state.duplication) {
            self.reset();
            return Err(error);
        }
        let game_rect = foreground_game_rect(output);
        let game_local = translate_rect(game_rect, -origin.x, -origin.y);
        let started = Instant::now();
        let deadline = started + FPS_SAMPLE_WINDOW;
        let mut game_frames = 0u32;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let timeout = remaining.as_millis().clamp(1, 50) as u32;
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut resource: Option<IDXGIResource> = None;
            // SAFETY: live duplication handle and stack outputs.
            match unsafe {
                state
                    .duplication
                    .AcquireNextFrame(timeout, &mut info, &mut resource)
            } {
                Ok(()) => {
                    let changed_game = if info.TotalMetadataBufferSize > 0 {
                        let rects = dirty_rects(&state.duplication, info.TotalMetadataBufferSize);
                        frame_updates_foreground_game(&rects, &exclusions, game_local)
                    } else {
                        false
                    };
                    // SAFETY: release the acquired frame before the next call.
                    let _ = unsafe { state.duplication.ReleaseFrame() };
                    drop(resource);
                    if changed_game {
                        game_frames = game_frames.saturating_add(info.AccumulatedFrames.max(1));
                    }
                }
                Err(error) if waitable(&error) => continue,
                Err(error) => {
                    // Topology change or capture contention: recreate later.
                    self.reset();
                    return Err(format!("AcquireNextFrame: {error}"));
                }
            }
        }
        let elapsed = started.elapsed().as_secs_f32();
        let fps = if elapsed > 0.05 {
            (game_frames as f32 / elapsed).clamp(0.0, 1000.0)
        } else {
            0.0
        };
        Ok(FpsSample { fps })
    }
}

impl Default for FpsSampler {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn containment_rejects_partial_dirty_rects() {
        let outer = RECT {
            left: 10,
            top: 10,
            right: 100,
            bottom: 60,
        };
        let inside = RECT {
            left: 20,
            top: 20,
            right: 90,
            bottom: 50,
        };
        let overlapping = RECT {
            left: 0,
            top: 20,
            right: 50,
            bottom: 50,
        };
        assert!(containment(inside, outer));
        assert!(!containment(overlapping, outer));
    }

    #[test]
    fn fullscreen_frame_ignores_island_and_shell_noise() {
        let screen = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let island = RECT {
            left: 652,
            top: 0,
            right: 1293,
            bottom: 208,
        };
        let exclusions = [island];
        let full = [screen];
        let island_only = [RECT {
            left: 781,
            top: 4,
            right: 1163,
            bottom: 46,
        }];
        // Small taskbar/tray animation in the bottom-left corner.
        let shell_noise = [RECT {
            left: 0,
            top: 1026,
            right: 105,
            bottom: 1080,
        }];
        assert!(frame_updates_foreground_game(&full, &exclusions, screen));
        assert!(!frame_updates_foreground_game(
            &island_only,
            &exclusions,
            screen
        ));
        assert!(!frame_updates_foreground_game(
            &shell_noise,
            &exclusions,
            screen
        ));
    }

    #[test]
    fn windowed_game_counts_only_significant_updates_inside_its_rect() {
        // Output at a non-zero origin: the foreground window is clipped to
        // the output and translated into output-local dirty-rect space.
        let origin = POINT { x: 1920, y: 0 };
        let output = RECT {
            left: 1920,
            top: 0,
            right: 3840,
            bottom: 1080,
        };
        let game_desktop = RECT {
            left: 2020,
            top: 100,
            right: 3020,
            bottom: 700,
        };
        let game_local = translate_rect(intersect_rect(game_desktop, output), -origin.x, -origin.y);
        let exclusions = [];
        let inside = [RECT {
            left: 180,
            top: 150,
            right: 980,
            bottom: 650,
        }];
        let outside = [RECT {
            left: 1200,
            top: 100,
            right: 1900,
            bottom: 600,
        }];
        let tiny_inside = [RECT {
            left: 180,
            top: 150,
            right: 240,
            bottom: 210,
        }];
        assert!(frame_updates_foreground_game(
            &inside,
            &exclusions,
            game_local
        ));
        assert!(!frame_updates_foreground_game(
            &outside,
            &exclusions,
            game_local
        ));
        assert!(!frame_updates_foreground_game(
            &tiny_inside,
            &exclusions,
            game_local
        ));
    }
}
