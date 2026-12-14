//! Port of the legacy `src/system_snapshot.h/.cpp`.
//!
//! Background system and media snapshot service (CPU, memory, GPU, battery,
//! network, and Windows media session state).

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::core::{Interface, PCWSTR};
use windows_future::IAsyncOperation;
use windows::Win32::Foundation::{FILETIME, NO_ERROR, WIN32_ERROR};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter3, IDXGIFactory6};
use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2, MIB_IF_ROW2};
use windows::Win32::NetworkManagement::Ndis::{IfOperStatusUp, MediaConnectStateConnected};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW, PdhRemoveCounter, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_FMT_LARGE,
    PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY_LOCAL_MACHINE, KEY_READ,
};
use windows::Win32::System::SystemInformation::{
    GetNativeSystemInfo, GlobalMemoryStatusEx, MEMORYSTATUSEX, SYSTEM_INFO,
};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};
use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager as MediaSessionManager;
use windows::Media::Control::GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus;

/// CPU snapshot.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CpuSnapshot {
    pub available: bool,
    pub usage_percent: f64,
    pub logical_processors: u32,
    pub name: String,
}

/// Memory snapshot.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MemorySnapshot {
    pub available: bool,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub free_bytes: u64,
    pub usage_percent: f64,
}

/// GPU snapshot.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GpuSnapshot {
    pub available: bool,
    pub name: String,
    pub usage_percent: f64,
    pub vram_total_bytes: u64,
    pub vram_used_bytes: u64,
}

/// Battery snapshot.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BatterySnapshot {
    pub available: bool,
    pub percent: f64,
    pub charging: bool,
    pub plugged_in: bool,
    pub saver: bool,
}

/// Network snapshot.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NetworkSnapshot {
    pub available: bool,
    pub connected: bool,
    pub download_bytes_per_sec: u64,
    pub upload_bytes_per_sec: u64,
    pub received_bytes: u64,
    pub sent_bytes: u64,
}

/// Media session snapshot.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaSnapshot {
    pub available: bool,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub source_app: String,
    pub playback_status: String,
    pub can_play_pause: bool,
    pub can_next: bool,
    pub can_previous: bool,
}

impl Default for MediaSnapshot {
    fn default() -> Self {
        Self {
            available: false,
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            source_app: String::new(),
            playback_status: "closed".to_string(),
            can_play_pause: false,
            can_next: false,
            can_previous: false,
        }
    }
}

/// Callback invoked when snapshots change: `(system_changed, media_changed)`.
pub type ChangedCallback = Arc<dyn Fn(bool, bool) + Send + Sync>;

const MEDIA_ACTION_NONE: u8 = 0;
const MEDIA_ACTION_PLAY_PAUSE: u8 = 1;
const MEDIA_ACTION_NEXT: u8 = 2;
const MEDIA_ACTION_PREVIOUS: u8 = 3;

#[derive(Default)]
struct Snapshots {
    cpu: CpuSnapshot,
    memory: MemorySnapshot,
    gpu: GpuSnapshot,
    battery: BatterySnapshot,
    network: NetworkSnapshot,
    media: MediaSnapshot,
    system_error: String,
    media_error: String,
}

#[derive(Default)]
struct PdhState {
    query: Option<PDH_HQUERY>,
    util_counter: Option<PDH_HCOUNTER>,
    mem_counter: Option<PDH_HCOUNTER>,
}

// SAFETY: PDH handle values are only accessed while holding the mutex.
unsafe impl Send for PdhState {}

#[derive(Default)]
struct PreviousSample {
    idle: u64,
    kernel: u64,
    user: u64,
    received: u64,
    sent: u64,
    network_sample: Option<Instant>,
}

struct ServiceState {
    snapshots: Mutex<Snapshots>,
    changed_callback: Mutex<Option<ChangedCallback>>,
    pending_media_action: AtomicU8,
    stop_requested: AtomicBool,
    gpu_pdh: Mutex<PdhState>,
    previous: Mutex<PreviousSample>,
    cpu_name: Mutex<String>,
}

fn filetime_value(value: &FILETIME) -> u64 {
    (u64::from(value.dwHighDateTime) << 32) | u64::from(value.dwLowDateTime)
}

fn media_equal(a: &MediaSnapshot, b: &MediaSnapshot) -> bool {
    a.available == b.available
        && a.title == b.title
        && a.artist == b.artist
        && a.album == b.album
        && a.source_app == b.source_app
        && a.playback_status == b.playback_status
        && a.can_play_pause == b.can_play_pause
        && a.can_next == b.can_next
        && a.can_previous == b.can_previous
}

fn cpu_equal(a: &CpuSnapshot, b: &CpuSnapshot) -> bool {
    a.available == b.available
        && a.usage_percent == b.usage_percent
        && a.logical_processors == b.logical_processors
        && a.name == b.name
}

fn memory_equal(a: &MemorySnapshot, b: &MemorySnapshot) -> bool {
    a.available == b.available
        && a.total_bytes == b.total_bytes
        && a.used_bytes == b.used_bytes
        && a.free_bytes == b.free_bytes
        && a.usage_percent == b.usage_percent
}

fn gpu_equal(a: &GpuSnapshot, b: &GpuSnapshot) -> bool {
    a.available == b.available
        && a.name == b.name
        && a.usage_percent == b.usage_percent
        && a.vram_total_bytes == b.vram_total_bytes
        && a.vram_used_bytes == b.vram_used_bytes
}

fn battery_equal(a: &BatterySnapshot, b: &BatterySnapshot) -> bool {
    a.available == b.available
        && a.percent == b.percent
        && a.charging == b.charging
        && a.plugged_in == b.plugged_in
        && a.saver == b.saver
}

fn network_equal(a: &NetworkSnapshot, b: &NetworkSnapshot) -> bool {
    a.available == b.available
        && a.connected == b.connected
        && a.download_bytes_per_sec == b.download_bytes_per_sec
        && a.upload_bytes_per_sec == b.upload_bytes_per_sec
        && a.received_bytes == b.received_bytes
        && a.sent_bytes == b.sent_bytes
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

fn from_wide_until_nul(buffer: &[u16]) -> String {
    let length = buffer.iter().position(|&unit| unit == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..length])
}

impl ServiceState {
    fn new() -> Self {
        Self {
            snapshots: Mutex::new(Snapshots::default()),
            changed_callback: Mutex::new(None),
            pending_media_action: AtomicU8::new(MEDIA_ACTION_NONE),
            stop_requested: AtomicBool::new(false),
            gpu_pdh: Mutex::new(PdhState::default()),
            previous: Mutex::new(PreviousSample::default()),
            cpu_name: Mutex::new(String::new()),
        }
    }

    fn init_gpu_pdh(&self) -> bool {
        let mut pdh = self.gpu_pdh.lock().unwrap_or_else(|e| e.into_inner());
        close_gpu_pdh_locked(&mut pdh);

        let mut query = PDH_HQUERY::default();
        // SAFETY: valid out pointer and counter paths below.
        let status = unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) };
        if status != 0 {
            return false;
        }

        let paths = [
            "\\GPU Engine(*engtype_3D)\\Utilization Percentage",
            "\\GPU Engine(*engtype_Graphics)\\Utilization Percentage",
            "\\GPU Engine(*)\\Utilization Percentage",
        ];
        let mut util_counter = PDH_HCOUNTER::default();
        let mut added = false;
        for path in paths {
            let path_w = wide(path);
            let status = unsafe {
                PdhAddEnglishCounterW(query, PCWSTR(path_w.as_ptr()), 0, &mut util_counter)
            };
            if status == 0 {
                added = true;
                break;
            }
        }
        if !added {
            // SAFETY: closes the query opened above.
            let _ = unsafe { PdhCloseQuery(query) };
            return false;
        }

        let mem_path = wide("\\GPU Adapter Memory(*)\\Dedicated Usage");
        let mut mem_counter = PDH_HCOUNTER::default();
        let mem_added = unsafe {
            PdhAddEnglishCounterW(query, PCWSTR(mem_path.as_ptr()), 0, &mut mem_counter)
        } == 0;
        // SAFETY: priming collection as in the legacy implementation.
        let _ = unsafe { PdhCollectQueryData(query) };

        pdh.query = Some(query);
        pdh.util_counter = Some(util_counter);
        pdh.mem_counter = if mem_added { Some(mem_counter) } else { None };
        true
    }

    fn close_gpu_pdh(&self) {
        let mut pdh = self.gpu_pdh.lock().unwrap_or_else(|e| e.into_inner());
        close_gpu_pdh_locked(&mut pdh);
    }

    fn read_gpu_utilization(&self) -> f64 {
        let pdh = self.gpu_pdh.lock().unwrap_or_else(|e| e.into_inner());
        read_pdh_counter_average(pdh.util_counter).clamp(0.0, 100.0)
    }

    fn read_gpu_mem_bytes(&self) -> u64 {
        let pdh = self.gpu_pdh.lock().unwrap_or_else(|e| e.into_inner());
        let Some(counter) = pdh.mem_counter else {
            return 0;
        };
        let mut buf_size = 0u32;
        let mut item_count = 0u32;
        // SAFETY: first call queries required buffer size only.
        let status = unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT_LARGE,
                &mut buf_size,
                &mut item_count,
                None,
            )
        };
        if status != PDH_MORE_DATA || item_count == 0 {
            return 0;
        }
        let mut buf: Vec<u64> = vec![0; (buf_size as usize).div_ceil(8)];
        let items = buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        // SAFETY: buffer is sized from the PDH_MORE_DATA response.
        let status = unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT_LARGE,
                &mut buf_size,
                &mut item_count,
                Some(items),
            )
        };
        if status != 0 || item_count == 0 {
            return 0;
        }
        let mut total: u64 = 0;
        for index in 0..item_count as usize {
            // SAFETY: item_count entries were written into `items`.
            let value = unsafe { (*items.add(index)).FmtValue.Anonymous.largeValue };
            total = total.wrapping_add(value as u64);
        }
        total
    }

    fn set_system_error(&self, message: String) {
        self.snapshots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .system_error = message;
    }

    fn set_media_error(&self, message: String) {
        self.snapshots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .media_error = message;
    }

    fn read_cpu_name(&self) -> String {
        let mut cached = self.cpu_name.lock().unwrap_or_else(|e| e.into_inner());
        if cached.is_empty() {
            let sub_key = wide("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0");
            let mut key = windows::Win32::System::Registry::HKEY::default();
            // SAFETY: registry APIs with valid pointers.
            let opened = unsafe {
                RegOpenKeyExW(
                    HKEY_LOCAL_MACHINE,
                    PCWSTR(sub_key.as_ptr()),
                    Some(0),
                    KEY_READ,
                    &mut key,
                )
            } == WIN32_ERROR(0);
            if opened {
                let value_name = wide("ProcessorNameString");
                let mut buffer = [0u16; 256];
                let mut size = (buffer.len() * 2) as u32;
                // SAFETY: `buffer` is writable for `size` bytes.
                let status = unsafe {
                    RegQueryValueExW(
                        key,
                        PCWSTR(value_name.as_ptr()),
                        None,
                        None,
                        Some(buffer.as_mut_ptr().cast::<u8>()),
                        Some(&mut size),
                    )
                };
                // SAFETY: closes the key opened above.
                let _ = unsafe { RegCloseKey(key) };
                if status == WIN32_ERROR(0) {
                    *cached = from_wide_until_nul(&buffer);
                }
            }
        }
        cached.clone()
    }

    fn sample_system(&self) -> bool {
        let mut errors = String::new();
        let mut add_error = |message: &str| {
            if !errors.is_empty() {
                errors.push('\n');
            }
            errors.push_str(message);
        };

        let mut cpu = CpuSnapshot::default();
        let mut system_info = SYSTEM_INFO::default();
        // SAFETY: valid pointer to a SYSTEM_INFO.
        unsafe { GetNativeSystemInfo(&mut system_info) };
        cpu.logical_processors = system_info.dwNumberOfProcessors;
        cpu.name = self.read_cpu_name();

        let mut idle = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        // SAFETY: three valid out pointers.
        let times_ok = unsafe {
            GetSystemTimes(
                Some(&mut idle),
                Some(&mut kernel),
                Some(&mut user),
            )
        }
        .is_ok();
        if times_ok {
            let idle_value = filetime_value(&idle);
            let kernel_value = filetime_value(&kernel);
            let user_value = filetime_value(&user);
            let mut previous = self.previous.lock().unwrap_or_else(|e| e.into_inner());
            let total_delta = kernel_value
                .wrapping_sub(previous.kernel)
                .wrapping_add(user_value.wrapping_sub(previous.user));
            let idle_delta = idle_value.wrapping_sub(previous.idle);
            cpu.available = previous.kernel != 0 && total_delta > 0;
            if cpu.available {
                cpu.usage_percent = (100.0
                    * total_delta.wrapping_sub(idle_delta) as f64
                    / total_delta as f64)
                    .clamp(0.0, 100.0);
            }
            previous.idle = idle_value;
            previous.kernel = kernel_value;
            previous.user = user_value;
        } else {
            add_error("CPU sampling failed.");
        }

        let mut memory = MemorySnapshot::default();
        let mut memory_status = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: `memory_status.dwLength` is initialized.
        if unsafe { GlobalMemoryStatusEx(&mut memory_status) }.is_ok() {
            memory.available = true;
            memory.total_bytes = memory_status.ullTotalPhys;
            memory.free_bytes = memory_status.ullAvailPhys;
            memory.used_bytes = memory.total_bytes - memory.free_bytes;
            memory.usage_percent = f64::from(memory_status.dwMemoryLoad);
        } else {
            add_error("Memory sampling failed.");
        }

        let mut battery = BatterySnapshot::default();
        let mut power = SYSTEM_POWER_STATUS::default();
        // SAFETY: valid out pointer.
        if unsafe { GetSystemPowerStatus(&mut power) }.is_ok() {
            battery.available = power.BatteryFlag != 128 && power.BatteryLifePercent != 255;
            battery.percent = if battery.available {
                f64::from(power.BatteryLifePercent)
            } else {
                0.0
            };
            battery.plugged_in = power.ACLineStatus == 1;
            battery.charging = (power.BatteryFlag & 8) != 0;
            battery.saver = power.SystemStatusFlag != 0;
        } else {
            add_error("Battery sampling failed.");
        }

        let mut network = NetworkSnapshot::default();
        let network_sample_time = Instant::now();
        let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        // SAFETY: GetIfTable2 allocates the table; freed via FreeMibTable.
        let table_status = unsafe { GetIfTable2(&mut table) };
        if table_status == NO_ERROR && !table.is_null() {
            network.available = true;
            // SAFETY: table is valid and has NumEntries rows.
            unsafe {
                let num_entries = (*table).NumEntries;
                let base = table as *const u8;
                let table_offset = core::mem::offset_of!(MIB_IF_TABLE2, Table);
                let row_size = std::mem::size_of::<MIB_IF_ROW2>();
                for index in 0..num_entries as usize {
                    let row = base
                        .add(table_offset + index * row_size)
                        .cast::<MIB_IF_ROW2>();
                    let row = &*row;
                    if row.Type == 24 // IF_TYPE_SOFTWARE_LOOPBACK
                        || row.OperStatus != IfOperStatusUp
                        || row.MediaConnectState != MediaConnectStateConnected
                    {
                        continue;
                    }
                    network.connected = true;
                    network.received_bytes =
                        network.received_bytes.wrapping_add(row.InOctets);
                    network.sent_bytes = network.sent_bytes.wrapping_add(row.OutOctets);
                }
                FreeMibTable(table as *const c_void);
            }
            let mut previous = self.previous.lock().unwrap_or_else(|e| e.into_inner());
            let elapsed_seconds = previous
                .network_sample
                .map(|sample| network_sample_time.duration_since(sample).as_secs_f64())
                .unwrap_or(0.0);
            if elapsed_seconds > 0.0
                && previous.received > 0
                && network.received_bytes >= previous.received
            {
                network.download_bytes_per_sec = ((network.received_bytes - previous.received)
                    as f64
                    / elapsed_seconds) as u64;
            }
            if elapsed_seconds > 0.0
                && previous.sent > 0
                && network.sent_bytes >= previous.sent
            {
                network.upload_bytes_per_sec =
                    ((network.sent_bytes - previous.sent) as f64 / elapsed_seconds) as u64;
            }
            previous.received = network.received_bytes;
            previous.sent = network.sent_bytes;
            previous.network_sample = Some(network_sample_time);
        } else {
            add_error("Network sampling failed.");
        }

        let mut gpu = GpuSnapshot::default();
        {
            // SAFETY: standard DXGI factory creation.
            if let Ok(factory) = unsafe { CreateDXGIFactory1::<IDXGIFactory6>() } {
                let mut best_vram: u64 = 0;
                for index in 0..4u32 {
                    // SAFETY: COM method; iteration stops on failure.
                    let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else {
                        break;
                    };
                    // SAFETY: COM method returns adapter description.
                    let Ok(desc) = (unsafe { adapter.GetDesc() }) else {
                        continue;
                    };
                    let dedicated = desc.DedicatedVideoMemory as u64;
                    if dedicated == 0 {
                        continue;
                    }
                    if dedicated > best_vram {
                        best_vram = dedicated;
                        gpu.available = true;
                        gpu.vram_total_bytes = dedicated;
                        gpu.name = from_wide_until_nul(&desc.Description);
                        let _ = adapter.cast::<IDXGIAdapter3>();
                    }
                }
            }

            let has_query = self
                .gpu_pdh
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .query
                .is_some();
            if gpu.available && !has_query {
                self.init_gpu_pdh();
            }
            let collect_ok = {
                let pdh = self.gpu_pdh.lock().unwrap_or_else(|e| e.into_inner());
                match pdh.query {
                    Some(query) => {
                        // SAFETY: query handle is valid while locked.
                        let status = unsafe { PdhCollectQueryData(query) };
                        status == 0
                    }
                    None => false,
                }
            };
            if gpu.available && collect_ok {
                gpu.usage_percent = self.read_gpu_utilization();
                let mem_bytes = self.read_gpu_mem_bytes();
                if mem_bytes > 0 {
                    gpu.vram_used_bytes = mem_bytes;
                }
            }
        }

        let changed = {
            let mut state = self.snapshots.lock().unwrap_or_else(|e| e.into_inner());
            let changed = !cpu_equal(&state.cpu, &cpu)
                || !memory_equal(&state.memory, &memory)
                || !gpu_equal(&state.gpu, &gpu)
                || !battery_equal(&state.battery, &battery)
                || !network_equal(&state.network, &network);
            state.cpu = cpu;
            state.memory = memory;
            state.gpu = gpu;
            state.battery = battery;
            state.network = network;
            changed
        };
        self.set_system_error(errors);
        changed
    }

    fn sample_media(&self) -> bool {
        let mut next = MediaSnapshot::default();
        let sample_result = sample_media_session(&mut next, &self.pending_media_action);
        match sample_result {
            Ok(()) => self.set_media_error(String::new()),
            Err(message) => {
                self.set_media_error(format!("Media session: {message}"));
                self.pending_media_action
                    .store(MEDIA_ACTION_NONE, Ordering::SeqCst);
            }
        }

        {
            let mut state = self.snapshots.lock().unwrap_or_else(|e| e.into_inner());
            let changed = !media_equal(&state.media, &next);
            state.media = next;
            changed
        }
    }

    fn worker_main(self: Arc<Self>) {
        // SAFETY: initializes the WinRT apartment for this worker thread.
        let apartment = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        let initialized = apartment.is_ok();
        if let Err(error) = apartment {
            self.set_media_error(format!("Media runtime: {}", error.message()));
        }

        while !self.stop_requested.load(Ordering::SeqCst) {
            let system_changed = self.sample_system();
            let media_changed = self.sample_media();
            if system_changed || media_changed {
                let callback = self
                    .changed_callback
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                if let Some(callback) = callback {
                    callback(system_changed, media_changed);
                }
            }
            for _ in 0..10 {
                if self.stop_requested.load(Ordering::SeqCst) {
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
        }

        if initialized {
            // SAFETY: balances the successful RoInitialize above.
            unsafe { RoUninitialize() };
        }
    }
}

fn close_gpu_pdh_locked(pdh: &mut PdhState) {
    if let Some(counter) = pdh.util_counter.take() {
        // SAFETY: counter was created for this query.
        let _ = unsafe { PdhRemoveCounter(counter) };
    }
    if let Some(counter) = pdh.mem_counter.take() {
        // SAFETY: counter was created for this query.
        let _ = unsafe { PdhRemoveCounter(counter) };
    }
    if let Some(query) = pdh.query.take() {
        // SAFETY: query handle is owned by this state.
        let _ = unsafe { PdhCloseQuery(query) };
    }
}

fn read_pdh_counter_average(counter: Option<PDH_HCOUNTER>) -> f64 {
    let Some(counter) = counter else {
        return 0.0;
    };
    let mut buf_size = 0u32;
    let mut item_count = 0u32;
    // SAFETY: first call queries required buffer size only.
    let status = unsafe {
        PdhGetFormattedCounterArrayW(
            counter,
            PDH_FMT_DOUBLE,
            &mut buf_size,
            &mut item_count,
            None,
        )
    };
    if status != PDH_MORE_DATA || item_count == 0 {
        return 0.0;
    }
    let mut buf: Vec<u64> = vec![0; (buf_size as usize).div_ceil(8)];
    let items = buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
    // SAFETY: buffer is sized from the PDH_MORE_DATA response.
    let status = unsafe {
        PdhGetFormattedCounterArrayW(
            counter,
            PDH_FMT_DOUBLE,
            &mut buf_size,
            &mut item_count,
            Some(items),
        )
    };
    if status != 0 || item_count == 0 {
        return 0.0;
    }
    let mut max_val = 0.0f64;
    for index in 0..item_count as usize {
        // SAFETY: item_count entries were written into `items`.
        let value = unsafe { (*items.add(index)).FmtValue.Anonymous.doubleValue };
        if value > max_val {
            max_val = value;
        }
    }
    max_val
}

thread_local! {
    static MEDIA_MANAGER: RefCell<Option<MediaSessionManager>> = const { RefCell::new(None) };
}

fn current_media_manager() -> windows::core::Result<MediaSessionManager> {
    let existing = MEDIA_MANAGER.with(|slot| slot.borrow().clone());
    if let Some(manager) = existing {
        return Ok(manager);
    }
    let operation: IAsyncOperation<MediaSessionManager> = MediaSessionManager::RequestAsync()?;
    let manager = operation.join()?;
    MEDIA_MANAGER.with(|slot| *slot.borrow_mut() = Some(manager.clone()));
    Ok(manager)
}

fn sample_media_session(
    next: &mut MediaSnapshot,
    pending_action: &AtomicU8,
) -> Result<(), String> {
    let result = (|| -> windows::core::Result<()> {
        let manager = current_media_manager()?;
        let session = manager.GetCurrentSession().ok();
        if let Some(session) = session {
            next.available = true;
            next.source_app = session.SourceAppUserModelId()?.to_string_lossy();
            let playback = session.GetPlaybackInfo()?;
            let controls = playback.Controls()?;
            next.can_play_pause = controls.IsPlayPauseToggleEnabled()?;
            next.can_next = controls.IsNextEnabled()?;
            next.can_previous = controls.IsPreviousEnabled()?;
            next.playback_status = match playback.PlaybackStatus()? {
                PlaybackStatus::Playing => "playing",
                PlaybackStatus::Paused => "paused",
                PlaybackStatus::Stopped => "stopped",
                _ => "closed",
            }
            .to_string();
            let properties = session.TryGetMediaPropertiesAsync()?.join()?;
            next.title = properties.Title()?.to_string_lossy();
            next.artist = properties.Artist()?.to_string_lossy();
            next.album = properties.AlbumTitle()?.to_string_lossy();

            match pending_action.swap(MEDIA_ACTION_NONE, Ordering::SeqCst) {
                MEDIA_ACTION_PLAY_PAUSE => {
                    session.TryTogglePlayPauseAsync()?.join()?;
                }
                MEDIA_ACTION_NEXT => {
                    session.TrySkipNextAsync()?.join()?;
                }
                MEDIA_ACTION_PREVIOUS => {
                    session.TrySkipPreviousAsync()?.join()?;
                }
                _ => {}
            }
        } else {
            pending_action.store(MEDIA_ACTION_NONE, Ordering::SeqCst);
        }
        Ok(())
    })();
    result.map_err(|error| error.message())
}

/// Background snapshot service.
pub struct SystemSnapshotService {
    state: Arc<ServiceState>,
    worker: Option<JoinHandle<()>>,
}

impl Default for SystemSnapshotService {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for SystemSnapshotService {
    fn drop(&mut self) {
        self.stop();
        self.state.close_gpu_pdh();
    }
}

impl SystemSnapshotService {
    /// Creates the service without starting sampling.
    pub fn new() -> Self {
        Self {
            state: Arc::new(ServiceState::new()),
            worker: None,
        }
    }

    /// Starts (or restarts) the background sampling worker.
    pub fn start(&mut self, callback: Option<ChangedCallback>) -> bool {
        self.stop();
        *self
            .state
            .changed_callback
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = callback;
        self.state.stop_requested.store(false, Ordering::SeqCst);
        let state = Arc::clone(&self.state);
        self.worker = Some(thread::spawn(move || state.worker_main()));
        true
    }

    /// Stops the background sampling worker.
    pub fn stop(&mut self) {
        if let Some(worker) = self.worker.take() {
            self.state.stop_requested.store(true, Ordering::SeqCst);
            let _ = worker.join();
        }
    }

    pub fn get_cpu(&self) -> CpuSnapshot {
        self.state
            .snapshots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cpu
            .clone()
    }

    pub fn get_memory(&self) -> MemorySnapshot {
        self.state
            .snapshots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .memory
            .clone()
    }

    pub fn get_gpu(&self) -> GpuSnapshot {
        self.state
            .snapshots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .gpu
            .clone()
    }

    pub fn get_battery(&self) -> BatterySnapshot {
        self.state
            .snapshots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .battery
            .clone()
    }

    pub fn get_network(&self) -> NetworkSnapshot {
        self.state
            .snapshots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .network
            .clone()
    }

    pub fn get_media(&self) -> MediaSnapshot {
        self.state
            .snapshots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .media
            .clone()
    }

    pub fn request_media_play_pause(&self) -> bool {
        if !self.get_media().can_play_pause {
            return false;
        }
        self.state
            .pending_media_action
            .store(MEDIA_ACTION_PLAY_PAUSE, Ordering::SeqCst);
        true
    }

    pub fn request_media_next(&self) -> bool {
        if !self.get_media().can_next {
            return false;
        }
        self.state
            .pending_media_action
            .store(MEDIA_ACTION_NEXT, Ordering::SeqCst);
        true
    }

    pub fn request_media_previous(&self) -> bool {
        if !self.get_media().can_previous {
            return false;
        }
        self.state
            .pending_media_action
            .store(MEDIA_ACTION_PREVIOUS, Ordering::SeqCst);
        true
    }

    pub fn get_last_error(&self) -> String {
        let state = self.state.snapshots.lock().unwrap_or_else(|e| e.into_inner());
        if state.system_error.is_empty() {
            return state.media_error.clone();
        }
        if state.media_error.is_empty() {
            return state.system_error.clone();
        }
        format!("{}\n{}", state.system_error, state.media_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_snapshot_default_status_is_closed() {
        let snapshot = MediaSnapshot::default();
        assert_eq!(snapshot.playback_status, "closed");
        assert!(!snapshot.available);
        assert!(media_equal(&snapshot, &MediaSnapshot::default()));
    }

    #[test]
    fn media_requests_require_capability() {
        let service = SystemSnapshotService::new();
        assert!(!service.request_media_play_pause());
        assert!(!service.request_media_next());
        assert!(!service.request_media_previous());
    }

    #[test]
    fn last_error_combines_system_and_media_errors() {
        let service = SystemSnapshotService::new();
        assert_eq!(service.get_last_error(), "");
        service.state.set_media_error("m".into());
        assert_eq!(service.get_last_error(), "m");
        service.state.set_system_error("s".into());
        assert_eq!(service.get_last_error(), "s\nm");
    }

    #[test]
    fn start_stop_worker_and_sample_system() {
        let mut service = SystemSnapshotService::new();
        let called = Arc::new(AtomicBool::new(false));
        let called_clone = Arc::clone(&called);
        assert!(service.start(Some(Arc::new(move |_, _| {
            called_clone.store(true, Ordering::SeqCst);
        }))));
        thread::sleep(Duration::from_millis(150));
        service.stop();
        let memory = service.get_memory();
        assert!(memory.total_bytes > 0);
        assert!(service.get_cpu().logical_processors > 0);
        let _ = called.load(Ordering::SeqCst);
    }

    #[test]
    fn percentage_helpers_match_legacy_comparisons() {
        assert!(cpu_equal(
            &CpuSnapshot::default(),
            &CpuSnapshot::default()
        ));
        assert!(memory_equal(
            &MemorySnapshot::default(),
            &MemorySnapshot::default()
        ));
        assert!(gpu_equal(&GpuSnapshot::default(), &GpuSnapshot::default()));
        assert!(battery_equal(
            &BatterySnapshot::default(),
            &BatterySnapshot::default()
        ));
        assert!(network_equal(
            &NetworkSnapshot::default(),
            &NetworkSnapshot::default()
        ));
    }
}
