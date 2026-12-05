use std::collections::HashMap;
use std::ffi::c_void;
use std::path::Path;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE, EVENT_OBJECT_SHOW,
    EVENT_SYSTEM_FOREGROUND, EnumWindows, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetClassNameW,
    GetForegroundWindow, GetWindow, GetWindowLongW, GetWindowRect, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed, PostMessageW,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP, WS_CAPTION, WS_EX_APPWINDOW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};
use windows::core::{BOOL, PWSTR};

pub const WM_APP_REFRESH_APPS: u32 = WM_APP + 1;

#[derive(Debug, Clone)]
pub struct RunningApp {
    pub exe_key: String,
    pub exe_path: String,
    pub display_name: String,
    pub windows: Vec<(isize, String)>,
    pub is_active: bool,
}

struct EnumContext {
    self_hwnd: isize,
    foreground_hwnd: isize,
    apps: HashMap<String, RunningApp>,
    order: Vec<String>,
}

/// 枚举当前桌面所有可见的顶层应用窗口，并按可执行文件路径分组。
pub fn enumerate_running_apps(self_hwnd: HWND) -> Vec<RunningApp> {
    let fg = unsafe { GetForegroundWindow() };
    let mut ctx = EnumContext {
        self_hwnd: self_hwnd.0 as isize,
        foreground_hwnd: fg.0 as isize,
        apps: HashMap::new(),
        order: Vec::new(),
    };

    unsafe {
        let _ = EnumWindows(
            Some(enum_window_proc),
            LPARAM(&mut ctx as *mut EnumContext as isize),
        );
    }

    ctx.order
        .into_iter()
        .filter_map(|k| ctx.apps.remove(&k))
        .collect()
}

unsafe extern "system" fn enum_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = unsafe { &mut *(lparam.0 as *mut EnumContext) };
    let hwnd_val = hwnd.0 as isize;

    if hwnd_val == ctx.self_hwnd {
        return BOOL(1);
    }

    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return BOOL(1);
        }

        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 && (ex_style & WS_EX_APPWINDOW.0) == 0 {
            return BOOL(1);
        }

        // 过滤 UWP 挂起/其他虚拟桌面的隐藏窗口
        let mut cloaked: u32 = 0;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut _ as *mut c_void,
            std::mem::size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
        {
            return BOOL(1);
        }

        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_err()
            || rect.right <= rect.left
            || rect.bottom <= rect.top
        {
            return BOOL(1);
        }

        let title_len = GetWindowTextLengthW(hwnd);
        if title_len <= 0 {
            return BOOL(1);
        }

        let class_name = get_window_class(hwnd);
        if matches!(
            class_name.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Windows.UI.Core.CoreWindow"
        ) {
            return BOOL(1);
        }

        let Some(exe_path) = get_window_exe_path(hwnd) else {
            return BOOL(1);
        };

        let exe_key = exe_path.to_lowercase();
        let file_name = Path::new(&exe_path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_lowercase();

        // 过滤系统宿主/内部界面进程
        if matches!(
            file_name.as_str(),
            "shellexperiencehost.exe"
                | "startmenuexperiencehost.exe"
                | "searchhost.exe"
                | "textinputhost.exe"
                | "lockapp.exe"
                | "applicationframehost.exe"
        ) {
            return BOOL(1);
        }

        // explorer.exe 只保留真正的文件资源管理器窗口
        if file_name == "explorer.exe"
            && class_name != "CabinetWClass"
            && class_name != "ExploreWClass"
        {
            return BOOL(1);
        }

        let is_active = hwnd_val == ctx.foreground_hwnd;
        let win_title = get_window_title(hwnd);
        if let Some(existing) = ctx.apps.get_mut(&exe_key) {
            existing.windows.push((hwnd_val, win_title));
            existing.is_active |= is_active;
        } else {
            let display_name = friendly_name_from_exe(&exe_path, hwnd);
            ctx.order.push(exe_key.clone());
            ctx.apps.insert(
                exe_key.clone(),
                RunningApp {
                    exe_key,
                    exe_path,
                    display_name,
                    windows: vec![(hwnd_val, win_title)],
                    is_active,
                },
            );
        }
    }

    BOOL(1)
}

unsafe fn get_window_class(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buf[..len as usize])
    }
}

unsafe fn get_window_title(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let len = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if len <= 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buf[..len as usize])
    }
}

unsafe fn get_window_exe_path(hwnd: HWND) -> Option<String> {
    let mut pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == 0 {
        return None;
    }

    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(handle);

        if ok && size > 0 {
            Some(String::from_utf16_lossy(&buf[..size as usize]))
        } else {
            None
        }
    }
}

fn friendly_name_from_exe(exe_path: &str, _hwnd: HWND) -> String {
    crate::platform::app_info::get_friendly_app_name(exe_path)
}

#[derive(Debug, Clone, Copy, Default)]
pub struct OcclusionState {
    pub is_fullscreen: bool,
}

/// 检测当前前台窗口是否处于全屏状态。
pub fn inspect_foreground_occlusion(dock_hwnd: HWND, _dock_rest_rect: RECT) -> OcclusionState {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_invalid()
            || fg == dock_hwnd
            || !IsWindowVisible(fg).as_bool()
            || IsIconic(fg).as_bool()
        {
            return OcclusionState::default();
        }

        let class_name = get_window_class(fg);
        if matches!(
            class_name.as_str(),
            "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "TaskListThumbnailWnd"
                | "XamlExplorerHostWindow"
                | "TopLevelWindowForOverflowXamlIsland"
                | "NotifyIconOverflowWindow"
                | "Xaml_WindowedPopupClass"
                | "Windows.UI.Core.CoreWindow"
                | "Progman"
                | "WorkerW"
                | "EasyDesk.DockWindow"
                | "EasyDesk.SettingsWindow"
                | "EasyDeskAppDrawer"
                | "EasyDeskAppPicker"
        ) {
            return OcclusionState::default();
        }
        // 其余来自 explorer.exe 的非文件资源管理器窗口（如任务栏多窗口缩略图 XAML 宿主）绝不误判为全屏应用
        if class_name != "CabinetWClass"
            && class_name != "ExploreWClass"
            && get_window_exe_path(fg).is_some_and(|p| {
                Path::new(&p)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case("explorer.exe"))
            })
        {
            return OcclusionState::default();
        }

        let mut fg_rect = RECT::default();
        if GetWindowRect(fg, &mut fg_rect).is_err() {
            return OcclusionState::default();
        }

        let monitor = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let style = GetWindowLongW(fg, GWL_STYLE) as u32;
        let is_maximized = IsZoomed(fg).as_bool();
        let has_caption = (style & WS_CAPTION.0) == WS_CAPTION.0;
        let is_fullscreen = if !is_maximized && !has_caption && GetMonitorInfoW(monitor, &mut mi).as_bool() {
            let mr = mi.rcMonitor;
            fg_rect.left <= mr.left
                && fg_rect.top <= mr.top
                && fg_rect.right >= mr.right
                && fg_rect.bottom >= mr.bottom
        } else {
            false
        };

        OcclusionState { is_fullscreen }
    }
}

struct VisibleAppCheck {
    self_hwnd: isize,
    found: bool,
}

/// 检测桌面上是否存在任意未最小化的可见普通应用窗口（用于在纯桌面无窗口时自动显示 Dock）。
pub fn has_any_visible_app_window(dock_hwnd: HWND) -> bool {
    let mut ctx = VisibleAppCheck {
        self_hwnd: dock_hwnd.0 as isize,
        found: false,
    };
    unsafe {
        let _ = EnumWindows(
            Some(check_visible_app_proc),
            LPARAM(&mut ctx as *mut VisibleAppCheck as isize),
        );
    }
    ctx.found
}

unsafe extern "system" fn check_visible_app_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = unsafe { &mut *(lparam.0 as *mut VisibleAppCheck) };
    if hwnd.0 as isize == ctx.self_hwnd {
        return BOOL(1);
    }
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return BOOL(1);
        }
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (ex_style & (WS_EX_NOACTIVATE.0 | WS_EX_TRANSPARENT.0)) != 0 {
            return BOOL(1);
        }
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 && (ex_style & WS_EX_APPWINDOW.0) == 0 {
            return BOOL(1);
        }
        if (ex_style & WS_EX_APPWINDOW.0) == 0
            && GetWindow(hwnd, GW_OWNER).is_ok_and(|owner| !owner.is_invalid())
        {
            return BOOL(1);
        }
        let mut cloaked: u32 = 0;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut _ as *mut c_void,
            std::mem::size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
        {
            return BOOL(1);
        }
        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_err()
            || (rect.right - rect.left) < 80
            || (rect.bottom - rect.top) < 80
            || rect.right <= 0
            || rect.bottom <= 0
        {
            return BOOL(1);
        }
        if GetWindowTextLengthW(hwnd) <= 0 {
            return BOOL(1);
        }
        let class_name = get_window_class(hwnd);
        if class_name == "Progman"
            || (class_name == "WorkerW" && hwnd == GetForegroundWindow())
        {
            // EnumWindows 按 Z-order 从顶到底遍历：若先遇到桌面窗口（如 Win+D 显示桌面），说明其下方窗口均被桌面遮挡
            return BOOL(0);
        }
        if matches!(
            class_name.as_str(),
            "WorkerW"
                | "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "Windows.UI.Core.CoreWindow"
                | "XamlExplorerHostWindow"
                | "Xaml_WindowedPopupClass"
                | "EasyDesk.DockWindow"
                | "EasyDesk.SettingsWindow"
                | "EasyDeskAppDrawer"
                | "EasyDeskAppPicker"
        ) {
            return BOOL(1);
        }
        if let Some(exe) = get_window_exe_path(hwnd) {
            let file_name = Path::new(&exe)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_lowercase();
            if matches!(
                file_name.as_str(),
                "shellexperiencehost.exe"
                    | "startmenuexperiencehost.exe"
                    | "searchhost.exe"
                    | "textinputhost.exe"
                    | "lockapp.exe"
                    | "applicationframehost.exe"
            ) {
                return BOOL(1);
            }
            if file_name == "explorer.exe"
                && class_name != "CabinetWClass"
                && class_name != "ExploreWClass"
            {
                return BOOL(1);
            }
        }
        ctx.found = true;
        BOOL(0)
    }
}

/// 全局 WinEvent 监听，应用启动、关闭、前台切换时主动通知 Dock 窗口刷新。
pub struct WinEventWatcher {
    hooks: Vec<HWINEVENTHOOK>,
}

static mut TARGET_NOTIFY_HWND: isize = 0;

impl WinEventWatcher {
    pub fn start(notify_hwnd: HWND) -> Self {
        unsafe {
            TARGET_NOTIFY_HWND = notify_hwnd.0 as isize;
            let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
            let mut hooks = Vec::new();

            let h1 = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(win_event_proc),
                0,
                0,
                flags,
            );
            if !h1.is_invalid() {
                hooks.push(h1);
            }

            let h2 = SetWinEventHook(
                EVENT_OBJECT_CREATE,
                EVENT_OBJECT_HIDE,
                None,
                Some(win_event_proc),
                0,
                0,
                flags,
            );
            if !h2.is_invalid() {
                hooks.push(h2);
            }

            Self { hooks }
        }
    }
}

impl Drop for WinEventWatcher {
    fn drop(&mut self) {
        unsafe {
            TARGET_NOTIFY_HWND = 0;
            for hook in self.hooks.drain(..) {
                let _ = UnhookWinEvent(hook);
            }
        }
    }
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    _id_child: i32,
    _event_thread: u32,
    _ms_time: u32,
) {
    // 只关心顶层窗口对象（OBJID_WINDOW == 0）
    if id_object != 0 || hwnd.is_invalid() {
        return;
    }
    if !matches!(
        event,
        EVENT_SYSTEM_FOREGROUND
            | EVENT_OBJECT_CREATE
            | EVENT_OBJECT_DESTROY
            | EVENT_OBJECT_SHOW
            | EVENT_OBJECT_HIDE
    ) {
        return;
    }

    unsafe {
        let target = TARGET_NOTIFY_HWND;
        if target != 0 {
            let _ = PostMessageW(
                Some(HWND(target as *mut _)),
                WM_APP_REFRESH_APPS,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}
