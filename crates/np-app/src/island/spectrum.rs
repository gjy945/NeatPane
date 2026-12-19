//! Real system-audio spectrum tap for the island waveform bars.
//!
//! A background thread opens a WASAPI shared-mode loopback stream on the
//! default render endpoint, mixes the samples to mono, runs a 1024-point FFT
//! with a Hann window and publishes 7 log-spaced band energies as atomics.
//! When WASAPI is unavailable (no endpoint / device error) the thread retries
//! quietly and the renderer falls back to its procedural waveform.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub const BAND_COUNT: usize = 7;
pub const FFT_SIZE: usize = 1024;

pub struct SpectrumShared {
    bands: [AtomicU32; BAND_COUNT],
    live: AtomicBool,
}

pub struct SpectrumTap {
    shared: Arc<SpectrumShared>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl SpectrumTap {
    pub fn start() -> Self {
        let shared = Arc::new(SpectrumShared {
            bands: std::array::from_fn(|_| AtomicU32::new(0.0_f32.to_bits())),
            live: AtomicBool::new(false),
        });
        let stop = Arc::new(AtomicBool::new(false));
        let shared_thread = Arc::clone(&shared);
        let stop_thread = Arc::clone(&stop);
        let handle = std::thread::Builder::new()
            .name("np-audio-spectrum".to_string())
            .spawn(move || {
                capture_thread(shared_thread, stop_thread);
            })
            .ok();
        Self {
            shared,
            stop,
            handle,
        }
    }

    /// Latest 7 band energies in 0.0..=1.0 (smoothed in the capture thread).
    pub fn snapshot(&self) -> [f32; BAND_COUNT] {
        std::array::from_fn(|index| {
            f32::from_bits(self.shared.bands[index].load(Ordering::Relaxed))
        })
    }

    /// True once the loopback stream has delivered at least one FFT frame and
    /// the audio endpoint is still running.
    pub fn is_live(&self) -> bool {
        self.shared.live.load(Ordering::Relaxed)
    }
}

impl Drop for SpectrumTap {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// In-place iterative radix-2 Cooley-Tukey FFT. `re`/`im` length must be a
/// power of two.
pub fn fft_in_place(re: &mut [f32], im: &mut [f32]) {
    let n = re.len().min(im.len());
    if n < 2 || !n.is_power_of_two() {
        return;
    }
    // Bit-reversal permutation.
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2usize;
    while len <= n {
        let angle = -std::f32::consts::TAU / len as f32;
        let (w_re, w_im) = (angle.cos(), angle.sin());
        let mut start = 0usize;
        while start < n {
            let (mut cur_re, mut cur_im) = (1.0_f32, 0.0_f32);
            let half = len / 2;
            for k in 0..half {
                let a = start + k;
                let b = a + half;
                let t_re = re[b] * cur_re - im[b] * cur_im;
                let t_im = re[b] * cur_im + im[b] * cur_re;
                re[b] = re[a] - t_re;
                im[b] = im[a] - t_im;
                re[a] += t_re;
                im[a] += t_im;
                let next_re = cur_re * w_re - cur_im * w_im;
                cur_im = cur_re * w_im + cur_im * w_re;
                cur_re = next_re;
            }
            start += len;
        }
        len <<= 1;
    }
}

/// Log-spaced band edges (Hz) from 60 Hz to 12 kHz across 7 bands.
pub fn band_edges() -> [f32; BAND_COUNT + 1] {
    const MIN_HZ: f32 = 60.0;
    const MAX_HZ: f32 = 12_000.0;
    std::array::from_fn(|index| {
        MIN_HZ * (MAX_HZ / MIN_HZ).powf(index as f32 / BAND_COUNT as f32)
    })
}

/// Analyzes one frame of mono samples into 7 normalized band energies
/// (0.0 = silence floor, 1.0 = full-scale tone). Pure logic, unit-testable.
pub fn analyze_samples(samples: &[f32; FFT_SIZE], sample_rate: f32) -> [f32; BAND_COUNT] {
    let mut re = [0.0_f32; FFT_SIZE];
    let mut im = [0.0_f32; FFT_SIZE];
    let mut window_sum = 0.0_f32;
    for index in 0..FFT_SIZE {
        let phase = std::f32::consts::TAU * index as f32 / (FFT_SIZE - 1) as f32;
        let window = 0.5 - 0.5 * phase.cos();
        window_sum += window;
        re[index] = samples[index] * window;
    }
    fft_in_place(&mut re, &mut im);
    let norm = (2.0 / window_sum.max(1e-6)) as f32;
    let edges = band_edges();
    let bin_hz = sample_rate.max(8000.0) / FFT_SIZE as f32;
    let mut bands = [0.0_f32; BAND_COUNT];
    for band in 0..BAND_COUNT {
        let low_bin = (edges[band] / bin_hz).floor() as usize;
        let high_bin = ((edges[band + 1] / bin_hz).ceil() as usize)
            .min(FFT_SIZE / 2)
            .max(low_bin + 1);
        let mut peak = 0.0_f32;
        for bin in low_bin..high_bin.min(FFT_SIZE / 2 + 1) {
            let magnitude = (re[bin] * re[bin] + im[bin] * im[bin]).sqrt() * norm;
            peak = peak.max(magnitude);
        }
        // Map -55 dB .. -8 dB to 0..1 with a slight high-band tilt.
        let db = 20.0 * (peak + 1e-6).log10();
        let normalized = ((db + 55.0) / 47.0).clamp(0.0, 1.0);
        let tilt = 1.0 + 0.05 * band as f32;
        bands[band] = (normalized * tilt).powf(1.15).clamp(0.0, 1.0);
    }
    bands
}

fn publish(shared: &SpectrumShared, raw: [f32; BAND_COUNT]) {
    for index in 0..BAND_COUNT {
        let previous = f32::from_bits(shared.bands[index].load(Ordering::Relaxed));
        // Fast attack / smooth release so beat transients pop without chatter.
        let next = if raw[index] > previous {
            previous + (raw[index] - previous) * 0.62
        } else {
            previous * 0.84 + raw[index] * 0.16
        };
        shared.bands[index].store(next.to_bits(), Ordering::Relaxed);
    }
}

#[cfg(windows)]
fn capture_thread(shared: Arc<SpectrumShared>, stop: Arc<AtomicBool>) {
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
    // SAFETY: COM initialized for this dedicated worker thread and balanced
    // by CoUninitialize below.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    while !stop.load(Ordering::Relaxed) {
        if run_capture_session(&shared, &stop).is_err() {
            shared.live.store(false, Ordering::Relaxed);
            std::thread::sleep(Duration::from_millis(1500));
        }
    }
    // SAFETY: balances CoInitializeEx on the same thread.
    unsafe {
        CoUninitialize();
    }
}

#[cfg(windows)]
fn run_capture_session(
    shared: &Arc<SpectrumShared>,
    stop: &Arc<AtomicBool>,
) -> Result<(), ()> {
    use windows::Win32::Media::Audio::{
        eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
        MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};

    // SAFETY: all COM calls stay inside this worker thread; every resource is
    // released before returning and the format pointer is freed below.
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|_| ())?;
        let device = enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .map_err(|_| ())?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(|_| ())?;
        let format_ptr = client.GetMixFormat().map_err(|_| ())?;
        let format = *format_ptr;
        let init_result = client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK,
            2_000_000, // 200 ms shared buffer
            0,
            format_ptr,
            None,
        );
        let capture: Result<IAudioCaptureClient, _> = client.GetService();
        CoTaskMemFree(Some(format_ptr as *const core::ffi::c_void));
        init_result.map_err(|_| ())?;
        let capture = capture.map_err(|_| ())?;
        let channels = format.nChannels.max(1) as usize;
        let block_align = format.nBlockAlign.max(1) as usize;
        let sample_rate = format.nSamplesPerSec.max(8000) as f32;
        let bits = format.wBitsPerSample as usize;
        let is_float = format.wFormatTag == 3 || (format.wFormatTag == 0xFFFE && bits == 32);
        client.Start().map_err(|_| ())?;
        shared.live.store(true, Ordering::Relaxed);
        crate::utils::write_diagnostic_log_entry(
            "Island spectrum loopback live",
            crate::utils::DiagnosticLogLevel::Info,
        );

        let mut ring = [0.0_f32; FFT_SIZE];
        let mut filled = 0usize;
        let mut silent_run = 0usize;
        while !stop.load(Ordering::Relaxed) {
            let mut packets = 0usize;
            loop {
                let packet_frames = match capture.GetNextPacketSize() {
                    Ok(frames) => frames,
                    Err(_) => break,
                };
                if packet_frames == 0 {
                    break;
                }
                let mut data: *mut u8 = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut flags = 0u32;
                if capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                    .is_err()
                {
                    break;
                }
                let silent = flags & 0x2 != 0 || data.is_null();
                let frame_count = frames as usize;
                if silent {
                    for _ in 0..frame_count {
                        ring[filled % FFT_SIZE] = 0.0;
                        filled += 1;
                    }
                } else {
                    let base = data as *const u8;
                    let total_bytes = frame_count.saturating_mul(block_align);
                    for frame in 0..frame_count {
                        let frame_offset = frame * block_align;
                        let mut sum = 0.0_f32;
                        for channel in 0..channels {
                            let bytes_per_sample = (bits / 8).max(1);
                            let offset = frame_offset + channel * bytes_per_sample;
                            if offset + bytes_per_sample > total_bytes {
                                break;
                            }
                            let sample = if is_float && bits == 32 {
                                let mut raw = [0u8; 4];
                                raw.copy_from_slice(std::slice::from_raw_parts(
                                    base.add(offset),
                                    4,
                                ));
                                f32::from_le_bytes(raw)
                            } else if bits == 16 {
                                let mut raw = [0u8; 2];
                                raw.copy_from_slice(std::slice::from_raw_parts(
                                    base.add(offset),
                                    2,
                                ));
                                i16::from_le_bytes(raw) as f32 / 32768.0
                            } else {
                                0.0
                            };
                            sum += sample;
                        }
                        ring[filled % FFT_SIZE] = sum / channels as f32;
                        filled += 1;
                    }
                }
                let _ = capture.ReleaseBuffer(frames);
                packets += 1;
                if packets > 8 {
                    break;
                }
            }
            if filled >= FFT_SIZE {
                let mut ordered = [0.0_f32; FFT_SIZE];
                let start = filled % FFT_SIZE;
                for index in 0..FFT_SIZE {
                    ordered[index] = ring[(start + index) % FFT_SIZE];
                }
                let raw = analyze_samples(&ordered, sample_rate);
                let peak = raw.iter().copied().fold(0.0_f32, f32::max);
                if peak < 0.04 {
                    silent_run += 1;
                    // After sustained silence, let bars settle to the floor.
                    if silent_run > 6 {
                        publish(shared, [0.02; BAND_COUNT]);
                    } else {
                        publish(shared, raw);
                    }
                } else {
                    silent_run = 0;
                    publish(shared, raw);
                }
                filled = 0;
            }
            std::thread::sleep(Duration::from_millis(8));
        }
        let _ = client.Stop();
        shared.live.store(false, Ordering::Relaxed);
    }
    Ok(())
}

#[cfg(not(windows))]
fn capture_thread(shared: Arc<SpectrumShared>, _stop: Arc<AtomicBool>) {
    shared.live.store(false, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(freq: f32, sample_rate: f32, amplitude: f32) -> [f32; FFT_SIZE] {
        std::array::from_fn(|index| {
            let t = index as f32 / sample_rate;
            (std::f32::consts::TAU * freq * t).sin() * amplitude
        })
    }

    #[test]
    fn fft_and_band_edges_are_stable() {
        let edges = band_edges();
        assert_eq!(edges.len(), BAND_COUNT + 1);
        assert!((edges[0] - 60.0).abs() < 0.01);
        assert!((edges[BAND_COUNT] - 12_000.0).abs() < 1.0);
        for pair in edges.windows(2) {
            assert!(pair[1] > pair[0]);
        }
    }

    #[test]
    fn silence_floor_stays_low_and_tones_peak_in_their_band() {
        let silence = analyze_samples(&[0.0; FFT_SIZE], 48_000.0);
        assert!(silence.iter().all(|value| *value < 0.05));
        let tone_1k = analyze_samples(&tone(1_000.0, 48_000.0, 0.5), 48_000.0);
        let peak_band = tone_1k
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .map(|(index, _)| index)
            .unwrap();
        assert_eq!(peak_band, 3, "1 kHz falls in band 3 (580-1237 Hz)");
        assert!(tone_1k[peak_band] > 0.55);
        assert!(tone_1k[0] < tone_1k[peak_band] * 0.5);
        let tone_low = analyze_samples(&tone(90.0, 48_000.0, 0.5), 48_000.0);
        assert!(tone_low[0] > tone_low[3], "90 Hz excites the low band");
        let tone_high = analyze_samples(&tone(6_000.0, 48_000.0, 0.5), 48_000.0);
        assert!(tone_high[6] > tone_high[2], "6 kHz excites a high band");
    }

    #[test]
    fn beat_attack_is_faster_than_release() {
        let shared = SpectrumShared {
            bands: std::array::from_fn(|_| AtomicU32::new(0.0_f32.to_bits())),
            live: AtomicBool::new(true),
        };
        let mut raw = [0.0_f32; BAND_COUNT];
        raw[2] = 0.8;
        publish(&shared, raw);
        let after_attack = f32::from_bits(shared.bands[2].load(Ordering::Relaxed));
        assert!(after_attack > 0.45, "attack {after_attack}");
        let mut silence = [0.0_f32; BAND_COUNT];
        silence[2] = 0.05;
        publish(&shared, silence);
        let after_release = f32::from_bits(shared.bands[2].load(Ordering::Relaxed));
        assert!(after_release > 0.25, "release should decay smoothly");
        assert!(after_release < after_attack);
    }
}
