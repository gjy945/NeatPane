//! NeatPane application entry point.
//!
//! The default mode attaches to the Explorer desktop and runs the wallpaper
//! layer. `--settings` opens the Slint settings window instead, and `--once`
//! attaches, presents a single frame and exits so the renderer can be
//! smoke-tested without an interactive session.

mod desktop_icons;
mod desktop_items;
mod desktop_layout;

use std::process::ExitCode;

use td_render::DesktopSession;

const HELP: &str = "\
NeatPane - 清序桌面

Usage:
  neatpane             Attach to the desktop and render the wallpaper layer
  neatpane --settings  Open the settings window
  neatpane --once      Attach, present one frame and exit
  neatpane --help      Show this help
";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("neatpane: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    match std::env::args().nth(1).as_deref() {
        None => run_desktop(),
        Some("--settings") => run_settings(),
        Some("--once") => run_once(),
        Some("--help" | "-h") => {
            print!("{HELP}");
            Ok(())
        }
        Some(other) => Err(format!("unknown option: {other}\n\n{HELP}").into()),
    }
}

fn run_desktop() -> Result<(), Box<dyn std::error::Error>> {
    let (mut session, items, icons) = open_session()?;
    println!(
        "neatpane: attached to the desktop on {} monitor(s) with {items} item(s), {icons} icon(s)",
        session.monitor_count()
    );
    session.run()?;
    Ok(())
}

fn run_once() -> Result<(), Box<dyn std::error::Error>> {
    let (mut session, items, icons) = open_session()?;
    session.present()?;
    println!(
        "neatpane: presented one frame on {} monitor(s) with {items} item(s), {icons} icon(s)",
        session.monitor_count()
    );
    Ok(())
}

fn open_session() -> Result<(DesktopSession, usize, usize), Box<dyn std::error::Error>> {
    let mut session = DesktopSession::new()?;
    let items = desktop_items::enumerate_desktop_items();
    let icons = desktop_icons::load_icons(&items);
    let scene = desktop_layout::build_scene(&items, &session.targets(), &icons);
    session.set_items(scene);
    Ok((session, items.len(), icons.len()))
}

fn run_settings() -> Result<(), Box<dyn std::error::Error>> {
    let mut settings = td_settings_ui::SettingsWindow::new();
    settings.open()?;
    td_settings_ui::run_event_loop()?;
    settings.close();
    Ok(())
}
