pub mod app_info;
pub mod app_picker;
pub mod autostart;
pub mod backdrop;
pub mod drawer_window;
pub mod drop_target;
pub mod folder_stack;
pub mod gpu_shared;
pub mod icons;
pub mod pill;
pub mod preview_window;
pub mod settings_window;
pub mod shortcut;
pub mod status_bar;
pub mod taskbar;
pub mod tooltip;
pub mod tray;
pub mod window;
pub mod windows_tracker;

use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};

pub fn init_dpi_awareness() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}
