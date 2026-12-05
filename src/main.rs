#![windows_subsystem = "windows"]

mod app;
mod config;
mod dock;
mod platform;
mod render;

fn main() {
    if std::env::args().any(|a| a == "--restore" || a == "--restore-taskbar") {
        platform::taskbar::force_restore_taskbar();
        return;
    }
    if let Err(err) = app::run() {
        platform::window::show_error_box("EasyDesk 启动失败", &err.to_string());
    }
}
