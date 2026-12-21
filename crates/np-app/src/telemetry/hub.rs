//! Owns the provider threads and exposes a cheap, non-blocking snapshot for
//! the top status bar UI thread.

use std::sync::Arc;

use crate::telemetry::providers::active_window::{ActiveWindowSample, ActiveWindowSampler};
use crate::telemetry::providers::battery::{BatterySample, BatterySampler};
use crate::telemetry::providers::clock::{spawn_clock_provider, ClockSample};
use crate::telemetry::providers::cpu::{CpuSample, CpuSampler};
use crate::telemetry::providers::fps::{FpsSample, FpsSampler};
use crate::telemetry::providers::gpu::{GpuSample, GpuSampler};
use crate::telemetry::providers::ime::{ImeSample, ImeSampler};
use crate::telemetry::providers::media::{MediaSample, MediaSampler};
use crate::telemetry::providers::memory::{MemorySample, MemorySampler};
use crate::telemetry::providers::network::{NetworkSample, NetworkSampler};
use crate::telemetry::providers::temperature::{TemperatureSample, TemperatureSampler};
use crate::telemetry::providers::volume::{VolumeSample, VolumeSampler};
use crate::telemetry::{read_fresh, ProviderCell, ProviderControl};

/// Provider enable flags and sampling periods (milliseconds).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TelemetryConfig {
    pub cpu_enabled: bool,
    pub cpu_interval_ms: u64,
    pub memory_enabled: bool,
    pub memory_interval_ms: u64,
    pub gpu_enabled: bool,
    pub gpu_interval_ms: u64,
    pub fps_enabled: bool,
    pub fps_interval_ms: u64,
    pub temperature_enabled: bool,
    pub temperature_interval_ms: u64,
    pub network_enabled: bool,
    pub network_interval_ms: u64,
    pub volume_enabled: bool,
    pub volume_interval_ms: u64,
    pub battery_enabled: bool,
    pub battery_interval_ms: u64,
    pub ime_enabled: bool,
    pub ime_interval_ms: u64,
    pub media_enabled: bool,
    pub media_interval_ms: u64,
    pub clock_enabled: bool,
    pub clock_interval_ms: u64,
    pub active_window_enabled: bool,
    pub active_window_interval_ms: u64,
}

impl TelemetryConfig {
    /// Island-only config: media sampling on/off with a short interval, all
    /// other providers off. Single constructor avoids field-by-field
    /// overwrites at the island call site.
    pub fn island_media(enabled: bool, interval_ms: u64) -> Self {
        Self {
            cpu_enabled: false,
            memory_enabled: false,
            gpu_enabled: false,
            fps_enabled: false,
            temperature_enabled: false,
            temperature_interval_ms: 1500,
            network_enabled: false,
            volume_enabled: false,
            battery_enabled: false,
            ime_enabled: false,
            clock_enabled: false,
            active_window_enabled: false,
            media_enabled: enabled,
            media_interval_ms: interval_ms.max(200),
            ..Self::default()
        }
    }
}

impl Default for TelemetryConfig {
    fn default() -> Self {
        Self {
            cpu_enabled: true,
            cpu_interval_ms: 1500,
            memory_enabled: true,
            memory_interval_ms: 2000,
            gpu_enabled: true,
            gpu_interval_ms: 2000,
            fps_enabled: true,
            fps_interval_ms: 600,
            temperature_enabled: false,
            temperature_interval_ms: 1500,
            network_enabled: true,
            network_interval_ms: 1000,
            volume_enabled: true,
            volume_interval_ms: 1000,
            battery_enabled: true,
            battery_interval_ms: 2000,
            ime_enabled: true,
            ime_interval_ms: 500,
            media_enabled: true,
            media_interval_ms: 1000,
            clock_enabled: true,
            clock_interval_ms: 1000,
            active_window_enabled: true,
            active_window_interval_ms: 400,
        }
    }
}

/// Snapshot values read on the UI thread. `None` means "render placeholder".
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TelemetrySnapshot {
    pub cpu: Option<CpuSample>,
    pub memory: Option<MemorySample>,
    pub gpu: Option<GpuSample>,
    pub fps: Option<FpsSample>,
    pub temperature: Option<TemperatureSample>,
    pub network: Option<NetworkSample>,
    pub volume: Option<VolumeSample>,
    pub battery: Option<BatterySample>,
    pub ime: Option<ImeSample>,
    pub media: Option<MediaSample>,
    pub clock: Option<ClockSample>,
    pub active_window: Option<ActiveWindowSample>,
}

pub struct TelemetryHub {
    cpu_cell: Arc<ProviderCell<CpuSample>>,
    memory_cell: Arc<ProviderCell<MemorySample>>,
    gpu_cell: Arc<ProviderCell<GpuSample>>,
    fps_cell: Arc<ProviderCell<FpsSample>>,
    temperature_cell: Arc<ProviderCell<TemperatureSample>>,
    network_cell: Arc<ProviderCell<NetworkSample>>,
    volume_cell: Arc<ProviderCell<VolumeSample>>,
    battery_cell: Arc<ProviderCell<BatterySample>>,
    ime_cell: Arc<ProviderCell<ImeSample>>,
    media_cell: Arc<ProviderCell<MediaSample>>,
    clock_cell: Arc<ProviderCell<ClockSample>>,
    active_window_cell: Arc<ProviderCell<ActiveWindowSample>>,
    cpu_control: Option<ProviderControl>,
    memory_control: Option<ProviderControl>,
    gpu_control: Option<ProviderControl>,
    fps_control: Option<ProviderControl>,
    temperature_control: Option<ProviderControl>,
    network_control: Option<ProviderControl>,
    volume_control: Option<ProviderControl>,
    battery_control: Option<ProviderControl>,
    ime_control: Option<ProviderControl>,
    media_control: Option<ProviderControl>,
    clock_control: Option<ProviderControl>,
    active_window_control: Option<ProviderControl>,
    cpu_interval_ms: u64,
    memory_interval_ms: u64,
    gpu_interval_ms: u64,
    fps_interval_ms: u64,
    temperature_interval_ms: u64,
    network_interval_ms: u64,
    volume_interval_ms: u64,
    battery_interval_ms: u64,
    ime_interval_ms: u64,
    media_interval_ms: u64,
    clock_interval_ms: u64,
    active_window_interval_ms: u64,
}

impl TelemetryHub {
    pub fn start(config: TelemetryConfig, on_dirty: Arc<dyn Fn() + Send + Sync>) -> Self {
        let cpu_cell = Arc::new(ProviderCell::new(Arc::clone(&on_dirty)));
        let memory_cell = Arc::new(ProviderCell::new(Arc::clone(&on_dirty)));
        let gpu_cell = Arc::new(ProviderCell::new(Arc::clone(&on_dirty)));
        let fps_cell = Arc::new(ProviderCell::new(Arc::clone(&on_dirty)));
        let temperature_cell = Arc::new(ProviderCell::new(Arc::clone(&on_dirty)));
        let network_cell = Arc::new(ProviderCell::new(Arc::clone(&on_dirty)));
        let volume_cell = Arc::new(ProviderCell::new(Arc::clone(&on_dirty)));
        let battery_cell = Arc::new(ProviderCell::new(Arc::clone(&on_dirty)));
        let ime_cell = Arc::new(ProviderCell::new(Arc::clone(&on_dirty)));
        let media_cell = Arc::new(ProviderCell::new(Arc::clone(&on_dirty)));
        let clock_cell = Arc::new(ProviderCell::new(Arc::clone(&on_dirty)));
        let active_window_cell = Arc::new(ProviderCell::new(on_dirty));

        let cpu_control = config.cpu_enabled.then(|| {
            let mut sampler = CpuSampler::new();
            crate::telemetry::spawn_provider(
                "cpu",
                config.cpu_interval_ms,
                Arc::clone(&cpu_cell),
                move || sampler.sample(),
            )
        });
        let memory_control = config.memory_enabled.then(|| {
            let mut sampler = MemorySampler::new();
            crate::telemetry::spawn_provider(
                "memory",
                config.memory_interval_ms,
                Arc::clone(&memory_cell),
                move || sampler.sample(),
            )
        });
        let gpu_control = config.gpu_enabled.then(|| {
            let mut sampler = GpuSampler::new();
            crate::telemetry::spawn_provider(
                "gpu",
                config.gpu_interval_ms,
                Arc::clone(&gpu_cell),
                move || sampler.sample(),
            )
        });
        let fps_control = config.fps_enabled.then(|| {
            let mut sampler = FpsSampler::new();
            crate::telemetry::spawn_provider(
                "fps",
                config.fps_interval_ms,
                Arc::clone(&fps_cell),
                move || sampler.sample(),
            )
        });
        let temperature_control = config.temperature_enabled.then(|| {
            let mut sampler = TemperatureSampler::new();
            crate::telemetry::spawn_provider(
                "temperature",
                config.temperature_interval_ms,
                Arc::clone(&temperature_cell),
                move || sampler.sample(),
            )
        });
        let network_control = config.network_enabled.then(|| {
            let mut sampler = NetworkSampler::new();
            crate::telemetry::spawn_provider(
                "network",
                config.network_interval_ms,
                Arc::clone(&network_cell),
                move || sampler.sample(),
            )
        });
        let volume_control = config.volume_enabled.then(|| {
            let mut sampler = VolumeSampler::new();
            crate::telemetry::spawn_provider(
                "volume",
                config.volume_interval_ms,
                Arc::clone(&volume_cell),
                move || sampler.sample(),
            )
        });
        let battery_control = config.battery_enabled.then(|| {
            let mut sampler = BatterySampler::new();
            crate::telemetry::spawn_provider(
                "battery",
                config.battery_interval_ms,
                Arc::clone(&battery_cell),
                move || sampler.sample(),
            )
        });
        let ime_control = config.ime_enabled.then(|| {
            let mut sampler = ImeSampler::new();
            crate::telemetry::spawn_provider(
                "ime",
                config.ime_interval_ms,
                Arc::clone(&ime_cell),
                move || sampler.sample(),
            )
        });
        let media_control = config.media_enabled.then(|| {
            let mut sampler = MediaSampler::new();
            crate::telemetry::spawn_provider(
                "media",
                config.media_interval_ms,
                Arc::clone(&media_cell),
                move || sampler.sample(),
            )
        });
        let clock_control = config
            .clock_enabled
            .then(|| spawn_clock_provider(Arc::clone(&clock_cell), config.clock_interval_ms));
        let active_window_control = config.active_window_enabled.then(|| {
            let mut sampler = ActiveWindowSampler::new();
            crate::telemetry::spawn_provider(
                "active-window",
                config.active_window_interval_ms,
                Arc::clone(&active_window_cell),
                move || sampler.sample(),
            )
        });

        Self {
            cpu_cell,
            memory_cell,
            gpu_cell,
            fps_cell,
            temperature_cell,
            network_cell,
            volume_cell,
            battery_cell,
            ime_cell,
            media_cell,
            clock_cell,
            active_window_cell,
            cpu_control,
            memory_control,
            gpu_control,
            fps_control,
            temperature_control,
            network_control,
            volume_control,
            battery_control,
            ime_control,
            media_control,
            clock_control,
            active_window_control,
            cpu_interval_ms: config.cpu_interval_ms,
            memory_interval_ms: config.memory_interval_ms,
            gpu_interval_ms: config.gpu_interval_ms,
            fps_interval_ms: config.fps_interval_ms,
            temperature_interval_ms: config.temperature_interval_ms,
            network_interval_ms: config.network_interval_ms,
            volume_interval_ms: config.volume_interval_ms,
            battery_interval_ms: config.battery_interval_ms,
            ime_interval_ms: config.ime_interval_ms,
            media_interval_ms: config.media_interval_ms,
            clock_interval_ms: config.clock_interval_ms,
            active_window_interval_ms: config.active_window_interval_ms,
        }
    }

    pub fn snapshot(&self) -> TelemetrySnapshot {
        TelemetrySnapshot {
            cpu: self
                .cpu_control
                .as_ref()
                .and_then(|_| read_fresh(&self.cpu_cell, self.cpu_interval_ms)),
            memory: self
                .memory_control
                .as_ref()
                .and_then(|_| read_fresh(&self.memory_cell, self.memory_interval_ms)),
            gpu: self
                .gpu_control
                .as_ref()
                .and_then(|_| read_fresh(&self.gpu_cell, self.gpu_interval_ms)),
            fps: self
                .fps_control
                .as_ref()
                .and_then(|_| read_fresh(&self.fps_cell, self.fps_interval_ms)),
            temperature: self
                .temperature_control
                .as_ref()
                .and_then(|_| read_fresh(&self.temperature_cell, self.temperature_interval_ms)),
            network: self
                .network_control
                .as_ref()
                .and_then(|_| read_fresh(&self.network_cell, self.network_interval_ms)),
            volume: self
                .volume_control
                .as_ref()
                .and_then(|_| read_fresh(&self.volume_cell, self.volume_interval_ms)),
            battery: self
                .battery_control
                .as_ref()
                .and_then(|_| read_fresh(&self.battery_cell, self.battery_interval_ms)),
            ime: self
                .ime_control
                .as_ref()
                .and_then(|_| read_fresh(&self.ime_cell, self.ime_interval_ms)),
            media: self
                .media_control
                .as_ref()
                .and_then(|_| read_fresh(&self.media_cell, self.media_interval_ms)),
            // The clock publishes once per minute, so its freshness window is
            // larger than the configured cadence.
            clock: self
                .clock_control
                .as_ref()
                .and_then(|_| read_fresh(&self.clock_cell, self.clock_interval_ms.max(75_000))),
            active_window: self
                .active_window_control
                .as_ref()
                .and_then(|_| read_fresh(&self.active_window_cell, self.active_window_interval_ms)),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn set_intervals(
        &mut self,
        cpu_ms: u64,
        memory_ms: u64,
        gpu_ms: u64,
        fps_ms: u64,
        temperature_ms: u64,
        network_ms: u64,
        volume_ms: u64,
        battery_ms: u64,
        ime_ms: u64,
        media_ms: u64,
        clock_ms: u64,
        active_window_ms: u64,
    ) {
        self.cpu_interval_ms = cpu_ms;
        self.memory_interval_ms = memory_ms;
        self.gpu_interval_ms = gpu_ms;
        self.fps_interval_ms = fps_ms;
        self.temperature_interval_ms = temperature_ms;
        self.network_interval_ms = network_ms;
        self.volume_interval_ms = volume_ms;
        self.battery_interval_ms = battery_ms;
        self.ime_interval_ms = ime_ms;
        self.media_interval_ms = media_ms;
        self.clock_interval_ms = clock_ms;
        self.active_window_interval_ms = active_window_ms;
        if let Some(control) = self.cpu_control.as_ref() {
            control.set_interval_ms(cpu_ms);
        }
        if let Some(control) = self.memory_control.as_ref() {
            control.set_interval_ms(memory_ms);
        }
        if let Some(control) = self.gpu_control.as_ref() {
            control.set_interval_ms(gpu_ms);
        }
        if let Some(control) = self.fps_control.as_ref() {
            control.set_interval_ms(fps_ms);
        }
        if let Some(control) = self.temperature_control.as_ref() {
            control.set_interval_ms(temperature_ms);
        }
        if let Some(control) = self.network_control.as_ref() {
            control.set_interval_ms(network_ms);
        }
        if let Some(control) = self.volume_control.as_ref() {
            control.set_interval_ms(volume_ms);
        }
        if let Some(control) = self.battery_control.as_ref() {
            control.set_interval_ms(battery_ms);
        }
        if let Some(control) = self.ime_control.as_ref() {
            control.set_interval_ms(ime_ms);
        }
        if let Some(control) = self.media_control.as_ref() {
            control.set_interval_ms(media_ms);
        }
        if let Some(control) = self.clock_control.as_ref() {
            control.set_interval_ms(clock_ms);
        }
        if let Some(control) = self.active_window_control.as_ref() {
            control.set_interval_ms(active_window_ms);
        }
    }

    pub fn stop_all(&mut self) {
        if let Some(mut control) = self.cpu_control.take() {
            control.stop();
        }
        if let Some(mut control) = self.memory_control.take() {
            control.stop();
        }
        if let Some(mut control) = self.gpu_control.take() {
            control.stop();
        }
        if let Some(mut control) = self.fps_control.take() {
            control.stop();
        }
        if let Some(mut control) = self.temperature_control.take() {
            control.stop();
        }
        if let Some(mut control) = self.network_control.take() {
            control.stop();
        }
        if let Some(mut control) = self.volume_control.take() {
            control.stop();
        }
        if let Some(mut control) = self.battery_control.take() {
            control.stop();
        }
        if let Some(mut control) = self.ime_control.take() {
            control.stop();
        }
        if let Some(mut control) = self.media_control.take() {
            control.stop();
        }
        if let Some(mut control) = self.clock_control.take() {
            control.stop();
        }
        if let Some(mut control) = self.active_window_control.take() {
            control.stop();
        }
    }
}

impl Drop for TelemetryHub {
    fn drop(&mut self) {
        self.stop_all();
    }
}
