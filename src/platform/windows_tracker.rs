use std::collections::HashMap;
use std::ffi::c_void;
use std::path::Path;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE, EVENT_OBJECT_SHOW,
    EVENT_SYSTEM_FOREGROUND, EnumWindows, GWL_EXSTYLE, GetClassNameW, GetForegroundWindow,
    GetWindowLongW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
    IsWindowVisible, PostMessageW, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP,
    WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, PWSTR};

pub const WM_APP_REFRESH_APPS: u32 = WM_APP + 1;

#[derive(Debug, Clone)]
pub struct RunningApp {
    pub exe_key: String,
    pub exe_path: String,
    pub display_name: String,
    pub hwnds: Vec<isize>,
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
        if let Some(existing) = ctx.apps.get_mut(&exe_key) {
            existing.hwnds.push(hwnd_val);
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
                    hwnds: vec![hwnd_val],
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

fn friendly_name_from_exe(exe_path: &str, hwnd: HWND) -> String {
    let stem = Path::new(exe_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if !stem.is_empty() {
        return stem.to_string();
    }
    unsafe { get_window_title(hwnd) }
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
