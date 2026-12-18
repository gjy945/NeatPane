//! Network throughput provider backed by `GetIfTable2` cumulative byte
//! counters, sampled as a delta over the actual elapsed time.

use std::time::Instant;

use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
use windows::Win32::NetworkManagement::Ndis::{IfOperStatusUp, MediaConnectStateConnected};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NetworkSample {
    pub connected: bool,
    pub download_bytes_per_sec: u64,
    pub upload_bytes_per_sec: u64,
}

pub struct NetworkSampler {
    previous: Option<(Instant, u64, u64)>,
    last: Option<NetworkSample>,
}

impl NetworkSampler {
    pub fn new() -> Self {
        Self {
            previous: None,
            last: None,
        }
    }

    pub fn sample(&mut self) -> Result<NetworkSample, String> {
        let mut received = 0u64;
        let mut sent = 0u64;
        let mut connected = false;
        // SAFETY: GetIfTable2 allocates a MIB_IF_TABLE2 freed with FreeMibTable.
        unsafe {
            let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
            let status = GetIfTable2(&mut table);
            if status.is_err() {
                return Err(format!("GetIfTable2: {status:?}"));
            }
            if table.is_null() {
                return Err("GetIfTable2 returned null".to_owned());
            }
            let count = (*table).NumEntries as usize;
            let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), count);
            for row in rows {
                if row.OperStatus == IfOperStatusUp
                    && row.MediaConnectState == MediaConnectStateConnected
                {
                    connected = true;
                    received = received.wrapping_add(row.InOctets);
                    sent = sent.wrapping_add(row.OutOctets);
                }
            }
            FreeMibTable(table as *const core::ffi::c_void);
        }
        let now = Instant::now();
        let mut sample = self.last.unwrap_or_default();
        sample.connected = connected;
        if let Some((then, prev_received, prev_sent)) = self.previous {
            let elapsed = now.duration_since(then).as_secs_f64();
            if elapsed >= 0.2 && received >= prev_received && sent >= prev_sent {
                sample.download_bytes_per_sec =
                    ((received - prev_received) as f64 / elapsed) as u64;
                sample.upload_bytes_per_sec = ((sent - prev_sent) as f64 / elapsed) as u64;
            }
        }
        self.previous = Some((now, received, sent));
        self.last = Some(sample);
        Ok(sample)
    }
}

impl Default for NetworkSampler {
    fn default() -> Self {
        Self::new()
    }
}
