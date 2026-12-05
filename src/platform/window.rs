use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WAIT_FAILED, WAIT_OBJECT_0, WPARAM};
use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
    ValidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    AttachThreadInput, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW,
    GetCurrentThreadId, INFINITE, SetWaitableTimer, TIMER_ALL_ACCESS,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE,
};
use windows::Win32::UI::Shell::{
    DragAcceptFiles, DragFinish, DragQueryFileW, FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION,
    HDROP, SHEmptyRecycleBinW, SHFILEOPSTRUCTW, SHFileOperationW, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, BringWindowToTop, CS_HREDRAW, CS_VREDRAW, CreatePopupMenu, CreateWindowExW,
    DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW, GA_ROOTOWNER, GetAncestor,
    GetClientRect, GetCursorPos, GetForegroundWindow, GetWindowLongW, GetWindowRect,
    GetWindowThreadProcessId, GWL_EXSTYLE, HMENU, HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW,
    IsIconic,
    IsWindowVisible,
    KillTimer, LoadCursorW, MB_ICONERROR, MB_OK, MF_SEPARATOR,
    MF_STRING, MSG, MWMO_INPUTAVAILABLE, MessageBoxW, MsgWaitForMultipleObjectsEx, PM_REMOVE,
    PeekMessageW, PostMessageW, PostQuitMessage, QS_ALLINPUT, RegisterClassExW, SPI_SETWORKAREA, SW_HIDE,
    SW_MINIMIZE, SW_RESTORE, SW_SHOW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, SwitchToThisWindow,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, TrackPopupMenu, TranslateMessage, WM_APP, WM_CLOSE,
    WM_COMMAND, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_DROPFILES, WM_ERASEBKGND,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_QUIT, WM_RBUTTONUP, WM_SETTINGCHANGE, WM_TIMER,
    WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::config::{AppConfig, AutoHideMode, GlassTheme};
use crate::dock::{
    COMPUTER_SHELL_PATH, DockMetrics, DockState, SpringValue, TRASH_ITEM_KEY, TRASH_SHELL_PATH,
};
use crate::platform::app_picker::open_app_picker;
use crate::platform::autostart::{is_autostart_enabled, set_autostart_enabled};
use crate::platform::backdrop::CompositionBackdrop;
use crate::platform::drawer_window::{
    close_drawer_window, drawer_window_rect, is_drawer_open, open_drawer_window,
    take_drawer_pending_config,
};
use crate::platform::drop_target::{
    OleDropRegistration, WM_APP_DROP_PATHS, take_dropped_paths, take_dropped_raw_paths,
};
use crate::platform::folder_stack::{
    close_folder_stack, folder_stack_rect, is_folder_stack_open_for, open_folder_stack,
};
use crate::platform::gpu_shared::trim_shared_gpu;
use crate::platform::icons::WM_APP_ICONS_READY;
use crate::platform::pill::RevealPill;
use crate::platform::preview_window::{
    close_preview_window, is_preview_open_for, open_preview_window, preview_window_rect,
};
use crate::platform::settings_window::{
    WM_APP_APPLY_CONFIG, open_settings_window, settings_preview_visible, take_pending_config,
};
use crate::platform::shortcut::resolve_lnk_target;
use crate::platform::status_bar::StatusBarWindow;
use crate::platform::taskbar::{
    TaskbarController, is_tray_overflow_open_on, taskbar_bottom_intrusion_px,
};
use crate::platform::tooltip::TooltipWindow;
use crate::platform::tray::{TrayIcon, WM_APP_TRAY};
use crate::platform::windows_tracker::{
    WM_APP_REFRESH_APPS, WinEventWatcher, enumerate_running_apps, has_any_visible_app_window,
    inspect_foreground_occlusion,
};
use crate::render::DockRenderer;

const WINDOW_CLASS: PCWSTR = w!("EasyDesk.DockWindow");
const WM_MOUSELEAVE: u32 = 0x02A3;
const EDGE_POLL_TIMER_ID: usize = 2;
const IDLE_TRIM_TIMER_ID: usize = 3;
const GLASS_FRAME_TIMER_ID: usize = 4;
const IDLE_TRIM_DELAY_MS: u32 = 30_000;
const IDM_LAUNCH_OR_SWITCH: usize = 1001;
const IDM_TOGGLE_PIN: usize = 1002;
const IDM_CLOSE_APP: usize = 1003;
const IDM_MOVE_TO_DRAWER: usize = 1004;
const IDM_ADD_TO_DRAWER: usize = 1005;
const IDM_EMPTY_TRASH: usize = 1006;
const WM_APP_REFRESH_TRASH_ICON: u32 = WM_APP + 10;
const IDM_TOGGLE_VISIBLE: usize = 1010;
const IDM_RELOAD_CONFIG: usize = 1011;
const IDM_OPEN_CONFIG_DIR: usize = 1012;
const IDM_OPEN_SETTINGS: usize = 1013;
const IDM_CYCLE_AUTO_HIDE: usize = 1014;
const IDM_TOGGLE_AUTOSTART: usize = 1015;
const IDM_EXIT: usize = 1099;
const IDM_SWITCH_WINDOW_BASE: usize = 3000;

struct DockGraphicsState {
    config: AppConfig,
    metrics: DockMetrics,
    dock_state: DockState,
    applications_dirty: bool,
    glass_requested: bool,
    backdrop: CompositionBackdrop,
    renderer: DockRenderer,
    tooltip: Option<TooltipWindow>,
    reveal_pill: Option<RevealPill>,
    status_bar: Option<StatusBarWindow>,
    taskbar: TaskbarController,
    dpi: u32,
    dock_width_spring: SpringValue,
    max_work_width_dip: f32,
    rest_rect: RECT,
    work_rect: RECT,
    monitor_rect: RECT,
    slide_y: SpringValue,
    edge_revealed: bool,
    pill_hover_since: Option<Instant>,
    drawer_leave_since: Option<Instant>,
    popup_leave_since: Option<Instant>,
    tracking_mouse: bool,
    animating: bool,
    frame_timer: HANDLE,
    frame_interval: Duration,
    last_frame: Instant,
    context_target_idx: Option<usize>,
    drag_idx: Option<usize>,
    drag_start_x_dip: f32,
    drag_cur_x_dip: f32,
    is_dragging: bool,
}

thread_local! {
    static DOCK_GRAPHICS: RefCell<Option<DockGraphicsState>> = const { RefCell::new(None) };
}

pub struct DockWindow {
    hwnd: HWND,
    frame_timer: OwnedHandle,
    _watcher: WinEventWatcher,
    _tray: TrayIcon,
    _drop_reg: OleDropRegistration,
}

impl DockWindow {
    pub fn create_and_show() -> windows::core::Result<Self> {
        unsafe {
            let instance = GetModuleHandleW(None)?;
            let cursor = LoadCursorW(None, IDC_ARROW)?;
            let timer = CreateWaitableTimerExW(
                None, None, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0,
            )?;
            let frame_timer = OwnedHandle::from_raw_handle(timer.0);

            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wnd_proc),
                hInstance: instance.into(),
                hCursor: cursor,
                lpszClassName: WINDOW_CLASS,
                ..Default::default()
            };

            let atom = RegisterClassExW(&wc);
            if atom == 0 {
                return Err(windows::core::Error::from_win32());
            }

            let ex_style = WS_EX_TOOLWINDOW
                | WS_EX_TOPMOST
                | WS_EX_NOACTIVATE
                | WS_EX_NOREDIRECTIONBITMAP;
            let style = WS_POPUP;

            let hwnd = CreateWindowExW(
                ex_style,
                WINDOW_CLASS,
                w!("EasyDesk Dock"),
                style,
                0,
                0,
                100,
                100,
                None,
                None,
                Some(instance.into()),
                None,
            )?;

            let drop_reg = OleDropRegistration::register(hwnd);
            if !drop_reg.registered() {
                DragAcceptFiles(hwnd, true);
            }

            let mut config = AppConfig::load_or_create();
            config.sync_auto_theme_tint();
            let metrics = config.to_metrics();
            let mut dock_state = DockState::from_pinned_paths(config.pinned_paths.clone());
            dock_state.sync_with_running(
                enumerate_running_apps(hwnd),
                config.show_running_unpinned,
            );

            let (max_work_width_dip, dpi_init) = query_work_bounds(hwnd);
            let init_layout = dock_state.compute_layout(metrics, 0.0, max_work_width_dip);
            let init_width_dip = init_layout.desired_width_dip;
            let (width, height, dpi, rest_rect, work_rect, monitor_rect) =
                position_at_bottom_width(hwnd, metrics, init_width_dip, 0);
            let mut layout = dock_state.compute_layout(metrics, init_width_dip, max_work_width_dip);
            dock_state.sync_layout_targets(&layout, None, 0.0, metrics.max_hover_scale);
            let _ = &mut layout;
            let scale = dpi as f32 / 96.0;
            let corner_radius_px = metrics.corner_radius_dip * scale;

            let work_width = work_rect.right - work_rect.left;
            let mut renderer =
                DockRenderer::new(work_width.max(width) as u32, height as u32, dpi, metrics)?;
            let swap_chain = renderer.swap_chain_unknown()?;
            let backdrop = CompositionBackdrop::new(
                hwnd,
                width as f32,
                height as f32,
                corner_radius_px,
                &swap_chain,
            )?;
            backdrop.set_dock_theme(&config)?;
            renderer.request_icons(hwnd, &dock_state.items);
            renderer.render(
                &dock_state.items,
                &layout,
                config.glass_content_theme(),
                config.icon_tile_style,
                None,
            )?;
            let _ = dpi_init;
            let tooltip = TooltipWindow::new().ok();
            let reveal_pill = RevealPill::new().ok();
            let status_bar = if config.show_status_bar {
                StatusBarWindow::create(
                    config.glass_content_theme(),
                    config.tint_alpha,
                    config.tint_r,
                    config.tint_g,
                    config.tint_b,
                )
                .ok()
            } else {
                None
            };

            let mut taskbar = TaskbarController::new();
            taskbar.apply(config.taskbar_mode);

            DOCK_GRAPHICS.with(|slot| {
                *slot.borrow_mut() = Some(DockGraphicsState {
                    config,
                    metrics,
                    dock_state,
                    applications_dirty: false,
                    glass_requested: false,
                    backdrop,
                    renderer,
                    tooltip,
                    reveal_pill,
                    status_bar,
                    taskbar,
                    dpi,
                    dock_width_spring: SpringValue::new(init_width_dip),
                    max_work_width_dip,
                    rest_rect,
                    work_rect,
                    monitor_rect,
                    slide_y: SpringValue::new(0.0),
                    edge_revealed: false,
                    pill_hover_since: None,
                    drawer_leave_since: None,
                    popup_leave_since: None,
                    tracking_mouse: false,
                    animating: false,
                    frame_timer: timer,
                    frame_interval: display_frame_interval(),
                    last_frame: Instant::now(),
                    context_target_idx: None,
                    drag_idx: None,
                    drag_start_x_dip: 0.0,
                    drag_cur_x_dip: 0.0,
                    is_dragging: false,
                });
            });

            let watcher = WinEventWatcher::start(hwnd);
            let tray = TrayIcon::create(hwnd);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetTimer(Some(hwnd), EDGE_POLL_TIMER_ID, 60, None);
            evaluate_auto_hide(hwnd);

            Ok(Self {
                hwnd,
                frame_timer,
                _watcher: watcher,
                _tray: tray,
                _drop_reg: drop_reg,
            })
        }
    }

    pub fn run_message_loop(&self) -> windows::core::Result<()> {
        let timer = HANDLE(self.frame_timer.as_raw_handle());
        unsafe {
            let mut msg = MSG::default();
            loop {
                match MsgWaitForMultipleObjectsEx(
                    Some(&[timer]), INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE,
                ) {
                    WAIT_OBJECT_0 => advance_animation(self.hwnd),
                    WAIT_FAILED => return Err(windows::core::Error::from_win32()),
                    _ => {}
                }
                if PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        return Ok(());
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
    }
}

impl Drop for DockWindow {
    fn drop(&mut self) {
        DOCK_GRAPHICS.with(|slot| {
            *slot.borrow_mut() = None;
        });
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

pub fn show_error_box(title: &str, message: &str) {
    let title_w = to_wide(title);
    let message_w = to_wide(message);
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(message_w.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

/// 将拖入回收站图标的文件/文件夹异步移入 Windows 回收站，并在完成后刷新回收站图标（空/满状态）。
fn recycle_paths_async(dock_hwnd: HWND, paths: Vec<String>) {
    let hwnd_raw = dock_hwnd.0 as isize;
    std::thread::spawn(move || unsafe {
        let mut from_w: Vec<u16> = Vec::new();
        for p in &paths {
            let trimmed = p.trim();
            if trimmed.is_empty() || trimmed.starts_with("::") || trimmed.starts_with("shell:") {
                continue;
            }
            from_w.extend(OsStr::new(trimmed).encode_wide());
            from_w.push(0);
        }
        if from_w.is_empty() {
            return;
        }
        from_w.push(0); // SHFileOperationW 要求双 NUL 结尾

        let mut op = SHFILEOPSTRUCTW {
            hwnd: HWND::default(),
            wFunc: FO_DELETE,
            pFrom: PCWSTR(from_w.as_ptr()),
            pTo: PCWSTR::null(),
            fFlags: (FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0) as u16,
            ..Default::default()
        };
        let _ = SHFileOperationW(&mut op);
        let _ = PostMessageW(
            Some(HWND(hwnd_raw as *mut _)),
            WM_APP_REFRESH_TRASH_ICON,
            WPARAM(0),
            LPARAM(0),
        );
    });
}

/// 异步调用系统原生清空回收站（带 Windows 确认弹窗），完成后刷新回收站图标。
fn empty_recycle_bin_async(dock_hwnd: HWND) {
    let hwnd_raw = dock_hwnd.0 as isize;
    std::thread::spawn(move || unsafe {
        let _ = SHEmptyRecycleBinW(None, None, 0);
        let _ = PostMessageW(
            Some(HWND(hwnd_raw as *mut _)),
            WM_APP_REFRESH_TRASH_ICON,
            WPARAM(0),
            LPARAM(0),
        );
    });
}

fn hide_dock(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
        let _ = SetTimer(Some(hwnd), IDLE_TRIM_TIMER_ID, IDLE_TRIM_DELAY_MS, None);
    }
}

fn sync_liquid_glass(hwnd: HWND, state: &mut DockGraphicsState, visible: bool) {
    let requested = visible && state.config.glass_theme == GlassTheme::Transparent;
    if requested == state.glass_requested {
        return;
    }
    state.glass_requested = requested;
    if requested {
        match state.renderer.start_liquid_glass(hwnd, state.rest_rect.top) {
            Ok(()) => unsafe {
                let _ = SetTimer(Some(hwnd), GLASS_FRAME_TIMER_ID, 16, None);
            },
            Err(error) => eprintln!("EasyDesk glass capture: {error}"),
        }
    } else {
        unsafe {
            let _ = KillTimer(Some(hwnd), GLASS_FRAME_TIMER_ID);
        }
        state.renderer.stop_liquid_glass();
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

unsafe fn query_work_bounds(hwnd: HWND) -> (f32, u32) {
    let monitor = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let work_rect = if unsafe { GetMonitorInfoW(monitor, &mut info).as_bool() } {
        info.rcWork
    } else {
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        }
    };
    let dpi = unsafe {
        let d = GetDpiForWindow(hwnd);
        if d == 0 { 96 } else { d }
    };
    let scale = dpi as f32 / 96.0;
    ((work_rect.right - work_rect.left) as f32 / scale, dpi)
}

unsafe fn position_at_bottom_width(
    hwnd: HWND,
    metrics: DockMetrics,
    width_dip: f32,
    slide_offset_px: i32,
) -> (i32, i32, u32, RECT, RECT, RECT) {
    let monitor = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };

    let (work_rect, monitor_rect) = if unsafe { GetMonitorInfoW(monitor, &mut info).as_bool() } {
        (info.rcWork, info.rcMonitor)
    } else {
        (
            RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1040,
            },
            RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
        )
    };

    let dpi = unsafe {
        let d = GetDpiForWindow(hwnd);
        if d == 0 { 96 } else { d }
    };

    let work_width = work_rect.right - work_rect.left;
    let (width, height, bottom_margin) = metrics.to_physical_size(dpi, width_dip);
    let x = work_rect.left + (work_width - width) / 2;
    let rest_y = work_rect.bottom - height - bottom_margin;
    let rest_rect = RECT {
        left: x,
        top: rest_y,
        right: x + width,
        bottom: rest_y + height,
    };

    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            x,
            rest_y + slide_offset_px,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    (width, height, dpi, rest_rect, work_rect, monitor_rect)
}

fn update_dock_bottom_clip(state: &DockGraphicsState, slide_px: i32) {
    let clip_bottom = if state.work_rect.bottom < state.monitor_rect.bottom {
        let dock_bottom = state.rest_rect.bottom + slide_px;
        (dock_bottom - state.work_rect.bottom).max(0) as f32
    } else {
        0.0
    };
    let _ = state.backdrop.set_bottom_clip(clip_bottom);
}

unsafe fn apply_dock_geometry_and_render(hwnd: HWND, state: &mut DockGraphicsState) {
    let prev_w = state.rest_rect.right - state.rest_rect.left;
    let prev_h = state.rest_rect.bottom - state.rest_rect.top;
    let prev_dpi = state.dpi;
    let prev_work_width = state.work_rect.right - state.work_rect.left;
    let cur_w = state.dock_width_spring.value;
    let slide_px = state.slide_y.value.round() as i32;
    let (width, height, dpi, rest_rect, work_rect, monitor_rect) =
        unsafe { position_at_bottom_width(hwnd, state.metrics, cur_w, slide_px) };
    state.dpi = dpi;
    state.rest_rect = rest_rect;
    state.work_rect = work_rect;
    state.monitor_rect = monitor_rect;
    update_dock_bottom_clip(state, slide_px);
    let scale = dpi as f32 / 96.0;
    let work_width = work_rect.right - work_rect.left;
    state.max_work_width_dip = work_width as f32 / scale;
    if height != prev_h || dpi != prev_dpi || work_width != prev_work_width {
        let _ = state.renderer.resize(work_width.max(width) as u32, height as u32, dpi);
    }
    if width != prev_w || height != prev_h || dpi != prev_dpi {
        let corner_radius_px = state.metrics.corner_radius_dip * scale;
        let _ = state
            .backdrop
            .update_layout(width as f32, height as f32, corner_radius_px);
    }
    let layout = state
        .dock_state
        .compute_layout(state.metrics, cur_w, state.max_work_width_dip);
    let dragging = if state.is_dragging { state.drag_idx } else { None };
    state.dock_state.sync_layout_targets(
        &layout,
        dragging,
        state.drag_cur_x_dip,
        state.metrics.max_hover_scale * 1.05,
    );
    let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
    sync_liquid_glass(hwnd, state, visible);
    if visible {
        let _ = state.renderer.render(
            &state.dock_state.items,
            &layout,
            state.config.glass_content_theme(),
            state.config.icon_tile_style,
            dragging,
        );
    }
}

unsafe fn refresh_layout_and_render(hwnd: HWND, resync_apps: bool) {
    DOCK_GRAPHICS.with(|slot| {
        if let Some(state) = slot.borrow_mut().as_mut() {
            if resync_apps {
                state.applications_dirty = false;
                state.dock_state.sync_with_running(
                    enumerate_running_apps(hwnd),
                    state.config.show_running_unpinned,
                );
            }
            state.renderer.request_icons(hwnd, &state.dock_state.items);
            let (max_w_dip, _) = unsafe { query_work_bounds(hwnd) };
            state.max_work_width_dip = max_w_dip;
            let layout = state.dock_state.compute_layout(
                state.metrics,
                state.dock_width_spring.value,
                state.max_work_width_dip,
            );
            state.dock_width_spring.target = layout.desired_width_dip;
            if !unsafe { IsWindowVisible(hwnd).as_bool() } {
                state.dock_width_spring = SpringValue::new(layout.desired_width_dip);
            } else if (state.dock_width_spring.target - state.dock_width_spring.value).abs() > 0.5 {
                ensure_animation_timer(state);
            }
            unsafe {
                apply_dock_geometry_and_render(hwnd, state);
            }
        }
    });
}

fn evaluate_auto_hide(hwnd: HWND) {
    let mut should_close_drawer = false;
    let mut should_close_preview = false;
    let mut should_close_stack = false;
    DOCK_GRAPHICS.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(state) = guard.as_mut() else {
            return;
        };

        let mut pt = POINT::default();
        let has_cursor = unsafe { GetCursorPos(&mut pt).is_ok() };

        // 鼠标离开应用展开栏及其触发图标后自动收回（保留 120ms 缓冲避免斜向移动误收起）
        if let Some((d_rect, suppress)) = drawer_window_rect() {
            if !suppress && has_cursor {
                let scale = state.dpi as f32 / 96.0;
                let drawer_slot_r = state.rest_rect.left
                    + ((state.metrics.horizontal_padding_dip + state.metrics.slot_step_dip * 1.35)
                        * scale)
                        .round() as i32;
                let in_drawer_popup = pt.x >= d_rect.left - 6
                    && pt.x <= d_rect.right + 6
                    && pt.y >= d_rect.top - 6
                    && pt.y <= state.rest_rect.top.max(d_rect.bottom) + 6;
                let in_drawer_icon = pt.x >= state.rest_rect.left - 4
                    && pt.x <= drawer_slot_r
                    && pt.y >= state.rest_rect.top - 12
                    && pt.y <= state.work_rect.bottom;
                if in_drawer_popup || in_drawer_icon {
                    state.drawer_leave_since = None;
                } else {
                    let since = *state.drawer_leave_since.get_or_insert_with(Instant::now);
                    if since.elapsed().as_millis() >= 120 {
                        should_close_drawer = true;
                        state.drawer_leave_since = None;
                    }
                }
            } else {
                state.drawer_leave_since = None;
            }
        } else {
            state.drawer_leave_since = None;
        }

        // 鼠标离开多窗口预览或文件夹堆栈且不在 Dock 内时自动收起（120ms 缓冲）
        let active_popup_rect = preview_window_rect().or_else(folder_stack_rect);
        if let Some(p_rect) = active_popup_rect {
            if has_cursor {
                let in_popup = pt.x >= p_rect.left - 8
                    && pt.x <= p_rect.right + 8
                    && pt.y >= p_rect.top - 8
                    && pt.y <= state.rest_rect.top.max(p_rect.bottom) + 8;
                let in_dock_bar = pt.x >= state.rest_rect.left
                    && pt.x <= state.rest_rect.right
                    && pt.y >= state.rest_rect.top - 12
                    && pt.y <= state.work_rect.bottom;
                if in_popup || in_dock_bar {
                    state.popup_leave_since = None;
                } else {
                    let since = *state.popup_leave_since.get_or_insert_with(Instant::now);
                    if since.elapsed().as_millis() >= 120 {
                        if preview_window_rect().is_some() {
                            should_close_preview = true;
                        }
                        if folder_stack_rect().is_some() {
                            should_close_stack = true;
                        }
                        state.popup_leave_since = None;
                    }
                }
            }
        } else {
            state.popup_leave_since = None;
        }

        let occlusion = inspect_foreground_occlusion(hwnd, state.rest_rect);
        let is_fullscreen = state.config.hide_when_fullscreen && occlusion.is_fullscreen;
        let force_hide = is_fullscreen || is_tray_overflow_open_on(state.monitor_rect);
        let cursor_on_taskbar = has_cursor
            && state.work_rect.bottom < state.monitor_rect.bottom
            && pt.y >= state.work_rect.bottom;
        if force_hide {
            state.edge_revealed = false;
            state.pill_hover_since = None;
            if state.drag_idx.take().is_some() {
                state.is_dragging = false;
                state.dock_state.set_pressed(None);
                unsafe { let _ = ReleaseCapture(); }
            }
            should_close_drawer = true;
            should_close_preview = true;
            should_close_stack = true;
        } else if has_cursor {
            let hit_pill = !cursor_on_taskbar
                && state.reveal_pill.as_ref().is_some_and(|pill| {
                    pt.x >= pill.hit_rect.left
                        && pt.x <= pill.hit_rect.right
                        && pt.y >= pill.hit_rect.top
                        && pt.y <= pill.hit_rect.bottom
                });
            let raised_top = state.rest_rect.top + (state.slide_y.target.min(0.0).round() as i32);
            let inside_dock = pt.x >= state.rest_rect.left
                && pt.x <= state.rest_rect.right
                && pt.y >= raised_top - 12
                && (state.work_rect.bottom >= state.monitor_rect.bottom
                    || pt.y < state.work_rect.bottom);

            let dock_visible = state.slide_y.target <= 0.5;
            // 鼠标划过小白条去点 Windows 任务栏时不触发，需手动停留在小白条上 >=180ms 才唤起
            let wake_dwell_met = if hit_pill {
                let since = *state.pill_hover_since.get_or_insert_with(Instant::now);
                since.elapsed().as_millis() >= 180
            } else {
                state.pill_hover_since = None;
                false
            };
            let has_open_popup = is_drawer_open()
                || preview_window_rect().is_some()
                || folder_stack_rect().is_some();
            if has_open_popup || wake_dwell_met || (dock_visible && inside_dock) {
                state.edge_revealed = true;
            } else if !inside_dock && !state.is_dragging {
                state.edge_revealed = false;
            }
        }

        let settings_visible = settings_preview_visible();
        let check_app_windows = state.status_bar.is_some()
            || (state.config.auto_hide == AutoHideMode::Smart && !state.edge_revealed);
        let has_app_window = !force_hide
            && !settings_visible
            && check_app_windows
            && has_any_visible_app_window(hwnd);

        let should_hide = if force_hide {
            true
        } else if settings_visible {
            false
        } else {
            match state.config.auto_hide {
                AutoHideMode::Never => false,
                AutoHideMode::Always => !state.edge_revealed,
                AutoHideMode::Smart => !state.edge_revealed && has_app_window,
            }
        };

        // 普通自动隐藏时显示底部超小小白条；全屏或 Dock 展开时隐藏小白条
        let work_rect = state.work_rect;
        let dpi = state.dpi;
        if let Some(pill) = state.reveal_pill.as_mut() {
            if should_hide && !force_hide {
                pill.show_centered(work_rect, dpi);
            } else {
                pill.hide();
            }
        }

        if let Some(bar) = state.status_bar.as_ref() {
            let show_bar = !force_hide && !settings_visible && !has_app_window;
            bar.update_state(
                show_bar,
                state.config.glass_content_theme(),
                state.config.tint_alpha,
                state.config.tint_r,
                state.config.tint_g,
                state.config.tint_b,
            );
        }

        // 从小白条位置（work_rect.bottom）弹出与收起；动画结束后再隐藏窗口，避免从屏幕最底部穿过任务栏
        let hidden_offset = (state.work_rect.bottom - state.rest_rect.top + 4)
            .max(state.rest_rect.bottom - state.rest_rect.top + 12) as f32;
        let target = if should_hide {
            hidden_offset
        } else {
            -(taskbar_bottom_intrusion_px(state.work_rect.bottom) as f32)
        };
        if force_hide {
            // Leave the foreground window's click area immediately.
            unsafe {
                if IsWindowVisible(hwnd).as_bool() {
                    hide_dock(hwnd);
                }
            }
            sync_liquid_glass(hwnd, state, false);
        } else if !should_hide {
            unsafe {
                if !IsWindowVisible(hwnd).as_bool() {
                    let _ = KillTimer(Some(hwnd), IDLE_TRIM_TIMER_ID);
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    apply_dock_geometry_and_render(hwnd, state);
                }
                let fg_is_topmost = {
                    let fg = GetForegroundWindow();
                    !fg.is_invalid()
                        && fg != hwnd
                        && ((GetWindowLongW(fg, GWL_EXSTYLE) as u32) & WS_EX_TOPMOST.0) != 0
                };
                if state.slide_y.target > 0.0 || occlusion.is_fullscreen || fg_is_topmost {
                    // 全屏或置顶应用（如商店版 ChatGPT 置顶窗口）会占据 TOPMOST 顶层，重新置顶确保 Dock 始终在最上层
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_TOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
            }
        }
        if !force_hide {
            sync_liquid_glass(hwnd, state, unsafe { IsWindowVisible(hwnd).as_bool() });
        }
        if (state.slide_y.target - target).abs() > 0.5 {
            state.slide_y.target = target;
            if should_hide && let Some(tip) = state.tooltip.as_mut() {
                tip.hide();
            }
            ensure_animation_timer(state);
        }
    });
    if should_close_drawer {
        close_drawer_window();
    }
    if should_close_preview {
        close_preview_window();
    }
    if should_close_stack {
        close_folder_stack();
    }
}

fn display_frame_interval() -> Duration {
    let mut timing = DWM_TIMING_INFO {
        cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32,
        ..Default::default()
    };
    let measured = unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut timing) }.is_ok();
    let ratio = timing.rateRefresh;
    if measured && ratio.uiNumerator > 0 && ratio.uiDenominator > 0 {
        Duration::from_secs_f64(f64::from(ratio.uiDenominator) / f64::from(ratio.uiNumerator))
    } else {
        Duration::from_secs_f64(1.0 / 60.0)
    }
}

fn arm_animation_timer(state: &mut DockGraphicsState) {
    let remaining = state.frame_interval.saturating_sub(state.last_frame.elapsed());
    let due_100ns = -((remaining.as_nanos() / 100).max(1) as i64);
    state.animating = unsafe {
        SetWaitableTimer(state.frame_timer, &due_100ns, 0, None, None, false)
    }.is_ok();
}

fn ensure_animation_timer(state: &mut DockGraphicsState) {
    if !state.animating {
        state.last_frame = Instant::now();
        arm_animation_timer(state);
    }
}

unsafe fn advance_animation(hwnd: HWND) {
    DOCK_GRAPHICS.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(state) = guard.as_mut().filter(|state| state.animating) else {
            return;
        };
        unsafe {
            let now = Instant::now();
            let dt = (now - state.last_frame).as_secs_f32().clamp(0.001, 0.05);
            state.last_frame = now;
            let stiffness = state.config.anim_stiffness.clamp(180.0, 650.0);
            let damping = state.config.anim_damping.clamp(14.0, 42.0);
            let icons_active = state.dock_state.step_animations(dt, stiffness, damping);

            let pre_layout = state.dock_state.compute_layout(
                state.metrics,
                state.dock_width_spring.value,
                state.max_work_width_dip,
            );
            let dragging = if state.is_dragging { state.drag_idx } else { None };
            state.dock_state.sync_layout_targets(
                &pre_layout,
                dragging,
                state.drag_cur_x_dip,
                state.metrics.max_hover_scale * 1.05,
            );
            state.dock_width_spring.target = pre_layout.desired_width_dip;
            let width_active = state.dock_width_spring.step_with(dt, stiffness, damping);

            let prev_slide = state.slide_y.value.round() as i32;
            let slide_active = state.slide_y.step_with(dt, stiffness, damping);
            let next_slide = state.slide_y.value.round() as i32;

            let (render_width, _, _) = state.metrics.to_physical_size(state.dpi, state.dock_width_spring.value);
            if render_width != state.rest_rect.right - state.rest_rect.left {
                apply_dock_geometry_and_render(hwnd, state);
            } else {
                if next_slide != prev_slide || slide_active {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        state.rest_rect.left,
                        state.rest_rect.top + next_slide,
                        0,
                        0,
                        SWP_NOZORDER
                            | SWP_NOACTIVATE
                            | windows::Win32::UI::WindowsAndMessaging::SWP_NOSIZE,
                    );
                    update_dock_bottom_clip(state, next_slide);
                }
                if (icons_active || !slide_active) && IsWindowVisible(hwnd).as_bool() {
                    let _ = state.renderer.render(
                        &state.dock_state.items,
                        &pre_layout,
                        state.config.glass_content_theme(),
                        state.config.icon_tile_style,
                        dragging,
                    );
                }
            }

            let hide_threshold = (state.work_rect.bottom - state.rest_rect.top) as f32 - 2.0;
            if state.slide_y.target > 0.5
                && (!slide_active || state.slide_y.value >= hide_threshold)
            {
                state.slide_y.value = state.slide_y.target;
                state.slide_y.velocity = 0.0;
                if let Some(tip) = state.tooltip.as_mut() {
                    tip.hide();
                }
                if IsWindowVisible(hwnd).as_bool() {
                    hide_dock(hwnd);
                }
                sync_liquid_glass(hwnd, state, false);
                state.animating = false;
            } else {
                state.animating = icons_active || width_active || slide_active;
                if state.animating {
                    arm_animation_timer(state);
                }
            }
        }
    });
}

fn cursor_x_dip_from_lparam(lparam: LPARAM, dpi: u32) -> f32 {
    let x_px = (lparam.0 & 0xFFFF) as i16 as f32;
    let scale = dpi as f32 / 96.0;
    x_px / scale
}

/// 模仿 Windows 任务栏切换逻辑激活目标窗口，绕过全屏/无激活 Dock 窗口的前台锁定限制。
unsafe fn activate_window(target: HWND) {
    unsafe {
        let prev_fg = GetForegroundWindow();
        if !prev_fg.is_invalid()
            && prev_fg != target
            && ((GetWindowLongW(prev_fg, GWL_EXSTYLE) as u32) & WS_EX_TOPMOST.0) != 0
        {
            // 若当前前台窗口带有置顶属性（如商店版 ChatGPT 伴随/置顶窗口），切走时解除其置顶，防止阻挡其他应用
            let _ = SetWindowPos(
                prev_fg,
                Some(HWND_NOTOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
        if IsIconic(target).as_bool() {
            let _ = ShowWindow(target, SW_RESTORE);
        }
        if !SetForegroundWindow(target).as_bool() || GetForegroundWindow() != target {
            let fg = GetForegroundWindow();
            let cur_tid = GetCurrentThreadId();
            let fg_tid = if !fg.0.is_null() {
                GetWindowThreadProcessId(fg, None)
            } else {
                0
            };
            let target_tid = GetWindowThreadProcessId(target, None);
            let attached_fg = fg_tid != 0
                && fg_tid != cur_tid
                && AttachThreadInput(cur_tid, fg_tid, true).as_bool();
            let attached_target = target_tid != 0
                && target_tid != cur_tid
                && target_tid != fg_tid
                && AttachThreadInput(cur_tid, target_tid, true).as_bool();

            let _ = BringWindowToTop(target);
            let _ = ShowWindow(target, SW_SHOW);
            let _ = SetForegroundWindow(target);

            if attached_target {
                let _ = AttachThreadInput(cur_tid, target_tid, false);
            }
            if attached_fg {
                let _ = AttachThreadInput(cur_tid, fg_tid, false);
            }

            if GetForegroundWindow() != target {
                SwitchToThisWindow(target, true);
            }
        }
    }
}

/// 实时判断目标窗口（或其拥有的弹窗/子窗口）当前是否位于前台。
unsafe fn is_window_foreground(target: HWND) -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return false;
        }
        fg == target || GetAncestor(fg, GA_ROOTOWNER) == target
    }
}

unsafe fn launch_or_toggle_item(hwnd: HWND, idx: usize) {
    if fullscreen_blocks_dock_input(hwnd) {
        return;
    }
    let item_opt = DOCK_GRAPHICS.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|s| s.dock_state.items.get(idx).cloned())
    });

    let Some(item) = item_opt else {
        return;
    };

    if item.is_computer {
        crate::platform::app_info::launch_app_async(COMPUTER_SHELL_PATH.to_string());
        return;
    }

    if item.is_trash {
        crate::platform::app_info::launch_app_async(TRASH_SHELL_PATH.to_string());
        return;
    }

    if item.is_drawer {
        let drawer_info = DOCK_GRAPHICS.with(|slot| {
            slot.borrow().as_ref().map(|state| {
                let layout = state.dock_state.compute_layout(
                    state.metrics,
                    state.dock_width_spring.value,
                    state.max_work_width_dip,
                );
                let scale = state.dpi as f32 / 96.0;
                let center_dip = layout.centers_dip.get(idx).copied().unwrap_or(0.0);
                let anchor_x_px = state.rest_rect.left + (center_dip * scale).round() as i32;
                let dock_top_px = state.rest_rect.top + state.slide_y.value.round() as i32;
                (anchor_x_px, dock_top_px, state.work_rect, state.config.clone())
            })
        });
        if let Some((anchor_x_px, dock_top_px, work_rect, cfg)) = drawer_info {
            open_drawer_window(hwnd, anchor_x_px, dock_top_px, work_rect, cfg);
        }
        return;
    }

    if item.is_running && !item.windows.is_empty() {
        unsafe {
            if item.windows.len() == 1 {
                let target = HWND(item.windows[0].0 as *mut _);
                if is_window_foreground(target) && !IsIconic(target).as_bool() {
                    let _ = ShowWindow(target, SW_MINIMIZE);
                } else {
                    activate_window(target);
                }
            } else {
                // 多窗口时：若仅当前前台窗口处于展开状态，再次点击直接最小化；否则在窗口间轮换激活
                let cur_pos = item
                    .windows
                    .iter()
                    .position(|(h, _)| is_window_foreground(HWND(*h as *mut _)));
                let non_iconic_count = item
                    .windows
                    .iter()
                    .filter(|(h, _)| !IsIconic(HWND(*h as *mut _)).as_bool())
                    .count();
                if let Some(i) = cur_pos
                    && non_iconic_count <= 1
                {
                    let target = HWND(item.windows[i].0 as *mut _);
                    let _ = ShowWindow(target, SW_MINIMIZE);
                } else {
                    let next_idx = match cur_pos {
                        Some(i) => (i + 1) % item.windows.len(),
                        None => 0,
                    };
                    let target = HWND(item.windows[next_idx].0 as *mut _);
                    activate_window(target);
                }
            }
            let _ = PostMessageW(Some(hwnd), WM_APP_REFRESH_APPS, WPARAM(0), LPARAM(0));
        }
    } else {
        DOCK_GRAPHICS.with(|slot| {
            if let Some(state) = slot.borrow_mut().as_mut()
                && state.config.launch_bounce
            {
                state.dock_state.trigger_bounce(idx);
                ensure_animation_timer(state);
            }
        });
        crate::platform::app_info::launch_app_async(item.exe_path);
    }
}

fn fullscreen_blocks_dock_input(hwnd: HWND) -> bool {
    DOCK_GRAPHICS.with(|slot| {
        slot.borrow().as_ref().is_some_and(|state| {
            state.config.hide_when_fullscreen
                && inspect_foreground_occlusion(hwnd, state.rest_rect).is_fullscreen
        })
    })
}

unsafe fn show_context_menu(hwnd: HWND, lparam: LPARAM) {
    if fullscreen_blocks_dock_input(hwnd) {
        return;
    }
    let hit_info = DOCK_GRAPHICS.with(|slot| {
        let mut guard = slot.borrow_mut();
        let state = guard.as_mut()?;
        let x_dip = cursor_x_dip_from_lparam(lparam, state.dpi);
        let idx = state.dock_state.hit_test(
            x_dip,
            state.metrics,
            state.dock_width_spring.value,
            state.max_work_width_dip,
        );
        state.context_target_idx = idx;
        idx.and_then(|i| state.dock_state.items.get(i).cloned())
    });

    unsafe {
        let menu: HMENU = match CreatePopupMenu() {
            Ok(m) => m,
            Err(_) => return,
        };

        if let Some(item) = hit_info {
            if item.is_computer {
                let _ = AppendMenuW(menu, MF_STRING, IDM_LAUNCH_OR_SWITCH, w!("打开此电脑"));
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            } else if item.is_trash {
                let _ = AppendMenuW(menu, MF_STRING, IDM_LAUNCH_OR_SWITCH, w!("打开回收站"));
                let _ = AppendMenuW(menu, MF_STRING, IDM_EMPTY_TRASH, w!("清空回收站"));
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            } else if item.is_drawer {
                let _ = AppendMenuW(menu, MF_STRING, IDM_LAUNCH_OR_SWITCH, w!("展开应用栏"));
                let _ = AppendMenuW(menu, MF_STRING, IDM_ADD_TO_DRAWER, w!("添加应用到展开栏..."));
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            } else {
                if item.is_running && item.windows.len() > 1 {
                    for (w_idx, (_, title)) in item.windows.iter().take(10).enumerate() {
                        let short: String = if title.chars().count() > 28 {
                            format!("{}...", title.chars().take(28).collect::<String>())
                        } else if title.is_empty() {
                            format!("{} #{}", item.name, w_idx + 1)
                        } else {
                            title.clone()
                        };
                        let label = format!("切换到: {}", short);
                        let label_w = to_wide(&label);
                        let _ = AppendMenuW(
                            menu,
                            MF_STRING,
                            IDM_SWITCH_WINDOW_BASE + w_idx,
                            PCWSTR(label_w.as_ptr()),
                        );
                    }
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
                } else {
                    let action_label = if item.is_running {
                        format!("切换到 {}", item.name)
                    } else {
                        format!("打开 {}", item.name)
                    };
                    let action_w = to_wide(&action_label);
                    let _ = AppendMenuW(
                        menu,
                        MF_STRING,
                        IDM_LAUNCH_OR_SWITCH,
                        PCWSTR(action_w.as_ptr()),
                    );
                }

                let pin_label = if item.is_pinned {
                    "从 Dock 取消固定"
                } else {
                    "固定到 Dock"
                };
                let pin_w = to_wide(pin_label);
                let _ = AppendMenuW(menu, MF_STRING, IDM_TOGGLE_PIN, PCWSTR(pin_w.as_ptr()));
                let _ = AppendMenuW(menu, MF_STRING, IDM_MOVE_TO_DRAWER, w!("移入应用展开栏"));

                if item.is_running {
                    let _ = AppendMenuW(menu, MF_STRING, IDM_CLOSE_APP, w!("关闭窗口"));
                }
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            }
        }

        let _ = AppendMenuW(menu, MF_STRING, IDM_OPEN_SETTINGS, w!("Dock 设置..."));
        let _ = AppendMenuW(menu, MF_STRING, IDM_EXIT, w!("退出 EasyDesk"));

        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_ok() {
            let _ = SetForegroundWindow(hwnd);
            let _ = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN,
                pt.x,
                pt.y,
                None,
                hwnd,
                None,
            );
        }
        let _ = DestroyMenu(menu);
    }
}

unsafe fn handle_drop_files(hwnd: HWND, hdrop: HDROP) {
    unsafe {
        let count = DragQueryFileW(hdrop, u32::MAX, None);
        let mut changed = false;
        for i in 0..count {
            let len = DragQueryFileW(hdrop, i, None);
            if len == 0 {
                continue;
            }
            let mut buf = vec![0u16; (len + 1) as usize];
            if DragQueryFileW(hdrop, i, Some(&mut buf)) > 0 {
                let raw_path = String::from_utf16_lossy(&buf[..len as usize]);
                let ext = Path::new(&raw_path)
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("");
                let target_exe = if ext.eq_ignore_ascii_case("exe") {
                    Some(raw_path)
                } else if ext.eq_ignore_ascii_case("lnk") {
                    resolve_lnk_target(&raw_path)
                } else {
                    None
                };

                if let Some(path) = target_exe {
                    DOCK_GRAPHICS.with(|slot| {
                        if let Some(state) = slot.borrow_mut().as_mut() {
                            state.dock_state.pin_path(path);
                            changed = true;
                        }
                    });
                }
            }
        }
        DragFinish(hdrop);
        if changed {
            DOCK_GRAPHICS.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.config.pinned_paths = state.dock_state.pinned_paths.clone();
                    state.config.save();
                }
            });
            refresh_layout_and_render(hwnd, true);
        }
    }
}

unsafe fn show_tray_menu(hwnd: HWND) {
    unsafe {
        let menu: HMENU = match CreatePopupMenu() {
            Ok(m) => m,
            Err(_) => return,
        };
        let visible = IsWindowVisible(hwnd).as_bool();
        let toggle_label = if visible { "隐藏 Dock" } else { "显示 Dock" };
        let toggle_w = to_wide(toggle_label);
        let _ = AppendMenuW(menu, MF_STRING, IDM_OPEN_SETTINGS, w!("打开设置"));
        let _ = AppendMenuW(menu, MF_STRING, IDM_TOGGLE_VISIBLE, PCWSTR(toggle_w.as_ptr()));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, IDM_EXIT, w!("退出 EasyDesk"));

        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_ok() {
            let _ = SetForegroundWindow(hwnd);
            let _ = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN,
                pt.x,
                pt.y,
                None,
                hwnd,
                None,
            );
        }
        let _ = DestroyMenu(menu);
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => unsafe {
            let _ = ValidateRect(Some(hwnd), None);
            DOCK_GRAPHICS.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut()
                    && !state.animating
                    && IsWindowVisible(hwnd).as_bool()
                {
                    let layout = state.dock_state.compute_layout(
                        state.metrics,
                        state.dock_width_spring.value,
                        state.max_work_width_dip,
                    );
                    let dragging = if state.is_dragging { state.drag_idx } else { None };
                    let _ = state.renderer.render(
                        &state.dock_state.items,
                        &layout,
                        state.config.glass_content_theme(),
                        state.config.icon_tile_style,
                        dragging,
                    );
                }
            });
            LRESULT(0)
        },
        WM_LBUTTONDOWN => unsafe {
            if fullscreen_blocks_dock_input(hwnd) {
                return LRESULT(0);
            }
            let mut captured = false;
            DOCK_GRAPHICS.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    let x_dip = cursor_x_dip_from_lparam(lparam, state.dpi);
                    if let Some(idx) = state.dock_state.hit_test(
                        x_dip,
                        state.metrics,
                        state.dock_width_spring.value,
                        state.max_work_width_dip,
                    ) {
                        state.dock_state.set_pressed(Some(idx));
                        ensure_animation_timer(state);
                        if idx < state.dock_state.pinned_count() {
                            state.drag_idx = Some(idx);
                            state.drag_start_x_dip = x_dip;
                            state.is_dragging = false;
                            captured = true;
                        }
                    }
                }
            });
            if captured {
                SetCapture(hwnd);
            }
            LRESULT(0)
        },
        WM_MOUSEMOVE => unsafe {
            let mut need_track = false;
            let mut hover_open_drawer: Option<(i32, i32, RECT, AppConfig)> = None;
            let mut hover_open_preview: Option<(i32, i32, RECT, AppConfig, String, Vec<(isize, String)>)> = None;
            let mut hover_open_stack: Option<(i32, i32, RECT, AppConfig, String)> = None;
            let mut close_non_matching_popups = (false, false); // (preview, stack)
            DOCK_GRAPHICS.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if state.slide_y.target > 0.5 {
                        if let Some(tip) = state.tooltip.as_mut() {
                            tip.hide();
                        }
                        return;
                    }
                    if !state.tracking_mouse {
                        state.tracking_mouse = true;
                        need_track = true;
                    }
                    let x_dip = cursor_x_dip_from_lparam(lparam, state.dpi);

                    // 拖拽重排固定图标（跟随鼠标 + 其余图标弹簧让位）
                    if let Some(from_idx) = state.drag_idx {
                        state.drag_cur_x_dip = x_dip;
                        if !state.is_dragging && (x_dip - state.drag_start_x_dip).abs() > 6.0 {
                            state.is_dragging = true;
                            state.dock_state.set_pressed(None);
                            if let Some(tip) = state.tooltip.as_mut() {
                                tip.hide();
                            }
                        }
                        if state.is_dragging {
                            let pinned_count = state.dock_state.pinned_count();
                            if pinned_count > 1 {
                                let layout = state.dock_state.compute_layout(
                                    state.metrics,
                                    state.dock_width_spring.value,
                                    state.max_work_width_dip,
                                );
                                let min_x = layout.centers_dip.first().copied().unwrap_or(x_dip) - 10.0;
                                let max_x = layout.centers_dip[..pinned_count]
                                    .last()
                                    .copied()
                                    .unwrap_or(x_dip)
                                    + 10.0;
                                let clamped_x = x_dip.clamp(min_x, max_x);
                                state.drag_cur_x_dip = clamped_x;

                                let to_idx = layout.centers_dip[..pinned_count]
                                    .iter()
                                    .enumerate()
                                    .min_by(|(_, a), (_, b)| {
                                        (clamped_x - **a).abs().total_cmp(&(clamped_x - **b).abs())
                                    })
                                    .map(|(i, _)| i)
                                    .unwrap_or(from_idx);
                                if state.dock_state.reorder_pinned(from_idx, to_idx) {
                                    state.drag_idx = Some(to_idx);
                                }
                                state.dock_state.update_hover(
                                    Some(clamped_x),
                                    state.metrics,
                                    state.dock_width_spring.value,
                                    state.max_work_width_dip,
                                    state.config.hover_spread,
                                );
                                let updated_layout = state.dock_state.compute_layout(
                                    state.metrics,
                                    state.dock_width_spring.value,
                                    state.max_work_width_dip,
                                );
                                state.dock_state.sync_layout_targets(
                                    &updated_layout,
                                    state.drag_idx,
                                    clamped_x,
                                    state.metrics.max_hover_scale * 1.05,
                                );
                                ensure_animation_timer(state);
                            }
                            return;
                        }
                    }

                    state.dock_state.update_hover(
                        Some(x_dip),
                        state.metrics,
                        state.dock_width_spring.value,
                        state.max_work_width_dip,
                        state.config.hover_spread,
                    );
                    if let Some(idx) = state.dock_state.hit_test(
                        x_dip,
                        state.metrics,
                        state.dock_width_spring.value,
                        state.max_work_width_dip,
                    ) {
                        let layout = state.dock_state.compute_layout(
                            state.metrics,
                            state.dock_width_spring.value,
                            state.max_work_width_dip,
                        );
                        let cx_dip = layout.centers_dip.get(idx).copied().unwrap_or(0.0);
                        let mut wr = RECT::default();
                        if GetWindowRect(hwnd, &mut wr).is_ok() {
                            let scale = state.dpi as f32 / 96.0;
                            let anchor_x = wr.left + (cx_dip * scale).round() as i32;
                            let anchor_y = wr.top;
                            let item = &state.dock_state.items[idx];
                            if item.is_drawer {
                                state.drawer_leave_since = None;
                                close_non_matching_popups = (true, true);
                                if let Some(tip) = state.tooltip.as_mut() {
                                    tip.hide();
                                }
                                if !is_drawer_open() {
                                    hover_open_drawer = Some((
                                        anchor_x,
                                        anchor_y,
                                        state.work_rect,
                                        state.config.clone(),
                                    ));
                                }
                            } else if state.config.enable_folder_stack
                                && !item.is_computer
                                && !item.is_trash
                                && !item.exe_path.is_empty()
                                && Path::new(&item.exe_path).is_dir()
                            {
                                state.popup_leave_since = None;
                                close_non_matching_popups = (true, false);
                                if let Some(tip) = state.tooltip.as_mut() {
                                    tip.hide();
                                }
                                if !is_folder_stack_open_for(&item.exe_path) {
                                    hover_open_stack = Some((
                                        anchor_x,
                                        anchor_y,
                                        state.work_rect,
                                        state.config.clone(),
                                        item.exe_path.clone(),
                                    ));
                                }
                            } else if state.config.enable_window_preview
                                && item.is_running
                                && item.windows.len() > 1
                            {
                                state.popup_leave_since = None;
                                close_non_matching_popups = (false, true);
                                if let Some(tip) = state.tooltip.as_mut() {
                                    tip.hide();
                                }
                                if !is_preview_open_for(&item.exe_key) {
                                    hover_open_preview = Some((
                                        anchor_x,
                                        anchor_y,
                                        state.work_rect,
                                        state.config.clone(),
                                        item.exe_key.clone(),
                                        item.windows.clone(),
                                    ));
                                }
                            } else {
                                close_non_matching_popups = (true, true);
                                let name = item.name.clone();
                                let dpi = state.dpi;
                                if let Some(tip) = state.tooltip.as_mut() {
                                    tip.show_at(&name, anchor_x, anchor_y, dpi);
                                }
                            }
                        }
                    } else {
                        close_non_matching_popups = (true, true);
                        if let Some(tip) = state.tooltip.as_mut() {
                            tip.hide();
                        }
                    }
                    ensure_animation_timer(state);
                }
            });
            if close_non_matching_popups.0 {
                close_preview_window();
            }
            if close_non_matching_popups.1 {
                close_folder_stack();
            }
            if let Some((anchor_x, anchor_y, work_rect, cfg)) = hover_open_drawer {
                open_drawer_window(hwnd, anchor_x, anchor_y, work_rect, cfg);
            } else if let Some((anchor_x, anchor_y, work_rect, cfg, folder)) = hover_open_stack {
                close_drawer_window();
                open_folder_stack(hwnd, anchor_x, anchor_y, work_rect, cfg, folder);
            } else if let Some((anchor_x, anchor_y, work_rect, cfg, key, wins)) = hover_open_preview
            {
                close_drawer_window();
                open_preview_window(hwnd, anchor_x, anchor_y, work_rect, cfg, key, wins);
            }
            if need_track {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
            }
            LRESULT(0)
        },
        WM_MOUSELEAVE => {
            DOCK_GRAPHICS.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.tracking_mouse = false;
                    state.dock_state.set_pressed(None);
                    if let Some(tip) = state.tooltip.as_mut() {
                        tip.hide();
                    }
                    state.dock_state.update_hover(
                        None,
                        state.metrics,
                        state.dock_width_spring.value,
                        state.max_work_width_dip,
                        state.config.hover_spread,
                    );
                    ensure_animation_timer(state);
                }
            });
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == EDGE_POLL_TIMER_ID => unsafe {
            if DOCK_GRAPHICS.with(|slot| {
                slot.borrow().as_ref().is_some_and(|state| state.applications_dirty)
            }) {
                refresh_layout_and_render(hwnd, true);
            }
            evaluate_auto_hide(hwnd);
            LRESULT(0)
        },
        WM_TIMER if wparam.0 == IDLE_TRIM_TIMER_ID => unsafe {
            let _ = KillTimer(Some(hwnd), IDLE_TRIM_TIMER_ID);
            if !IsWindowVisible(hwnd).as_bool() {
                trim_shared_gpu();
            }
            LRESULT(0)
        },
        WM_TIMER if wparam.0 == GLASS_FRAME_TIMER_ID => unsafe {
            DOCK_GRAPHICS.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if !IsWindowVisible(hwnd).as_bool() {
                        sync_liquid_glass(hwnd, state, false);
                    } else if !state.animating {
                        match state.renderer.update_liquid_glass() {
                            Some(true) => { let _ = InvalidateRect(Some(hwnd), None, false); }
                            None => { let _ = KillTimer(Some(hwnd), GLASS_FRAME_TIMER_ID); }
                            Some(false) => {}
                        }
                    }
                }
            });
            LRESULT(0)
        },
        WM_LBUTTONUP => unsafe {
            let _ = ReleaseCapture();
            let was_dragging = DOCK_GRAPHICS.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.dock_state.set_pressed(None);
                    ensure_animation_timer(state);
                    let dragged = state.is_dragging;
                    state.drag_idx = None;
                    state.is_dragging = false;
                    if dragged {
                        let layout = state.dock_state.compute_layout(
                            state.metrics,
                            state.dock_width_spring.value,
                            state.max_work_width_dip,
                        );
                        state.dock_state.sync_layout_targets(
                            &layout,
                            None,
                            0.0,
                            state.metrics.max_hover_scale,
                        );
                        state.config.pinned_paths = state.dock_state.pinned_paths.clone();
                        state.config.save();
                    }
                    dragged
                } else {
                    false
                }
            });
            if !was_dragging {
                let idx = DOCK_GRAPHICS.with(|slot| {
                    slot.borrow().as_ref().and_then(|state| {
                        let x_dip = cursor_x_dip_from_lparam(lparam, state.dpi);
                        state.dock_state.hit_test(
                            x_dip,
                            state.metrics,
                            state.dock_width_spring.value,
                            state.max_work_width_dip,
                        )
                    })
                });
                if let Some(i) = idx {
                    launch_or_toggle_item(hwnd, i);
                }
            }
            LRESULT(0)
        },
        WM_APP_REFRESH_APPS => {
            DOCK_GRAPHICS.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.applications_dirty = true;
                }
            });
            LRESULT(0)
        }
        WM_APP_ICONS_READY => unsafe {
            if IsWindowVisible(hwnd).as_bool() {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        },
        WM_APP_REFRESH_TRASH_ICON => {
            DOCK_GRAPHICS.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.renderer.invalidate_icon(TRASH_ITEM_KEY);
                }
            });
            unsafe {
                refresh_layout_and_render(hwnd, false);
            }
            LRESULT(0)
        }
        WM_APP_DROP_PATHS => {
            let paths = take_dropped_paths();
            let raw_paths = take_dropped_raw_paths();
            if !paths.is_empty() || !raw_paths.is_empty() {
                let mut recycle_targets: Vec<String> = Vec::new();
                let mut need_refresh = false;
                DOCK_GRAPHICS.with(|slot| {
                    if let Some(state) = slot.borrow_mut().as_mut() {
                        let mut pt = POINT::default();
                        let hit_item = if unsafe { GetCursorPos(&mut pt).is_ok() } {
                            let scale = state.dpi as f32 / 96.0;
                            let x_dip = (pt.x - state.rest_rect.left) as f32 / scale;
                            state
                                .dock_state
                                .hit_test(
                                    x_dip,
                                    state.metrics,
                                    state.dock_width_spring.value,
                                    state.max_work_width_dip,
                                )
                                .and_then(|i| state.dock_state.items.get(i))
                                .map(|item| (item.is_drawer, item.is_trash))
                        } else {
                            None
                        };
                        let (drop_on_drawer, drop_on_trash) = hit_item.unwrap_or((false, false));
                        if drop_on_trash {
                            // 拖入回收站时使用原始文件路径（避免 .lnk 解析后误删程序本体）
                            recycle_targets = if !raw_paths.is_empty() {
                                raw_paths
                            } else {
                                paths
                            };
                        } else if drop_on_drawer {
                            for p in paths {
                                if !state
                                    .config
                                    .drawer_paths
                                    .iter()
                                    .any(|e| e.eq_ignore_ascii_case(&p))
                                {
                                    state.config.drawer_paths.push(p);
                                }
                            }
                            state.config.save();
                            need_refresh = true;
                        } else {
                            for p in paths {
                                state.dock_state.pin_path(p);
                            }
                            state.config.pinned_paths = state.dock_state.pinned_paths.clone();
                            state.config.save();
                            need_refresh = true;
                        }
                    }
                });
                if !recycle_targets.is_empty() {
                    recycle_paths_async(hwnd, recycle_targets);
                } else if need_refresh {
                    unsafe {
                        refresh_layout_and_render(hwnd, true);
                    }
                }
            }
            LRESULT(0)
        }
        WM_APP_APPLY_CONFIG => {
            if let Some(cfg) = take_pending_config().or_else(take_drawer_pending_config) {
                DOCK_GRAPHICS.with(|slot| {
                    if let Some(state) = slot.borrow_mut().as_mut() {
                        let metrics = cfg.to_metrics();
                        state.metrics = metrics;
                        state.renderer.set_metrics(metrics);
                        let _ = state.backdrop.set_dock_theme(&cfg);
                        let scale = state.dpi as f32 / 96.0;
                        let w = (state.rest_rect.right - state.rest_rect.left) as f32;
                        let h = (state.rest_rect.bottom - state.rest_rect.top) as f32;
                        let _ = state
                            .backdrop
                            .update_layout(w, h, metrics.corner_radius_dip * scale);
                        state.dock_state.pinned_paths = cfg.pinned_paths.clone();
                        state.taskbar.apply(cfg.taskbar_mode);
                        if cfg.show_status_bar && state.status_bar.is_none() {
                            state.status_bar = StatusBarWindow::create(
                                cfg.glass_content_theme(),
                                cfg.tint_alpha,
                                cfg.tint_r,
                                cfg.tint_g,
                                cfg.tint_b,
                            )
                            .ok();
                        } else if !cfg.show_status_bar {
                            state.status_bar = None;
                        }
                        state.config = cfg;
                    }
                });
                unsafe {
                    refresh_layout_and_render(hwnd, true);
                }
                evaluate_auto_hide(hwnd);
            }
            LRESULT(0)
        }
        WM_APP_TRAY => unsafe {
            let event = (lparam.0 as u32) & 0xFFFF;
            if event == WM_LBUTTONUP {
                let visible = IsWindowVisible(hwnd).as_bool();
                let _ = ShowWindow(hwnd, if visible { SW_HIDE } else { SW_SHOWNOACTIVATE });
                if !visible {
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_TOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
            } else if event == WM_RBUTTONUP {
                show_tray_menu(hwnd);
            }
            LRESULT(0)
        },
        WM_RBUTTONUP => unsafe {
            DOCK_GRAPHICS.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut()
                    && let Some(tip) = state.tooltip.as_mut()
                {
                    tip.hide();
                }
            });
            show_context_menu(hwnd, lparam);
            LRESULT(0)
        },
        WM_DROPFILES => unsafe {
            handle_drop_files(hwnd, HDROP(wparam.0 as *mut _));
            LRESULT(0)
        },
        WM_COMMAND => {
            let cmd = wparam.0 & 0xFFFF;
            let target_idx = DOCK_GRAPHICS.with(|slot| {
                slot.borrow().as_ref().and_then(|s| s.context_target_idx)
            });

            match cmd {
                IDM_EXIT => unsafe {
                    let _ = DestroyWindow(hwnd);
                    return LRESULT(0);
                },
                IDM_LAUNCH_OR_SWITCH => {
                    if let Some(idx) = target_idx {
                        unsafe {
                            launch_or_toggle_item(hwnd, idx);
                        }
                    }
                    return LRESULT(0);
                }
                IDM_TOGGLE_PIN => {
                    if let Some(idx) = target_idx {
                        DOCK_GRAPHICS.with(|slot| {
                            if let Some(state) = slot.borrow_mut().as_mut() {
                                state.dock_state.toggle_pin(idx);
                                state.config.pinned_paths = state.dock_state.pinned_paths.clone();
                                state.config.save();
                            }
                        });
                        unsafe {
                            refresh_layout_and_render(hwnd, true);
                        }
                    }
                    return LRESULT(0);
                }
                IDM_MOVE_TO_DRAWER => {
                    if let Some(idx) = target_idx {
                        DOCK_GRAPHICS.with(|slot| {
                            if let Some(state) = slot.borrow_mut().as_mut()
                                && let Some(item) = state.dock_state.items.get(idx).cloned()
                                && !item.is_drawer
                            {
                                let path = item.exe_path;
                                state
                                    .dock_state
                                    .pinned_paths
                                    .retain(|p| !p.eq_ignore_ascii_case(&path));
                                state.config.pinned_paths = state.dock_state.pinned_paths.clone();
                                if !state
                                    .config
                                    .drawer_paths
                                    .iter()
                                    .any(|p| p.eq_ignore_ascii_case(&path))
                                {
                                    state.config.drawer_paths.push(path);
                                }
                                state.config.save();
                            }
                        });
                        unsafe {
                            refresh_layout_and_render(hwnd, true);
                        }
                    }
                    return LRESULT(0);
                }
                IDM_ADD_TO_DRAWER => {
                    open_app_picker(
                        hwnd,
                        Box::new(move |picked| {
                            DOCK_GRAPHICS.with(|slot| {
                                if let Some(state) = slot.borrow_mut().as_mut()
                                    && !state
                                        .config
                                        .drawer_paths
                                        .iter()
                                        .any(|p| p.eq_ignore_ascii_case(&picked))
                                {
                                    state.config.drawer_paths.push(picked);
                                    state.config.save();
                                }
                            });
                            unsafe {
                                refresh_layout_and_render(hwnd, true);
                            }
                        }),
                    );
                    return LRESULT(0);
                }
                IDM_EMPTY_TRASH => {
                    empty_recycle_bin_async(hwnd);
                    return LRESULT(0);
                }
                IDM_CYCLE_AUTO_HIDE => {
                    DOCK_GRAPHICS.with(|slot| {
                        if let Some(state) = slot.borrow_mut().as_mut() {
                            state.config.auto_hide = state.config.auto_hide.next();
                            state.config.save();
                        }
                    });
                    evaluate_auto_hide(hwnd);
                    return LRESULT(0);
                }
                IDM_TOGGLE_AUTOSTART => {
                    let current = is_autostart_enabled();
                    let _ = set_autostart_enabled(!current);
                    return LRESULT(0);
                }
                IDM_TOGGLE_VISIBLE => unsafe {
                    let visible = IsWindowVisible(hwnd).as_bool();
                    if visible {
                        hide_dock(hwnd);
                    } else {
                        let _ = KillTimer(Some(hwnd), IDLE_TRIM_TIMER_ID);
                        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                        refresh_layout_and_render(hwnd, false);
                        let _ = SetWindowPos(
                            hwnd,
                            Some(HWND_TOPMOST),
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                    }
                    return LRESULT(0);
                },
                IDM_RELOAD_CONFIG => {
                    DOCK_GRAPHICS.with(|slot| {
                        if let Some(state) = slot.borrow_mut().as_mut() {
                            let cfg = AppConfig::load_or_create();
                            let metrics = cfg.to_metrics();
                            state.metrics = metrics;
                            state.renderer.set_metrics(metrics);
                            let _ = state.backdrop.set_dock_theme(&cfg);
                            state.dock_state.pinned_paths = cfg.pinned_paths.clone();
                            state.taskbar.apply(cfg.taskbar_mode);
                        state.config = cfg;
                        }
                    });
                    unsafe {
                        refresh_layout_and_render(hwnd, true);
                    }
                    return LRESULT(0);
                }
                IDM_OPEN_SETTINGS => {
                    let cfg = DOCK_GRAPHICS.with(|slot| {
                        slot.borrow().as_ref().map(|s| s.config.clone())
                    });
                    if let Some(c) = cfg {
                        open_settings_window(hwnd, c);
                    }
                    return LRESULT(0);
                }
                IDM_OPEN_CONFIG_DIR => unsafe {
                    let dir = AppConfig::config_dir();
                    let _ = std::fs::create_dir_all(&dir);
                    let dir_w = to_wide(&dir.to_string_lossy());
                    let _ = ShellExecuteW(
                        Some(hwnd),
                        w!("open"),
                        PCWSTR(dir_w.as_ptr()),
                        None,
                        None,
                        SW_SHOW,
                    );
                    return LRESULT(0);
                },
                IDM_CLOSE_APP => {
                    if let Some(idx) = target_idx {
                        let hwnds: Vec<isize> = DOCK_GRAPHICS.with(|slot| {
                            slot.borrow()
                                .as_ref()
                                .and_then(|s| s.dock_state.items.get(idx))
                                .map(|item| item.windows.iter().map(|(h, _)| *h).collect())
                                .unwrap_or_default()
                        });
                        for h in hwnds {
                            unsafe {
                                let _ = PostMessageW(
                                    Some(HWND(h as *mut _)),
                                    WM_CLOSE,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                        }
                    }
                    return LRESULT(0);
                }
                c if (IDM_SWITCH_WINDOW_BASE..IDM_SWITCH_WINDOW_BASE + 20).contains(&c) => {
                    let w_idx = c - IDM_SWITCH_WINDOW_BASE;
                    if let Some(idx) = target_idx {
                        let win_hwnd = DOCK_GRAPHICS.with(|slot| {
                            slot.borrow()
                                .as_ref()
                                .and_then(|s| s.dock_state.items.get(idx))
                                .and_then(|item| item.windows.get(w_idx))
                                .map(|(h, _)| *h)
                        });
                        if let Some(h) = win_hwnd {
                            let target = HWND(h as *mut _);
                            unsafe {
                                activate_window(target);
                            }
                        }
                    }
                    return LRESULT(0);
                }
                _ => {}
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_SETTINGCHANGE => {
            if wparam.0 == SPI_SETWORKAREA.0 as usize {
                unsafe {
                    refresh_layout_and_render(hwnd, false);
                }
                evaluate_auto_hide(hwnd);
            } else {
                // 监听 Windows 系统浅色/深色模式切换（ImmersiveColorSet）
                let mut theme_updated = false;
                DOCK_GRAPHICS.with(|slot| {
                    if let Some(state) = slot.borrow_mut().as_mut()
                        && state.config.glass_theme == GlassTheme::Auto
                    {
                        state.config.sync_auto_theme_tint();
                        let _ = state.backdrop.set_dock_theme(&state.config);
                        theme_updated = true;
                    }
                });
                if theme_updated {
                    unsafe {
                        refresh_layout_and_render(hwnd, false);
                    }
                }
            }
            LRESULT(0)
        }
        WM_DPICHANGED | WM_DISPLAYCHANGE => unsafe {
            DOCK_GRAPHICS.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    sync_liquid_glass(hwnd, state, false);
                }
            });
            if msg == WM_DISPLAYCHANGE {
                DOCK_GRAPHICS.with(|slot| {
                    if let Some(state) = slot.borrow_mut().as_mut() {
                        state.frame_interval = display_frame_interval();
                    }
                });
            }
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            refresh_layout_and_render(hwnd, false);
            LRESULT(0)
        },
        WM_DESTROY => unsafe {
            let _ = KillTimer(Some(hwnd), EDGE_POLL_TIMER_ID);
            let _ = KillTimer(Some(hwnd), IDLE_TRIM_TIMER_ID);
            let _ = KillTimer(Some(hwnd), GLASS_FRAME_TIMER_ID);
            DOCK_GRAPHICS.with(|slot| {
                *slot.borrow_mut() = None;
            });
            PostQuitMessage(0);
            LRESULT(0)
        },
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
