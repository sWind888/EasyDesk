use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
    D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_ROUNDED_RECT, ID2D1Bitmap1, ID2D1DeviceContext,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_WORD_WRAPPING_NO_WRAP,
    IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dwm::{
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_SOURCECLIENTAREAONLY,
    DWM_TNP_VISIBLE, DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmUnregisterThumbnail,
    DwmUpdateThumbnailProperties,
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
    CreateWindowExW, DefWindowProcW, GetWindowRect, IDC_ARROW, IsIconic, KillTimer, LoadCursorW,
    PostMessageW, RegisterClassExW, SW_HIDE, SW_RESTORE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SWP_NOZORDER, SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, SwitchToThisWindow,
    WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT,
    WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{Interface, PCWSTR, Result, w};

use crate::config::AppConfig;
use crate::platform::backdrop::CompositionBackdrop;
use crate::platform::gpu_shared::shared_gpu;

const PREVIEW_CLASS: PCWSTR = w!("EasyDeskWindowPreview");
const WM_MOUSELEAVE: u32 = 0x02A3;
const PREVIEW_HIDE_TIMER_ID: usize = 1;

const PAD_DIP: f32 = 10.0;
const CARD_W_DIP: f32 = 196.0;
const CARD_H_DIP: f32 = 142.0;
const CARD_GAP_DIP: f32 = 8.0;
const HEADER_H_DIP: f32 = 26.0;
const MAX_CARDS: usize = 4;

struct PreviewCard {
    target_hwnd: isize,
    title: String,
    thumb_id: isize,
}

struct PreviewState {
    hwnd: HWND,
    backdrop: CompositionBackdrop,
    swap_chain: IDXGISwapChain1,
    d2d_context: ID2D1DeviceContext,
    target_bitmap: Option<ID2D1Bitmap1>,
    font_title: IDWriteTextFormat,
    font_small: IDWriteTextFormat,
    dpi: u32,
    width_px: i32,
    height_px: i32,
    anchor_x_px: i32,
    dock_top_px: i32,
    work_rect: RECT,
    config: AppConfig,
    exe_key: String,
    cards: Vec<PreviewCard>,
    hovered_idx: Option<usize>,
    tracking_mouse: bool,
    visible: bool,
    closing: bool,
}

thread_local! {
    static PREVIEW_STATE: RefCell<Option<PreviewState>> = const { RefCell::new(None) };
    static PREVIEW_CLASS_REG: RefCell<bool> = const { RefCell::new(false) };
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

pub fn preview_window_rect() -> Option<RECT> {
    PREVIEW_STATE.with(|s| {
        s.borrow().as_ref().and_then(|st| {
            if !st.visible || st.closing {
                return None;
            }
            let mut r = RECT::default();
            if unsafe { GetWindowRect(st.hwnd, &mut r).is_ok() } {
                Some(r)
            } else {
                None
            }
        })
    })
}

pub fn is_preview_open_for(exe_key: &str) -> bool {
    PREVIEW_STATE.with(|s| {
        s.borrow()
            .as_ref()
            .is_some_and(|st| st.visible && !st.closing && st.exe_key == exe_key)
    })
}

pub fn close_preview_window() {
    PREVIEW_STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut()
            && st.visible
            && !st.closing
        {
            st.closing = true;
            unregister_all_thumbs(st);
            let ax = local_anchor_x(st);
            let _ = st.backdrop.animate_popup(ax, st.height_px as f32, false);
            unsafe {
                let _ = SetTimer(Some(st.hwnd), PREVIEW_HIDE_TIMER_ID, 185, None);
            }
        }
    });
}

fn local_anchor_x(state: &PreviewState) -> f32 {
    let mut r = RECT::default();
    if unsafe { GetWindowRect(state.hwnd, &mut r).is_ok() } {
        ((state.anchor_x_px - r.left) as f32).clamp(24.0, (state.width_px as f32 - 24.0).max(24.0))
    } else {
        state.width_px as f32 * 0.5
    }
}

fn compute_size_dip(count: usize) -> (f32, f32) {
    let n = count.clamp(1, MAX_CARDS) as f32;
    let w = PAD_DIP * 2.0 + n * CARD_W_DIP + (n - 1.0).max(0.0) * CARD_GAP_DIP;
    let h = PAD_DIP * 2.0 + CARD_H_DIP;
    (w, h)
}

fn card_rect_dip(idx: usize) -> D2D_RECT_F {
    let left = PAD_DIP + (idx as f32) * (CARD_W_DIP + CARD_GAP_DIP);
    D2D_RECT_F {
        left,
        top: PAD_DIP,
        right: left + CARD_W_DIP,
        bottom: PAD_DIP + CARD_H_DIP,
    }
}

fn close_btn_rect_dip(card: D2D_RECT_F) -> D2D_RECT_F {
    D2D_RECT_F {
        left: card.right - 22.0,
        top: card.top + 4.0,
        right: card.right - 4.0,
        bottom: card.top + 22.0,
    }
}

fn unregister_all_thumbs(state: &mut PreviewState) {
    for c in &mut state.cards {
        if c.thumb_id != 0 {
            unsafe {
                let _ = DwmUnregisterThumbnail(c.thumb_id);
            }
            c.thumb_id = 0;
        }
    }
}

fn register_and_layout_thumbs(state: &mut PreviewState) {
    unregister_all_thumbs(state);
    let scale = state.dpi as f32 / 96.0;
    for (idx, card) in state.cards.iter_mut().enumerate() {
        let src = HWND(card.target_hwnd as *mut _);
        let Ok(thumb_id) = (unsafe { DwmRegisterThumbnail(state.hwnd, src) }) else {
            continue;
        };
        card.thumb_id = thumb_id;
        let c = card_rect_dip(idx);
        let area_l = ((c.left + 6.0) * scale).round() as i32;
        let area_t = ((c.top + HEADER_H_DIP + 2.0) * scale).round() as i32;
        let area_r = ((c.right - 6.0) * scale).round() as i32;
        let area_b = ((c.bottom - 6.0) * scale).round() as i32;
        let area_w = (area_r - area_l).max(1) as f32;
        let area_h = (area_b - area_t).max(1) as f32;

        let src_sz = unsafe { DwmQueryThumbnailSourceSize(thumb_id).unwrap_or(SIZE { cx: 16, cy: 9 }) };
        let (dst_l, dst_t, dst_r, dst_b) = if src_sz.cx > 0 && src_sz.cy > 0 {
            let ratio = (area_w / src_sz.cx as f32).min(area_h / src_sz.cy as f32);
            let w = (src_sz.cx as f32 * ratio).round() as i32;
            let h = (src_sz.cy as f32 * ratio).round() as i32;
            let ox = area_l + ((area_w as i32 - w) / 2).max(0);
            let oy = area_t + ((area_h as i32 - h) / 2).max(0);
            (ox, oy, ox + w.max(1), oy + h.max(1))
        } else {
            (area_l, area_t, area_r, area_b)
        };

        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION
                | DWM_TNP_VISIBLE
                | DWM_TNP_OPACITY
                | DWM_TNP_SOURCECLIENTAREAONLY,
            rcDestination: RECT {
                left: dst_l,
                top: dst_t,
                right: dst_r,
                bottom: dst_b,
            },
            opacity: 255,
            fVisible: true.into(),
            fSourceClientAreaOnly: false.into(),
            ..Default::default()
        };
        unsafe {
            let _ = DwmUpdateThumbnailProperties(thumb_id, &props);
        }
    }
}

pub fn open_preview_window(
    dock_hwnd: HWND,
    anchor_x_px: i32,
    dock_top_px: i32,
    work_rect: RECT,
    config: AppConfig,
    exe_key: String,
    windows: Vec<(isize, String)>,
) {
    if windows.is_empty() {
        return;
    }
    let cards: Vec<PreviewCard> = windows
        .into_iter()
        .take(MAX_CARDS)
        .map(|(h, title)| PreviewCard {
            target_hwnd: h,
            title: if title.is_empty() {
                "窗口".to_string()
            } else {
                title
            },
            thumb_id: 0,
        })
        .collect();

    let reused = PREVIEW_STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            unsafe {
                let _ = KillTimer(Some(st.hwnd), PREVIEW_HIDE_TIMER_ID);
            }
            let same_open = st.visible && !st.closing && st.exe_key == exe_key;
            unregister_all_thumbs(st);
            st.anchor_x_px = anchor_x_px;
            st.dock_top_px = dock_top_px;
            st.work_rect = work_rect;
            st.exe_key = exe_key.clone();
            st.cards = cards.iter().map(|c| PreviewCard {
                target_hwnd: c.target_hwnd,
                title: c.title.clone(),
                thumb_id: 0,
            }).collect();
            st.config = config.clone();
            let _ = st.backdrop.set_popup_tint(
                st.config.tint_alpha,
                st.config.tint_r,
                st.config.tint_g,
                st.config.tint_b,
            );
            st.hovered_idx = None;
            st.closing = false;
            st.visible = true;
            unsafe {
                resize_and_reposition(st);
            }
            render_preview(st);
            register_and_layout_thumbs(st);
            if !same_open {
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
    let _ = create_preview_internal(
        dock_hwnd,
        anchor_x_px,
        dock_top_px,
        work_rect,
        config,
        exe_key,
        cards,
    );
}

fn create_preview_internal(
    dock_hwnd: HWND,
    anchor_x_px: i32,
    dock_top_px: i32,
    work_rect: RECT,
    config: AppConfig,
    exe_key: String,
    cards: Vec<PreviewCard>,
) -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        PREVIEW_CLASS_REG.with(|reg| {
            if !*reg.borrow() {
                let wc = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(preview_wnd_proc),
                    hInstance: instance.into(),
                    hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                    lpszClassName: PREVIEW_CLASS,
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
        let (dip_w, dip_h) = compute_size_dip(cards.len());
        let width_px = (dip_w * scale).round() as i32;
        let height_px = (dip_h * scale).round() as i32;
        let gap_px = (10.0 * scale).round() as i32;
        let x = (anchor_x_px - width_px / 2)
            .clamp(work_rect.left + 8, (work_rect.right - width_px - 8).max(work_rect.left + 8));
        let y = (dock_top_px - height_px - gap_px).max(work_rect.top + 8);

        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
            PREVIEW_CLASS,
            w!("窗口预览"),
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

        let gpu = shared_gpu()?;
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width_px.max(1) as u32,
            Height: height_px.max(1) as u32,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            ..Default::default()
        };
        let swap_chain = gpu
            .dxgi_factory
            .CreateSwapChainForComposition(&gpu.d3d_device, &desc, None)?;
        let swap_unk: windows::core::IUnknown = swap_chain.cast()?;
        let d2d_context = gpu
            .d2d_device
            .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
        d2d_context.SetDpi(dpi as f32, dpi as f32);

        let backdrop = CompositionBackdrop::new(
            hwnd,
            width_px as f32,
            height_px as f32,
            14.0 * scale,
            &swap_unk,
        )?;
        let _ = backdrop.set_popup_tint(config.tint_alpha, config.tint_r, config.tint_g, config.tint_b);

        let font_title = create_format(&gpu.dwrite_factory, 11.5)?;
        let font_small = create_format(&gpu.dwrite_factory, 11.5)?;

        let mut state = PreviewState {
            hwnd,
            backdrop,
            swap_chain,
            d2d_context,
            target_bitmap: None,
            font_title,
            font_small,
            dpi,
            width_px,
            height_px,
            anchor_x_px,
            dock_top_px,
            work_rect,
            config,
            exe_key,
            cards,
            hovered_idx: None,
            tracking_mouse: false,
            visible: true,
            closing: false,
        };
        bind_target(&mut state)?;
        render_preview(&mut state);
        register_and_layout_thumbs(&mut state);
        let ax = local_anchor_x(&state);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = state.backdrop.animate_popup(ax, state.height_px as f32, true);

        PREVIEW_STATE.with(|slot| {
            *slot.borrow_mut() = Some(state);
        });
        Ok(())
    }
}

unsafe fn create_format(factory: &IDWriteFactory, size: f32) -> Result<IDWriteTextFormat> {
    unsafe {
        let fmt = factory.CreateTextFormat(
            w!("Microsoft YaHei UI"),
            None,
            DWRITE_FONT_WEIGHT_MEDIUM,
            DWRITE_FONT_STYLE_NORMAL,
            windows::Win32::Graphics::DirectWrite::DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!("zh-CN"),
        )?;
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        Ok(fmt)
    }
}

unsafe fn bind_target(state: &mut PreviewState) -> Result<()> {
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

unsafe fn resize_and_reposition(state: &mut PreviewState) {
    let scale = state.dpi as f32 / 96.0;
    let (dip_w, dip_h) = compute_size_dip(state.cards.len());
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
                .update_layout(new_w as f32, new_h as f32, 14.0 * scale);
            let _ = bind_target(state);
        }
    }
}

fn render_preview(state: &PreviewState) {
    let is_dark = state.config.glass_content_theme().is_dark();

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

        let _ = state.font_title.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        let _ = state.font_small.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);

        for (idx, card) in state.cards.iter().enumerate() {
            let c = card_rect_dip(idx);
            if state.hovered_idx == Some(idx) {
                state.d2d_context.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: c,
                        radiusX: 10.0,
                        radiusY: 10.0,
                    },
                    &hover_brush,
                );
            }
            let title_w = to_wide(&card.title);
            state.d2d_context.DrawText(
                &title_w[..title_w.len() - 1],
                &state.font_title,
                &D2D_RECT_F {
                    left: c.left + 8.0,
                    top: c.top + 3.0,
                    right: c.right - 26.0,
                    bottom: c.top + HEADER_H_DIP,
                },
                &text_primary,
                windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
                windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
            );

            if state.hovered_idx == Some(idx) {
                let btn = close_btn_rect_dip(c);
                let del_bg = state
                    .d2d_context
                    .CreateSolidColorBrush(
                        &D2D1_COLOR_F { r: 0.88, g: 0.24, b: 0.24, a: 0.86 },
                        None,
                    )
                    .unwrap();
                let del_fg = state
                    .d2d_context
                    .CreateSolidColorBrush(
                        &D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.98 },
                        None,
                    )
                    .unwrap();
                state.d2d_context.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: btn,
                        radiusX: 9.0,
                        radiusY: 9.0,
                    },
                    &del_bg,
                );
                let x_w = to_wide("×");
                state.d2d_context.DrawText(
                    &x_w[..x_w.len() - 1],
                    &state.font_small,
                    &btn,
                    &del_fg,
                    windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_NONE,
                    windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        let _ = state.d2d_context.EndDraw(None, None);
        let _ = state.swap_chain.Present(1, DXGI_PRESENT(0));
    }
}

fn hit_card(state: &PreviewState, x_dip: f32, y_dip: f32) -> Option<usize> {
    for idx in 0..state.cards.len() {
        let c = card_rect_dip(idx);
        if x_dip >= c.left && x_dip <= c.right && y_dip >= c.top && y_dip <= c.bottom {
            return Some(idx);
        }
    }
    None
}

unsafe extern "system" fn preview_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TIMER if wparam.0 == PREVIEW_HIDE_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), PREVIEW_HIDE_TIMER_ID);
            }
            PREVIEW_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut()
                    && state.closing
                {
                    state.closing = false;
                    state.visible = false;
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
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
            PREVIEW_STATE.with(|slot| {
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
                    let hit = hit_card(state, x_dip, y_dip);
                    if hit != state.hovered_idx {
                        state.hovered_idx = hit;
                        render_preview(state);
                    }
                }
            });
            LRESULT(0)
        },
        WM_MOUSELEAVE => {
            PREVIEW_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.tracking_mouse = false;
                    if state.hovered_idx.is_some() {
                        state.hovered_idx = None;
                        render_preview(state);
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let mut activate_hwnd: Option<isize> = None;
            let mut close_target: Option<isize> = None;
            let mut close_popup = false;
            PREVIEW_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    let scale = state.dpi as f32 / 96.0;
                    let x_dip = ((lparam.0 & 0xFFFF) as i16 as f32) / scale;
                    let y_dip = (((lparam.0 >> 16) & 0xFFFF) as i16 as f32) / scale;
                    if let Some(idx) = hit_card(state, x_dip, y_dip) {
                        let c = card_rect_dip(idx);
                        let btn = close_btn_rect_dip(c);
                        if x_dip >= btn.left
                            && x_dip <= btn.right
                            && y_dip >= btn.top
                            && y_dip <= btn.bottom
                        {
                            close_target = Some(state.cards[idx].target_hwnd);
                            unregister_all_thumbs(state);
                            state.cards.remove(idx);
                            if state.cards.is_empty() {
                                close_popup = true;
                            } else {
                                state.hovered_idx = None;
                                unsafe { resize_and_reposition(state) };
                                render_preview(state);
                                register_and_layout_thumbs(state);
                            }
                        } else {
                            activate_hwnd = Some(state.cards[idx].target_hwnd);
                            close_popup = true;
                        }
                    }
                }
            });
            if let Some(h) = close_target {
                unsafe {
                    let _ = PostMessageW(Some(HWND(h as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            if let Some(h) = activate_hwnd {
                let target = HWND(h as *mut _);
                unsafe {
                    if IsIconic(target).as_bool() {
                        let _ = ShowWindow(target, SW_RESTORE);
                    }
                    if !SetForegroundWindow(target).as_bool() {
                        SwitchToThisWindow(target, true);
                    }
                }
            }
            if close_popup {
                close_preview_window();
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                close_preview_window();
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_CLOSE => {
            close_preview_window();
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                let _ = KillTimer(Some(hwnd), PREVIEW_HIDE_TIMER_ID);
            }
            PREVIEW_STATE.with(|slot| {
                if let Some(mut state) = slot.borrow_mut().take() {
                    unregister_all_thumbs(&mut state);
                }
            });
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
