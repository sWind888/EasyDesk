use std::cell::RefCell;
use std::ffi::{OsStr, c_void};
use std::os::windows::ffi::OsStrExt;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
    D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ROUNDED_RECT,
    ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CAPTION_COLOR, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_TEXT_COLOR,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMSBT_MAINWINDOW, DWMWCP_ROUND,
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGISurface, IDXGISwapChain1,
};
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect,
    GetSystemMetrics, IDC_ARROW, IsIconic, IsWindowVisible, LoadCursorW, PostMessageW, RegisterClassExW, SM_CXSCREEN,
    SM_CYSCREEN, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow, WM_APP, WM_CAPTURECHANGED,
    WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT,
    WM_SETTINGCHANGE, WM_SIZE, WNDCLASSEXW, WS_CAPTION, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
};
use windows::core::{Interface, PCWSTR, Result, w};

use crate::config::{AppConfig, AutoHideMode, GlassTheme, IconTileStyle, TaskbarMode, is_system_dark_mode};
use crate::platform::autostart::{is_autostart_enabled, set_autostart_enabled};
use crate::platform::backdrop::CompositionBackdrop;

pub const WM_APP_APPLY_CONFIG: u32 = WM_APP + 3;
const SETTINGS_CLASS: PCWSTR = w!("EasyDesk.ModernSettingsWindow");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsCategory {
    Appearance,
    Animation,
    Theme,
    General,
}

impl SettingsCategory {
    fn label(self) -> &'static str {
        match self {
            Self::Appearance => "外观与尺寸",
            Self::Animation => "动画与手感",
            Self::Theme => "材质与图标",
            Self::General => "通用与系统",
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum SliderKind {
    Height,
    BottomMargin,
    CornerRadius,
    IconSize,
    TintAlpha,
    HoverScale,
    AnimStiffness,
    AnimDamping,
    HoverSpread,
}

#[derive(Debug, Clone, Copy)]
enum HitAction {
    Category(SettingsCategory),
    Slider(SliderKind, D2D_RECT_F, f32, f32),
    Theme(GlassTheme),
    TileStyle(IconTileStyle),
    Taskbar(TaskbarMode),
    AutoHide(AutoHideMode),
    ToggleLaunchBounce,
    ToggleShowRunningUnpinned,
    ToggleWindowPreview,
    ToggleFolderStack,
    ToggleFullscreen,
    ToggleAutostart,
    ToggleStatusBar,
    OpenAppPicker,
    OpenConfigDir,
    ResetDefaults,
    CloseWindow,
}

struct HitTarget {
    rect: D2D_RECT_F,
    action: HitAction,
}

struct SettingsWindowState {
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
    font_section: IDWriteTextFormat,
    font_body: IDWriteTextFormat,
    font_body_semi: IDWriteTextFormat,
    font_small: IDWriteTextFormat,
    font_small_semi: IDWriteTextFormat,
    width: u32,
    height: u32,
    dpi: u32,
    config: AppConfig,
    dark: bool,
    autostart: bool,
    category: SettingsCategory,
    hits: Vec<HitTarget>,
    dragging_slider: Option<(SliderKind, D2D_RECT_F, f32, f32)>,
}

thread_local! {
    static SETTINGS_STATE: RefCell<Option<SettingsWindowState>> = const { RefCell::new(None) };
    static PENDING_CONFIG: RefCell<Option<AppConfig>> = const { RefCell::new(None) };
    static CLASS_REGISTERED: RefCell<bool> = const { RefCell::new(false) };
}

pub fn take_pending_config() -> Option<AppConfig> {
    PENDING_CONFIG.with(|slot| slot.borrow_mut().take())
}

pub fn settings_preview_visible() -> bool {
    SETTINGS_STATE.with(|slot| {
        slot.borrow().as_ref().is_some_and(|state| unsafe {
            IsWindowVisible(state.hwnd).as_bool() && !IsIconic(state.hwnd).as_bool()
        })
    })
}

pub fn close_settings_window() {
    let hwnd = SETTINGS_STATE.with(|slot| slot.borrow().as_ref().map(|state| state.hwnd));
    if let Some(hwnd) = hwnd {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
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

    let _ = create_modern_settings(dock_hwnd, current_config);
}

fn create_modern_settings(dock_hwnd: HWND, current_config: AppConfig) -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let already = CLASS_REGISTERED.with(|c| *c.borrow());
        if !already {
            let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
            let app_icon = windows::Win32::UI::WindowsAndMessaging::LoadIconW(
                Some(instance.into()),
                PCWSTR(1 as *const u16),
            )
            .unwrap_or_default();
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(settings_wnd_proc),
                hInstance: instance.into(),
                hIcon: app_icon,
                hIconSm: app_icon,
                hCursor: cursor,
                lpszClassName: SETTINGS_CLASS,
                ..Default::default()
            };
            if RegisterClassExW(&wc) != 0 {
                CLASS_REGISTERED.with(|c| *c.borrow_mut() = true);
            }
        }

        let dpi_sys = windows::Win32::UI::HiDpi::GetDpiForSystem();
        let sys_scale = if dpi_sys == 0 { 1.0 } else { dpi_sys as f32 / 96.0 };
        let win_w = (760.0 * sys_scale).round() as i32;
        let win_h = (610.0 * sys_scale).round() as i32;
        let screen_w = GetSystemMetrics(SM_CXSCREEN);
        let screen_h = GetSystemMetrics(SM_CYSCREEN);
        let x = (screen_w - win_w) / 2;
        let y = (screen_h - win_h) / 2;

        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let hwnd = CreateWindowExW(
            Default::default(),
            SETTINGS_CLASS,
            w!("EasyDesk 设置"),
            style,
            x,
            y,
            win_w,
            win_h,
            None,
            None,
            Some(instance.into()),
            None,
        )?;

        // Windows 11 原生圆角 + 融合标题栏
        let corner_pref = DWMWCP_ROUND.0;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner_pref as *const _ as *const c_void,
            std::mem::size_of::<i32>() as u32,
        );
        let backdrop_type = DWMSBT_MAINWINDOW.0;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop_type as *const _ as *const c_void,
            std::mem::size_of::<i32>() as u32,
        );
        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);

        let mut cr = RECT::default();
        let _ = GetClientRect(hwnd, &mut cr);
        let width = (cr.right - cr.left).max(1) as u32;
        let height = (cr.bottom - cr.top).max(1) as u32;
        let dpi = {
            let d = GetDpiForWindow(hwnd);
            if d == 0 { 96 } else { d }
        };

        let gpu = crate::platform::gpu_shared::shared_gpu()?;
        let d3d_device = gpu.d3d_device;
        let dxgi_device = gpu.dxgi_device;
        let d2d_factory = gpu.d2d_factory;
        let d2d_device = gpu.d2d_device;
        let d2d_context = d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
        let dxgi_factory = gpu.dxgi_factory;
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width,
            Height: height,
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
        let swap_chain = dxgi_factory.CreateSwapChainForComposition(&dxgi_device, &desc, None)?;
        let swap_unk = swap_chain.cast()?;

        let backdrop =
            CompositionBackdrop::new(hwnd, width as f32, height as f32, 0.0, &swap_unk)?;
        let dark = is_system_dark_mode();
        apply_settings_theme(hwnd, &backdrop, dark);

        let dwrite_factory = gpu.dwrite_factory;
        let font_title = create_format(&dwrite_factory, 24.0, DWRITE_FONT_WEIGHT_BOLD)?;
        let font_section = create_format(&dwrite_factory, 12.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        let font_body = create_format(&dwrite_factory, 14.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        let font_body_semi = create_format(&dwrite_factory, 14.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let font_small = create_format(&dwrite_factory, 12.5, DWRITE_FONT_WEIGHT_NORMAL)?;
        let font_small_semi = create_format(&dwrite_factory, 12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;

        let mut state = SettingsWindowState {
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
            font_section,
            font_body,
            font_body_semi,
            font_small,
            font_small_semi,
            width,
            height,
            dpi,
            config: current_config,
            dark,
            autostart: is_autostart_enabled(),
            category: SettingsCategory::Appearance,
            hits: Vec::new(),
            dragging_slider: None,
        };
        bind_target(&mut state)?;
        render_settings(&mut state);

        SETTINGS_STATE.with(|slot| {
            *slot.borrow_mut() = Some(state);
        });

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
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
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!("zh-CN"),
        )?;
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        Ok(fmt)
    }
}

fn bind_target(state: &mut SettingsWindowState) -> Result<()> {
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

fn draw_text(
    ctx: &ID2D1DeviceContext,
    fmt: &IDWriteTextFormat,
    text: &str,
    rect: D2D_RECT_F,
    brush: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
    align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
) {
    let wide: Vec<u16> = OsStr::new(text).encode_wide().collect();
    unsafe {
        let _ = fmt.SetTextAlignment(align);
        ctx.DrawText(
            &wide,
            fmt,
            &rect,
            brush,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
            windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
        );
    }
}

fn apply_settings_theme(hwnd: HWND, backdrop: &CompositionBackdrop, dark: bool) {
    let dark_mode = i32::from(dark);
    let caption_color: u32 = if dark { 0x001C1818 } else { 0x00F7F2F2 };
    let text_color: u32 = if dark { 0x00F7F2F2 } else { 0x001E1C1C };
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_mode as *const _ as *const c_void,
            std::mem::size_of_val(&dark_mode) as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR,
            &caption_color as *const _ as *const c_void,
            std::mem::size_of_val(&caption_color) as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TEXT_COLOR,
            &text_color as *const _ as *const c_void,
            std::mem::size_of_val(&text_color) as u32,
        );
    }
    let (r, g, b) = if dark { (24, 24, 28) } else { (242, 242, 247) };
    let _ = backdrop.set_tint(225, r, g, b);
}

fn color(rgb: u32, alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 0xff) as f32 / 255.0,
        g: ((rgb >> 8) & 0xff) as f32 / 255.0,
        b: (rgb & 0xff) as f32 / 255.0,
        a: alpha,
    }
}

fn render_settings(state: &mut SettingsWindowState) {
    state.hits.clear();
    let scale = state.dpi as f32 / 96.0;
    let dip_w = state.width as f32 / scale;
    let dip_h = state.height as f32 / scale;

    unsafe {
        let tone = |light, dark| if state.dark { dark } else { light };
        let brush = |rgb, alpha| state.d2d_context.CreateSolidColorBrush(&color(rgb, alpha), None);
        let Ok([
            card_bg, border_brush, text_primary, text_muted, accent_brush,
            accent_text, accent_soft, track_bg, selected_bg, white_brush, green_brush,
        ]) = (|| -> Result<_> {
            Ok([
                brush(tone(0xffffff, 0x28282e), 0.98)?,
                brush(tone(0x303039, 0xffffff), if state.dark { 0.13 } else { 0.12 })?,
                brush(tone(0x202026, 0xf6f6fa), 1.0)?,
                brush(tone(0x60606d, 0xbebec9), 1.0)?,
                brush(tone(0x007aff, 0x0a84ff), 1.0)?,
                brush(tone(0x007aff, 0x4da3ff), 1.0)?,
                brush(tone(0x007aff, 0x0a84ff), if state.dark { 0.20 } else { 0.11 })?,
                brush(tone(0xe6e6ed, 0x383841), 1.0)?,
                brush(tone(0xffffff, 0x55555f), 1.0)?,
                brush(0xffffff, 1.0)?,
                brush(tone(0x34c759, 0x30d158), 1.0)?,
            ])
        })() else {
            return;
        };
        state.d2d_context.BeginDraw();
        state.d2d_context.Clear(Some(&color(tone(0xf2f2f7, 0x18181c), 0.94)));

        let content_x = 28.0;
        let content_r = dip_w - content_x;
        let page_top = 109.0;
        let tabs = [
            SettingsCategory::Appearance,
            SettingsCategory::Animation,
            SettingsCategory::Theme,
            SettingsCategory::General,
        ].map(|category| {
            (category.label(), HitAction::Category(category), state.category == category)
        });
        draw_segmented(
            &state.d2d_context,
            &state.font_body,
            D2D_RECT_F {
                left: content_x,
                top: 16.0,
                right: content_r,
                bottom: 53.0,
            },
            &tabs,
            &track_bg,
            &selected_bg,
            &text_primary,
            &mut state.hits,
        );
        draw_text(
            &state.d2d_context,
            &state.font_title,
            state.category.label(),
            D2D_RECT_F {
                left: content_x,
                top: 60.0,
                right: content_r,
                bottom: 101.0,
            },
            &text_primary,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        );

        match state.category {
            SettingsCategory::Appearance => {
                let quick = D2D_RECT_F {
                    left: content_x,
                    top: page_top,
                    right: content_r,
                    bottom: page_top + 98.0,
                };
                draw_card(&state.d2d_context, quick, &card_bg);

                draw_text(
                    &state.d2d_context,
                    &state.font_body,
                    "主题",
                    D2D_RECT_F {
                        left: quick.left + 16.0,
                        top: quick.top + 16.0,
                        right: quick.left + 120.0,
                        bottom: quick.top + 46.0,
                    },
                    &text_primary,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                );
                let active_theme = state.config.glass_theme.resolve();
                let theme_opts = [
                    ("透明", HitAction::Theme(GlassTheme::Transparent), active_theme == GlassTheme::Transparent),
                    ("浅色磨砂", HitAction::Theme(GlassTheme::Light), active_theme == GlassTheme::Light),
                    ("深色磨砂", HitAction::Theme(GlassTheme::Dark), active_theme == GlassTheme::Dark),
                ];
                draw_segmented(
                    &state.d2d_context,
                    &state.font_small,
                    D2D_RECT_F {
                        left: quick.right - 250.0,
                        top: quick.top + 16.0,
                        right: quick.right - 16.0,
                        bottom: quick.top + 46.0,
                    },
                    &theme_opts,
                    &track_bg,
                    &selected_bg,
                    &text_primary,
                    &mut state.hits,
                );

                draw_row_separator(&state.d2d_context, quick, quick.top + 51.0, &border_brush);

                // 自动隐藏模式
                draw_text(
                    &state.d2d_context,
                    &state.font_body,
                    "自动隐藏模式",
                    D2D_RECT_F {
                        left: quick.left + 16.0,
                        top: quick.top + 56.0,
                        right: quick.left + 130.0,
                        bottom: quick.top + 86.0,
                    },
                    &text_primary,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                );
                let hide_opts = [
                    ("关闭", HitAction::AutoHide(AutoHideMode::Never), state.config.auto_hide == AutoHideMode::Never),
                    ("智能避让", HitAction::AutoHide(AutoHideMode::Smart), state.config.auto_hide == AutoHideMode::Smart),
                    ("总是隐藏", HitAction::AutoHide(AutoHideMode::Always), state.config.auto_hide == AutoHideMode::Always),
                ];
                draw_segmented(
                    &state.d2d_context,
                    &state.font_small,
                    D2D_RECT_F {
                        left: quick.right - 250.0,
                        top: quick.top + 56.0,
                        right: quick.right - 16.0,
                        bottom: quick.top + 86.0,
                    },
                    &hide_opts,
                    &track_bg,
                    &selected_bg,
                    &text_primary,
                    &mut state.hits,
                );

                let card1 = D2D_RECT_F {
                    left: content_x,
                    top: page_top + 110.0,
                    right: content_r,
                    bottom: page_top + 324.0,
                };
                draw_card(&state.d2d_context, card1, &card_bg);

                let sliders = [
                    (SliderKind::Height, "底座高度", state.config.height_dip, 48.0, 104.0, "dp"),
                    (SliderKind::BottomMargin, "底部边距", state.config.bottom_margin_dip, 0.0, 48.0, "dp"),
                    (SliderKind::CornerRadius, "圆角半径", state.config.corner_radius_dip, 0.0, 36.0, "dp"),
                    (SliderKind::IconSize, "图标大小", state.config.icon_size_dip, 28.0, 60.0, "dp"),
                    (SliderKind::HoverScale, "悬停放大", state.config.max_hover_scale * 100.0, 100.0, 160.0, "%"),
                ];
                for (i, (kind, title, val, min_v, max_v, unit)) in sliders.iter().enumerate() {
                    let row_y = card1.top + 14.0 + (i as f32) * 38.0;
                    if i > 0 {
                        draw_row_separator(&state.d2d_context, card1, row_y - 5.0, &border_brush);
                    }
                    draw_slider_row(
                        &state.d2d_context,
                        &state.font_body,
                        &state.font_small,
                        card1,
                        row_y,
                        title,
                        *val,
                        *min_v,
                        *max_v,
                        unit,
                        *kind,
                        &text_primary,
                        &text_muted,
                        &track_bg,
                        &accent_brush,
                        &white_brush,
                        &border_brush,
                        &mut state.hits,
                    );
                }
            }
            SettingsCategory::Animation => {
                let card = D2D_RECT_F {
                    left: content_x,
                    top: page_top,
                    right: content_r,
                    bottom: page_top + 188.0,
                };
                draw_card(&state.d2d_context, card, &card_bg);

                let sliders = [
                    (SliderKind::AnimStiffness, "动画速度 (刚度)", state.config.anim_stiffness, 180.0, 650.0, ""),
                    (SliderKind::AnimDamping, "回弹阻尼", state.config.anim_damping, 14.0, 40.0, ""),
                    (SliderKind::HoverSpread, "悬停波及范围", state.config.hover_spread * 10.0, 12.0, 32.0, ""),
                ];
                for (i, (kind, title, val, min_v, max_v, unit)) in sliders.iter().enumerate() {
                    let row_y = card.top + 16.0 + (i as f32) * 42.0;
                    if i > 0 {
                        draw_row_separator(&state.d2d_context, card, row_y - 7.0, &border_brush);
                    }
                    draw_slider_row(
                        &state.d2d_context,
                        &state.font_body,
                        &state.font_small,
                        card,
                        row_y,
                        title,
                        *val,
                        *min_v,
                        *max_v,
                        unit,
                        *kind,
                        &text_primary,
                        &text_muted,
                        &track_bg,
                        &accent_brush,
                        &white_brush,
                        &border_brush,
                        &mut state.hits,
                    );
                }

                let row_y = card.top + 146.0;
                draw_row_separator(&state.d2d_context, card, row_y - 7.0, &border_brush);
                draw_toggle_row(
                    &state.d2d_context, &state.font_body, card, row_y,
                    "点击未启动应用时弹跳提示", state.config.launch_bounce,
                    HitAction::ToggleLaunchBounce, &text_primary, &track_bg,
                    &green_brush, &white_brush, &mut state.hits,
                );
            }
            SettingsCategory::Theme => {
                let show_frost = state.config.glass_theme != GlassTheme::Transparent;
                let tile_top = page_top + if show_frost { 60.0 } else { 16.0 };
                let card2 = D2D_RECT_F {
                    left: content_x,
                    top: page_top,
                    right: content_r,
                    bottom: tile_top + 50.0,
                };
                draw_card(&state.d2d_context, card2, &card_bg);

                if show_frost {
                    draw_row_separator(&state.d2d_context, card2, tile_top - 7.0, &border_brush);
                    draw_slider_row(
                        &state.d2d_context,
                        &state.font_body,
                        &state.font_small,
                        card2,
                        card2.top + 16.0,
                        "磨砂浓度",
                        state.config.tint_alpha as f32,
                        0.0,
                        180.0,
                        "",
                        SliderKind::TintAlpha,
                        &text_primary,
                        &text_muted,
                        &track_bg,
                        &accent_brush,
                        &white_brush,
                        &border_brush,
                        &mut state.hits,
                    );
                }

                draw_text(
                    &state.d2d_context,
                    &state.font_body,
                    "图标圆角底板",
                    D2D_RECT_F {
                        left: card2.left + 16.0,
                        top: tile_top,
                        right: card2.left + 120.0,
                        bottom: tile_top + 30.0,
                    },
                    &text_primary,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                );
                let tile_opts = [
                    ("自动取色", HitAction::TileStyle(IconTileStyle::AutoAccent), state.config.icon_tile_style == IconTileStyle::AutoAccent),
                    ("珠光白", HitAction::TileStyle(IconTileStyle::PearlWhite), state.config.icon_tile_style == IconTileStyle::PearlWhite),
                    ("深空灰", HitAction::TileStyle(IconTileStyle::DarkSlate), state.config.icon_tile_style == IconTileStyle::DarkSlate),
                ];
                draw_segmented(
                    &state.d2d_context,
                    &state.font_small,
                    D2D_RECT_F {
                        left: card2.right - 250.0,
                        top: tile_top,
                        right: card2.right - 16.0,
                        bottom: tile_top + 30.0,
                    },
                    &tile_opts,
                    &track_bg,
                    &selected_bg,
                    &text_primary,
                    &mut state.hits,
                );
            }
            SettingsCategory::General => {
                let card = D2D_RECT_F {
                    left: content_x,
                    top: page_top,
                    right: content_r,
                    bottom: page_top + 332.0,
                };
                draw_card(&state.d2d_context, card, &card_bg);

                // Windows 原生任务栏控制
                draw_text(
                    &state.d2d_context,
                    &state.font_body,
                    "Windows 任务栏",
                    D2D_RECT_F {
                        left: card.left + 16.0,
                        top: card.top + 16.0,
                        right: card.left + 140.0,
                        bottom: card.top + 46.0,
                    },
                    &text_primary,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                );
                let tb_opts = [
                    ("默认", HitAction::Taskbar(TaskbarMode::Normal), state.config.taskbar_mode != TaskbarMode::AutoHide),
                    ("自动隐藏", HitAction::Taskbar(TaskbarMode::AutoHide), state.config.taskbar_mode == TaskbarMode::AutoHide),
                ];
                draw_segmented(
                    &state.d2d_context,
                    &state.font_small,
                    D2D_RECT_F {
                        left: card.right - 200.0,
                        top: card.top + 16.0,
                        right: card.right - 16.0,
                        bottom: card.top + 46.0,
                    },
                    &tb_opts,
                    &track_bg,
                    &selected_bg,
                    &text_primary,
                    &mut state.hits,
                );

                let toggles = [
                    ("显示未固定的运行中应用", state.config.show_running_unpinned, HitAction::ToggleShowRunningUnpinned),
                    ("多窗口实时缩略图预览", state.config.enable_window_preview, HitAction::ToggleWindowPreview),
                    ("文件夹悬停堆栈展开", state.config.enable_folder_stack, HitAction::ToggleFolderStack),
                    ("全屏游戏/视频时自动隐藏", state.config.hide_when_fullscreen, HitAction::ToggleFullscreen),
                    ("开机自动启动 EasyDesk", state.autostart, HitAction::ToggleAutostart),
                    ("显示顶部类 macOS 信息栏（实验）", state.config.show_status_bar, HitAction::ToggleStatusBar),
                ];
                for (i, (label, on, action)) in toggles.iter().enumerate() {
                    let row_y = card.top + 60.0 + (i as f32) * 38.0;
                    draw_row_separator(&state.d2d_context, card, row_y - 5.0, &border_brush);
                    draw_toggle_row(
                        &state.d2d_context, &state.font_body, card, row_y,
                        label, *on, *action, &text_primary, &track_bg,
                        &green_brush, &white_brush, &mut state.hits,
                    );
                }

                // 添加商店/开始菜单应用按钮行
                let picker_y = card.top + 292.0;
                draw_row_separator(&state.d2d_context, card, picker_y - 7.0, &border_brush);
                draw_text(
                    &state.d2d_context,
                    &state.font_body,
                    "添加商店 / 开始菜单应用",
                    D2D_RECT_F {
                        left: card.left + 16.0,
                        top: picker_y,
                        right: card.right - 130.0,
                        bottom: picker_y + 30.0,
                    },
                    &text_primary,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                );
                draw_button(
                    &state.d2d_context,
                    &state.font_small,
                    "选择应用...",
                    D2D_RECT_F {
                        left: card.right - 120.0,
                        top: picker_y,
                        right: card.right - 16.0,
                        bottom: picker_y + 28.0,
                    },
                    &accent_soft,
                    &accent_text,
                    HitAction::OpenAppPicker,
                    &mut state.hits,
                );
            }
        }

        // 3. 底部操作按钮栏
        let btn_y = dip_h - 50.0;
        draw_button(
            &state.d2d_context,
            &state.font_small,
            "打开配置文件夹",
            D2D_RECT_F {
                left: content_x,
                top: btn_y,
                right: content_x + 116.0,
                bottom: btn_y + 32.0,
            },
            &accent_soft,
            &accent_text,
            HitAction::OpenConfigDir,
            &mut state.hits,
        );
        draw_button(
            &state.d2d_context,
            &state.font_small,
            "恢复默认",
            D2D_RECT_F {
                left: content_r - 186.0,
                top: btn_y,
                right: content_r - 96.0,
                bottom: btn_y + 32.0,
            },
            &track_bg,
            &text_primary,
            HitAction::ResetDefaults,
            &mut state.hits,
        );
        draw_button(
            &state.d2d_context,
            &state.font_small,
            "完成",
            D2D_RECT_F {
                left: content_r - 84.0,
                top: btn_y,
                right: content_r,
                bottom: btn_y + 32.0,
            },
            &accent_brush,
            &white_brush,
            HitAction::CloseWindow,
            &mut state.hits,
        );

        let _ = state.d2d_context.EndDraw(None, None);
        let _ = state.swap_chain.Present(1, DXGI_PRESENT(0));
    }
}

fn draw_slider_row(
    ctx: &ID2D1DeviceContext,
    font_body: &IDWriteTextFormat,
    font_small: &IDWriteTextFormat,
    card: D2D_RECT_F,
    row_y: f32,
    title: &str,
    val: f32,
    min_v: f32,
    max_v: f32,
    unit: &str,
    kind: SliderKind,
    text_primary: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
    text_muted: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
    track_bg: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
    accent_brush: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
    white_brush: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
    border_brush: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
    hits: &mut Vec<HitTarget>,
) {
    draw_text(
        ctx,
        font_body,
        title,
        D2D_RECT_F {
            left: card.left + 16.0,
            top: row_y,
            right: card.left + 130.0,
            bottom: row_y + 28.0,
        },
        text_primary,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );

    let track_rect = D2D_RECT_F {
        left: card.left + 135.0,
        top: row_y + 4.0,
        right: card.right - 78.0,
        bottom: row_y + 24.0,
    };
    let t = ((val - min_v) / (max_v - min_v)).clamp(0.0, 1.0);
    let bar_y = (track_rect.top + track_rect.bottom) * 0.5;
    unsafe {
        ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: track_rect.left,
                    top: bar_y - 2.5,
                    right: track_rect.right,
                    bottom: bar_y + 2.5,
                },
                radiusX: 2.5,
                radiusY: 2.5,
            },
            track_bg,
        );
        let thumb_x = track_rect.left + (track_rect.right - track_rect.left) * t;
        ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: track_rect.left,
                    top: bar_y - 2.5,
                    right: thumb_x,
                    bottom: bar_y + 2.5,
                },
                radiusX: 2.5,
                radiusY: 2.5,
            },
            accent_brush,
        );
        let thumb_r = 8.5;
        ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: thumb_x - thumb_r,
                    top: bar_y - thumb_r,
                    right: thumb_x + thumb_r,
                    bottom: bar_y + thumb_r,
                },
                radiusX: thumb_r,
                radiusY: thumb_r,
            },
            white_brush,
        );
        ctx.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: thumb_x - thumb_r,
                    top: bar_y - thumb_r,
                    right: thumb_x + thumb_r,
                    bottom: bar_y + thumb_r,
                },
                radiusX: thumb_r,
                radiusY: thumb_r,
            },
            border_brush,
            1.0,
            None,
        );
    }

    let val_text = if unit.is_empty() {
        format!("{}", val.round() as i32)
    } else {
        format!("{} {}", val.round() as i32, unit)
    };
    draw_text(
        ctx,
        font_small,
        &val_text,
        D2D_RECT_F {
            left: card.right - 72.0,
            top: row_y,
            right: card.right - 16.0,
            bottom: row_y + 28.0,
        },
        text_muted,
        DWRITE_TEXT_ALIGNMENT_TRAILING,
    );

    let hit_rect = D2D_RECT_F {
        left: track_rect.left - 10.0,
        top: track_rect.top - 4.0,
        right: track_rect.right + 10.0,
        bottom: track_rect.bottom + 4.0,
    };
    hits.push(HitTarget {
        rect: hit_rect,
        action: HitAction::Slider(kind, track_rect, min_v, max_v),
    });
}

fn draw_card(ctx: &ID2D1DeviceContext, rect: D2D_RECT_F, bg: &ID2D1SolidColorBrush) {
    unsafe {
        ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT { rect, radiusX: 16.0, radiusY: 16.0 },
            bg,
        );
    }
}

fn draw_row_separator(
    ctx: &ID2D1DeviceContext,
    card: D2D_RECT_F,
    y: f32,
    brush: &ID2D1SolidColorBrush,
) {
    unsafe {
        ctx.FillRectangle(
            &D2D_RECT_F {
                left: card.left + 16.0,
                top: y,
                right: card.right - 16.0,
                bottom: y + 0.75,
            },
            brush,
        );
    }
}

fn draw_toggle_row(
    ctx: &ID2D1DeviceContext,
    font: &IDWriteTextFormat,
    card: D2D_RECT_F,
    row_y: f32,
    label: &str,
    on: bool,
    action: HitAction,
    text_brush: &ID2D1SolidColorBrush,
    track: &ID2D1SolidColorBrush,
    enabled: &ID2D1SolidColorBrush,
    thumb: &ID2D1SolidColorBrush,
    hits: &mut Vec<HitTarget>,
) {
    let row = D2D_RECT_F {
        left: card.left + 16.0,
        top: row_y - 4.0,
        right: card.right - 16.0,
        bottom: row_y + 34.0,
    };
    let switch = D2D_RECT_F {
        left: row.right - 45.0,
        top: row_y + 3.0,
        right: row.right,
        bottom: row_y + 27.0,
    };
    draw_text(
        ctx, font, label,
        D2D_RECT_F { right: switch.left - 12.0, ..row },
        text_brush, DWRITE_TEXT_ALIGNMENT_LEADING,
    );
    let center_x = if on { switch.right - 12.0 } else { switch.left + 12.0 };
    let center_y = row_y + 15.0;
    unsafe {
        ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT { rect: switch, radiusX: 12.0, radiusY: 12.0 },
            if on { enabled } else { track },
        );
        ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: center_x - 9.5,
                    top: center_y - 9.5,
                    right: center_x + 9.5,
                    bottom: center_y + 9.5,
                },
                radiusX: 9.5,
                radiusY: 9.5,
            },
            thumb,
        );
    }
    hits.push(HitTarget { rect: row, action });
}

fn draw_segmented(
    ctx: &ID2D1DeviceContext,
    fmt: &IDWriteTextFormat,
    rect: D2D_RECT_F,
    options: &[(&str, HitAction, bool)],
    track_bg: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
    pill_bg: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
    text_brush: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
    hits: &mut Vec<HitTarget>,
) {
    unsafe {
        ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect,
                radiusX: 11.0,
                radiusY: 11.0,
            },
            track_bg,
        );
        let n = options.len().max(1) as f32;
        let seg_w = (rect.right - rect.left - 4.0) / n;
        for (i, (label, action, active)) in options.iter().enumerate() {
            let seg = D2D_RECT_F {
                left: rect.left + 2.0 + (i as f32) * seg_w,
                top: rect.top + 2.0,
                right: rect.left + 2.0 + ((i + 1) as f32) * seg_w,
                bottom: rect.bottom - 2.0,
            };
            if *active {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: seg,
                        radiusX: 9.0,
                        radiusY: 9.0,
                    },
                    pill_bg,
                );
            }
            draw_text(ctx, fmt, label, seg, text_brush, DWRITE_TEXT_ALIGNMENT_CENTER);
            hits.push(HitTarget {
                rect: seg,
                action: *action,
            });
        }
    }
}

fn draw_button(
    ctx: &ID2D1DeviceContext,
    fmt: &IDWriteTextFormat,
    label: &str,
    rect: D2D_RECT_F,
    bg: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
    text_brush: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
    action: HitAction,
    hits: &mut Vec<HitTarget>,
) {
    unsafe {
        let rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: 15.0,
            radiusY: 15.0,
        };
        ctx.FillRoundedRectangle(&rr, bg);
        draw_text(ctx, fmt, label, rect, text_brush, DWRITE_TEXT_ALIGNMENT_CENTER);
        hits.push(HitTarget { rect, action });
    }
}

fn update_slider_value(state: &mut SettingsWindowState, kind: SliderKind, x_dip: f32, rect: D2D_RECT_F, min_v: f32, max_v: f32) {
    let t = ((x_dip - rect.left) / (rect.right - rect.left)).clamp(0.0, 1.0);
    let val = min_v + t * (max_v - min_v);
    match kind {
        SliderKind::Height => state.config.height_dip = val.round(),
        SliderKind::BottomMargin => state.config.bottom_margin_dip = val.round(),
        SliderKind::CornerRadius => state.config.corner_radius_dip = val.round(),
        SliderKind::IconSize => state.config.icon_size_dip = val.round(),
        SliderKind::TintAlpha => state.config.tint_alpha = val.round().clamp(0.0, 180.0) as u8,
        SliderKind::HoverScale => state.config.max_hover_scale = (val.round() / 100.0).clamp(1.0, 1.6),
        SliderKind::AnimStiffness => state.config.anim_stiffness = val.round().clamp(180.0, 650.0),
        SliderKind::AnimDamping => state.config.anim_damping = val.round().clamp(14.0, 40.0),
        SliderKind::HoverSpread => state.config.hover_spread = (val.round() / 10.0).clamp(1.2, 3.2),
    }
    notify_dock(&state.config, state.dock_hwnd);
}

fn notify_dock(cfg: &AppConfig, dock_hwnd: HWND) {
    PENDING_CONFIG.with(|p| {
        *p.borrow_mut() = Some(cfg.clone());
    });
    unsafe {
        let _ = PostMessageW(Some(dock_hwnd), WM_APP_APPLY_CONFIG, WPARAM(0), LPARAM(0));
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => unsafe {
            let _ = ValidateRect(Some(hwnd), None);
            SETTINGS_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    render_settings(state);
                }
            });
            LRESULT(0)
        },
        WM_SETTINGCHANGE => {
            SETTINGS_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    let dark = is_system_dark_mode();
                    if state.dark != dark {
                        state.dark = dark;
                        state.config.sync_auto_theme_tint();
                        apply_settings_theme(state.hwnd, &state.backdrop, dark);
                        render_settings(state);
                    }
                }
            });
            LRESULT(0)
        }
        WM_SIZE => {
            SETTINGS_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    let w = (lparam.0 & 0xFFFF) as u32;
                    let h = ((lparam.0 >> 16) & 0xFFFF) as u32;
                    if w > 0 && h > 0 {
                        state.width = w;
                        state.height = h;
                        state.target_bitmap = None;
                        unsafe {
                            let _ = state.d2d_context.SetTarget(None);
                            let _ = state.swap_chain.ResizeBuffers(
                                2,
                                w,
                                h,
                                DXGI_FORMAT_B8G8R8A8_UNORM,
                                Default::default(),
                            );
                        }
                        let _ = bind_target(state);
                        let _ = state.backdrop.update_layout(w as f32, h as f32, 0.0);
                        render_settings(state);
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => unsafe {
            let mut close_now = false;
            let mut capture = false;
            SETTINGS_STATE.with(|slot| {
                let mut guard = slot.borrow_mut();
                let Some(state) = guard.as_mut() else {
                    return;
                };
                let scale = state.dpi as f32 / 96.0;
                let x = (lparam.0 & 0xFFFF) as i16 as f32 / scale;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / scale;

                let hit = state.hits.iter().find(|h| {
                    x >= h.rect.left && x <= h.rect.right && y >= h.rect.top && y <= h.rect.bottom
                }).map(|h| h.action);

                if let Some(action) = hit {
                    match action {
                        HitAction::Category(cat) => {
                            state.category = cat;
                        }
                        HitAction::Slider(kind, rect, min_v, max_v) => {
                            state.dragging_slider = Some((kind, rect, min_v, max_v));
                            update_slider_value(state, kind, x, rect, min_v, max_v);
                            capture = true;
                        }
                        HitAction::Theme(theme) => {
                            state.config.apply_glass_theme(theme);
                            notify_dock(&state.config, state.dock_hwnd);
                        }
                        HitAction::TileStyle(style) => {
                            state.config.icon_tile_style = style;
                            notify_dock(&state.config, state.dock_hwnd);
                        }
                        HitAction::Taskbar(mode) => {
                            state.config.taskbar_mode = mode;
                            notify_dock(&state.config, state.dock_hwnd);
                        }
                        HitAction::AutoHide(mode) => {
                            state.config.auto_hide = mode;
                            notify_dock(&state.config, state.dock_hwnd);
                        }
                        HitAction::ToggleLaunchBounce => {
                            state.config.launch_bounce = !state.config.launch_bounce;
                            notify_dock(&state.config, state.dock_hwnd);
                        }
                        HitAction::ToggleShowRunningUnpinned => {
                            state.config.show_running_unpinned = !state.config.show_running_unpinned;
                            notify_dock(&state.config, state.dock_hwnd);
                        }
                        HitAction::ToggleWindowPreview => {
                            state.config.enable_window_preview = !state.config.enable_window_preview;
                            notify_dock(&state.config, state.dock_hwnd);
                        }
                        HitAction::ToggleFolderStack => {
                            state.config.enable_folder_stack = !state.config.enable_folder_stack;
                            notify_dock(&state.config, state.dock_hwnd);
                        }
                        HitAction::ToggleFullscreen => {
                            state.config.hide_when_fullscreen = !state.config.hide_when_fullscreen;
                            notify_dock(&state.config, state.dock_hwnd);
                        }
                        HitAction::ToggleAutostart => {
                            let next = !state.autostart;
                            if set_autostart_enabled(next) {
                                state.autostart = next;
                            }
                        }
                        HitAction::ToggleStatusBar => {
                            state.config.show_status_bar = !state.config.show_status_bar;
                            notify_dock(&state.config, state.dock_hwnd);
                        }
                        HitAction::OpenAppPicker => {
                            crate::platform::app_picker::open_app_picker(
                                hwnd,
                                Box::new(|launch_path| {
                                    SETTINGS_STATE.with(|s_slot| {
                                        if let Some(s) = s_slot.borrow_mut().as_mut() {
                                            let key = launch_path.to_lowercase();
                                            if !s
                                                .config
                                                .pinned_paths
                                                .iter()
                                                .any(|p| p.to_lowercase() == key)
                                            {
                                                s.config.pinned_paths.push(launch_path);
                                                s.config.save();
                                                notify_dock(&s.config, s.dock_hwnd);
                                            }
                                        }
                                    });
                                }),
                            );
                        }
                        HitAction::OpenConfigDir => {
                            let dir = AppConfig::config_dir();
                            let _ = std::fs::create_dir_all(&dir);
                            let dir_w = to_wide(&dir.to_string_lossy());
                            let _ = ShellExecuteW(
                                Some(hwnd),
                                w!("open"),
                                PCWSTR(dir_w.as_ptr()),
                                None,
                                None,
                                SW_SHOW,
                            );
                        }
                        HitAction::ResetDefaults => {
                            let pinned = state.config.pinned_paths.clone();
                            let drawer = state.config.drawer_paths.clone();
                            let mut def = AppConfig::default();
                            def.pinned_paths = pinned;
                            def.drawer_paths = drawer;
                            state.config = def;
                            notify_dock(&state.config, state.dock_hwnd);
                        }
                        HitAction::CloseWindow => {
                            close_now = true;
                        }
                    }
                    render_settings(state);
                }
            });
            if capture {
                SetCapture(hwnd);
            }
            if close_now {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        },
        WM_MOUSEMOVE => {
            SETTINGS_STATE.with(|slot| {
                let mut guard = slot.borrow_mut();
                let Some(state) = guard.as_mut() else {
                    return;
                };
                if let Some((kind, rect, min_v, max_v)) = state.dragging_slider {
                    let scale = state.dpi as f32 / 96.0;
                    let x = (lparam.0 & 0xFFFF) as i16 as f32 / scale;
                    update_slider_value(state, kind, x, rect, min_v, max_v);
                    render_settings(state);
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED => unsafe {
            if msg == WM_LBUTTONUP {
                let _ = ReleaseCapture();
            }
            SETTINGS_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.dragging_slider = None;
                }
            });
            LRESULT(0)
        },
        WM_CLOSE => unsafe {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        },
        WM_DESTROY => {
            SETTINGS_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().take() {
                    state.config.save();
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
