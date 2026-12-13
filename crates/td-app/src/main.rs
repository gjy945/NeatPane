//! NeatPane application entry point.
//!
//! The default mode attaches to the Explorer desktop, hides the Explorer icon
//! layer and runs the NeatPane item layer. `--settings` opens the Slint
//! settings window, `--once` presents a single frame without taking over the
//! desktop, `--seconds N` runs a bounded takeover for smoke tests and
//! `--restore-icons` repairs a desktop left hidden by a forced termination.

mod desktop_icons;
mod desktop_items;
mod desktop_layout;
mod desktop_open;
mod layout_store;

use std::cell::RefCell;
use std::process::ExitCode;
use std::rc::Rc;
use std::time::Duration;

use td_render::DesktopSession;

const HELP: &str = "\
NeatPane - 清序桌面

Usage:
  neatpane                 Take over the desktop item layer
  neatpane --settings      Open the settings window
  neatpane --once          Attach, present one frame and exit
  neatpane --seconds N     Take over for N seconds, then exit and restore
  neatpane --restore-icons Show Explorer desktop icons again
  neatpane --help          Show this help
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
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        None => run_desktop(None),
        Some("--settings") => run_settings(),
        Some("--once") => run_once(),
        Some("--seconds") => {
            let value = args.next().ok_or("--seconds needs a number")?;
            let seconds: u64 = value.parse()?;
            run_desktop(Some(Duration::from_secs(seconds)))
        }
        Some("--restore-icons") => restore_icons(),
        Some("--help" | "-h") => {
            print!("{HELP}");
            Ok(())
        }
        Some(other) => Err(format!("unknown option: {other}\n\n{HELP}").into()),
    }
}

fn run_desktop(bounded: Option<Duration>) -> Result<(), Box<dyn std::error::Error>> {
    let (mut session, items, icons) = open_session(true)?;
    println!(
        "neatpane: desktop layer on {} monitor(s) with {items} item(s), {icons} icon(s)",
        session.monitor_count()
    );
    match bounded {
        Some(duration) => session.run_for(duration)?,
        None => session.run()?,
    }
    Ok(())
}

fn run_once() -> Result<(), Box<dyn std::error::Error>> {
    let (mut session, items, icons) = open_session(false)?;
    session.present()?;
    println!(
        "neatpane: presented one frame on {} monitor(s) with {items} item(s), {icons} icon(s)",
        session.monitor_count()
    );
    Ok(())
}

fn restore_icons() -> Result<(), Box<dyn std::error::Error>> {
    td_render::restore_explorer_icons()?;
    println!("neatpane: Explorer desktop icons are visible");
    Ok(())
}

fn open_session(
    take_over: bool,
) -> Result<(DesktopSession, usize, usize), Box<dyn std::error::Error>> {
    let mut session = DesktopSession::new()?;
    // Repair a desktop left hidden by a previous forced termination.
    let _ = session.show_explorer_icons();

    let items = desktop_items::enumerate_desktop_items();
    let icons = desktop_icons::load_icons(&items);
    let saved = layout_store::load();
    let scene = desktop_layout::build_scene(&items, &session.targets(), &icons, &saved);
    let placements = Rc::new(RefCell::new(scene.placements.clone()));
    session.set_grids(scene.grids.clone());
    session.set_items(scene.visuals);
    session.set_action_handler(desktop_open::action_handler(&items, Rc::clone(&placements)));

    if take_over {
        layout_store::save(&placements.borrow()[..]);
        session.take_over_icons()?;
    }
    Ok((session, items.len(), icons.len()))
}

fn run_settings() -> Result<(), Box<dyn std::error::Error>> {
    let mut settings = td_settings_ui::SettingsWindow::new();
    settings.open()?;
    td_settings_ui::run_event_loop()?;
    settings.close();
    Ok(())
}
