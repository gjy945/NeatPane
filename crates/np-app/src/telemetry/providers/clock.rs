//! Clock provider that wakes on the next minute boundary instead of drifting
//! on a fixed sleep interval.

use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::telemetry::{
    stop_requested, wait_until, ProviderCell, ProviderControl, MIN_INTERVAL_MS,
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClockSample {
    pub time_text: String,
    pub date_text: String,
    /// Single-line center text, e.g. `Sun, Dec 18  21:56`.
    pub center_text: String,
}

const WEEKDAY_ABBREV: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTH_ABBREV: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

pub fn read_clock() -> ClockSample {
    // SAFETY: GetLocalTime returns a value struct.
    let now = unsafe { GetLocalTime() };
    let weekday = WEEKDAY_ABBREV[(now.wDayOfWeek as usize) % 7];
    let month = MONTH_ABBREV[((now.wMonth.max(1) - 1) as usize) % 12];
    let time_text = format!("{:02}:{:02}", now.wHour, now.wMinute);
    let date_text = format!("{:02}/{:02}", now.wMonth, now.wDay);
    ClockSample {
        center_text: format!(
            "{weekday}, {month} {}  {time_text}",
            now.wDay
        ),
        time_text,
        date_text,
    }
}

/// Milliseconds until the next wall-clock minute boundary.
fn milliseconds_to_next_minute() -> u64 {
    // SAFETY: GetLocalTime returns a value struct.
    let now = unsafe { GetLocalTime() };
    let elapsed = u64::from(now.wSecond) * 1000 + u64::from(now.wMilliseconds);
    // Wake up just after the rollover so the new minute is visible.
    60_000u64.saturating_sub(elapsed) + 16
}

pub fn spawn_clock_provider(
    cell: Arc<ProviderCell<ClockSample>>,
    interval_ms: u64,
) -> ProviderControl {
    let stop = Arc::new((Mutex::new(false), Condvar::new()));
    let cadence = Arc::new(AtomicU64::new(interval_ms.max(MIN_INTERVAL_MS)));
    let stop_thread = Arc::clone(&stop);
    let join = std::thread::Builder::new()
        .name("np-telemetry-clock".to_owned())
        .spawn(move || loop {
            if stop_requested(&stop_thread) {
                break;
            }
            cell.publish(Ok(read_clock()), Instant::now());
            let deadline = Instant::now() + Duration::from_millis(milliseconds_to_next_minute());
            wait_until(&stop_thread, deadline);
            if stop_requested(&stop_thread) {
                break;
            }
        })
        .expect("spawn clock telemetry provider");
    ProviderControl {
        stop,
        interval_ms: cadence,
        join: Some(join),
    }
}
