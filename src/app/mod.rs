use crate::platform;

pub fn run() -> windows::core::Result<()> {
    platform::init_dpi_awareness();
    let _dock_window = platform::window::DockWindow::create_and_show()?;
    platform::window::run_message_loop();
    Ok(())
}
