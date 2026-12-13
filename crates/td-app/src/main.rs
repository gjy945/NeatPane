//! NeatPane application entry point.
//!
//! The desktop shell is built in later steps. For now the binary opens the
//! Slint settings window and keeps the event loop alive until it is closed.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut settings = td_settings_ui::SettingsWindow::new();
    settings.open()?;
    td_settings_ui::run_event_loop()?;
    settings.close();
    Ok(())
}
