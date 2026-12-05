use std::cell::RefCell;
use std::ffi::c_void;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use windows::System::DispatcherQueueController;
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionColorGradientStop, CompositionRoundedRectangleGeometry, CompositionSpriteShape,
    CompositionStretch, Compositor, ContainerVisual, ShapeVisual, SpriteVisual,
};
use windows_numerics::{Vector2, Vector3};
use windows::Win32::Foundation::{HANDLE, HWND, WAIT_FAILED, WAIT_OBJECT_0};
use windows::Win32::Graphics::Dwm::{
    DWMWA_USE_HOSTBACKDROPBRUSH, DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent};
use windows::Win32::System::WinRT::Composition::{
    ICompositorDesktopInterop, ICompositorInterop,
};
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT,
    DispatcherQueueOptions,
};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE,
    PeekMessageW, QS_ALLINPUT, TranslateMessage,
};
use windows::core::{Error, IUnknown, Interface, Result, h};
use windows_future::AsyncActionCompletedHandler;

use crate::config::{AppConfig, GlassTheme};

thread_local! {
    static THREAD_DISPATCHER_QUEUE: RefCell<Option<DispatcherQueueController>> = const { RefCell::new(None) };
}

fn ensure_dispatcher_queue() -> Result<()> {
    let exists = THREAD_DISPATCHER_QUEUE.with(|slot| slot.borrow().is_some());
    if exists {
        return Ok(());
    }
    let options = DispatcherQueueOptions {
        dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
        threadType: DQTYPE_THREAD_CURRENT,
        apartmentType: DQTAT_COM_NONE,
    };
    let controller = unsafe { CreateDispatcherQueueController(options)? };
    THREAD_DISPATCHER_QUEUE.with(|slot| {
        *slot.borrow_mut() = Some(controller);
    });
    Ok(())
}

pub fn shutdown_dispatcher_queue() -> Result<()> {
    let Some(controller) = THREAD_DISPATCHER_QUEUE.with(|slot| slot.borrow_mut().take()) else {
        return Ok(());
    };
    unsafe {
        let event = CreateEventW(None, false, false, None)?;
        let _event_owner = OwnedHandle::from_raw_handle(event.0);
        let event_address = event.0 as usize;
        let shutdown = controller.ShutdownQueueAsync()?;
        shutdown.SetCompleted(&AsyncActionCompletedHandler::new(move |_, _| {
            SetEvent(HANDLE(event_address as *mut _))
        }))?;

        // A dispatcher queue on the UI thread needs its message pump through shutdown.
        loop {
            match MsgWaitForMultipleObjectsEx(
                Some(&[event]), INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE,
            ) {
                WAIT_OBJECT_0 => return shutdown.GetResults(),
                WAIT_FAILED => return Err(Error::from_win32()),
                _ => {
                    let mut msg = MSG::default();
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            }
        }
    }
}

/// 将系统背景、玻璃材质和 Direct2D 前景合成到同一个圆角窗口。
pub struct CompositionBackdrop {
    compositor: Compositor,
    _target: DesktopWindowTarget,
    clip_visual: ContainerVisual,
    root_visual: ContainerVisual,
    backdrop_visual: SpriteVisual,
    clip_geometry: CompositionRoundedRectangleGeometry,
    glass_visual: ShapeVisual,
    glass_geometry: CompositionRoundedRectangleGeometry,
    glass_shape: CompositionSpriteShape,
    tint_top: CompositionColorGradientStop,
    tint_bottom: CompositionColorGradientStop,
    foreground_visual: SpriteVisual,
}

impl CompositionBackdrop {
    pub fn new(
        hwnd: HWND,
        width: f32,
        height: f32,
        corner_radius: f32,
        swap_chain: &IUnknown,
    ) -> Result<Self> {
        unsafe {
            // 开启 DWM HostBackdropBrush 支持
            let use_host_backdrop: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_HOSTBACKDROPBRUSH,
                &use_host_backdrop as *const _ as *const c_void,
                std::mem::size_of_val(&use_host_backdrop) as u32,
            );

            let margins = MARGINS {
                cxLeftWidth: -1,
                cxRightWidth: -1,
                cyTopHeight: -1,
                cyBottomHeight: -1,
            };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);

            ensure_dispatcher_queue()?;

            let compositor = Compositor::new()?;
            let desktop_interop: ICompositorDesktopInterop = compositor.cast()?;
            let target = desktop_interop.CreateDesktopWindowTarget(hwnd, false)?;

            let clip_visual = compositor.CreateContainerVisual()?;
            let root_visual = compositor.CreateContainerVisual()?;
            target.SetRoot(&clip_visual)?;
            clip_visual.Children()?.InsertAtTop(&root_visual)?;

            // 层 1：系统实时 HostBackdropBrush（真实模糊背后的桌面与窗口）
            let backdrop_visual = compositor.CreateSpriteVisual()?;
            let host_brush = compositor.CreateHostBackdropBrush()?;
            backdrop_visual.SetBrush(&host_brush)?;

            let clip_geometry = compositor.CreateRoundedRectangleGeometry()?;
            root_visual.SetClip(&compositor.CreateGeometricClipWithGeometry(&clip_geometry)?)?;

            // 色调在玻璃表面缓慢过渡，边缘单独反光。
            let tint = Color {
                A: 42,
                R: 245,
                G: 245,
                B: 250,
            };
            let tint_brush = compositor.CreateLinearGradientBrush()?;
            tint_brush.SetEndPoint(Vector2 { X: 0.0, Y: 1.0 })?;
            let tint_top = compositor.CreateColorGradientStopWithOffsetAndColor(0.0, tint)?;
            let tint_bottom = compositor.CreateColorGradientStopWithOffsetAndColor(1.0, tint)?;
            tint_brush.ColorStops()?.Append(&tint_top)?;
            tint_brush.ColorStops()?.Append(&tint_bottom)?;

            let edge_brush = compositor.CreateLinearGradientBrush()?;
            edge_brush.SetEndPoint(Vector2 { X: 0.0, Y: 1.0 })?;
            let edge_stops = edge_brush.ColorStops()?;
            for (offset, a, r, g, b) in [
                (0.0, 176, 255, 255, 255),
                (0.50, 64, 255, 255, 255),
                (0.82, 36, 255, 255, 255),
                (1.0, 88, 28, 35, 47),
            ] {
                let stop = compositor.CreateColorGradientStopWithOffsetAndColor(
                    offset,
                    Color { A: a, R: r, G: g, B: b },
                )?;
                edge_stops.Append(&stop)?;
            }

            let glass_visual = compositor.CreateShapeVisual()?;
            let glass_geometry = compositor.CreateRoundedRectangleGeometry()?;
            let glass_shape = compositor.CreateSpriteShapeWithGeometry(&glass_geometry)?;
            glass_shape.SetFillBrush(&tint_brush)?;
            glass_shape.SetStrokeBrush(&edge_brush)?;
            glass_visual.Shapes()?.Append(&glass_shape)?;

            // 层 3：Direct2D / DXGI SwapChain 前景层（高光描边 + 图标）
            let foreground_visual = compositor.CreateSpriteVisual()?;
            let comp_interop: ICompositorInterop = compositor.cast()?;
            let surface = comp_interop.CreateCompositionSurfaceForSwapChain(swap_chain)?;
            let surface_brush = compositor.CreateSurfaceBrushWithSurface(&surface)?;
            // The Dock clips a wider backing buffer at native size as its visible width changes.
            surface_brush.SetStretch(CompositionStretch::None)?;
            surface_brush.SetHorizontalAlignmentRatio(0.0)?;
            surface_brush.SetVerticalAlignmentRatio(0.0)?;
            foreground_visual.SetBrush(&surface_brush)?;

            let children = root_visual.Children()?;
            children.InsertAtTop(&backdrop_visual)?;
            children.InsertAtTop(&glass_visual)?;
            children.InsertAtTop(&foreground_visual)?;

            let instance = Self {
                compositor,
                _target: target,
                clip_visual,
                root_visual,
                backdrop_visual,
                clip_geometry,
                glass_visual,
                glass_geometry,
                glass_shape,
                tint_top,
                tint_bottom,
                foreground_visual,
            };
            instance.update_layout(width, height, corner_radius)?;
            Ok(instance)
        }
    }

    pub fn update_layout(&self, width: f32, height: f32, corner_radius: f32) -> Result<()> {
        let size = Vector2 { X: width, Y: height };
        self.clip_visual.SetSize(size)?;
        self.root_visual.SetSize(size)?;
        self.backdrop_visual.SetSize(size)?;
        self.glass_visual.SetSize(size)?;
        self.foreground_visual.SetSize(size)?;

        let radius = corner_radius.clamp(0.0, width.min(height) * 0.5);
        self.clip_geometry.SetSize(size)?;
        self.clip_geometry.SetCornerRadius(Vector2 { X: radius, Y: radius })?;

        let inset = if radius > 0.0 { 0.7 } else { 0.0 };
        self.glass_geometry.SetOffset(Vector2 { X: inset, Y: inset })?;
        self.glass_geometry.SetSize(Vector2 {
            X: (width - 2.0 * inset).max(0.0),
            Y: (height - 2.0 * inset).max(0.0),
        })?;
        self.glass_geometry.SetCornerRadius(Vector2 {
            X: (radius - inset).max(0.0),
            Y: (radius - inset).max(0.0),
        })?;
        self.glass_shape.SetStrokeThickness(2.0 * inset)?;
        Ok(())
    }

    pub fn set_dock_theme(&self, config: &AppConfig) -> Result<()> {
        let transparent = config.glass_theme == GlassTheme::Transparent;
        self.backdrop_visual.SetIsVisible(!transparent)?;
        self.glass_visual.SetIsVisible(!transparent)?;
        if transparent {
            return Ok(());
        }
        self.set_tint(config.tint_alpha, config.tint_r, config.tint_g, config.tint_b)
    }

    pub fn set_tint(&self, a: u8, r: u8, g: u8, b: u8) -> Result<()> {
        let spread = (a / 4).min((255 - a) / 2);
        let light = u16::from(r) + u16::from(g) + u16::from(b) >= 384;
        let (top, bottom) = if light {
            (a + spread, a - spread)
        } else {
            (a - spread, a + spread)
        };
        self.tint_top.SetColor(Color { A: top, R: r, G: g, B: b })?;
        self.tint_bottom.SetColor(Color { A: bottom, R: r, G: g, B: b })?;
        Ok(())
    }

    pub fn set_popup_tint(&self, a: u8, r: u8, g: u8, b: u8) -> Result<()> {
        // Increase tint under text while preserving the transparent and opaque endpoints.
        let popup_alpha = a + a.saturating_mul(2).min((255 - a) / 2);
        self.set_tint(popup_alpha, r, g, b)
    }

    /// 在向小白条收起/弹出时裁剪超出工作区底边的像素，避免动画期间覆盖原生任务栏。
    pub fn set_bottom_clip(&self, clip_bottom: f32) -> Result<()> {
        if clip_bottom <= 0.5 {
            self.clip_visual.SetClip(None)?;
        } else {
            let clip = self.compositor.CreateInsetClip()?;
            clip.SetBottomInset(clip_bottom)?;
            self.clip_visual.SetClip(&clip)?;
        }
        Ok(())
    }

    pub fn slide_up(&self, height: f32, duration_ms: u32) -> Result<()> {
        self.clip_visual.SetClip(&self.compositor.CreateInsetClip()?)?;
        let ease = self.compositor.CreateCubicBezierEasingFunction(
            Vector2 { X: 0.25, Y: 0.1 },
            Vector2 { X: 0.25, Y: 1.0 },
        )?;
        let slide = self.compositor.CreateVector3KeyFrameAnimation()?;
        slide.InsertKeyFrameWithEasingFunction(
            1.0,
            Vector3 { X: 0.0, Y: -height, Z: 0.0 },
            &ease,
        )?;
        slide.SetDuration(windows::Foundation::TimeSpan {
            Duration: i64::from(duration_ms) * 10_000,
        })?;
        self.root_visual.StartAnimation(h!("Offset"), &slide)
    }

    pub fn reset_slide(&self) -> Result<()> {
        self.root_visual.StopAnimation(h!("Offset"))?;
        self.root_visual.SetOffset(Vector3::default())
    }

    /// 使用 Windows DWM 原生 GPU 物理弹簧动画（原生 60/120/144Hz 刷新率），实现类 macOS/iOS 弹性绽放与轻柔收回。
    pub fn animate_popup(
        &self,
        anchor_x: f32,
        height: f32,
        opening: bool,
    ) -> Result<()> {
        self.root_visual.SetCenterPoint(Vector3 {
            X: anchor_x,
            Y: height,
            Z: 0.0,
        })?;
        self.root_visual.SetOffset(Vector3 {
            X: 0.0,
            Y: 0.0,
            Z: 0.0,
        })?;

        if opening {
            // 类 Apple 弹性绽放：略微纵向压缩起步 (0.78, 0.72) -> 轻盈过冲 (1.022, 1.028) -> 柔顺落位 (1.0, 1.0)
            let ease_bloom = self.compositor.CreateCubicBezierEasingFunction(
                Vector2 { X: 0.22, Y: 1.0 },
                Vector2 { X: 0.36, Y: 1.0 },
            )?;
            let ease_settle = self.compositor.CreateCubicBezierEasingFunction(
                Vector2 { X: 0.45, Y: 0.0 },
                Vector2 { X: 0.55, Y: 1.0 },
            )?;
            let scale_anim = self.compositor.CreateVector3KeyFrameAnimation()?;
            scale_anim.InsertKeyFrame(
                0.0,
                Vector3 {
                    X: 0.78,
                    Y: 0.72,
                    Z: 1.0,
                },
            )?;
            scale_anim.InsertKeyFrameWithEasingFunction(
                0.68,
                Vector3 {
                    X: 1.022,
                    Y: 1.028,
                    Z: 1.0,
                },
                &ease_bloom,
            )?;
            scale_anim.InsertKeyFrameWithEasingFunction(
                1.0,
                Vector3 {
                    X: 1.0,
                    Y: 1.0,
                    Z: 1.0,
                },
                &ease_settle,
            )?;
            scale_anim.SetDuration(windows::Foundation::TimeSpan {
                Duration: 280 * 10_000,
            })?;
            self.root_visual.StartAnimation(h!("Scale"), &scale_anim)?;

            let alpha_anim = self.compositor.CreateScalarKeyFrameAnimation()?;
            alpha_anim.InsertKeyFrame(0.0, 0.0)?;
            alpha_anim.InsertKeyFrameWithEasingFunction(1.0, 1.0, &ease_bloom)?;
            alpha_anim.SetDuration(windows::Foundation::TimeSpan {
                Duration: 210 * 10_000,
            })?;
            self.root_visual
                .StartAnimation(h!("Opacity"), &alpha_anim)?;
        } else {
            // 收回采用丝滑先慢后快曲线，轻柔缩回展开栏图标中
            let ease = self.compositor.CreateCubicBezierEasingFunction(
                Vector2 { X: 0.32, Y: 0.0 },
                Vector2 { X: 0.67, Y: 0.0 },
            )?;
            let scale_anim = self.compositor.CreateVector3KeyFrameAnimation()?;
            scale_anim.InsertKeyFrameWithEasingFunction(
                1.0,
                Vector3 {
                    X: 0.84,
                    Y: 0.78,
                    Z: 1.0,
                },
                &ease,
            )?;
            scale_anim.SetDuration(windows::Foundation::TimeSpan {
                Duration: 180 * 10_000,
            })?;
            self.root_visual.StartAnimation(h!("Scale"), &scale_anim)?;

            let alpha_anim = self.compositor.CreateScalarKeyFrameAnimation()?;
            alpha_anim.InsertKeyFrameWithEasingFunction(1.0, 0.0, &ease)?;
            alpha_anim.SetDuration(windows::Foundation::TimeSpan {
                Duration: 170 * 10_000,
            })?;
            self.root_visual
                .StartAnimation(h!("Opacity"), &alpha_anim)?;
        }
        Ok(())
    }
}
