//! Renders one widget package frame on the command line.

use std::sync::Arc;

use td_lua::{NullHost, SandboxLimits, WidgetPackage, WidgetRuntime};
use windows::Win32::System::SystemInformation::GetLocalTime;

/// Loads `directory`, calls `render(now)` and prints the resulting frame.
pub fn run(directory: &str, now: Option<&str>) -> Result<(), Box<dyn std::error::Error>> {
    let package = WidgetPackage::open(directory)?;
    let runtime = WidgetRuntime::new(&package, Arc::new(NullHost), SandboxLimits::default())?;
    let now = now.map_or_else(local_time, str::to_owned);
    let frame = runtime.render(&now)?;

    println!("{}", frame.title);
    for line in frame.lines {
        println!("{line}");
    }
    Ok(())
}

fn local_time() -> String {
    // SAFETY: `GetLocalTime` fills a plain value and cannot fail.
    let time = unsafe { GetLocalTime() };
    format!("{:02}:{:02}", time.wHour, time.wMinute)
}
