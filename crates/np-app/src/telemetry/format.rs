//! Stable value formatting for the top status bar telemetry cells.
//!
//! Width stability is enforced by fixed layout slots in the renderer; these
//! functions only produce monotonic, predictable text.

/// Formats a utilization percentage as an integer with a percent sign.
#[must_use]
pub fn format_percent(value: f32) -> String {
    if !value.is_finite() {
        return "—".to_owned();
    }
    format!("{}%", value.clamp(0.0, 100.0).round() as u32)
}

/// Formats a byte count using compact binary units (B / KB / MB / GB / TB).
#[must_use]
pub fn format_bytes_compact(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else if value >= 10.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.2} {}", UNITS[unit])
    }
}

/// Placeholder displayed for stale or failed telemetry cells.
pub const PLACEHOLDER: &str = "—";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_rounds_and_clamps() {
        assert_eq!(format_percent(0.0), "0%");
        assert_eq!(format_percent(9.4), "9%");
        assert_eq!(format_percent(9.6), "10%");
        assert_eq!(format_percent(100.0), "100%");
        assert_eq!(format_percent(140.0), "100%");
        assert_eq!(format_percent(-3.0), "0%");
        assert_eq!(format_percent(f32::NAN), PLACEHOLDER);
    }

    #[test]
    fn bytes_compact_units() {
        assert_eq!(format_bytes_compact(0), "0 B");
        assert_eq!(format_bytes_compact(512), "512 B");
        assert_eq!(format_bytes_compact(1536), "1.50 KB");
        assert_eq!(format_bytes_compact(15 * 1024 * 1024), "15.0 MB");
        assert_eq!(format_bytes_compact(128 * 1024 * 1024), "128 MB");
        assert_eq!(format_bytes_compact(2 * 1024 * 1024 * 1024), "2.00 GB");
    }
}
