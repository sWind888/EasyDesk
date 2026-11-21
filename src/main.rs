#![windows_subsystem = "windows"]

mod app;
mod config;
mod dock;
mod platform;
mod render;

fn main() {
    if let Err(err) = app::run() {
        platform::window::show_error_box("EasyDesk 启动失败", &err.to_string());
    }
}
