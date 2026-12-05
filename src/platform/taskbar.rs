use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::UI::Shell::{
    ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetWindowRect, IsWindowVisible,
};
use windows::core::w;

use crate::config::TaskbarMode;

/// 调用 Windows 原生 AppBar 接口切换任务栏「默认 / 自动隐藏」状态，
/// 退出或切回默认时自动恢复原状态。
pub struct TaskbarController {
    modified: bool,
    saved_appbar_state: Option<usize>,
}

impl TaskbarController {
    pub fn new() -> Self {
        Self {
            modified: false,
            saved_appbar_state: None,
        }
    }

    pub fn apply(&mut self, mode: TaskbarMode) {
        let Ok(primary) = (unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }) else {
            return;
        };
        if primary.is_invalid() {
            return;
        }

        match mode {
            TaskbarMode::AutoHide => unsafe {
                let mut abd = APPBARDATA {
                    cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                    hWnd: primary,
                    ..Default::default()
                };
                let cur = SHAppBarMessage(ABM_GETSTATE, &mut abd);
                if self.saved_appbar_state.is_none() {
                    self.saved_appbar_state = Some(cur);
                }
                // 保留原有标志位（如 ABS_ALWAYSONTOP），只置位 ABS_AUTOHIDE
                abd.lParam = LPARAM((cur | (ABS_AUTOHIDE as usize)) as isize);
                let _ = SHAppBarMessage(ABM_SETSTATE, &mut abd);
                self.modified = true;
            },
            TaskbarMode::Normal | TaskbarMode::Other => {
                unsafe {
                    let mut abd = APPBARDATA {
                        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                        hWnd: primary,
                        ..Default::default()
                    };
                    let cur = SHAppBarMessage(ABM_GETSTATE, &mut abd);
                    if (cur & (ABS_AUTOHIDE as usize)) != 0 {
                        abd.lParam = LPARAM((cur & !(ABS_AUTOHIDE as usize)) as isize);
                        let _ = SHAppBarMessage(ABM_SETSTATE, &mut abd);
                    }
                }
                self.saved_appbar_state = None;
                self.modified = false;
            }
        }
    }
}

impl Drop for TaskbarController {
    fn drop(&mut self) {
        if self.modified {
            self.apply(TaskbarMode::Normal);
        }
    }
}

pub fn is_tray_overflow_open_on(monitor_rect: RECT) -> bool {
    for class in [
        w!("TopLevelWindowForOverflowXamlIsland"),
        w!("NotifyIconOverflowWindow"),
    ] {
        let mut previous = None;
        while let Ok(hwnd) = unsafe { FindWindowExW(None, previous, class, None) } {
            previous = Some(hwnd);
            let mut rect = RECT::default();
            if unsafe { IsWindowVisible(hwnd).as_bool() && GetWindowRect(hwnd, &mut rect).is_ok() }
                && rect.left.max(monitor_rect.left) < rect.right.min(monitor_rect.right)
                && rect.top.max(monitor_rect.top) < rect.bottom.min(monitor_rect.bottom)
            {
                return true;
            }
        }
    }
    false
}

/// 检测原生任务栏当前向上侵入 Dock 参考底边（`work_rect.bottom`）的像素高度（未侵入或收起时返回 0）。
pub fn taskbar_bottom_intrusion_px(work_bottom: i32) -> i32 {
    let Ok(primary) = (unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }) else {
        return 0;
    };
    if primary.is_invalid() {
        return 0;
    }
    unsafe {
        if !IsWindowVisible(primary).as_bool() {
            return 0;
        }
        let mut rect = RECT::default();
        if GetWindowRect(primary, &mut rect).is_err() {
            return 0;
        }
        let bar_height = rect.bottom - rect.top;
        // 仅处理停靠在屏幕底部的任务栏；收起时在底部仅露 1~3px，超过 10px 说明当前处于展开状态
        if bar_height <= 10 || bar_height >= 200 || rect.bottom < work_bottom - 10 {
            return 0;
        }
        let intrusion = work_bottom - rect.top;
        if intrusion > 10 && intrusion < 200 {
            intrusion
        } else {
            0
        }
    }
}

/// 强制将 Windows 任务栏恢复为非自动隐藏的默认状态（--restore 参数）。
pub fn force_restore_taskbar() {
    if let Ok(primary) = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }
        && !primary.is_invalid()
    {
        unsafe {
            let mut abd = APPBARDATA {
                cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                hWnd: primary,
                ..Default::default()
            };
            let cur = SHAppBarMessage(ABM_GETSTATE, &mut abd);
            abd.lParam = LPARAM((cur & !(ABS_AUTOHIDE as usize)) as isize);
            let _ = SHAppBarMessage(ABM_SETSTATE, &mut abd);
        }
    }
}
