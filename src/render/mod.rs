use std::collections::HashMap;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP,
    D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2,
    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext,
    ID2D1Factory1, ID2D1RenderTarget,
};
use windows_numerics::Vector2;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIFactory2,
    IDXGISurface, IDXGISwapChain1,
};
use windows::core::{IUnknown, Interface, Result};

use crate::dock::{DockItem, DockMetrics};
use crate::platform::icons::extract_exe_icon;

/// D3D11 + Direct2D 透明前景渲染器（通过 CompositionSurface 挂载到 Windows.UI.Composition）。
pub struct DockRenderer {
    _d3d_device: ID3D11Device,
    swap_chain: IDXGISwapChain1,
    _d2d_factory: ID2D1Factory1,
    _d2d_device: ID2D1Device,
    d2d_context: ID2D1DeviceContext,
    target_bitmap: Option<ID2D1Bitmap1>,
    icon_cache: HashMap<String, Option<ID2D1Bitmap1>>,
    width: u32,
    height: u32,
    dpi: u32,
    metrics: DockMetrics,
}

impl DockRenderer {
    pub fn new(width: u32, height: u32, dpi: u32, metrics: DockMetrics) -> Result<Self> {
        unsafe {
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
            let d3d_device = d3d_device.expect("D3D11CreateDevice succeeded without device");
            let dxgi_device: IDXGIDevice = d3d_device.cast()?;

            let d2d_factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let d2d_device = d2d_factory.CreateDevice(&dxgi_device)?;
            let d2d_context = d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;

            let dxgi_factory: IDXGIFactory2 = CreateDXGIFactory1()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width.max(1),
                Height: height.max(1),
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

            let mut renderer = Self {
                _d3d_device: d3d_device,
                swap_chain,
                _d2d_factory: d2d_factory,
                _d2d_device: d2d_device,
                d2d_context,
                target_bitmap: None,
                icon_cache: HashMap::new(),
                width: width.max(1),
                height: height.max(1),
                dpi,
                metrics,
            };
            renderer.bind_swap_chain_target()?;
            Ok(renderer)
        }
    }

    pub fn swap_chain_unknown(&self) -> Result<IUnknown> {
        self.swap_chain.cast()
    }

    pub fn set_metrics(&mut self, metrics: DockMetrics) {
        self.metrics = metrics;
    }

    pub fn resize(&mut self, width: u32, height: u32, dpi: u32) -> Result<()> {
        let width = width.max(1);
        let height = height.max(1);
        self.dpi = dpi;
        if self.width == width && self.height == height {
            unsafe {
                self.d2d_context.SetDpi(dpi as f32, dpi as f32);
            }
            return Ok(());
        }

        unsafe {
            self.d2d_context.SetTarget(None);
            self.target_bitmap = None;
            self.swap_chain.ResizeBuffers(
                2,
                width,
                height,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                Default::default(),
            )?;
        }
        self.width = width;
        self.height = height;
        self.bind_swap_chain_target()?;
        Ok(())
    }

    fn bind_swap_chain_target(&mut self) -> Result<()> {
        unsafe {
            let surface: IDXGISurface = self.swap_chain.GetBuffer(0)?;
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: self.dpi as f32,
                dpiY: self.dpi as f32,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                colorContext: std::mem::ManuallyDrop::new(None),
            };
            let bitmap = self
                .d2d_context
                .CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
            self.d2d_context.SetTarget(&bitmap);
            self.d2d_context.SetDpi(self.dpi as f32, self.dpi as f32);
            self.target_bitmap = Some(bitmap);
            Ok(())
        }
    }

    fn get_or_load_icon(&mut self, exe_key: &str, exe_path: &str) -> Option<&ID2D1Bitmap1> {
        if !self.icon_cache.contains_key(exe_key) {
            let bitmap = extract_exe_icon(exe_path).and_then(|icon| unsafe {
                let props = D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                    colorContext: std::mem::ManuallyDrop::new(None),
                };
                self.d2d_context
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
            self.icon_cache.insert(exe_key.to_string(), bitmap);
        }
        self.icon_cache.get(exe_key).and_then(|opt| opt.as_ref())
    }

    pub fn render(&mut self, items: &[DockItem]) -> Result<()> {
        // 先确保所有需要绘制的图标已缓存
        for item in items {
            let _ = self.get_or_load_icon(&item.exe_key, &item.exe_path);
        }

        unsafe {
            let scale = self.dpi as f32 / 96.0;
            let dip_w = self.width as f32 / scale;
            let dip_h = self.height as f32 / scale;

            self.d2d_context.BeginDraw();
            self.d2d_context.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            // 绘制各应用图标与运行状态指示点（含 Hover 弹簧放大与微上浮）
            let pinned_count = items.iter().filter(|i| i.is_pinned).count();
            let total_count = items.len();
            let base_icon_size = self.metrics.icon_size_dip;
            let base_icon_y = ((dip_h - base_icon_size) * 0.5) - 3.5;

            let dot_brush_running = self.d2d_context.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.18,
                    g: 0.18,
                    b: 0.22,
                    a: 0.65,
                },
                None,
            )?;
            let dot_brush_active = self.d2d_context.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.05,
                    g: 0.45,
                    b: 0.95,
                    a: 0.95,
                },
                None,
            )?;

            if let Some(div_x) = self.metrics.divider_x_dip(dip_w, pinned_count, total_count) {
                let divider_brush = self.d2d_context.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 0.15,
                        g: 0.15,
                        b: 0.18,
                        a: 0.28,
                    },
                    None,
                )?;
                let div_w = 1.5;
                let div_h = 34.0;
                let div_top = (dip_h - div_h) * 0.5 - 2.0;
                let div_rect = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: div_x - div_w * 0.5,
                        top: div_top,
                        right: div_x + div_w * 0.5,
                        bottom: div_top + div_h,
                    },
                    radiusX: div_w * 0.5,
                    radiusY: div_w * 0.5,
                };
                self.d2d_context
                    .FillRoundedRectangle(&div_rect, &divider_brush);
            }

            let shadow_outer_brush = self.d2d_context.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.07,
                },
                None,
            )?;
            let shadow_inner_brush = self.d2d_context.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.14,
                },
                None,
            )?;
            let tile_rim_brush = self.d2d_context.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 0.88,
                },
                None,
            )?;
            let gradient_stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: D2D1_COLOR_F {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 0.96,
                    },
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: D2D1_COLOR_F {
                        r: 0.91,
                        g: 0.92,
                        b: 0.95,
                        a: 0.92,
                    },
                },
            ];
            let stop_collection = ID2D1RenderTarget::CreateGradientStopCollection(
                &self.d2d_context,
                &gradient_stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            )?;

            for (idx, item) in items.iter().enumerate() {
                let s = item.scale.value;
                let tile_size = base_icon_size * s;
                let lift_y = (s - 1.0) * 14.0;
                let tile_radius = tile_size * 0.225;

                let slot_center_x =
                    self.metrics
                        .slot_center_x_dip(idx, dip_w, pinned_count, total_count);
                let tile_left = slot_center_x - tile_size * 0.5;
                let tile_top = base_icon_y - (tile_size - base_icon_size) * 0.5 - lift_y;
                let tile_right = tile_left + tile_size;
                let tile_bottom = tile_top + tile_size;

                // 1. 柔和双层投影，让圆角方块图标浮于毛玻璃之上
                let outer_shadow = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: tile_left - 0.5,
                        top: tile_top + 2.5 * s,
                        right: tile_right + 0.5,
                        bottom: tile_bottom + 3.5 * s,
                    },
                    radiusX: tile_radius + 0.5,
                    radiusY: tile_radius + 0.5,
                };
                self.d2d_context
                    .FillRoundedRectangle(&outer_shadow, &shadow_outer_brush);

                let inner_shadow = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: tile_left,
                        top: tile_top + 1.2 * s,
                        right: tile_right,
                        bottom: tile_bottom + 1.8 * s,
                    },
                    radiusX: tile_radius,
                    radiusY: tile_radius,
                };
                self.d2d_context
                    .FillRoundedRectangle(&inner_shadow, &shadow_inner_brush);

                // 2. 手机 App 风格统一圆角正方形（Squircle 比例）渐变底板
                let tile_brush = self.d2d_context.CreateLinearGradientBrush(
                    &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                        startPoint: Vector2 {
                            X: tile_left,
                            Y: tile_top,
                        },
                        endPoint: Vector2 {
                            X: tile_left,
                            Y: tile_bottom,
                        },
                    },
                    None,
                    &stop_collection,
                )?;

                let tile_rect = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: tile_left,
                        top: tile_top,
                        right: tile_right,
                        bottom: tile_bottom,
                    },
                    radiusX: tile_radius,
                    radiusY: tile_radius,
                };
                self.d2d_context
                    .FillRoundedRectangle(&tile_rect, &tile_brush);

                let rim_rect = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: tile_left + 0.4,
                        top: tile_top + 0.4,
                        right: tile_right - 0.4,
                        bottom: tile_bottom - 0.4,
                    },
                    radiusX: (tile_radius - 0.4).max(0.0),
                    radiusY: (tile_radius - 0.4).max(0.0),
                };
                self.d2d_context
                    .DrawRoundedRectangle(&rim_rect, &tile_rim_brush, 0.8, None);

                // 3. 应用原始图标居中内嵌于圆角方块内（保留 16% 内边距）
                let inner_size = tile_size * 0.68;
                let inner_left = slot_center_x - inner_size * 0.5;
                let inner_top = tile_top + (tile_size - inner_size) * 0.5;
                let dest = D2D_RECT_F {
                    left: inner_left,
                    top: inner_top,
                    right: inner_left + inner_size,
                    bottom: inner_top + inner_size,
                };

                if let Some(Some(bitmap)) = self.icon_cache.get(&item.exe_key) {
                    self.d2d_context.DrawBitmap(
                        bitmap,
                        Some(&dest),
                        1.0,
                        D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                        None,
                        None,
                    );
                }

                if item.is_running {
                    let dot_w = if item.is_active { 10.0 } else { 4.5 };
                    let dot_h = 4.0;
                    let dot_y = dip_h - 8.5;
                    let dot_rect = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: slot_center_x - dot_w * 0.5,
                            top: dot_y - dot_h * 0.5,
                            right: slot_center_x + dot_w * 0.5,
                            bottom: dot_y + dot_h * 0.5,
                        },
                        radiusX: dot_h * 0.5,
                        radiusY: dot_h * 0.5,
                    };
                    let brush = if item.is_active {
                        &dot_brush_active
                    } else {
                        &dot_brush_running
                    };
                    self.d2d_context.FillRoundedRectangle(&dot_rect, brush);
                }
            }

            // 1px 玻璃内高光描边（与 CompositionRoundedRectangleGeometry 圆角严丝合缝）
            let border_brush = self.d2d_context.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 0.55,
                },
                None,
            )?;

            let inset = 0.5;
            let rect = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: inset,
                    top: inset,
                    right: (dip_w - inset).max(inset),
                    bottom: (dip_h - inset).max(inset),
                },
                radiusX: self.metrics.corner_radius_dip,
                radiusY: self.metrics.corner_radius_dip,
            };
            self.d2d_context
                .DrawRoundedRectangle(&rect, &border_brush, 1.0, None);

            self.d2d_context.EndDraw(None, None)?;
            self.swap_chain.Present(1, DXGI_PRESENT(0)).ok()?;
            Ok(())
        }
    }
}
