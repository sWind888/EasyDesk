use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject, HBITMAP};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_SETVERSION, NOTIFYICONDATAW,
    NOTIFYICON_VERSION, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow, HICON,
    ICONINFO, IDI_APPLICATION, LoadIconW, PostMessageW, RegisterClassExW, RegisterWindowMessageW,
    WM_APP, WNDCLASSEXW, WS_OVERLAPPED,
};
use windows::core::{PCWSTR, w};

pub const WM_APP_TRAY: u32 = WM_APP + 2;
const TRAY_ICON_ID: u32 = 1;
const TRAY_CLASS: PCWSTR = w!("EasyDesk.TrayWindow");

static mut FORWARD_DOCK_HWND: isize = 0;
static mut TASKBAR_CREATED_MSG: u32 = 0;
static mut TRAY_ICON_HANDLE: isize = 0;

pub struct TrayIcon {
    tray_hwnd: HWND,
    hicon: Option<HICON>,
    owns_icon: bool,
    added: bool,
}

impl TrayIcon {
    pub fn create(dock_hwnd: HWND) -> Self {
        let tray_hwnd = unsafe { create_tray_message_window(dock_hwnd) }.unwrap_or(dock_hwnd);

        let (hicon, owns_icon) = unsafe {
            if let Ok(inst) = GetModuleHandleW(None)
                && let Ok(embedded) = LoadIconW(Some(inst.into()), PCWSTR(1 as *const u16))
            {
                (Some(embedded), false)
            } else {
                match create_easydesk_tray_icon() {
                    Some(icon) => (Some(icon), true),
                    None => (LoadIconW(None, IDI_APPLICATION).ok(), false),
                }
            }
        };

        unsafe {
            TASKBAR_CREATED_MSG = RegisterWindowMessageW(w!("TaskbarCreated"));
            TRAY_ICON_HANDLE = hicon.map(|h| h.0 as isize).unwrap_or(0);
        }
        let mut tray = Self {
            tray_hwnd,
            hicon,
            owns_icon,
            added: false,
        };
        tray.add_to_tray();
        tray
    }

    pub fn add_to_tray(&mut self) {
        self.added = register_tray_icon(self.tray_hwnd, self.hicon.unwrap_or_default());
    }
}

fn register_tray_icon(tray_hwnd: HWND, hicon: HICON) -> bool {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: tray_hwnd,
        uID: TRAY_ICON_ID,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_APP_TRAY,
        hIcon: hicon,
        ..Default::default()
    };

    let tip = "EasyDesk Dock";
    for (dst, ch) in nid.szTip.iter_mut().zip(tip.encode_utf16()) {
        *dst = ch;
    }

    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        let mut added = Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
        if !added {
            nid.cbSize = 952;
            added = Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
        }
        if added {
            let ver = NOTIFYICONDATAW {
                cbSize: nid.cbSize,
                hWnd: tray_hwnd,
                uID: TRAY_ICON_ID,
                Anonymous: windows::Win32::UI::Shell::NOTIFYICONDATAW_0 {
                    uVersion: NOTIFYICON_VERSION,
                },
                ..Default::default()
            };
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &ver);
        }
        added
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        if self.added {
            let nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.tray_hwnd,
                uID: TRAY_ICON_ID,
                ..Default::default()
            };
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
        }
        if !self.tray_hwnd.is_invalid() {
            unsafe {
                FORWARD_DOCK_HWND = 0;
                let _ = DestroyWindow(self.tray_hwnd);
            }
        }
        if self.owns_icon
            && let Some(icon) = self.hicon.take()
        {
            unsafe {
                let _ = DestroyIcon(icon);
            }
        }
    }
}

unsafe fn create_tray_message_window(dock_hwnd: HWND) -> Option<HWND> {
    unsafe {
        FORWARD_DOCK_HWND = dock_hwnd.0 as isize;
        let instance = GetModuleHandleW(None).ok()?;
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(tray_wnd_proc),
            hInstance: instance.into(),
            lpszClassName: TRAY_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);
        CreateWindowExW(
            Default::default(),
            TRAY_CLASS,
            w!("EasyDesk.TrayMessageWindow"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .ok()
    }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_APP_TRAY {
        unsafe {
            let dock = FORWARD_DOCK_HWND;
            if dock != 0 {
                let _ = PostMessageW(Some(HWND(dock as *mut _)), WM_APP_TRAY, wparam, lparam);
            }
        }
        return LRESULT(0);
    }
    unsafe {
        if TASKBAR_CREATED_MSG != 0 && msg == TASKBAR_CREATED_MSG && TRAY_ICON_HANDLE != 0 {
            let _ = register_tray_icon(hwnd, HICON(TRAY_ICON_HANDLE as *mut _));
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

/// 绘制一个高对比度的 32x32 蓝白圆角方形托盘图标，避免在深色/浅色任务栏上看不清。
fn create_easydesk_tray_icon() -> Option<HICON> {
    const SIZE: i32 = 32;
    let mut bgra = vec![0u8; (SIZE * SIZE * 4) as usize];

    for y in 0..SIZE {
        for x in 0..SIZE {
            let idx = ((y * SIZE + x) * 4) as usize;
            let cx = (x as f32 - 15.5).abs() - 6.5;
            let cy = (y as f32 - 15.5).abs() - 6.5;
            let dx = cx.max(0.0);
            let dy = cy.max(0.0);
            let dist = (dx * dx + dy * dy).sqrt() + cx.max(cy).min(0.0) - 7.0;

            if dist <= 0.5 {
                let alpha = ((0.5 - dist).clamp(0.0, 1.0) * 255.0) as u8;
                let in_dock_bar = (20..=23).contains(&y) && (7..=24).contains(&x);
                if in_dock_bar {
                    bgra[idx] = 255;
                    bgra[idx + 1] = 255;
                    bgra[idx + 2] = 255;
                    bgra[idx + 3] = alpha;
                } else {
                    let t = y as f32 / SIZE as f32;
                    bgra[idx] = (245.0 - t * 25.0) as u8;
                    bgra[idx + 1] = (145.0 - t * 35.0) as u8;
                    bgra[idx + 2] = (35.0 - t * 10.0) as u8;
                    bgra[idx + 3] = alpha;
                }
            }
        }
    }

    let mask_bytes = vec![0u8; ((SIZE / 8) * SIZE) as usize];

    unsafe {
        let color_bmp: HBITMAP = CreateBitmap(
            SIZE,
            SIZE,
            1,
            32,
            Some(bgra.as_ptr() as *const _),
        );
        if color_bmp.is_invalid() {
            return None;
        }
        let mask_bmp: HBITMAP = CreateBitmap(
            SIZE,
            SIZE,
            1,
            1,
            Some(mask_bytes.as_ptr() as *const _),
        );
        if mask_bmp.is_invalid() {
            let _ = DeleteObject(color_bmp.into());
            return None;
        }

        let info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let icon = CreateIconIndirect(&info).ok();
        let _ = DeleteObject(color_bmp.into());
        let _ = DeleteObject(mask_bmp.into());
        icon
    }
}
