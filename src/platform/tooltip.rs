use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1DCRenderTarget,
    ID2D1Factory1,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_METRICS, DWriteCreateFactory, IDWriteFactory,
    IDWriteTextFormat,
};
use windows_numerics::Vector2;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassExW,
    SW_HIDE, SW_SHOWNOACTIVATE, ShowWindow, ULW_ALPHA, UpdateLayeredWindow, WNDCLASSEXW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_POPUP,
};
use windows::core::{PCWSTR, Result, w};

const TOOLTIP_CLASS: PCWSTR = w!("EasyDesk.TooltipWindow");

pub struct TooltipWindow {
    hwnd: HWND,
    dc_target: ID2D1DCRenderTarget,
    dwrite_factory: IDWriteFactory,
    text_format: IDWriteTextFormat,
    visible: bool,
    last_text: String,
    last_anchor_x: i32,
    last_anchor_y: i32,
    last_dpi: u32,
}

impl TooltipWindow {
    pub fn new() -> Result<Self> {
        unsafe {
            let instance = GetModuleHandleW(None)?;
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(tooltip_wnd_proc),
                hInstance: instance.into(),
                lpszClassName: TOOLTIP_CLASS,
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
                TOOLTIP_CLASS,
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

            let dwrite_factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let text_format = dwrite_factory.CreateTextFormat(
                w!("Microsoft YaHei UI"),
                None,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                12.5,
                w!("zh-CN"),
            )?;

            Ok(Self {
                hwnd,
                dc_target,
                dwrite_factory,
                text_format,
                visible: false,
                last_text: String::new(),
                last_anchor_x: 0,
                last_anchor_y: 0,
                last_dpi: 96,
            })
        }
    }

    pub fn show_at(&mut self, text: &str, anchor_x: i32, anchor_y: i32, dpi: u32) {
        if self.visible
            && self.last_text == text
            && self.last_anchor_x == anchor_x
            && self.last_anchor_y == anchor_y
            && self.last_dpi == dpi
        {
            return;
        }

        let wide: Vec<u16> = OsStr::new(text).encode_wide().collect();
        let scale = dpi as f32 / 96.0;

        unsafe {
            let Ok(layout) = self
                .dwrite_factory
                .CreateTextLayout(&wide, &self.text_format, 360.0, 40.0)
            else {
                return;
            };
            let mut metrics = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut metrics).is_err() {
                return;
            }

            let pad_x = 12.0;
            let pad_y = 6.0;
            let dip_w = (metrics.widthIncludingTrailingWhitespace + pad_x * 2.0).clamp(36.0, 320.0);
            let dip_h = (metrics.height + pad_y * 2.0).clamp(24.0, 44.0);

            let px_w = (dip_w * scale).ceil() as i32;
            let px_h = (dip_h * scale).ceil() as i32;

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

                if let (Ok(bg_brush), Ok(border_brush), Ok(text_brush)) = (
                    self.dc_target.CreateSolidColorBrush(
                        &D2D1_COLOR_F {
                            r: 0.14,
                            g: 0.14,
                            b: 0.17,
                            a: 0.88,
                        },
                        None,
                    ),
                    self.dc_target.CreateSolidColorBrush(
                        &D2D1_COLOR_F {
                            r: 1.0,
                            g: 1.0,
                            b: 1.0,
                            a: 0.24,
                        },
                        None,
                    ),
                    self.dc_target.CreateSolidColorBrush(
                        &D2D1_COLOR_F {
                            r: 1.0,
                            g: 1.0,
                            b: 1.0,
                            a: 0.96,
                        },
                        None,
                    ),
                ) {
                    let r = 8.0;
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
                    self.dc_target.FillRoundedRectangle(&pill, &bg_brush);
                    self.dc_target
                        .DrawRoundedRectangle(&pill, &border_brush, 1.0, None);
                    self.dc_target.DrawTextLayout(
                        Vector2 { X: pad_x, Y: pad_y },
                        &layout,
                        &text_brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                    );
                }

                let _ = self.dc_target.EndDraw(None, None);
            }

            let dst_pt = POINT {
                x: anchor_x - px_w / 2,
                y: anchor_y - px_h - (8.0 * scale).round() as i32,
            };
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
            self.last_text.clear();
            self.last_text.push_str(text);
            self.last_anchor_x = anchor_x;
            self.last_anchor_y = anchor_y;
            self.last_dpi = dpi;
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

impl Drop for TooltipWindow {
    fn drop(&mut self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

unsafe extern "system" fn tooltip_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
