use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::time::Instant;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, ValidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE,
};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CS_HREDRAW, CS_VREDRAW, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyMenu, DestroyWindow, DispatchMessageW, GetClientRect, GetCursorPos, GetMessageW,
    GetWindowRect, HMENU, IDC_ARROW, IsIconic, IsWindowVisible, KillTimer, LoadCursorW,
    MB_ICONERROR, MB_OK, MF_SEPARATOR, MF_STRING, MSG, MessageBoxW, PostMessageW, PostQuitMessage,
    RegisterClassExW, SW_HIDE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SWP_NOZORDER, SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, TPM_BOTTOMALIGN,
    TPM_LEFTALIGN, TrackPopupMenu, TranslateMessage, WM_CLOSE, WM_COMMAND, WM_DESTROY,
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_DROPFILES, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::config::AppConfig;
use crate::dock::{DockMetrics, DockState};
use crate::platform::backdrop::CompositionBackdrop;
use crate::platform::settings_window::{
    WM_APP_APPLY_CONFIG, open_settings_window, take_pending_config,
};
use crate::platform::tooltip::TooltipWindow;
use crate::platform::tray::{TrayIcon, WM_APP_TRAY};
use crate::platform::windows_tracker::{
    WM_APP_REFRESH_APPS, WinEventWatcher, enumerate_running_apps,
};
use crate::render::DockRenderer;

const WINDOW_CLASS: PCWSTR = w!("EasyDesk.DockWindow");
const WM_MOUSELEAVE: u32 = 0x02A3;
const ANIM_TIMER_ID: usize = 1;
const IDM_LAUNCH_OR_SWITCH: usize = 1001;
const IDM_TOGGLE_PIN: usize = 1002;
const IDM_CLOSE_APP: usize = 1003;
const IDM_TOGGLE_VISIBLE: usize = 1010;
const IDM_RELOAD_CONFIG: usize = 1011;
const IDM_OPEN_CONFIG_DIR: usize = 1012;
const IDM_OPEN_SETTINGS: usize = 1013;
const IDM_EXIT: usize = 1099;

struct DockGraphicsState {
    config: AppConfig,
    metrics: DockMetrics,
    dock_state: DockState,
    backdrop: CompositionBackdrop,
    renderer: DockRenderer,
    tooltip: Option<TooltipWindow>,
    dpi: u32,
    dock_width_dip: f32,
    tracking_mouse: bool,
    animating: bool,
    last_frame: Instant,
    context_target_idx: Option<usize>,
}

thread_local! {
    static DOCK_GRAPHICS: RefCell<Option<DockGraphicsState>> = const { RefCell::new(None) };
}

pub struct DockWindow {
    hwnd: HWND,
    _watcher: WinEventWatcher,
    _tray: TrayIcon,
}

impl DockWindow {
    pub fn create_and_show() -> windows::core::Result<Self> {
        unsafe {
            let instance = GetModuleHandleW(None)?;
            let cursor = LoadCursorW(None, IDC_ARROW)?;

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

            DragAcceptFiles(hwnd, true);

            let config = AppConfig::load_or_create();
            let metrics = config.to_metrics();
            let mut dock_state = DockState::from_pinned_paths(config.pinned_paths.clone());
            dock_state.sync_with_running(enumerate_running_apps(hwnd));

            let (width, height, dpi, dock_width_dip) = position_at_bottom(
                hwnd,
                metrics,
                dock_state.pinned_count(),
                dock_state.items.len(),
            );
            let scale = dpi as f32 / 96.0;
            let corner_radius_px = metrics.corner_radius_dip * scale;

            let mut renderer = DockRenderer::new(width as u32, height as u32, dpi, metrics)?;
            let swap_chain = renderer.swap_chain_unknown()?;
            let backdrop = CompositionBackdrop::new(
                hwnd,
                width as f32,
                height as f32,
                corner_radius_px,
                &swap_chain,
            )?;
            let _ = backdrop.set_tint(config.tint_alpha, config.tint_r, config.tint_g, config.tint_b);
            renderer.render(&dock_state.items)?;
            let tooltip = TooltipWindow::new().ok();

            DOCK_GRAPHICS.with(|slot| {
                *slot.borrow_mut() = Some(DockGraphicsState {
                    config,
                    metrics,
                    dock_state,
                    backdrop,
                    renderer,
                    tooltip,
                    dpi,
                    dock_width_dip,
                    tracking_mouse: false,
                    animating: false,
                    last_frame: Instant::now(),
                    context_target_idx: None,
                });
            });

            let watcher = WinEventWatcher::start(hwnd);
            let tray = TrayIcon::create(hwnd);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);

            Ok(Self {
                hwnd,
                _watcher: watcher,
                _tray: tray,
            })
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

pub fn run_message_loop() {
    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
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

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

unsafe fn position_at_bottom(
    hwnd: HWND,
    metrics: DockMetrics,
    pinned_count: usize,
    item_count: usize,
) -> (i32, i32, u32, f32) {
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
    let work_width = work_rect.right - work_rect.left;
    let max_work_width_dip = work_width as f32 / scale;
    let width_dip = metrics.width_dip_for_layout(pinned_count, item_count, max_work_width_dip);

    let (width, height, bottom_margin) = metrics.to_physical_size(dpi, width_dip);
    let x = work_rect.left + (work_width - width) / 2;
    let y = work_rect.bottom - height - bottom_margin;

    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            x,
            y,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    (width, height, dpi, width_dip)
}

unsafe fn refresh_layout_and_render(hwnd: HWND, resync_apps: bool) {
    DOCK_GRAPHICS.with(|slot| {
        if let Some(state) = slot.borrow_mut().as_mut() {
            if resync_apps {
                state
                    .dock_state
                    .sync_with_running(enumerate_running_apps(hwnd));
            }
            let (width, height, dpi, dock_width_dip) = unsafe {
                position_at_bottom(
                    hwnd,
                    state.metrics,
                    state.dock_state.pinned_count(),
                    state.dock_state.items.len(),
                )
            };
            state.dpi = dpi;
            state.dock_width_dip = dock_width_dip;
            let scale = dpi as f32 / 96.0;
            let corner_radius_px = state.metrics.corner_radius_dip * scale;
            let _ = state.renderer.resize(width as u32, height as u32, dpi);
            let _ = state
                .backdrop
                .update_layout(width as f32, height as f32, corner_radius_px);
            let _ = state.renderer.render(&state.dock_state.items);
        }
    });
}

fn ensure_animation_timer(hwnd: HWND, state: &mut DockGraphicsState) {
    if !state.animating {
        state.animating = true;
        state.last_frame = Instant::now();
        unsafe {
            let _ = SetTimer(Some(hwnd), ANIM_TIMER_ID, 8, None);
        }
    }
}

fn cursor_x_dip_from_lparam(lparam: LPARAM, dpi: u32) -> f32 {
    let x_px = (lparam.0 & 0xFFFF) as i16 as f32;
    let scale = dpi as f32 / 96.0;
    x_px / scale
}

unsafe fn launch_or_toggle_item(hwnd: HWND, idx: usize) {
    let item_opt = DOCK_GRAPHICS.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|s| s.dock_state.items.get(idx).cloned())
    });

    let Some(item) = item_opt else {
        return;
    };

    if item.is_running && !item.hwnds.is_empty() {
        let target = HWND(item.hwnds[0] as *mut _);
        unsafe {
            if item.is_active && !IsIconic(target).as_bool() {
                let _ = ShowWindow(target, SW_MINIMIZE);
            } else {
                if IsIconic(target).as_bool() {
                    let _ = ShowWindow(target, SW_RESTORE);
                }
                let _ = SetForegroundWindow(target);
            }
        }
    } else {
        let path_w = to_wide(&item.exe_path);
        unsafe {
            let _ = ShellExecuteW(
                Some(hwnd),
                w!("open"),
                PCWSTR(path_w.as_ptr()),
                None,
                None,
                SW_SHOW,
            );
        }
    }
}

unsafe fn show_context_menu(hwnd: HWND, lparam: LPARAM) {
    let hit_info = DOCK_GRAPHICS.with(|slot| {
        let mut guard = slot.borrow_mut();
        let state = guard.as_mut()?;
        let x_dip = cursor_x_dip_from_lparam(lparam, state.dpi);
        let idx = state
            .dock_state
            .hit_test(x_dip, state.metrics, state.dock_width_dip);
        state.context_target_idx = idx;
        idx.and_then(|i| state.dock_state.items.get(i).cloned())
    });

    unsafe {
        let menu: HMENU = match CreatePopupMenu() {
            Ok(m) => m,
            Err(_) => return,
        };

        if let Some(item) = hit_info {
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

            let pin_label = if item.is_pinned {
                "从 Dock 取消固定"
            } else {
                "固定到 Dock"
            };
            let pin_w = to_wide(pin_label);
            let _ = AppendMenuW(menu, MF_STRING, IDM_TOGGLE_PIN, PCWSTR(pin_w.as_ptr()));

            if item.is_running {
                let _ = AppendMenuW(menu, MF_STRING, IDM_CLOSE_APP, w!("关闭窗口"));
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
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
                let path = String::from_utf16_lossy(&buf[..len as usize]);
                if Path::new(&path)
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
                {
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
        let _ = AppendMenuW(menu, MF_STRING, IDM_TOGGLE_VISIBLE, PCWSTR(toggle_w.as_ptr()));
        let _ = AppendMenuW(menu, MF_STRING, IDM_RELOAD_CONFIG, w!("重新加载配置 (config.toml)"));
        let _ = AppendMenuW(menu, MF_STRING, IDM_OPEN_CONFIG_DIR, w!("打开配置文件夹"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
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
                if let Some(state) = slot.borrow_mut().as_mut() {
                    let _ = state.renderer.render(&state.dock_state.items);
                }
            });
            LRESULT(0)
        },
        WM_MOUSEMOVE => unsafe {
            let mut need_track = false;
            DOCK_GRAPHICS.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if !state.tracking_mouse {
                        state.tracking_mouse = true;
                        need_track = true;
                    }
                    let x_dip = cursor_x_dip_from_lparam(lparam, state.dpi);
                    state.dock_state.update_hover(
                        Some(x_dip),
                        state.metrics,
                        state.dock_width_dip,
                    );
                    if let Some(idx) =
                        state
                            .dock_state
                            .hit_test(x_dip, state.metrics, state.dock_width_dip)
                    {
                        let pinned_count = state.dock_state.pinned_count();
                        let total_count = state.dock_state.items.len();
                        let cx_dip = state.metrics.slot_center_x_dip(
                            idx,
                            state.dock_width_dip,
                            pinned_count,
                            total_count,
                        );
                        let mut wr = RECT::default();
                        if GetWindowRect(hwnd, &mut wr).is_ok() {
                            let scale = state.dpi as f32 / 96.0;
                            let anchor_x = wr.left + (cx_dip * scale).round() as i32;
                            let anchor_y = wr.top;
                            let name = state.dock_state.items[idx].name.clone();
                            let dpi = state.dpi;
                            if let Some(tip) = state.tooltip.as_mut() {
                                tip.show_at(&name, anchor_x, anchor_y, dpi);
                            }
                        }
                    } else if let Some(tip) = state.tooltip.as_mut() {
                        tip.hide();
                    }
                    ensure_animation_timer(hwnd, state);
                }
            });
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
                    if let Some(tip) = state.tooltip.as_mut() {
                        tip.hide();
                    }
                    state
                        .dock_state
                        .update_hover(None, state.metrics, state.dock_width_dip);
                    ensure_animation_timer(hwnd, state);
                }
            });
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == ANIM_TIMER_ID => unsafe {
            let mut keep_running = false;
            DOCK_GRAPHICS.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    let now = Instant::now();
                    let dt = (now - state.last_frame).as_secs_f32().clamp(0.001, 0.05);
                    state.last_frame = now;
                    keep_running = state.dock_state.step_animations(dt);
                    let _ = state.renderer.render(&state.dock_state.items);
                    if !keep_running {
                        state.animating = false;
                    }
                }
            });
            if !keep_running {
                let _ = KillTimer(Some(hwnd), ANIM_TIMER_ID);
            }
            LRESULT(0)
        },
        WM_LBUTTONUP => unsafe {
            let idx = DOCK_GRAPHICS.with(|slot| {
                slot.borrow().as_ref().and_then(|state| {
                    let x_dip = cursor_x_dip_from_lparam(lparam, state.dpi);
                    state
                        .dock_state
                        .hit_test(x_dip, state.metrics, state.dock_width_dip)
                })
            });
            if let Some(i) = idx {
                launch_or_toggle_item(hwnd, i);
            }
            LRESULT(0)
        },
        WM_APP_REFRESH_APPS => unsafe {
            refresh_layout_and_render(hwnd, true);
            LRESULT(0)
        },
        WM_APP_APPLY_CONFIG => {
            if let Some(cfg) = take_pending_config() {
                DOCK_GRAPHICS.with(|slot| {
                    if let Some(state) = slot.borrow_mut().as_mut() {
                        let metrics = cfg.to_metrics();
                        state.metrics = metrics;
                        state.renderer.set_metrics(metrics);
                        let _ = state
                            .backdrop
                            .set_tint(cfg.tint_alpha, cfg.tint_r, cfg.tint_g, cfg.tint_b);
                        state.config = cfg;
                    }
                });
                unsafe {
                    refresh_layout_and_render(hwnd, false);
                }
            }
            LRESULT(0)
        }
        WM_APP_TRAY => unsafe {
            let event = (lparam.0 as u32) & 0xFFFF;
            if event == WM_LBUTTONUP {
                let visible = IsWindowVisible(hwnd).as_bool();
                let _ = ShowWindow(hwnd, if visible { SW_HIDE } else { SW_SHOWNOACTIVATE });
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
                IDM_TOGGLE_VISIBLE => unsafe {
                    let visible = IsWindowVisible(hwnd).as_bool();
                    let _ = ShowWindow(hwnd, if visible { SW_HIDE } else { SW_SHOWNOACTIVATE });
                    return LRESULT(0);
                },
                IDM_RELOAD_CONFIG => {
                    DOCK_GRAPHICS.with(|slot| {
                        if let Some(state) = slot.borrow_mut().as_mut() {
                            let cfg = AppConfig::load_or_create();
                            let metrics = cfg.to_metrics();
                            state.metrics = metrics;
                            state.renderer.set_metrics(metrics);
                            let _ = state.backdrop.set_tint(cfg.tint_alpha, cfg.tint_r, cfg.tint_g, cfg.tint_b);
                            state.dock_state.pinned_paths = cfg.pinned_paths.clone();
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
                        let hwnds = DOCK_GRAPHICS.with(|slot| {
                            slot.borrow()
                                .as_ref()
                                .and_then(|s| s.dock_state.items.get(idx))
                                .map(|item| item.hwnds.clone())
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
        WM_DPICHANGED | WM_DISPLAYCHANGE => unsafe {
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            refresh_layout_and_render(hwnd, false);
            LRESULT(0)
        },
        WM_DESTROY => unsafe {
            let _ = KillTimer(Some(hwnd), ANIM_TIMER_ID);
            PostQuitMessage(0);
            LRESULT(0)
        },
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
