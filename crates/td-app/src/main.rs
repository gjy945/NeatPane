//! NeatPane application entry point.
//!
//! The default mode attaches to the Explorer desktop, hides the Explorer icon
//! layer and runs the NeatPane item layer. The scene is refreshed every few
//! seconds, so files added or removed on the desktop appear without a restart.
//! `--settings` opens the Slint settings window, `--once` presents a single
//! frame without taking over the desktop, `--seconds N` runs a bounded takeover
//! for smoke tests and `--restore-icons` repairs a desktop left hidden by a
//! forced termination.

mod collection_store;
mod desktop_icons;
mod desktop_items;
mod desktop_layout;
mod desktop_open;
mod instance;
mod layout_store;
mod legacy_import;
mod quick_search;
mod settings_store;
mod widget_preview;

use std::process::ExitCode;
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
  neatpane --search TEXT   Search desktop items, apps and Everything
  neatpane --widget DIR    Render one widget package frame
  neatpane --import-legacy DIR
                           Import layout and wallpaper rules from TidyDesktop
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
        Some("--search") => {
            let query = args.next().ok_or("--search needs a query")?;
            quick_search::run(&query)
        }
        Some("--import-legacy") => {
            let source = args.next().ok_or("--import-legacy needs a directory")?;
            legacy_import::run(&source)?;
            Ok(())
        }
        Some("--widget") => {
            let directory = args.next().ok_or("--widget needs a package directory")?;
            let now = args.next();
            widget_preview::run(&directory, now.as_deref())
        }
        Some("--help" | "-h") => {
            print!("{HELP}");
            Ok(())
        }
        Some(other) => Err(format!("unknown option: {other}\n\n{HELP}").into()),
    }
}

fn run_desktop(bounded: Option<Duration>) -> Result<(), Box<dyn std::error::Error>> {
    let Some(_guard) = instance::acquire()? else {
        println!("neatpane: another instance is already running");
        return Ok(());
    };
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

    let targets = session.targets();
    let mut controller = desktop_open::DesktopController::new(layout_store::load(), take_over);
    controller.set_groups(collection_store::load());
    controller.set_legacy_widgets(collection_store::load_widgets());
    if let Ok(page) = std::env::var("NEATPANE_PAGE") {
        if let Ok(page) = page.parse::<usize>() {
            controller.set_page(page.saturating_sub(1));
        }
    }
    let initial = controller.refresh(&targets);
    let (items, icons) = (controller.item_count(), controller.icon_count());
    if std::env::var_os("NEATPANE_DEBUG_LAYOUT").is_some() {
        for grid in &initial.grids {
            eprintln!(
                "grid {:?} area {:?} metrics {:?}",
                grid.monitor_id, grid.area, grid.metrics
            );
        }
        for widget in &initial.widgets {
            eprintln!("widget {:?} {:?}", widget.title, widget.bounds);
        }
        for item in initial.items.iter().take(3) {
            eprintln!("item {:?} {:?}", item.label, item.bounds);
        }
    }

    session.set_grids(initial.grids);
    session.set_collections(initial.collections);
    session.set_items(initial.items);
    session.set_widgets(initial.widgets);
    session.set_widget_menu(controller.widget_menu());
    session.set_action_handler(move |action| controller.handle(action));

    if take_over {
        session.take_over_icons()?;
    }
    Ok((session, items, icons))
}

fn run_settings() -> Result<(), Box<dyn std::error::Error>> {
    let mut settings = td_settings_ui::SettingsWindow::with_settings(settings_store::load());
    settings.open()?;
    td_settings_ui::run_event_loop()?;
    settings.close();
    settings_store::save(&settings.settings())?;
    Ok(())
}
