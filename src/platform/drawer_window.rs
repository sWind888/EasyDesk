use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows_numerics::Vector2;
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
    D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
    D2D1_ROUNDED_RECT, ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1,
};
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
    IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_PRESENT, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGISurface, IDXGISwapChain1,
};
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, GetCursorPos, GetWindowRect, HMENU, IDC_ARROW, KillTimer, LoadCursorW, MF_STRING, PostMessageW,
    RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER,
    SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TPM_RETURNCMD, TrackPopupMenu, WA_INACTIVE, WM_ACTIVATE, WM_APP, WM_CLOSE, WM_DESTROY,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_TIMER,
    WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};
use windows::core::{Interface, PCWSTR, Result, w};

use crate::config::AppConfig;
use crate::platform::app_info::get_friendly_app_name;
use crate::platform::app_picker::open_app_picker;
use crate::platform::backdrop::CompositionBackdrop;
use crate::platform::drop_target::{OleDropRegistration, WM_APP_DROP_PATHS, take_dropped_paths};
use crate::platform::icons::{IconCache, WM_APP_ICONS_READY};

const DRAWER_CLASS: PCWSTR = w!("EasyDeskAppDrawer");
const WM_APP_APPLY_CONFIG: u32 = WM_APP + 2;
const WM_MOUSELEAVE: u32 = 0x02A3;
const DRAWER_ANIM_TIMER_ID: usize = 1;

const HEADER_H_DIP: f32 = 38.0;
const PAD_DIP: f32 = 14.0;
const CELL_W_DIP: f32 = 78.0;
const CELL_H_DIP: f32 = 82.0;
const ICON_SIZE_DIP: f32 = 38.0;

#[derive(Clone)]
struct DrawerAppItem {
    icon_key: String,
    path: String,
    name: String,
}

struct DrawerState {
    hwnd: HWND,
    dock_hwnd: HWND,
    backdrop: CompositionBackdrop,
    _d3d_device: ID3D11Device,
    swap_chain: IDXGISwapChain1,
    _d2d_factory: ID2D1Factory1,
    _d2d_device: ID2D1Device,
    d2d_context: ID2D1DeviceContext,
    target_bitmap: Option<ID2D1Bitmap1>,
    _dwrite_factory: IDWriteFactory,
    font_title: IDWriteTextFormat,
    font_label: IDWriteTextFormat,
    font_small: IDWriteTextFormat,
    dpi: u32,
    width_px: i32,
    height_px: i32,
    anchor_x_px: i32,
    dock_top_px: i32,
    work_rect: RECT,
    config: AppConfig,
    items: Vec<DrawerAppItem>,
    icons: IconCache,
    hovered_idx: Option<usize>,
    add_btn_rect: D2D_RECT_F,
    hover_add_btn: bool,
    tracking_mouse: bool,
    suppress_deactivate: bool,
    visible: bool,
    closing: bool,
    _drop_reg: OleDropRegistration,
}

thread_local! {
    static DRAWER_STATE: RefCell<Option<DrawerState>> = const { RefCell::new(None) };
    static DRAWER_CLASS_REG: RefCell<bool> = const { RefCell::new(false) };
    static PENDING_CONFIG: RefCell<Option<AppConfig>> = const { RefCell::new(None) };
}

pub fn take_drawer_pending_config() -> Option<AppConfig> {
    PENDING_CONFIG.with(|p| p.borrow_mut().take())
}

pub fn is_drawer_open() -> bool {
    DRAWER_STATE.with(|s| s.borrow().as_ref().is_some_and(|st| st.visible && !st.closing))
}

pub fn drawer_window_rect() -> Option<(RECT, bool)> {
    DRAWER_STATE.with(|s| {
        s.borrow().as_ref().and_then(|st| {
            if !st.visible || st.closing {
                return None;
            }
            let mut r = RECT::default();
            if unsafe { GetWindowRect(st.hwnd, &mut r).is_ok() } {
                Some((r, st.suppress_deactivate))
            } else {
                None
            }
        })
    })
}

fn local_anchor_x(state: &DrawerState) -> f32 {
    let mut r = RECT::default();
    if unsafe { GetWindowRect(state.hwnd, &mut r).is_ok() } {
        ((state.anchor_x_px - r.left) as f32).clamp(24.0, (state.width_px as f32 - 24.0).max(24.0))
    } else {
        state.width_px as f32 * 0.5
    }
}

pub fn close_drawer_window() {
    DRAWER_STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut()
            && st.visible
            && !st.closing
        {
            st.closing = true;
            let ax = local_anchor_x(st);
            let _ = st.backdrop.animate_popup(ax, st.height_px as f32, false);
            unsafe {
                let _ = SetTimer(Some(st.hwnd), DRAWER_ANIM_TIMER_ID, 190, None);
            }
        }
    });
}

pub fn open_drawer_window(
    dock_hwnd: HWND,
    anchor_x_px: i32,
    dock_top_px: i32,
    work_rect: RECT,
    config: AppConfig,
) {
    let reused = DRAWER_STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            unsafe {
                let _ = KillTimer(Some(st.hwnd), DRAWER_ANIM_TIMER_ID);
            }
            let already_open = st.visible && !st.closing;
            st.anchor_x_px = anchor_x_px;
            st.dock_top_px = dock_top_px;
            st.work_rect = work_rect;
            let paths_changed = st.config.drawer_paths != config.drawer_paths;
            let theme_changed = st.config.glass_theme != config.glass_theme
                || st.config.tint_alpha != config.tint_alpha
                || st.config.tint_r != config.tint_r
                || st.config.tint_g != config.tint_g
                || st.config.tint_b != config.tint_b;
            st.config = config.clone();
            if theme_changed {
                let _ = st.backdrop.set_popup_tint(
                    st.config.tint_alpha,
                    st.config.tint_r,
                    st.config.tint_g,
                    st.config.tint_b,
                );
            }
            if paths_changed {
                st.items = build_items(&st.config.drawer_paths);
            }
            if !already_open {
                st.hovered_idx = None;
                st.hover_add_btn = false;
                st.closing = false;
                st.visible = true;
                unsafe {
                    resize_and_reposition(st);
                }
                if paths_changed || theme_changed || st.icons.upload_ready(&st.d2d_context) {
                    render_drawer(st);
                }
                let ax = local_anchor_x(st);
                unsafe {
                    let _ = ShowWindow(st.hwnd, SW_SHOWNOACTIVATE);
                }
                let _ = st.backdrop.animate_popup(ax, st.height_px as f32, true);
            }
            true
        } else {
            false
        }
    });
    if reused {
        return;
    }
    let _ = open_drawer_internal(dock_hwnd, anchor_x_px, dock_top_px, work_rect, config);
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

fn build_items(paths: &[String]) -> Vec<DrawerAppItem> {
    paths
        .iter()
        .map(|p| DrawerAppItem {
            icon_key: p.to_lowercase(),
            path: p.clone(),
            name: get_friendly_app_name(p),
        })
        .collect()
}

fn compute_window_dip_size(count: usize) -> (f32, f32, usize) {
    if count == 0 {
        return (336.0, 152.0, 4);
    }
    let cols = count.clamp(2, 4);
    let rows = count.div_ceil(cols);
    let w = PAD_DIP * 2.0 + (cols as f32) * CELL_W_DIP;
    let h = PAD_DIP + HEADER_H_DIP + (rows as f32) * CELL_H_DIP + PAD_DIP;
    (w, h, cols)
}

fn open_drawer_internal(
    dock_hwnd: HWND,
    anchor_x_px: i32,
    dock_top_px: i32,
    work_rect: RECT,
    config: AppConfig,
) -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        DRAWER_CLASS_REG.with(|reg| {
            if !*reg.borrow() {
                let wc = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(drawer_wnd_proc),
                    hInstance: instance.into(),
                    hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                    lpszClassName: DRAWER_CLASS,
                    ..Default::default()
                };
                if RegisterClassExW(&wc) != 0 {
                    *reg.borrow_mut() = true;
                }
            }
        });

        let dpi = {
            let d = GetDpiForWindow(dock_hwnd);
            if d == 0 { 96 } else { d }
        };
        let scale = dpi as f32 / 96.0;
        let items = build_items(&config.drawer_paths);
        let (dip_w, dip_h, _) = compute_window_dip_size(items.len());
        let width_px = (dip_w * scale).round() as i32;
        let height_px = (dip_h * scale).round() as i32;
        let gap_px = (10.0 * scale).round() as i32;

        let x = (anchor_x_px - width_px / 2)
            .clamp(work_rect.left + 8, (work_rect.right - width_px - 8).max(work_rect.left + 8));
        let y = (dock_top_px - height_px - gap_px).max(work_rect.top + 8);

        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
            DRAWER_CLASS,
            w!("应用展开栏"),
            WS_POPUP,
            x,
            y,
            width_px,
            height_px,
            Some(dock_hwnd),
            None,
            Some(instance.into()),
            None,
        )?;

        let gpu = crate::platform::gpu_shared::shared_gpu()?;
        let d3d_device = gpu.d3d_device;
        let factory = gpu.dxgi_factory;

        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width_px.max(1) as u32,
            Height: height_px.max(1) as u32,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            ..Default::default()
        };
        let swap_chain = factory.CreateSwapChainForComposition(&d3d_device, &desc, None)?;
        let swap_unknown: windows::core::IUnknown = swap_chain.cast()?;

        let d2d_factory = gpu.d2d_factory;
        let d2d_device = gpu.d2d_device;
        let d2d_context = d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
        d2d_context.SetDpi(dpi as f32, dpi as f32);

        let backdrop = CompositionBackdrop::new(
            hwnd,
            width_px as f32,
            height_px as f32,
            18.0 * scale,
            &swap_unknown,
        )?;
        let _ = backdrop.set_popup_tint(config.tint_alpha, config.tint_r, config.tint_g, config.tint_b);

        let dwrite_factory = gpu.dwrite_factory;
        let font_title = create_format(&dwrite_factory, 13.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let font_label = create_format(&dwrite_factory, 11.5, DWRITE_FONT_WEIGHT_MEDIUM)?;
        let ellipsis = dwrite_factory.CreateEllipsisTrimmingSign(&font_label)?;
        font_label.SetTrimming(
            &DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                ..Default::default()
            },
            &ellipsis,
        )?;
        let font_small = create_format(&dwrite_factory, 11.5, DWRITE_FONT_WEIGHT_MEDIUM)?;

        let mut state = DrawerState {
            hwnd,
            dock_hwnd,
            backdrop,
            _d3d_device: d3d_device,
            swap_chain,
            _d2d_factory: d2d_factory,
            _d2d_device: d2d_device,
            d2d_context,
            target_bitmap: None,
            _dwrite_factory: dwrite_factory,
            font_title,
            font_label,
            font_small,
            dpi,
            width_px,
            height_px,
            anchor_x_px,
            dock_top_px,
            work_rect,
            config,
            items,
            icons: IconCache::new(),
            hovered_idx: None,
            add_btn_rect: D2D_RECT_F::default(),
            hover_add_btn: false,
            tracking_mouse: false,
            suppress_deactivate: false,
            visible: true,
            closing: false,
            _drop_reg: OleDropRegistration::register(hwnd),
        };
        bind_target(&mut state)?;
        render_drawer(&mut state);
        let ax = local_anchor_x(&state);

        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = state.backdrop.animate_popup(ax, state.height_px as f32, true);

        DRAWER_STATE.with(|slot| {
            *slot.borrow_mut() = Some(state);
        });
        Ok(())
    }
}

unsafe fn create_format(
    factory: &IDWriteFactory,
    size: f32,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
) -> Result<IDWriteTextFormat> {
    unsafe {
        let fmt = factory.CreateTextFormat(
            w!("Microsoft YaHei UI"),
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            windows::Win32::Graphics::DirectWrite::DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!("zh-CN"),
        )?;
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        Ok(fmt)
    }
}

unsafe fn bind_target(state: &mut DrawerState) -> Result<()> {
    unsafe {
        state.d2d_context.SetTarget(None);
        state.target_bitmap = None;
        let back_buffer: IDXGISurface = state.swap_chain.GetBuffer(0)?;
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: state.dpi as f32,
            dpiY: state.dpi as f32,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            ..Default::default()
        };
        let bmp = state
            .d2d_context
            .CreateBitmapFromDxgiSurface(&back_buffer, Some(&props))?;
        state.d2d_context.SetTarget(&bmp);
        state.target_bitmap = Some(bmp);
        Ok(())
    }
}

unsafe fn resize_and_reposition(state: &mut DrawerState) {
    let scale = state.dpi as f32 / 96.0;
    let (dip_w, dip_h, _) = compute_window_dip_size(state.items.len());
    let new_w = (dip_w * scale).round() as i32;
    let new_h = (dip_h * scale).round() as i32;
    let gap_px = (10.0 * scale).round() as i32;
    let x = (state.anchor_x_px - new_w / 2).clamp(
        state.work_rect.left + 8,
        (state.work_rect.right - new_w - 8).max(state.work_rect.left + 8),
    );
    let y = (state.dock_top_px - new_h - gap_px).max(state.work_rect.top + 8);

    unsafe {
        let _ = SetWindowPos(
            state.hwnd,
            None,
            x,
            y,
            new_w,
            new_h,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
        if new_w != state.width_px || new_h != state.height_px {
            state.width_px = new_w;
            state.height_px = new_h;
            state.d2d_context.SetTarget(None);
            state.target_bitmap = None;
            let _ = state.swap_chain.ResizeBuffers(
                2,
                new_w.max(1) as u32,
                new_h.max(1) as u32,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                Default::default(),
            );
            let _ = state
                .backdrop
                .update_layout(new_w as f32, new_h as f32, 18.0 * scale);
            let _ = bind_target(state);
        }
    }
}

fn delete_btn_rect(cell: D2D_RECT_F) -> D2D_RECT_F {
    D2D_RECT_F {
        left: cell.right - 20.0,
        top: cell.top + 3.0,
        right: cell.right - 4.0,
        bottom: cell.top + 19.0,
    }
}

fn cell_rect_dip(idx: usize, cols: usize) -> D2D_RECT_F {
    let col = idx % cols;
    let row = idx / cols;
    let left = PAD_DIP + (col as f32) * CELL_W_DIP;
    let top = PAD_DIP + HEADER_H_DIP + (row as f32) * CELL_H_DIP;
    D2D_RECT_F {
        left,
        top,
        right: left + CELL_W_DIP,
        bottom: top + CELL_H_DIP,
    }
}

fn render_drawer(state: &mut DrawerState) {
    state.icons.upload_ready(&state.d2d_context);
    state.icons.request(
        state.hwnd,
        state.items.iter().map(|item| (item.icon_key.as_str(), item.path.as_str())),
    );

    let scale = state.dpi as f32 / 96.0;
    let dip_w = state.width_px as f32 / scale;
    let dip_h = state.height_px as f32 / scale;
    let is_dark = state.config.glass_content_theme().is_dark();

    let add_rect = D2D_RECT_F {
        left: dip_w - PAD_DIP - 78.0,
        top: PAD_DIP + 2.0,
        right: dip_w - PAD_DIP,
        bottom: PAD_DIP + 26.0,
    };
    state.add_btn_rect = add_rect;

    unsafe {
        state.d2d_context.BeginDraw();
        state.d2d_context.Clear(Some(&D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        }));

        let text_primary = state
            .d2d_context
            .CreateSolidColorBrush(
                &if is_dark {
                    D2D1_COLOR_F { r: 0.96, g: 0.97, b: 0.99, a: 0.96 }
                } else {
                    D2D1_COLOR_F { r: 0.10, g: 0.12, b: 0.16, a: 0.95 }
                },
                None,
            )
            .unwrap();
        let text_muted = state
            .d2d_context
            .CreateSolidColorBrush(
                &if is_dark {
                    D2D1_COLOR_F { r: 0.78, g: 0.80, b: 0.86, a: 0.78 }
                } else {
                    D2D1_COLOR_F { r: 0.34, g: 0.38, b: 0.45, a: 0.85 }
                },
                None,
            )
            .unwrap();
        let hover_brush = state
            .d2d_context
            .CreateSolidColorBrush(
                &if is_dark {
                    D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.14 }
                } else {
                    D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.08 }
                },
                None,
            )
            .unwrap();
        let btn_brush = state
            .d2d_context
            .CreateSolidColorBrush(
                &if state.hover_add_btn {
                    D2D1_COLOR_F { r: 0.22, g: 0.52, b: 0.98, a: 0.90 }
                } else if is_dark {
                    D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.12 }
                } else {
                    D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.07 }
                },
                None,
            )
            .unwrap();

        // 标题与「+ 添加应用」按钮
        let _ = state.font_title.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        let title_w = to_wide("应用展开栏");
        state.d2d_context.DrawText(
            &title_w[..title_w.len() - 1],
            &state.font_title,
            &D2D_RECT_F {
                left: PAD_DIP + 2.0,
                top: PAD_DIP,
                right: add_rect.left - 8.0,
                bottom: PAD_DIP + 28.0,
            },
            &text_primary,
            windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_NONE,
            windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
        );

        state.d2d_context.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: add_rect,
                radiusX: 8.0,
                radiusY: 8.0,
            },
            &btn_brush,
        );
        let _ = state.font_small.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let add_w = to_wide("+ 添加应用");
        let btn_text_brush = if state.hover_add_btn {
            state
                .d2d_context
                .CreateSolidColorBrush(&D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }, None)
                .unwrap()
        } else {
            text_primary.clone()
        };
        state.d2d_context.DrawText(
            &add_w[..add_w.len() - 1],
            &state.font_small,
            &add_rect,
            &btn_text_brush,
            windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_NONE,
            windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
        );

        // 分隔线
        state.d2d_context.DrawLine(
            Vector2 { X: PAD_DIP, Y: PAD_DIP + 32.0 },
            Vector2 { X: dip_w - PAD_DIP, Y: PAD_DIP + 32.0 },
            &hover_brush,
            1.0,
            None,
        );

        if state.items.is_empty() {
            let _ = state.font_label.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let hint = to_wide("暂无收纳的应用\n可拖入桌面快捷方式、右键 Dock 图标移入或点击右上角添加");
            state.d2d_context.DrawText(
                &hint[..hint.len() - 1],
                &state.font_label,
                &D2D_RECT_F {
                    left: PAD_DIP,
                    top: PAD_DIP + HEADER_H_DIP,
                    right: dip_w - PAD_DIP,
                    bottom: dip_h - PAD_DIP,
                },
                &text_muted,
                windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
                windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
            );
        } else {
            let (_, _, cols) = compute_window_dip_size(state.items.len());
            let _ = state.font_label.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = state.font_label.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);

            for (idx, item) in state.items.iter().enumerate() {
                let cell = cell_rect_dip(idx, cols);
                if state.hovered_idx == Some(idx) {
                    state.d2d_context.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: cell.left + 3.0,
                                top: cell.top + 2.0,
                                right: cell.right - 3.0,
                                bottom: cell.bottom - 2.0,
                            },
                            radiusX: 11.0,
                            radiusY: 11.0,
                        },
                        &hover_brush,
                    );
                }

                let icon_left = cell.left + (CELL_W_DIP - ICON_SIZE_DIP) * 0.5;
                let icon_top = cell.top + 8.0;
                let icon_dest = D2D_RECT_F {
                    left: icon_left,
                    top: icon_top,
                    right: icon_left + ICON_SIZE_DIP,
                    bottom: icon_top + ICON_SIZE_DIP,
                };
                if let Some(icon) = state.icons.get(&item.icon_key) {
                    state.d2d_context.DrawBitmap(
                        &icon.bitmap,
                        Some(&icon_dest),
                        1.0,
                        D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                        None,
                        None,
                    );
                }

                let label_w = to_wide(&item.name);
                state.d2d_context.DrawText(
                    &label_w[..label_w.len() - 1],
                    &state.font_label,
                    &D2D_RECT_F {
                        left: cell.left + 4.0,
                        top: icon_top + ICON_SIZE_DIP + 4.0,
                        right: cell.right - 4.0,
                        bottom: cell.bottom - 4.0,
                    },
                    &text_primary,
                    windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                );

                // 悬停时在卡片右上角显示删除角标「×」，点击可直接移除该快捷方式
                if state.hovered_idx == Some(idx) {
                    let del_rect = delete_btn_rect(cell);
                    let del_bg = state
                        .d2d_context
                        .CreateSolidColorBrush(
                            &D2D1_COLOR_F {
                                r: 0.88,
                                g: 0.24,
                                b: 0.24,
                                a: 0.86,
                            },
                            None,
                        )
                        .unwrap();
                    let del_fg = state
                        .d2d_context
                        .CreateSolidColorBrush(
                            &D2D1_COLOR_F {
                                r: 1.0,
                                g: 1.0,
                                b: 1.0,
                                a: 0.98,
                            },
                            None,
                        )
                        .unwrap();
                    state.d2d_context.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: del_rect,
                            radiusX: 8.0,
                            radiusY: 8.0,
                        },
                        &del_bg,
                    );
                    let x_w = to_wide("×");
                    state.d2d_context.DrawText(
                        &x_w[..x_w.len() - 1],
                        &state.font_small,
                        &del_rect,
                        &del_fg,
                        windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_NONE,
                        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
        }

        let _ = state.d2d_context.EndDraw(None, None);
        let _ = state.swap_chain.Present(1, DXGI_PRESENT(0));
    }
}

fn hit_test(state: &DrawerState, x_dip: f32, y_dip: f32) -> (bool, Option<usize>) {
    let r = state.add_btn_rect;
    if x_dip >= r.left && x_dip <= r.right && y_dip >= r.top && y_dip <= r.bottom {
        return (true, None);
    }
    if state.items.is_empty() {
        return (false, None);
    }
    let (_, _, cols) = compute_window_dip_size(state.items.len());
    for idx in 0..state.items.len() {
        let c = cell_rect_dip(idx, cols);
        if x_dip >= c.left && x_dip <= c.right && y_dip >= c.top && y_dip <= c.bottom {
            return (false, Some(idx));
        }
    }
    (false, None)
}

fn sync_config_to_dock(state: &mut DrawerState) {
    state.config.save();
    PENDING_CONFIG.with(|p| {
        *p.borrow_mut() = Some(state.config.clone());
    });
    unsafe {
        let _ = PostMessageW(Some(state.dock_hwnd), WM_APP_APPLY_CONFIG, WPARAM(0), LPARAM(0));
    }
}

fn launch_path(_hwnd: HWND, path: &str) {
    crate::platform::app_info::launch_app_async(path.to_string());
}

unsafe extern "system" fn drawer_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TIMER if wparam.0 == DRAWER_ANIM_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), DRAWER_ANIM_TIMER_ID);
            }
            DRAWER_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut()
                    && state.closing
                {
                    state.closing = false;
                    state.visible = false;
                    unsafe { let _ = ShowWindow(hwnd, SW_HIDE); }
                }
            });
            LRESULT(0)
        }
        WM_APP_ICONS_READY => {
            DRAWER_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut()
                    && state.visible && !state.closing
                    && state.icons.upload_ready(&state.d2d_context)
                {
                    render_drawer(state);
                }
            });
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => unsafe {
            DRAWER_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if !state.tracking_mouse {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        let _ = TrackMouseEvent(&mut tme);
                        state.tracking_mouse = true;
                    }
                    let scale = state.dpi as f32 / 96.0;
                    let x_dip = ((lparam.0 & 0xFFFF) as i16 as f32) / scale;
                    let y_dip = (((lparam.0 >> 16) & 0xFFFF) as i16 as f32) / scale;
                    let (hover_add, hover_idx) = hit_test(state, x_dip, y_dip);
                    if hover_add != state.hover_add_btn || hover_idx != state.hovered_idx {
                        state.hover_add_btn = hover_add;
                        state.hovered_idx = hover_idx;
                        render_drawer(state);
                    }
                }
            });
            LRESULT(0)
        },
        WM_MOUSELEAVE => {
            DRAWER_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.tracking_mouse = false;
                    if state.hover_add_btn || state.hovered_idx.is_some() {
                        state.hover_add_btn = false;
                        state.hovered_idx = None;
                        render_drawer(state);
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let mut action_launch: Option<String> = None;
            let mut open_picker = false;
            DRAWER_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    let scale = state.dpi as f32 / 96.0;
                    let x_dip = ((lparam.0 & 0xFFFF) as i16 as f32) / scale;
                    let y_dip = (((lparam.0 >> 16) & 0xFFFF) as i16 as f32) / scale;
                    let (hit_add, hit_idx) = hit_test(state, x_dip, y_dip);
                    if hit_add {
                        state.suppress_deactivate = true;
                        open_picker = true;
                    } else if let Some(idx) = hit_idx {
                        let (_, _, cols) = compute_window_dip_size(state.items.len());
                        let del_r = delete_btn_rect(cell_rect_dip(idx, cols));
                        if x_dip >= del_r.left
                            && x_dip <= del_r.right
                            && y_dip >= del_r.top
                            && y_dip <= del_r.bottom
                            && idx < state.config.drawer_paths.len()
                        {
                            state.config.drawer_paths.remove(idx);
                            state.items = build_items(&state.config.drawer_paths);
                            state.hovered_idx = None;
                            sync_config_to_dock(state);
                            unsafe { resize_and_reposition(state) };
                            render_drawer(state);
                        } else if let Some(item) = state.items.get(idx) {
                            action_launch = Some(item.path.clone());
                        }
                    }
                }
            });

            if open_picker {
                open_app_picker(
                    hwnd,
                    Box::new(|picked| {
                        DRAWER_STATE.with(|slot| {
                            if let Some(state) = slot.borrow_mut().as_mut() {
                                state.suppress_deactivate = false;
                                let key = picked.to_lowercase();
                                if !state
                                    .config
                                    .drawer_paths
                                    .iter()
                                    .any(|p| p.to_lowercase() == key)
                                {
                                    state.config.drawer_paths.push(picked);
                                    state.items = build_items(&state.config.drawer_paths);
                                    sync_config_to_dock(state);
                                    unsafe { resize_and_reposition(state) };
                                    render_drawer(state);
                                }
                            }
                        });
                    }),
                );
            } else if let Some(path) = action_launch {
                launch_path(hwnd, &path);
                close_drawer_window();
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => unsafe {
            let target_idx = DRAWER_STATE.with(|slot| {
                slot.borrow().as_ref().and_then(|state| {
                    let scale = state.dpi as f32 / 96.0;
                    let x_dip = ((lparam.0 & 0xFFFF) as i16 as f32) / scale;
                    let y_dip = (((lparam.0 >> 16) & 0xFFFF) as i16 as f32) / scale;
                    hit_test(state, x_dip, y_dip).1
                })
            });
            let Some(idx) = target_idx else {
                return LRESULT(0);
            };
            let Ok(menu): windows::core::Result<HMENU> = CreatePopupMenu() else {
                return LRESULT(0);
            };
            let _ = AppendMenuW(menu, MF_STRING, 1, w!("打开应用"));
            let _ = AppendMenuW(menu, MF_STRING, 2, w!("移回 Dock 栏"));
            let _ = AppendMenuW(menu, MF_STRING, 3, w!("从展开栏移除"));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            DRAWER_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.suppress_deactivate = true;
                }
            });
            let _ = SetForegroundWindow(hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD,
                pt.x,
                pt.y,
                None,
                hwnd,
                None,
            )
            .0 as usize;
            let _ = DestroyMenu(menu);

            let mut launch_after: Option<String> = None;
            DRAWER_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.suppress_deactivate = false;
                    match cmd {
                        1 => {
                            if let Some(item) = state.items.get(idx) {
                                launch_after = Some(item.path.clone());
                            }
                        }
                        2 => {
                            if idx < state.config.drawer_paths.len() {
                                let moved = state.config.drawer_paths.remove(idx);
                                if !state
                                    .config
                                    .pinned_paths
                                    .iter()
                                    .any(|p| p.eq_ignore_ascii_case(&moved))
                                {
                                    state.config.pinned_paths.push(moved);
                                }
                                state.items = build_items(&state.config.drawer_paths);
                                sync_config_to_dock(state);
                                resize_and_reposition(state);
                                render_drawer(state);
                            }
                        }
                        3 => {
                            if idx < state.config.drawer_paths.len() {
                                state.config.drawer_paths.remove(idx);
                                state.items = build_items(&state.config.drawer_paths);
                                sync_config_to_dock(state);
                                resize_and_reposition(state);
                                render_drawer(state);
                            }
                        }
                        _ => {}
                    }
                }
            });
            if let Some(path) = launch_after {
                launch_path(hwnd, &path);
                close_drawer_window();
            }
            LRESULT(0)
        },
        WM_APP_DROP_PATHS => {
            let paths = take_dropped_paths();
            if !paths.is_empty() {
                DRAWER_STATE.with(|slot| {
                    if let Some(state) = slot.borrow_mut().as_mut() {
                        let mut changed = false;
                        for p in paths {
                            if !state
                                .config
                                .drawer_paths
                                .iter()
                                .any(|e| e.eq_ignore_ascii_case(&p))
                            {
                                state.config.drawer_paths.push(p);
                                changed = true;
                            }
                        }
                        if changed {
                            state.items = build_items(&state.config.drawer_paths);
                            sync_config_to_dock(state);
                            unsafe { resize_and_reposition(state) };
                            render_drawer(state);
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                let should_close = DRAWER_STATE.with(|slot| {
                    slot.borrow()
                        .as_ref()
                        .is_some_and(|s| s.visible && !s.suppress_deactivate)
                });
                if should_close {
                    close_drawer_window();
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                close_drawer_window();
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_CLOSE => {
            close_drawer_window();
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                let _ = KillTimer(Some(hwnd), DRAWER_ANIM_TIMER_ID);
            }
            DRAWER_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().take() {
                    unsafe {
                        if let Ok(dxgi3) = state
                            ._d3d_device
                            .cast::<windows::Win32::Graphics::Dxgi::IDXGIDevice3>()
                        {
                            dxgi3.Trim();
                        }
                        state._d2d_device.ClearResources(0);
                    }
                }
            });
            unsafe {
                let _ = windows::Win32::System::Memory::SetProcessWorkingSetSizeEx(
                    windows::Win32::System::Threading::GetCurrentProcess(),
                    usize::MAX,
                    usize::MAX,
                    Default::default(),
                );
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
