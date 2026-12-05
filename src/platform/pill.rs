use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1DCRenderTarget,
    ID2D1Factory1,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST,
    RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SetWindowPos, ShowWindow, ULW_ALPHA, UpdateLayeredWindow, WNDCLASSEXW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{PCWSTR, Result, w};

const PILL_CLASS: PCWSTR = w!("EasyDesk.RevealPill");

/// 收起 Dock 时在屏幕底部中央显示的超小唤出小白条（类似 iOS Home Indicator）。
pub struct RevealPill {
    hwnd: HWND,
    dc_target: ID2D1DCRenderTarget,
    visible: bool,
    last_dpi: u32,
    last_x: i32,
    last_y: i32,
    pub hit_rect: RECT,
}

impl RevealPill {
    pub fn new() -> Result<Self> {
        unsafe {
            let instance = GetModuleHandleW(None)?;
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(pill_wnd_proc),
                hInstance: instance.into(),
                lpszClassName: PILL_CLASS,
                ..Default::default()
            };
            let _ = RegisterClassExW(&wc);

            let ex_style = WS_EX_TOOLWINDOW
                | WS_EX_TOPMOST
                | WS_EX_NOACTIVATE
                | WS_EX_LAYERED
                | WS_EX_TRANSPARENT;

            let hwnd = CreateWindowExW(
                ex_style,
                PILL_CLASS,
                w!(""),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(instance.into()),
                None,
            )?;

            let d2d_factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let dc_target = d2d_factory.CreateDCRenderTarget(&rt_props)?;

            Ok(Self {
                hwnd,
                dc_target,
                visible: false,
                last_dpi: 0,
                last_x: 0,
                last_y: 0,
                hit_rect: RECT::default(),
            })
        }
    }

    /// 在指定屏幕底部中心显示小白条，并更新紧凑的防误触触发热区。
    pub fn show_centered(&mut self, work_rect: RECT, dpi: u32) {
        let scale = dpi as f32 / 96.0;
        let dip_w = 96.0_f32;
        let dip_h = 4.5_f32;
        let bottom_gap = 2.0_f32;

        let px_w = (dip_w * scale).round() as i32;
        let px_h = (dip_h * scale).round() as i32;
        let gap_px = (bottom_gap * scale).round() as i32;

        let x = work_rect.left + ((work_rect.right - work_rect.left) - px_w) / 2;
        let y = work_rect.bottom - px_h - gap_px;

        // 触发热区严格收紧在小白条本身上方，避免触碰下方 Windows 任务栏时误触发
        let pad_x = (6.0 * scale).round() as i32;
        let pad_top = (3.0 * scale).round() as i32;
        self.hit_rect = RECT {
            left: x - pad_x,
            top: y - pad_top,
            right: x + px_w + pad_x,
            bottom: work_rect.bottom - 1,
        };

        if self.visible && self.last_dpi == dpi && self.last_x == x && self.last_y == y {
            return;
        }

        unsafe {
            let mem_dc = CreateCompatibleDC(None);
            if mem_dc.is_invalid() {
                return;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: px_w,
                    biHeight: -px_h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let Ok(dib) = CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                let _ = DeleteDC(mem_dc);
                return;
            };

            let old = SelectObject(mem_dc, dib.into());
            let rect = RECT {
                left: 0,
                top: 0,
                right: px_w,
                bottom: px_h,
            };

            self.dc_target.SetDpi(dpi as f32, dpi as f32);
            if self.dc_target.BindDC(mem_dc, &rect).is_ok() {
                self.dc_target.BeginDraw();
                self.dc_target.Clear(Some(&D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                }));

                if let (Ok(fill), Ok(border)) = (
                    self.dc_target.CreateSolidColorBrush(
                        &D2D1_COLOR_F {
                            r: 1.0,
                            g: 1.0,
                            b: 1.0,
                            a: 0.72,
                        },
                        None,
                    ),
                    self.dc_target.CreateSolidColorBrush(
                        &D2D1_COLOR_F {
                            r: 0.0,
                            g: 0.0,
                            b: 0.0,
                            a: 0.25,
                        },
                        None,
                    ),
                ) {
                    let r = (dip_h - 1.0) * 0.5;
                    let pill = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: 0.5,
                            top: 0.5,
                            right: dip_w - 0.5,
                            bottom: dip_h - 0.5,
                        },
                        radiusX: r,
                        radiusY: r,
                    };
                    self.dc_target.FillRoundedRectangle(&pill, &fill);
                    self.dc_target.DrawRoundedRectangle(&pill, &border, 0.8, None);
                }

                let _ = self.dc_target.EndDraw(None, None);
            }

            let dst_pt = POINT { x, y };
            let win_size = SIZE { cx: px_w, cy: px_h };
            let src_pt = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };

            let _ = UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&dst_pt),
                Some(&win_size),
                Some(mem_dc),
                Some(&src_pt),
                Default::default(),
                Some(&blend),
                ULW_ALPHA,
            );

            SelectObject(mem_dc, old);
            let _ = DeleteObject(dib.into());
            let _ = DeleteDC(mem_dc);

            if !self.visible {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                self.visible = true;
            }
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            self.last_dpi = dpi;
            self.last_x = x;
            self.last_y = y;
        }
    }

    pub fn hide(&mut self) {
        if self.visible {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.visible = false;
        }
    }
}

impl Drop for RevealPill {
    fn drop(&mut self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

unsafe extern "system" fn pill_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
