//! Renders one widget package frame on the command line.

use std::sync::Arc;

use std::path::Path;

use td_lua::{
    LegacyLayout, LegacyWidgetRuntime, NullHost, SandboxLimits, WidgetPackage, WidgetRuntime,
};
use windows::Win32::System::SystemInformation::GetLocalTime;

/// Loads `directory`, calls `render(now)` and prints the resulting frame.
pub fn run(directory: &str, now: Option<&str>) -> Result<(), Box<dyn std::error::Error>> {
    let path = Path::new(directory);
    if !path.join("manifest.json").is_file() && path.join("widget.json").is_file() {
        return run_legacy(path);
    }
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

/// Renders a legacy TidyDesktop widget and reports its drawing commands.
fn run_legacy(path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let runtime = LegacyWidgetRuntime::open(
        path,
        Arc::new(NullHost),
        SandboxLimits::default(),
        LegacyLayout {
            width: 276.0,
            height: 928.0,
            columns: 3,
            rows: 8,
            cell_width: 92.0,
            cell_height: 116.0,
        },
        Arc::new(local_parts),
    )?;
    let draws = runtime.render()?;
    println!("{} (legacy)", runtime.title());
    println!("draw commands: {}", draws.len());
    Ok(())
}

fn local_parts() -> [u32; 7] {
    // SAFETY: `GetLocalTime` fills a plain value and cannot fail.
    let time = unsafe { GetLocalTime() };
    [
        u32::from(time.wYear),
        u32::from(time.wMonth),
        u32::from(time.wDay),
        u32::from(time.wDayOfWeek),
        u32::from(time.wHour),
        u32::from(time.wMinute),
        u32::from(time.wSecond),
    ]
}

fn local_time() -> String {
    // SAFETY: `GetLocalTime` fills a plain value and cannot fail.
    let time = unsafe { GetLocalTime() };
    format!("{:02}:{:02}", time.wHour, time.wMinute)
}
