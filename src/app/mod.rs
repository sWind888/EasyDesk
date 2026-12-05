use crate::platform;
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::System::WinRT::{RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize};

pub fn run() -> windows::core::Result<()> {
    let Some(_guard) = platform::autostart::SingleInstanceGuard::acquire() else {
        return Ok(());
    };
    platform::init_dpi_awareness();
    unsafe { RoInitialize(RO_INIT_SINGLETHREADED) }?;
    let result = unsafe { OleInitialize(None) }.and_then(|()| {
        let result = platform::window::DockWindow::create_and_show().and_then(|dock| {
            let run = dock.run_message_loop();
            platform::settings_window::close_settings_window();
            drop(dock);
            run
        });
        platform::icons::stop_icon_worker();
        platform::gpu_shared::release_shared_gpu();
        let shutdown = platform::backdrop::shutdown_dispatcher_queue();
        unsafe { OleUninitialize() };
        result.and(shutdown)
    });
    unsafe { RoUninitialize() };
    result
}
