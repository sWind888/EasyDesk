use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    COLOR_WINDOW, CreateFontW, DEFAULT_GUI_FONT, DeleteObject, FONT_CHARSET, FONT_CLIP_PRECISION,
    FONT_OUTPUT_PRECISION, FONT_QUALITY, FW_NORMAL, GetStockObject, HBRUSH, HFONT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    ICC_BAR_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    BM_CLICK, BS_PUSHBUTTON, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW,
    DestroyWindow, GetSystemMetrics, HMENU, IDC_ARROW, LoadCursorW, PostMessageW,
    RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN, SW_RESTORE, SW_SHOW, SetForegroundWindow,
    SetWindowTextW, ShowWindow, WM_APP, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_HSCROLL,
    WM_SETFONT, WNDCLASSEXW, WS_CAPTION, WS_CHILD, WS_MINIMIZEBOX, WS_OVERLAPPED,
    WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};
use windows::core::{PCWSTR, w};

use crate::config::AppConfig;

pub const WM_APP_APPLY_CONFIG: u32 = WM_APP + 3;

const SETTINGS_CLASS: PCWSTR = w!("EasyDesk.SettingsWindow");
const TBM_GETPOS: u32 = 0x0400;
const TBM_SETPOS: u32 = 0x0405;
const TBM_SETRANGE: u32 = 0x0406;

const ID_BTN_RESET: usize = 2001;
const ID_BTN_CLOSE: usize = 2002;

struct SliderRow {
    slider: HWND,
    value_label: HWND,
}

struct SettingsWindowState {
    hwnd: HWND,
    dock_hwnd: HWND,
    font: HFONT,
    owns_font: bool,
    config: AppConfig,
    rows: [SliderRow; 6],
}

thread_local! {
    static SETTINGS_STATE: RefCell<Option<SettingsWindowState>> = const { RefCell::new(None) };
    static PENDING_CONFIG: RefCell<Option<AppConfig>> = const { RefCell::new(None) };
    static CLASS_REGISTERED: RefCell<bool> = const { RefCell::new(false) };
}

pub fn take_pending_config() -> Option<AppConfig> {
    PENDING_CONFIG.with(|slot| slot.borrow_mut().take())
}

pub fn open_settings_window(dock_hwnd: HWND, current_config: AppConfig) {
    let existing = SETTINGS_STATE.with(|slot| slot.borrow().as_ref().map(|s| s.hwnd));
    if let Some(hwnd) = existing {
        unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
        }
        return;
    }

    unsafe {
        let icc = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_BAR_CLASSES,
        };
        let _ = InitCommonControlsEx(&icc);

        let instance = match GetModuleHandleW(None) {
            Ok(h) => h,
            Err(_) => return,
        };

        let already = CLASS_REGISTERED.with(|c| *c.borrow());
        if !already {
            let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(settings_wnd_proc),
                hInstance: instance.into(),
                hCursor: cursor,
                hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as *mut _),
                lpszClassName: SETTINGS_CLASS,
                ..Default::default()
            };
            if RegisterClassExW(&wc) != 0 {
                CLASS_REGISTERED.with(|c| *c.borrow_mut() = true);
            }
        }

        let screen_w = GetSystemMetrics(SM_CXSCREEN);
        let screen_h = GetSystemMetrics(SM_CYSCREEN);
        let win_w = 420;
        let win_h = 370;
        let x = (screen_w - win_w) / 2;
        let y = (screen_h - win_h) / 2;

        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let Ok(hwnd) = CreateWindowExW(
            Default::default(),
            SETTINGS_CLASS,
            w!("EasyDesk Dock 参数设置"),
            style,
            x,
            y,
            win_w,
            win_h,
            None,
            None,
            Some(instance.into()),
            None,
        ) else {
            return;
        };

        let dpi = GetDpiForWindow(hwnd);
        let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        let font_h = -(13.0 * scale).round() as i32;
        let created_font = CreateFontW(
            font_h,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            FONT_CHARSET(1),
            FONT_OUTPUT_PRECISION(0),
            FONT_CLIP_PRECISION(0),
            FONT_QUALITY(0),
            0,
            w!("Microsoft YaHei UI"),
        );
        let (font, owns_font) = if !created_font.is_invalid() {
            (created_font, true)
        } else {
            (HFONT(GetStockObject(DEFAULT_GUI_FONT).0), false)
        };

        let specs: [(&str, i32, i32, i32); 6] = [
            ("底座高度 (dp)", 48, 104, current_config.height_dip.round() as i32),
            ("底部边距 (dp)", 0, 48, current_config.bottom_margin_dip.round() as i32),
            ("圆角半径 (dp)", 0, 36, current_config.corner_radius_dip.round() as i32),
            ("图标大小 (dp)", 28, 60, current_config.icon_size_dip.round() as i32),
            ("磨砂浓度 (0-180)", 0, 180, current_config.tint_alpha as i32),
            (
                "悬停放大 (%)",
                100,
                160,
                (current_config.max_hover_scale * 100.0).round() as i32,
            ),
        ];

        let mut rows_vec = Vec::with_capacity(6);
        for (i, (title, min_v, max_v, val)) in specs.iter().enumerate() {
            let row_y = 20 + (i as i32) * 44;
            let title_w = to_wide(title);
            let lbl = CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                PCWSTR(title_w.as_ptr()),
                WS_CHILD | WS_VISIBLE,
                20,
                row_y + 4,
                120,
                22,
                Some(hwnd),
                None,
                Some(instance.into()),
                None,
            )
            .unwrap_or_default();
            let _ = PostMessageW(Some(lbl), WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));

            let slider = CreateWindowExW(
                Default::default(),
                w!("msctls_trackbar32"),
                w!(""),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP,
                145,
                row_y,
                185,
                28,
                Some(hwnd),
                Some(HMENU((100 + i) as *mut _)),
                Some(instance.into()),
                None,
            )
            .unwrap_or_default();
            let range_lparam = ((max_v & 0xFFFF) << 16) | (min_v & 0xFFFF);
            let _ = windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                slider,
                TBM_SETRANGE,
                Some(WPARAM(1)),
                Some(LPARAM(range_lparam as isize)),
            );
            let _ = windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                slider,
                TBM_SETPOS,
                Some(WPARAM(1)),
                Some(LPARAM(*val as isize)),
            );

            let val_str = to_wide(&val.to_string());
            let val_lbl = CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                PCWSTR(val_str.as_ptr()),
                WS_CHILD | WS_VISIBLE,
                340,
                row_y + 4,
                50,
                22,
                Some(hwnd),
                None,
                Some(instance.into()),
                None,
            )
            .unwrap_or_default();
            let _ = PostMessageW(Some(val_lbl), WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));

            rows_vec.push(SliderRow {
                slider,
                value_label: val_lbl,
            });
        }

        let btn_reset = CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("恢复默认"),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_PUSHBUTTON as u32),
            170,
            290,
            100,
            30,
            Some(hwnd),
            Some(HMENU(ID_BTN_RESET as *mut _)),
            Some(instance.into()),
            None,
        )
        .unwrap_or_default();
        let _ = PostMessageW(Some(btn_reset), WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));

        let btn_close = CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("保存并关闭"),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_PUSHBUTTON as u32),
            285,
            290,
            105,
            30,
            Some(hwnd),
            Some(HMENU(ID_BTN_CLOSE as *mut _)),
            Some(instance.into()),
            None,
        )
        .unwrap_or_default();
        let _ = PostMessageW(Some(btn_close), WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));

        let rows: [SliderRow; 6] = rows_vec.try_into().unwrap_or_else(|_| unreachable!());
        SETTINGS_STATE.with(|slot| {
            *slot.borrow_mut() = Some(SettingsWindowState {
                hwnd,
                dock_hwnd,
                font,
                owns_font,
                config: current_config,
                rows,
            });
        });

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

unsafe fn sync_from_sliders() {
    SETTINGS_STATE.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(state) = guard.as_mut() else {
            return;
        };

        let read_pos = |slider: HWND| -> i32 {
            unsafe {
                windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                    slider,
                    TBM_GETPOS,
                    None,
                    None,
                )
                .0 as i32
            }
        };

        let h = read_pos(state.rows[0].slider);
        let m = read_pos(state.rows[1].slider);
        let r = read_pos(state.rows[2].slider);
        let i = read_pos(state.rows[3].slider);
        let a = read_pos(state.rows[4].slider);
        let s = read_pos(state.rows[5].slider);

        let vals = [h, m, r, i, a, s];
        for (row, val) in state.rows.iter().zip(vals.iter()) {
            let txt = to_wide(&val.to_string());
            unsafe {
                let _ = SetWindowTextW(row.value_label, PCWSTR(txt.as_ptr()));
            }
        }

        state.config.height_dip = h as f32;
        state.config.bottom_margin_dip = m as f32;
        state.config.corner_radius_dip = r as f32;
        state.config.icon_size_dip = i as f32;
        state.config.tint_alpha = a.clamp(0, 255) as u8;
        state.config.max_hover_scale = s as f32 / 100.0;

        PENDING_CONFIG.with(|p| {
            *p.borrow_mut() = Some(state.config.clone());
        });
        unsafe {
            let _ = PostMessageW(
                Some(state.dock_hwnd),
                WM_APP_APPLY_CONFIG,
                WPARAM(0),
                LPARAM(0),
            );
        }
    });
}

unsafe fn reset_to_defaults() {
    SETTINGS_STATE.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(state) = guard.as_mut() else {
            return;
        };
        let pinned = state.config.pinned_paths.clone();
        let mut def = AppConfig::default();
        def.pinned_paths = pinned;
        state.config = def;

        let vals = [
            state.config.height_dip.round() as i32,
            state.config.bottom_margin_dip.round() as i32,
            state.config.corner_radius_dip.round() as i32,
            state.config.icon_size_dip.round() as i32,
            state.config.tint_alpha as i32,
            (state.config.max_hover_scale * 100.0).round() as i32,
        ];

        for (row, val) in state.rows.iter().zip(vals.iter()) {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                    row.slider,
                    TBM_SETPOS,
                    Some(WPARAM(1)),
                    Some(LPARAM(*val as isize)),
                );
            }
        }
    });
    unsafe {
        sync_from_sliders();
    }
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_HSCROLL => unsafe {
            sync_from_sliders();
            LRESULT(0)
        },
        WM_COMMAND => {
            let cmd = wparam.0 & 0xFFFF;
            if cmd == ID_BTN_RESET {
                unsafe {
                    reset_to_defaults();
                }
                return LRESULT(0);
            } else if cmd == ID_BTN_CLOSE {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_CLOSE => unsafe {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        },
        WM_DESTROY => {
            SETTINGS_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().take() {
                    state.config.save();
                    if state.owns_font && !state.font.is_invalid() {
                        unsafe {
                            let _ = DeleteObject(state.font.into());
                        }
                    }
                }
            });
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

const _: Option<RECT> = None;
const _: u32 = BM_CLICK;
