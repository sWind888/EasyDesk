use std::cell::RefCell;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CreateFontW, DEFAULT_CHARSET, DeleteObject, FONT_CLIP_PRECISION,
    FONT_OUTPUT_PRECISION, HFONT, InvalidateRect,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::EM_SETCUEBANNER;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::Shell::{
    IEnumIDList, ILCombine, ILFree, IShellFolder, SHBindToObject, SHCONTF_NONFOLDERS,
    SHGetNameFromIDList, SHParseDisplayName, SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_NORMALDISPLAY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CreateWindowExW, DefWindowProcW, DestroyWindow, EN_CHANGE,
    ES_AUTOHSCROLL, GetWindowRect, GetWindowTextLengthW, GetWindowTextW, IDC_ARROW, LB_ADDSTRING,
    LB_GETCURSEL, LB_RESETCONTENT, LBN_DBLCLK, LBS_NOTIFY, LoadCursorW, RegisterClassExW,
    SW_SHOW, SendMessageW, ShowWindow, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_SETFONT, WNDCLASSEXW,
    WS_BORDER, WS_CAPTION, WS_CHILD, WS_EX_TOOLWINDOW, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP,
    WS_VISIBLE, WS_VSCROLL,
};
use windows::core::{PCWSTR, w};

const PICKER_CLASS: PCWSTR = w!("EasyDeskAppPicker");
const IDC_SEARCH_EDIT: usize = 101;
const IDC_APP_LIST: usize = 102;
const IDC_BTN_ADD: usize = 103;
const IDC_BTN_CANCEL: usize = 104;

#[derive(Clone)]
struct InstalledAppEntry {
    name: String,
    launch_path: String,
}

struct PickerState {
    hwnd: HWND,
    edit_hwnd: HWND,
    list_hwnd: HWND,
    font: HFONT,
    all_apps: Vec<InstalledAppEntry>,
    filtered_indices: Vec<usize>,
    on_pick: Box<dyn FnMut(String)>,
}

thread_local! {
    static PICKER_STATE: RefCell<Option<PickerState>> = const { RefCell::new(None) };
    static CLASS_REGISTERED: RefCell<bool> = const { RefCell::new(false) };
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

/// 从 `shell:AppsFolder` 枚举所有已安装应用（包含微软商店 UWP/MSIX 与开始菜单桌面应用）。
fn enumerate_installed_apps() -> Vec<InstalledAppEntry> {
    let mut apps = Vec::new();
    let mut seen = HashSet::new();

    unsafe {
        let mut apps_pidl = std::ptr::null_mut();
        if SHParseDisplayName(w!("shell:AppsFolder"), None, &mut apps_pidl, 0, None).is_err()
            || apps_pidl.is_null()
        {
            return apps;
        }

        let folder: Result<IShellFolder, _> = SHBindToObject(None, apps_pidl, None);
        if let Ok(folder) = folder {
            let mut enum_id: Option<IEnumIDList> = None;
            if folder
                .EnumObjects(HWND::default(), SHCONTF_NONFOLDERS.0 as u32, &mut enum_id)
                .is_ok()
                && let Some(enum_id) = enum_id
            {
                let mut child_pidl = std::ptr::null_mut();
                let mut fetched = 0u32;
                while enum_id
                    .Next(std::slice::from_mut(&mut child_pidl), Some(&mut fetched))
                    .is_ok()
                    && fetched == 1
                {
                    if !child_pidl.is_null() {
                        let full_pidl = ILCombine(Some(apps_pidl), Some(child_pidl));
                        if !full_pidl.is_null() {
                            let name = SHGetNameFromIDList(full_pidl, SIGDN_NORMALDISPLAY)
                                .ok()
                                .and_then(|p| {
                                    let s = p.to_string().ok();
                                    CoTaskMemFree(Some(p.0 as *const _));
                                    s
                                })
                                .unwrap_or_default();

                            let raw_parse =
                                SHGetNameFromIDList(full_pidl, SIGDN_DESKTOPABSOLUTEPARSING)
                                    .ok()
                                    .and_then(|p| {
                                        let s = p.to_string().ok();
                                        CoTaskMemFree(Some(p.0 as *const _));
                                        s
                                    })
                                    .unwrap_or_default();

                            if !name.is_empty() && !raw_parse.is_empty() {
                                let launch_path = if raw_parse.starts_with("::")
                                    || raw_parse.starts_with("shell:")
                                    || raw_parse.contains(":\\")
                                    || raw_parse.starts_with("\\\\")
                                {
                                    raw_parse
                                } else {
                                    format!("shell:AppsFolder\\{raw_parse}")
                                };
                                let dedup_key =
                                    format!("{}|{}", name.to_lowercase(), launch_path.to_lowercase());
                                if seen.insert(dedup_key) {
                                    apps.push(InstalledAppEntry { name, launch_path });
                                }
                            }
                            ILFree(Some(full_pidl));
                        }
                        ILFree(Some(child_pidl));
                        child_pidl = std::ptr::null_mut();
                    }
                    fetched = 0;
                }
            }
        }
        ILFree(Some(apps_pidl));
    }

    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    apps
}

pub fn open_app_picker(owner: HWND, on_pick: Box<dyn FnMut(String)>) {
    let existing = PICKER_STATE.with(|s| s.borrow().as_ref().map(|p| p.hwnd));
    if let Some(hwnd) = existing {
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetFocus(Some(hwnd));
        }
        return;
    }

    unsafe {
        let instance = match GetModuleHandleW(None) {
            Ok(h) => h,
            Err(_) => return,
        };

        CLASS_REGISTERED.with(|reg| {
            if !*reg.borrow() {
                let wc = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(picker_wnd_proc),
                    hInstance: instance.into(),
                    hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                    hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH(6 as *mut _), // COLOR_BTNFACE + 1
                    lpszClassName: PICKER_CLASS,
                    ..Default::default()
                };
                if RegisterClassExW(&wc) != 0 {
                    *reg.borrow_mut() = true;
                }
            }
        });

        let dpi = GetDpiForWindow(owner);
        let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        let win_w = (400.0 * scale).round() as i32;
        let win_h = (480.0 * scale).round() as i32;

        let mut owner_rect = RECT::default();
        let _ = GetWindowRect(owner, &mut owner_rect);
        let x = owner_rect.left + ((owner_rect.right - owner_rect.left) - win_w) / 2;
        let y = owner_rect.top + ((owner_rect.bottom - owner_rect.top) - win_h) / 2;

        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            PICKER_CLASS,
            w!("添加已安装应用（商店 / 开始菜单）"),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
            x,
            y,
            win_w,
            win_h,
            Some(owner),
            None,
            Some(instance.into()),
            None,
        ) else {
            return;
        };

        let pad = (14.0 * scale).round() as i32;
        let client_w = win_w - (16.0 * scale).round() as i32;
        let client_h = win_h - (39.0 * scale).round() as i32;
        let inner_w = client_w - pad * 2;
        let edit_h = (28.0 * scale).round() as i32;
        let btn_h = (30.0 * scale).round() as i32;
        let btn_w = (96.0 * scale).round() as i32;
        let list_y = pad + edit_h + (10.0 * scale).round() as i32;
        let list_h = client_h - list_y - pad - btn_h - (10.0 * scale).round() as i32;
        let btn_y = client_h - pad - btn_h;

        let edit_hwnd = CreateWindowExW(
            Default::default(),
            w!("EDIT"),
            w!(""),
            WS_CHILD | WS_VISIBLE | WS_BORDER | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            pad,
            pad,
            inner_w,
            edit_h,
            Some(hwnd),
            Some(windows::Win32::UI::WindowsAndMessaging::HMENU(IDC_SEARCH_EDIT as *mut _)),
            Some(instance.into()),
            None,
        )
        .unwrap_or_default();

        let cue = to_wide("输入应用名称筛选，如 ChatGPT...");
        let _ = SendMessageW(
            edit_hwnd,
            EM_SETCUEBANNER,
            Some(WPARAM(1)),
            Some(LPARAM(cue.as_ptr() as isize)),
        );

        let list_hwnd = CreateWindowExW(
            Default::default(),
            w!("LISTBOX"),
            w!(""),
            WS_CHILD
                | WS_VISIBLE
                | WS_BORDER
                | WS_VSCROLL
                | WS_TABSTOP
                | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(LBS_NOTIFY as u32),
            pad,
            list_y,
            inner_w,
            list_h,
            Some(hwnd),
            Some(windows::Win32::UI::WindowsAndMessaging::HMENU(IDC_APP_LIST as *mut _)),
            Some(instance.into()),
            None,
        )
        .unwrap_or_default();

        let btn_add = CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("添加到 Dock"),
            WS_CHILD
                | WS_VISIBLE
                | WS_TABSTOP
                | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
            pad + inner_w - btn_w * 2 - (10.0 * scale).round() as i32,
            btn_y,
            btn_w,
            btn_h,
            Some(hwnd),
            Some(windows::Win32::UI::WindowsAndMessaging::HMENU(IDC_BTN_ADD as *mut _)),
            Some(instance.into()),
            None,
        )
        .unwrap_or_default();

        let btn_cancel = CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("取消"),
            WS_CHILD
                | WS_VISIBLE
                | WS_TABSTOP
                | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_PUSHBUTTON as u32),
            pad + inner_w - btn_w,
            btn_y,
            btn_w,
            btn_h,
            Some(hwnd),
            Some(windows::Win32::UI::WindowsAndMessaging::HMENU(IDC_BTN_CANCEL as *mut _)),
            Some(instance.into()),
            None,
        )
        .unwrap_or_default();

        let font = CreateFontW(
            -(14.0 * scale).round() as i32,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            FONT_OUTPUT_PRECISION(0),
            FONT_CLIP_PRECISION(0),
            CLEARTYPE_QUALITY,
            0,
            w!("Microsoft YaHei UI"),
        );

        for child in [edit_hwnd, list_hwnd, btn_add, btn_cancel] {
            if !child.0.is_null() && !font.0.is_null() {
                let _ = SendMessageW(
                    child,
                    WM_SETFONT,
                    Some(WPARAM(font.0 as usize)),
                    Some(LPARAM(1)),
                );
            }
        }

        let all_apps = enumerate_installed_apps();
        let filtered_indices: Vec<usize> = (0..all_apps.len()).collect();
        let mut state = PickerState {
            hwnd,
            edit_hwnd,
            list_hwnd,
            font,
            all_apps,
            filtered_indices,
            on_pick,
        };
        populate_listbox(&mut state, "");

        PICKER_STATE.with(|slot| {
            *slot.borrow_mut() = Some(state);
        });

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetFocus(Some(edit_hwnd));
        let _ = InvalidateRect(Some(hwnd), None, true);
    }
}

unsafe fn populate_listbox(state: &mut PickerState, filter: &str) {
    let query = filter.trim().to_lowercase();
    state.filtered_indices.clear();
    unsafe {
        let _ = SendMessageW(state.list_hwnd, LB_RESETCONTENT, None, None);
        for (i, app) in state.all_apps.iter().enumerate() {
            if query.is_empty() || app.name.to_lowercase().contains(&query) {
                state.filtered_indices.push(i);
                let wname = to_wide(&app.name);
                let _ = SendMessageW(
                    state.list_hwnd,
                    LB_ADDSTRING,
                    None,
                    Some(LPARAM(wname.as_ptr() as isize)),
                );
            }
        }
    }
}

unsafe fn read_edit_text(edit_hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(edit_hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let copied = GetWindowTextW(edit_hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..copied as usize])
    }
}

unsafe fn pick_selected_and_close() {
    let hwnd_to_close = PICKER_STATE.with(|slot| {
        if let Some(state) = slot.borrow_mut().as_mut() {
            let sel = unsafe { SendMessageW(state.list_hwnd, LB_GETCURSEL, None, None).0 };
            if sel >= 0 {
                let idx = sel as usize;
                if let Some(&app_idx) = state.filtered_indices.get(idx)
                    && let Some(app) = state.all_apps.get(app_idx)
                {
                    (state.on_pick)(app.launch_path.clone());
                    return Some(state.hwnd);
                }
            }
        }
        None
    });

    if let Some(hwnd) = hwnd_to_close {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

unsafe extern "system" fn picker_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            let code = (wparam.0 >> 16) & 0xFFFF;
            match id {
                IDC_SEARCH_EDIT if code == EN_CHANGE as usize => {
                    PICKER_STATE.with(|slot| {
                        if let Some(state) = slot.borrow_mut().as_mut() {
                            let filter = unsafe { read_edit_text(state.edit_hwnd) };
                            unsafe { populate_listbox(state, &filter) };
                        }
                    });
                    return LRESULT(0);
                }
                IDC_APP_LIST if code == LBN_DBLCLK as usize => {
                    unsafe { pick_selected_and_close() };
                    return LRESULT(0);
                }
                IDC_BTN_ADD => {
                    unsafe { pick_selected_and_close() };
                    return LRESULT(0);
                }
                IDC_BTN_CANCEL => {
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                    return LRESULT(0);
                }
                _ => {}
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_CLOSE => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            PICKER_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().take()
                    && !state.font.0.is_null()
                {
                    unsafe {
                        let _ = DeleteObject(state.font.into());
                    }
                }
            });
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
