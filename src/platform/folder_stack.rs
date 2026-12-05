use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::time::SystemTime;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
    D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
    D2D1_ROUNDED_RECT, ID2D1Bitmap1, ID2D1DeviceContext,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_WORD_WRAPPING_NO_WRAP, IDWriteFactory, IDWriteTextFormat,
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
    CreateWindowExW, DefWindowProcW, GetWindowRect, IDC_ARROW, KillTimer, LoadCursorW,
    RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER, SetTimer,
    SetWindowPos, ShowWindow, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_PAINT, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{Interface, PCWSTR, Result, w};
use windows_numerics::Vector2;

use crate::config::AppConfig;
use crate::platform::app_info::launch_app_async;
use crate::platform::backdrop::CompositionBackdrop;
use crate::platform::gpu_shared::shared_gpu;
use crate::platform::icons::extract_exe_icon;

const FOLDER_STACK_CLASS: PCWSTR = w!("EasyDeskFolderStack");
const WM_MOUSELEAVE: u32 = 0x02A3;
const STACK_HIDE_TIMER_ID: usize = 1;

const STACK_W_DIP: f32 = 286.0;
const PAD_DIP: f32 = 12.0;
const HEADER_H_DIP: f32 = 34.0;
const ROW_H_DIP: f32 = 32.0;
const MAX_ENTRIES: usize = 10;

struct FolderEntry {
    path: String,
    name: String,
}

struct FolderStackState {
    hwnd: HWND,
    backdrop: CompositionBackdrop,
    swap_chain: IDXGISwapChain1,
    d2d_context: ID2D1DeviceContext,
    target_bitmap: Option<ID2D1Bitmap1>,
    font_title: IDWriteTextFormat,
    font_row: IDWriteTextFormat,
    font_small: IDWriteTextFormat,
    dpi: u32,
    width_px: i32,
    height_px: i32,
    anchor_x_px: i32,
    dock_top_px: i32,
    work_rect: RECT,
    config: AppConfig,
    folder_path: String,
    folder_title: String,
    entries: Vec<FolderEntry>,
    icons: HashMap<String, Option<ID2D1Bitmap1>>,
    open_btn_rect: D2D_RECT_F,
    hover_open_btn: bool,
    hovered_idx: Option<usize>,
    tracking_mouse: bool,
    visible: bool,
    closing: bool,
}

thread_local! {
    static STACK_STATE: RefCell<Option<FolderStackState>> = const { RefCell::new(None) };
    static STACK_CLASS_REG: RefCell<bool> = const { RefCell::new(false) };
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

pub fn folder_stack_rect() -> Option<RECT> {
    STACK_STATE.with(|s| {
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

pub fn is_folder_stack_open_for(folder_path: &str) -> bool {
    STACK_STATE.with(|s| {
        s.borrow().as_ref().is_some_and(|st| {
            st.visible && !st.closing && st.folder_path.eq_ignore_ascii_case(folder_path)
        })
    })
}

pub fn close_folder_stack() {
    STACK_STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut()
            && st.visible
            && !st.closing
        {
            st.closing = true;
            let ax = local_anchor_x(st);
            let _ = st.backdrop.animate_popup(ax, st.height_px as f32, false);
            unsafe {
                let _ = SetTimer(Some(st.hwnd), STACK_HIDE_TIMER_ID, 185, None);
            }
        }
    });
}

fn local_anchor_x(state: &FolderStackState) -> f32 {
    let mut r = RECT::default();
    if unsafe { GetWindowRect(state.hwnd, &mut r).is_ok() } {
        ((state.anchor_x_px - r.left) as f32).clamp(24.0, (state.width_px as f32 - 24.0).max(24.0))
    } else {
        state.width_px as f32 * 0.5
    }
}

fn list_recent_entries(folder_path: &str) -> Vec<FolderEntry> {
    let Ok(rd) = std::fs::read_dir(folder_path) else {
        return Vec::new();
    };
    let mut items: Vec<(SystemTime, FolderEntry)> = Vec::new();
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.is_empty() || name.starts_with('.') || name.eq_ignore_ascii_case("desktop.ini") {
            continue;
        }
        let mtime = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        items.push((
            mtime,
            FolderEntry {
                path: entry.path().to_string_lossy().to_string(),
                name,
            },
        ));
    }
    items.sort_by(|a, b| b.0.cmp(&a.0));
    items
        .into_iter()
        .take(MAX_ENTRIES)
        .map(|(_, e)| e)
        .collect()
}

fn compute_size_dip(count: usize) -> (f32, f32) {
    let rows = count.max(1) as f32;
    let h = PAD_DIP + HEADER_H_DIP + rows * ROW_H_DIP + PAD_DIP;
    (STACK_W_DIP, h)
}

fn row_rect_dip(idx: usize) -> D2D_RECT_F {
    let top = PAD_DIP + HEADER_H_DIP + (idx as f32) * ROW_H_DIP;
    D2D_RECT_F {
        left: PAD_DIP,
        top,
        right: STACK_W_DIP - PAD_DIP,
        bottom: top + ROW_H_DIP,
    }
}

pub fn open_folder_stack(
    dock_hwnd: HWND,
    anchor_x_px: i32,
    dock_top_px: i32,
    work_rect: RECT,
    config: AppConfig,
    folder_path: String,
) {
    let folder_title = Path::new(&folder_path)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&folder_path)
        .to_string();
    let entries = list_recent_entries(&folder_path);

    let reused = STACK_STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            unsafe {
                let _ = KillTimer(Some(st.hwnd), STACK_HIDE_TIMER_ID);
            }
            let same_open =
                st.visible && !st.closing && st.folder_path.eq_ignore_ascii_case(&folder_path);
            st.anchor_x_px = anchor_x_px;
            st.dock_top_px = dock_top_px;
            st.work_rect = work_rect;
            st.folder_path = folder_path.clone();
            st.folder_title = folder_title.clone();
            st.entries = entries
                .iter()
                .map(|e| FolderEntry {
                    path: e.path.clone(),
                    name: e.name.clone(),
                })
                .collect();
            st.config = config.clone();
            let _ = st.backdrop.set_popup_tint(
                st.config.tint_alpha,
                st.config.tint_r,
                st.config.tint_g,
                st.config.tint_b,
            );
            st.hovered_idx = None;
            st.hover_open_btn = false;
            st.closing = false;
            st.visible = true;
            unsafe {
                resize_and_reposition(st);
            }
            render_stack(st);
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
    let _ = create_stack_internal(
        dock_hwnd,
        anchor_x_px,
        dock_top_px,
        work_rect,
        config,
        folder_path,
        folder_title,
        entries,
    );
}

fn create_stack_internal(
    dock_hwnd: HWND,
    anchor_x_px: i32,
    dock_top_px: i32,
    work_rect: RECT,
    config: AppConfig,
    folder_path: String,
    folder_title: String,
    entries: Vec<FolderEntry>,
) -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        STACK_CLASS_REG.with(|reg| {
            if !*reg.borrow() {
                let wc = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(stack_wnd_proc),
                    hInstance: instance.into(),
                    hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                    lpszClassName: FOLDER_STACK_CLASS,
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
        let (dip_w, dip_h) = compute_size_dip(entries.len());
        let width_px = (dip_w * scale).round() as i32;
        let height_px = (dip_h * scale).round() as i32;
        let gap_px = (10.0 * scale).round() as i32;
        let x = (anchor_x_px - width_px / 2)
            .clamp(work_rect.left + 8, (work_rect.right - width_px - 8).max(work_rect.left + 8));
        let y = (dock_top_px - height_px - gap_px).max(work_rect.top + 8);

        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
            FOLDER_STACK_CLASS,
            w!("文件夹堆栈"),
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
            16.0 * scale,
            &swap_unk,
        )?;
        let _ = backdrop.set_popup_tint(config.tint_alpha, config.tint_r, config.tint_g, config.tint_b);

        let font_title = create_format(&gpu.dwrite_factory, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let font_row = create_format(&gpu.dwrite_factory, 12.0, DWRITE_FONT_WEIGHT_MEDIUM)?;
        let font_small = create_format(&gpu.dwrite_factory, 11.0, DWRITE_FONT_WEIGHT_MEDIUM)?;

        let mut state = FolderStackState {
            hwnd,
            backdrop,
            swap_chain,
            d2d_context,
            target_bitmap: None,
            font_title,
            font_row,
            font_small,
            dpi,
            width_px,
            height_px,
            anchor_x_px,
            dock_top_px,
            work_rect,
            config,
            folder_path,
            folder_title,
            entries,
            icons: HashMap::new(),
            open_btn_rect: D2D_RECT_F::default(),
            hover_open_btn: false,
            hovered_idx: None,
            tracking_mouse: false,
            visible: true,
            closing: false,
        };
        bind_target(&mut state)?;
        render_stack(&mut state);
        let ax = local_anchor_x(&state);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = state.backdrop.animate_popup(ax, state.height_px as f32, true);

        STACK_STATE.with(|slot| {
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
        let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        Ok(fmt)
    }
}

unsafe fn bind_target(state: &mut FolderStackState) -> Result<()> {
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

unsafe fn resize_and_reposition(state: &mut FolderStackState) {
    let scale = state.dpi as f32 / 96.0;
    let (dip_w, dip_h) = compute_size_dip(state.entries.len());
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
                .update_layout(new_w as f32, new_h as f32, 16.0 * scale);
            let _ = bind_target(state);
        }
    }
}

fn ensure_icon(state: &mut FolderStackState, path: &str) {
    let key = path.to_lowercase();
    if state.icons.contains_key(&key) {
        return;
    }
    if state.icons.len() > 64 {
        state.icons.clear();
    }
    let bmp = extract_exe_icon(path).and_then(|icon| unsafe {
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        state
            .d2d_context
            .CreateBitmap(
                D2D_SIZE_U {
                    width: icon.width,
                    height: icon.height,
                },
                Some(icon.bgra_premultiplied.as_ptr() as *const _),
                icon.width * 4,
                &props,
            )
            .ok()
    });
    state.icons.insert(key, bmp);
}

fn render_stack(state: &mut FolderStackState) {
    let paths: Vec<String> = state.entries.iter().map(|e| e.path.clone()).collect();
    for p in &paths {
        ensure_icon(state, p);
    }

    let scale = state.dpi as f32 / 96.0;
    let dip_w = state.width_px as f32 / scale;
    let is_dark = state.config.glass_content_theme().is_dark();

    let open_rect = D2D_RECT_F {
        left: dip_w - PAD_DIP - 74.0,
        top: PAD_DIP + 1.0,
        right: dip_w - PAD_DIP,
        bottom: PAD_DIP + 24.0,
    };
    state.open_btn_rect = open_rect;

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
                &if state.hover_open_btn {
                    D2D1_COLOR_F { r: 0.22, g: 0.52, b: 0.98, a: 0.90 }
                } else if is_dark {
                    D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.12 }
                } else {
                    D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.07 }
                },
                None,
            )
            .unwrap();

        let _ = state.font_title.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        let title_w = to_wide(&state.folder_title);
        state.d2d_context.DrawText(
            &title_w[..title_w.len() - 1],
            &state.font_title,
            &D2D_RECT_F {
                left: PAD_DIP + 2.0,
                top: PAD_DIP,
                right: open_rect.left - 8.0,
                bottom: PAD_DIP + 25.0,
            },
            &text_primary,
            windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
            windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
        );

        state.d2d_context.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: open_rect,
                radiusX: 7.0,
                radiusY: 7.0,
            },
            &btn_brush,
        );
        let _ = state.font_small.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let open_w = to_wide("打开文件夹");
        let btn_fg = if state.hover_open_btn {
            state
                .d2d_context
                .CreateSolidColorBrush(&D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }, None)
                .unwrap()
        } else {
            text_primary.clone()
        };
        state.d2d_context.DrawText(
            &open_w[..open_w.len() - 1],
            &state.font_small,
            &open_rect,
            &btn_fg,
            windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_NONE,
            windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
        );

        state.d2d_context.DrawLine(
            Vector2 { X: PAD_DIP, Y: PAD_DIP + 29.0 },
            Vector2 { X: dip_w - PAD_DIP, Y: PAD_DIP + 29.0 },
            &hover_brush,
            1.0,
            None,
        );

        if state.entries.is_empty() {
            let _ = state.font_row.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let empty_w = to_wide("空文件夹");
            state.d2d_context.DrawText(
                &empty_w[..empty_w.len() - 1],
                &state.font_row,
                &row_rect_dip(0),
                &text_muted,
                windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_NONE,
                windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
            );
        } else {
            let _ = state.font_row.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            for (idx, entry) in state.entries.iter().enumerate() {
                let r = row_rect_dip(idx);
                if state.hovered_idx == Some(idx) {
                    state.d2d_context.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: r,
                            radiusX: 8.0,
                            radiusY: 8.0,
                        },
                        &hover_brush,
                    );
                }
                let icon_sz = 20.0;
                let icon_top = r.top + (ROW_H_DIP - icon_sz) * 0.5;
                let icon_dest = D2D_RECT_F {
                    left: r.left + 6.0,
                    top: icon_top,
                    right: r.left + 6.0 + icon_sz,
                    bottom: icon_top + icon_sz,
                };
                if let Some(Some(bmp)) = state.icons.get(&entry.path.to_lowercase()) {
                    state.d2d_context.DrawBitmap(
                        bmp,
                        Some(&icon_dest),
                        1.0,
                        D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                        None,
                        None,
                    );
                }
                let name_w = to_wide(&entry.name);
                state.d2d_context.DrawText(
                    &name_w[..name_w.len() - 1],
                    &state.font_row,
                    &D2D_RECT_F {
                        left: r.left + 32.0,
                        top: r.top,
                        right: r.right - 6.0,
                        bottom: r.bottom,
                    },
                    &text_primary,
                    windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        let _ = state.d2d_context.EndDraw(None, None);
        let _ = state.swap_chain.Present(1, DXGI_PRESENT(0));
    }
}

fn hit_test(state: &FolderStackState, x_dip: f32, y_dip: f32) -> (bool, Option<usize>) {
    let b = state.open_btn_rect;
    if x_dip >= b.left && x_dip <= b.right && y_dip >= b.top && y_dip <= b.bottom {
        return (true, None);
    }
    for idx in 0..state.entries.len() {
        let r = row_rect_dip(idx);
        if x_dip >= r.left && x_dip <= r.right && y_dip >= r.top && y_dip <= r.bottom {
            return (false, Some(idx));
        }
    }
    (false, None)
}

unsafe extern "system" fn stack_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TIMER if wparam.0 == STACK_HIDE_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), STACK_HIDE_TIMER_ID);
            }
            STACK_STATE.with(|slot| {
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
            STACK_STATE.with(|slot| {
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
                    let (h_btn, h_idx) = hit_test(state, x_dip, y_dip);
                    if h_btn != state.hover_open_btn || h_idx != state.hovered_idx {
                        state.hover_open_btn = h_btn;
                        state.hovered_idx = h_idx;
                        render_stack(state);
                    }
                }
            });
            LRESULT(0)
        },
        WM_MOUSELEAVE => {
            STACK_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.tracking_mouse = false;
                    if state.hover_open_btn || state.hovered_idx.is_some() {
                        state.hover_open_btn = false;
                        state.hovered_idx = None;
                        render_stack(state);
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let mut open_target: Option<String> = None;
            STACK_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    let scale = state.dpi as f32 / 96.0;
                    let x_dip = ((lparam.0 & 0xFFFF) as i16 as f32) / scale;
                    let y_dip = (((lparam.0 >> 16) & 0xFFFF) as i16 as f32) / scale;
                    let (h_btn, h_idx) = hit_test(state, x_dip, y_dip);
                    if h_btn {
                        open_target = Some(state.folder_path.clone());
                    } else if let Some(idx) = h_idx
                        && let Some(entry) = state.entries.get(idx)
                    {
                        open_target = Some(entry.path.clone());
                    }
                }
            });
            if let Some(path) = open_target {
                launch_app_async(path);
                close_folder_stack();
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                close_folder_stack();
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_CLOSE => {
            close_folder_stack();
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                let _ = KillTimer(Some(hwnd), STACK_HIDE_TIMER_ID);
            }
            STACK_STATE.with(|slot| {
                *slot.borrow_mut() = None;
            });
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
