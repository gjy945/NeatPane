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
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_11_0,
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

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FpsSample {
    pub fps: f32,
}

struct DuplicationState {
    _device: ID3D11Device,
    duplication: IDXGIOutputDuplication,
    origin: POINT,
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

fn dirty_rects(duplication: &IDXGIOutputDuplication, metadata_bytes: u32) -> Vec<RECT> {
    let rect_bytes = std::mem::size_of::<RECT>() as u32;
    // Size the buffer from TotalMetadataBufferSize: a zero-size probe returns
    // E_INVALIDARG on some Windows builds instead of reporting the requirement.
    let capacity = metadata_bytes.clamp(rect_bytes, 16 * 1024 * 1024);
    let count = (capacity as usize).div_ceil(std::mem::size_of::<RECT>());
    let mut buffer = vec![RECT::default(); count];
    let mut size = 0u32;
    // SAFETY: buffer holds `capacity` bytes and `size` is writable.
    let mut result = unsafe {
        duplication.GetFrameDirtyRects(capacity, buffer.as_mut_ptr(), &mut size)
    };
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
                unsafe {
                    MonitorFromPoint(
                        POINT { x: 0, y: 0 },
                        MONITOR_DEFAULTTOPRIMARY,
                    )
                }
            } else {
                // SAFETY: plain monitor lookup for the foreground window.
                unsafe { MonitorFromWindow(foreground, MONITOR_DEFAULTTONEAREST) }
            };
            self.state = Some(resolve_duplication_for_monitor(monitor)?);
        }
        let state = self.state.as_ref().expect("duplication initialized");
        let origin = state.origin;
        let exclusions = island_exclusion_rects(origin);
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
                    let mut changed_outside_island = false;
                    if info.TotalMetadataBufferSize > 0 {
                        let rects =
                            dirty_rects(&state.duplication, info.TotalMetadataBufferSize);
                        changed_outside_island = rects.iter().any(|rect| {
                            rect.right > rect.left
                                && rect.bottom > rect.top
                                && !exclusions.iter().any(|outer| containment(*rect, *outer))
                        });
                    }
                    // SAFETY: release the acquired frame before the next call.
                    let _ = unsafe { state.duplication.ReleaseFrame() };
                    drop(resource);
                    if changed_outside_island {
                        game_frames = game_frames
                            .saturating_add(info.AccumulatedFrames.max(1));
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
}
