use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SYSTEMTIME, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
    D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_DRAW_TEXT_OPTIONS_NONE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1Bitmap1,
    ID2D1Device, ID2D1DeviceContext, ID2D1Factory1,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_METRICS,
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIFactory2,
    IDXGISurface, IDXGISwapChain1,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
    ValidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, IDC_ARROW, KillTimer,
    LoadCursorW, RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SWP_NOZORDER, SetTimer, SetWindowPos, ShowWindow, WM_DESTROY,
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ERASEBKGND, WM_PAINT, WM_TIMER,
    WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};
use windows::core::{Interface, PCWSTR, Result, w};
use windows_numerics::Vector2;

use crate::config::GlassTheme;
use crate::platform::backdrop::CompositionBackdrop;

const BAR_CLASS: PCWSTR = w!("EasyDesk.StatusBarWindow");
const CLOCK_TIMER_ID: usize = 10;
const HIDE_TIMER_ID: usize = 11;
const HIDE_DURATION_MS: u32 = 170;
const BAR_HEIGHT_DIP: f32 = 28.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum BarVisibility {
    Hidden,
    Shown,
    Hiding,
}

struct StatusBarState {
    backdrop: CompositionBackdrop,
    _d3d_device: ID3D11Device,
    swap_chain: IDXGISwapChain1,
    _d2d_factory: ID2D1Factory1,
    _d2d_device: ID2D1Device,
    d2d_context: ID2D1DeviceContext,
    target_bitmap: Option<ID2D1Bitmap1>,
    dwrite_factory: IDWriteFactory,
    font_regular: IDWriteTextFormat,
    font_bold: IDWriteTextFormat,
    width: u32,
    height: u32,
    dpi: u32,
    theme: GlassTheme,
    tint: [u8; 4],
    visibility: BarVisibility,
}

thread_local! {
    static BAR_STATE: RefCell<Option<StatusBarState>> = const { RefCell::new(None) };
}

pub struct StatusBarWindow {
    hwnd: HWND,
}

impl StatusBarWindow {
    pub fn create(
        theme: GlassTheme,
        tint_a: u8,
        tint_r: u8,
        tint_g: u8,
        tint_b: u8,
    ) -> Result<Self> {
        unsafe {
            let instance = GetModuleHandleW(None)?;
            let cursor = LoadCursorW(None, IDC_ARROW)?;

            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(bar_wnd_proc),
                hInstance: instance.into(),
                hCursor: cursor,
                lpszClassName: BAR_CLASS,
                ..Default::default()
            };
            let _ = RegisterClassExW(&wc);

            let ex_style = WS_EX_TOOLWINDOW
                | WS_EX_TOPMOST
                | WS_EX_NOACTIVATE
                | WS_EX_NOREDIRECTIONBITMAP;

            let hwnd = CreateWindowExW(
                ex_style,
                BAR_CLASS,
                w!("EasyDesk StatusBar"),
                WS_POPUP,
                0,
                0,
                800,
                28,
                None,
                None,
                Some(instance.into()),
                None,
            )?;

            let (width, height, dpi) = position_top_bar(hwnd);

            let feature_levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
            let mut d3d_device = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut d3d_device),
                None,
                None,
            )?;
            let d3d_device = d3d_device.expect("D3D11CreateDevice");
            let dxgi_device: IDXGIDevice = d3d_device.cast()?;

            let d2d_factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let d2d_device = d2d_factory.CreateDevice(&dxgi_device)?;
            let d2d_context = d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;

            let dxgi_factory: IDXGIFactory2 = CreateDXGIFactory1()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width.max(1) as u32,
                Height: height.max(1) as u32,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                Stereo: false.into(),
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                Flags: 0,
            };
            let swap_chain =
                dxgi_factory.CreateSwapChainForComposition(&dxgi_device, &desc, None)?;
            let swap_chain_unk = swap_chain.cast()?;

            let backdrop = CompositionBackdrop::new(
                hwnd,
                width as f32,
                height as f32,
                0.0,
                &swap_chain_unk,
            )?;
            let _ = backdrop.set_tint(tint_a, tint_r, tint_g, tint_b);

            let dwrite_factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let font_regular = dwrite_factory.CreateTextFormat(
                w!("Microsoft YaHei UI"),
                None,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                12.5,
                w!("zh-CN"),
            )?;
            let font_bold = dwrite_factory.CreateTextFormat(
                w!("Microsoft YaHei UI"),
                None,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                12.5,
                w!("zh-CN"),
            )?;

            let mut state = StatusBarState {
                backdrop,
                _d3d_device: d3d_device,
                swap_chain,
                _d2d_factory: d2d_factory,
                _d2d_device: d2d_device,
                d2d_context,
                target_bitmap: None,
                dwrite_factory,
                font_regular,
                font_bold,
                width: width.max(1) as u32,
                height: height.max(1) as u32,
                dpi,
                theme,
                tint: [tint_a, tint_r, tint_g, tint_b],
                visibility: BarVisibility::Hidden,
            };
            bind_target(&mut state)?;
            render_bar(&mut state);

            BAR_STATE.with(|slot| {
                *slot.borrow_mut() = Some(state);
            });

            let _ = SetTimer(Some(hwnd), CLOCK_TIMER_ID, 5000, None);

            Ok(Self { hwnd })
        }
    }

    pub fn update_state(
        &self,
        show: bool,
        theme: GlassTheme,
        tint_a: u8,
        tint_r: u8,
        tint_g: u8,
        tint_b: u8,
    ) {
        let command = BAR_STATE.with(|slot| {
            let mut guard = slot.borrow_mut();
            let state = guard.as_mut()?;
            let tint = [tint_a, tint_r, tint_g, tint_b];
            let redraw = state.theme != theme
                || state.tint != tint
                || state.visibility != BarVisibility::Shown;
            state.theme = theme;
            if state.tint != tint {
                state.tint = tint;
                let _ = state.backdrop.set_tint(tint_a, tint_r, tint_g, tint_b);
            }
            if show {
                let was_hidden = state.visibility == BarVisibility::Hidden;
                if state.visibility != BarVisibility::Shown {
                    unsafe { let _ = KillTimer(Some(self.hwnd), HIDE_TIMER_ID); }
                    let _ = state.backdrop.reset_slide();
                    state.visibility = BarVisibility::Shown;
                }
                if redraw {
                    unsafe { let _ = InvalidateRect(Some(self.hwnd), None, false); }
                }
                was_hidden.then_some(SW_SHOWNOACTIVATE)
            } else if state.visibility == BarVisibility::Shown {
                let animated = state.backdrop.slide_up(state.height as f32, HIDE_DURATION_MS).is_ok();
                unsafe {
                    if animated && SetTimer(Some(self.hwnd), HIDE_TIMER_ID, HIDE_DURATION_MS + 20, None) != 0 {
                        state.visibility = BarVisibility::Hiding;
                        return None;
                    }
                }
                state.visibility = BarVisibility::Hidden;
                Some(SW_HIDE)
            } else {
                None
            }
        });
        if let Some(command) = command {
            unsafe { let _ = ShowWindow(self.hwnd, command); }
        }
    }
}

impl Drop for StatusBarWindow {
    fn drop(&mut self) {
        BAR_STATE.with(|slot| {
            *slot.borrow_mut() = None;
        });
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), CLOCK_TIMER_ID);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

unsafe fn position_top_bar(hwnd: HWND) -> (i32, i32, u32) {
    let monitor = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mr = if unsafe { GetMonitorInfoW(monitor, &mut info).as_bool() } {
        info.rcMonitor
    } else {
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        }
    };
    let dpi = unsafe {
        let d = GetDpiForWindow(hwnd);
        if d == 0 { 96 } else { d }
    };
    let scale = dpi as f32 / 96.0;
    let width = mr.right - mr.left;
    let height = (BAR_HEIGHT_DIP * scale).round() as i32;
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            mr.left,
            mr.top,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    (width, height, dpi)
}

fn bind_target(state: &mut StatusBarState) -> Result<()> {
    unsafe {
        let surface: IDXGISurface = state.swap_chain.GetBuffer(0)?;
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: state.dpi as f32,
            dpiY: state.dpi as f32,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            colorContext: std::mem::ManuallyDrop::new(None),
        };
        let bitmap = state
            .d2d_context
            .CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
        state.d2d_context.SetTarget(&bitmap);
        state.d2d_context.SetDpi(state.dpi as f32, state.dpi as f32);
        state.target_bitmap = Some(bitmap);
        Ok(())
    }
}

fn measure_text(
    factory: &IDWriteFactory,
    format: &IDWriteTextFormat,
    text: &str,
) -> Option<(windows::Win32::Graphics::DirectWrite::IDWriteTextLayout, f32, f32)> {
    let wide: Vec<u16> = OsStr::new(text).encode_wide().collect();
    unsafe {
        let layout = factory.CreateTextLayout(&wide, format, 400.0, 28.0).ok()?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut metrics).ok()?;
        Some((layout, metrics.widthIncludingTrailingWhitespace, metrics.height))
    }
}

fn format_now() -> String {
    unsafe {
        let st: SYSTEMTIME = GetLocalTime();
        let weekday = match st.wDayOfWeek {
            0 => "周日",
            1 => "周一",
            2 => "周二",
            3 => "周三",
            4 => "周四",
            5 => "周五",
            _ => "周六",
        };
        format!(
            "{}月{}日 {} {:02}:{:02}",
            st.wMonth, st.wDay, weekday, st.wHour, st.wMinute
        )
    }
}

fn render_bar(state: &mut StatusBarState) {
    let scale = state.dpi as f32 / 96.0;
    let dip_w = state.width as f32 / scale;
    let dip_h = state.height as f32 / scale;
    let is_dark = state.theme == GlassTheme::Dark;

    unsafe {
        state.d2d_context.BeginDraw();
        state.d2d_context.Clear(Some(&D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        }));

        let text_color = if is_dark {
            D2D1_COLOR_F {
                r: 0.96,
                g: 0.96,
                b: 0.98,
                a: 0.94,
            }
        } else {
            D2D1_COLOR_F {
                r: 0.10,
                g: 0.10,
                b: 0.14,
                a: 0.92,
            }
        };

        if let Ok(text_brush) = state.d2d_context.CreateSolidColorBrush(&text_color, None) {
            // 右侧：时间 + 网络 + 声音入口
            let clock_str = format_now();
            let mut right_cursor = dip_w - 14.0;
            if let Some((layout, w, h)) =
                measure_text(&state.dwrite_factory, &state.font_bold, &clock_str)
            {
                right_cursor -= w;
                state.d2d_context.DrawTextLayout(
                    Vector2 {
                        X: right_cursor,
                        Y: (dip_h - h) * 0.5,
                    },
                    &layout,
                    &text_brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
                right_cursor -= 16.0;
            }

            if let Some((layout, w, h)) =
                measure_text(&state.dwrite_factory, &state.font_regular, "网络")
            {
                right_cursor -= w;
                state.d2d_context.DrawTextLayout(
                    Vector2 {
                        X: right_cursor,
                        Y: (dip_h - h) * 0.5,
                    },
                    &layout,
                    &text_brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
                right_cursor -= 14.0;
            }

            if let Some((layout, w, h)) =
                measure_text(&state.dwrite_factory, &state.font_regular, "声音")
            {
                right_cursor -= w;
                state.d2d_context.DrawTextLayout(
                    Vector2 {
                        X: right_cursor,
                        Y: (dip_h - h) * 0.5,
                    },
                    &layout,
                    &text_brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
            }
        }

        // 底部分割细线
        if let Ok(line_brush) = state.d2d_context.CreateSolidColorBrush(
            &D2D1_COLOR_F {
                r: if is_dark { 1.0 } else { 0.0 },
                g: if is_dark { 1.0 } else { 0.0 },
                b: if is_dark { 1.0 } else { 0.0 },
                a: if is_dark { 0.14 } else { 0.10 },
            },
            None,
        ) {
            let line_rect = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 0.0,
                    top: dip_h - 0.8,
                    right: dip_w,
                    bottom: dip_h,
                },
                radiusX: 0.0,
                radiusY: 0.0,
            };
            state.d2d_context.FillRoundedRectangle(&line_rect, &line_brush);
        }

        let _ = state.d2d_context.EndDraw(None, None);
        let _ = state.swap_chain.Present(1, DXGI_PRESENT(0));
    }
}

unsafe extern "system" fn bar_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => unsafe {
            let _ = ValidateRect(Some(hwnd), None);
            BAR_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if state.visibility == BarVisibility::Shown {
                        render_bar(state);
                    }
                }
            });
            LRESULT(0)
        },
        WM_TIMER if wparam.0 == CLOCK_TIMER_ID => {
            BAR_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut()
                    && state.visibility == BarVisibility::Shown
                {
                    render_bar(state);
                }
            });
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == HIDE_TIMER_ID => unsafe {
            let _ = KillTimer(Some(hwnd), HIDE_TIMER_ID);
            let should_hide = BAR_STATE.with(|slot| {
                let mut guard = slot.borrow_mut();
                if let Some(state) = guard.as_mut()
                    && state.visibility == BarVisibility::Hiding
                {
                    state.visibility = BarVisibility::Hidden;
                    true
                } else {
                    false
                }
            });
            if should_hide {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            LRESULT(0)
        },
        WM_DPICHANGED | WM_DISPLAYCHANGE => unsafe {
            let (width, height, dpi) = position_top_bar(hwnd);
            BAR_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.dpi = dpi;
                    state.width = width.max(1) as u32;
                    state.height = height.max(1) as u32;
                    state.target_bitmap = None;
                    let _ = state.d2d_context.SetTarget(None);
                    let _ = state.swap_chain.ResizeBuffers(
                        2,
                        state.width,
                        state.height,
                        DXGI_FORMAT_B8G8R8A8_UNORM,
                        Default::default(),
                    );
                    let _ = bind_target(state);
                    let _ = state
                        .backdrop
                        .update_layout(state.width as f32, state.height as f32, 0.0);
                    render_bar(state);
                }
            });
            LRESULT(0)
        },
        WM_DESTROY => unsafe {
            let _ = KillTimer(Some(hwnd), CLOCK_TIMER_ID);
            let _ = KillTimer(Some(hwnd), HIDE_TIMER_ID);
            LRESULT(0)
        },
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
