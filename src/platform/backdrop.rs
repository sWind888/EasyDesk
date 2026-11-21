use std::ffi::c_void;
use windows::System::DispatcherQueueController;
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{Compositor, ContainerVisual, SpriteVisual};
use windows_numerics::Vector2;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{
    DWMWA_USE_HOSTBACKDROPBRUSH, DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
};
use windows::Win32::System::WinRT::Composition::{
    ICompositorDesktopInterop, ICompositorInterop,
};
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT,
    DispatcherQueueOptions, RO_INIT_SINGLETHREADED, RoInitialize,
};
use windows::Win32::UI::Controls::MARGINS;
use windows::core::{IUnknown, Interface, Result};

/// 基于 Windows.UI.Composition 的原生 HostBackdropBrush 合成器：
/// 1. 实时采集并模糊窗口背后的桌面/壁纸/窗口（无需截屏）
/// 2. 使用 CompositionRoundedRectangleGeometry 实现 iOS 风格大圆角裁剪
/// 3. 挂载透明 SwapChain 图层用于 Direct2D 绘制玻璃高光与图标
pub struct CompositionBackdrop {
    _dispatcher_queue: DispatcherQueueController,
    compositor: Compositor,
    _target: DesktopWindowTarget,
    root_visual: ContainerVisual,
    backdrop_visual: SpriteVisual,
    tint_visual: SpriteVisual,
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
            let _ = RoInitialize(RO_INIT_SINGLETHREADED);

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

            let options = DispatcherQueueOptions {
                dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_NONE,
            };
            let dispatcher_queue = CreateDispatcherQueueController(options)?;

            let compositor = Compositor::new()?;
            let desktop_interop: ICompositorDesktopInterop = compositor.cast()?;
            let target = desktop_interop.CreateDesktopWindowTarget(hwnd, false)?;

            let root_visual = compositor.CreateContainerVisual()?;
            target.SetRoot(&root_visual)?;

            // 层 1：系统实时 HostBackdropBrush（真实模糊背后的桌面与窗口）
            let backdrop_visual = compositor.CreateSpriteVisual()?;
            let host_brush = compositor.CreateHostBackdropBrush()?;
            backdrop_visual.SetBrush(&host_brush)?;

            // 层 2：轻度 iOS 乳白磨砂色调叠加（保留足够透明度让背后色彩透出）
            let tint_visual = compositor.CreateSpriteVisual()?;
            let tint_brush = compositor.CreateColorBrushWithColor(Color {
                A: 42,
                R: 245,
                G: 245,
                B: 250,
            })?;
            tint_visual.SetBrush(&tint_brush)?;

            // 层 3：Direct2D / DXGI SwapChain 前景层（高光描边 + 图标）
            let foreground_visual = compositor.CreateSpriteVisual()?;
            let comp_interop: ICompositorInterop = compositor.cast()?;
            let surface = comp_interop.CreateCompositionSurfaceForSwapChain(swap_chain)?;
            let surface_brush = compositor.CreateSurfaceBrushWithSurface(&surface)?;
            foreground_visual.SetBrush(&surface_brush)?;

            let children = root_visual.Children()?;
            children.InsertAtTop(&backdrop_visual)?;
            children.InsertAtTop(&tint_visual)?;
            children.InsertAtTop(&foreground_visual)?;

            let instance = Self {
                _dispatcher_queue: dispatcher_queue,
                compositor,
                _target: target,
                root_visual,
                backdrop_visual,
                tint_visual,
                foreground_visual,
            };
            instance.update_layout(width, height, corner_radius)?;
            Ok(instance)
        }
    }

    pub fn update_layout(&self, width: f32, height: f32, corner_radius: f32) -> Result<()> {
        let size = Vector2 { X: width, Y: height };
        self.root_visual.SetSize(size)?;
        self.backdrop_visual.SetSize(size)?;
        self.tint_visual.SetSize(size)?;
        self.foreground_visual.SetSize(size)?;

        // 硬件抗锯齿圆角裁剪
        let rounded_rect = self.compositor.CreateRoundedRectangleGeometry()?;
        rounded_rect.SetSize(size)?;
        rounded_rect.SetCornerRadius(Vector2 {
            X: corner_radius,
            Y: corner_radius,
        })?;
        let clip = self
            .compositor
            .CreateGeometricClipWithGeometry(&rounded_rect)?;
        self.root_visual.SetClip(&clip)?;
        Ok(())
    }

    pub fn set_tint(&self, a: u8, r: u8, g: u8, b: u8) -> Result<()> {
        let tint_brush = self
            .compositor
            .CreateColorBrushWithColor(Color { A: a, R: r, G: g, B: b })?;
        self.tint_visual.SetBrush(&tint_brush)?;
        Ok(())
    }
}
