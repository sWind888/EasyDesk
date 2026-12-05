use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP,
    D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
    D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
    D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2,
    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT, ID2D1Bitmap1,
    ID2D1Device, ID2D1DeviceContext, ID2D1Factory1, ID2D1RenderTarget,
    ID2D1SolidColorBrush,
};
use windows_numerics::Vector2;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11RenderTargetView, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGISurface, IDXGISwapChain1,
};
use windows::Win32::Foundation::HWND;
use windows::core::{IUnknown, Interface, Result};

use crate::config::{GlassTheme, IconTileStyle};
use crate::dock::{DockItem, DockLayout, DockMetrics};
use crate::platform::icons::IconCache;

mod liquid_glass;
use liquid_glass::LiquidGlass;

/// D3D11 + Direct2D 透明前景渲染器（通过 CompositionSurface 挂载到 Windows.UI.Composition）。
pub struct DockRenderer {
    _d3d_device: ID3D11Device,
    swap_chain: IDXGISwapChain1,
    _d2d_factory: ID2D1Factory1,
    _d2d_device: ID2D1Device,
    d2d_context: ID2D1DeviceContext,
    target_bitmap: Option<ID2D1Bitmap1>,
    glass_target: Option<ID3D11RenderTargetView>,
    liquid_glass: Option<LiquidGlass>,
    tile_shadow_brush: ID2D1SolidColorBrush,
    icon_cache: IconCache,
    buffer_width: u32,
    height: u32,
    dpi: u32,
    metrics: DockMetrics,
}

impl DockRenderer {
    pub fn new(
        width: u32,
        height: u32,
        dpi: u32,
        metrics: DockMetrics,
    ) -> Result<Self> {
        unsafe {
            let gpu = crate::platform::gpu_shared::shared_gpu()?;
            let d3d_device = gpu.d3d_device;
            let dxgi_device = gpu.dxgi_device;
            let d2d_factory = gpu.d2d_factory;
            let d2d_device = gpu.d2d_device;
            let d2d_context = d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;

            let dxgi_factory = gpu.dxgi_factory;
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

            let tile_shadow_brush = d2d_context.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.12,
                },
                None,
            )?;

            let mut renderer = Self {
                _d3d_device: d3d_device,
                swap_chain,
                _d2d_factory: d2d_factory,
                _d2d_device: d2d_device,
                d2d_context,
                target_bitmap: None,
                glass_target: None,
                liquid_glass: None,
                tile_shadow_brush,
                icon_cache: IconCache::new(),
                buffer_width: desc.Width,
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

    pub fn start_liquid_glass(&mut self, hwnd: HWND, top: i32) -> Result<()> {
        if self.liquid_glass.is_none() {
            self.liquid_glass = Some(LiquidGlass::new(&self._d3d_device)?);
        }
        if let Some(glass) = &mut self.liquid_glass {
            glass.start(&self._d3d_device, hwnd, top)?;
        }
        Ok(())
    }

    pub fn stop_liquid_glass(&mut self) {
        if let Some(glass) = &mut self.liquid_glass {
            glass.stop();
        }
    }

    pub fn update_liquid_glass(&mut self) -> Option<bool> {
        self.liquid_glass.as_mut()?.update()
    }

    pub fn invalidate_icon(&mut self, exe_key: &str) {
        self.icon_cache.invalidate(exe_key);
    }

    pub fn resize(&mut self, width: u32, height: u32, dpi: u32) -> Result<()> {
        let buffer_width = width.max(1);
        let height = height.max(1);
        unsafe {
            if self.buffer_width != buffer_width || self.height != height {
                self.d2d_context.SetTarget(None);
                self.target_bitmap = None;
                self.glass_target = None;
                if let Err(err) = self.swap_chain.ResizeBuffers(
                    2, buffer_width, height, DXGI_FORMAT_B8G8R8A8_UNORM, Default::default(),
                ) {
                    self.bind_swap_chain_target()?;
                    return Err(err);
                }
                self.buffer_width = buffer_width;
                self.height = height;
                self.bind_swap_chain_target()?;
            }
            if self.dpi != dpi {
                self.d2d_context.SetDpi(dpi as f32, dpi as f32);
                self.dpi = dpi;
            }
        }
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
            let texture: ID3D11Texture2D = self.swap_chain.GetBuffer(0)?;
            self._d3d_device.CreateRenderTargetView(&texture, None, Some(&mut self.glass_target))?;
            Ok(())
        }
    }

    pub fn request_icons(&mut self, hwnd: HWND, items: &[DockItem]) {
        self.icon_cache.request(
            hwnd,
            items.iter().filter(|item| !item.is_drawer)
                .map(|item| (item.exe_key.as_str(), item.exe_path.as_str())),
        );
    }

    pub fn render(
        &mut self,
        items: &[DockItem],
        layout: &DockLayout,
        theme: GlassTheme,
        tile_style: IconTileStyle,
        dragging_idx: Option<usize>,
    ) -> Result<()> {
        self.icon_cache.upload_ready(&self.d2d_context);
        let _ = self.update_liquid_glass();
        let glass_drawn = self.liquid_glass.as_ref()
            .zip(self.glass_target.as_ref())
            .is_some_and(|(glass, target)| glass.draw(target, self.metrics.corner_radius_dip, self.dpi));

        unsafe {
            let scale = self.dpi as f32 / 96.0;
            let dip_h = self.height as f32 / scale;

            self.d2d_context.BeginDraw();
            if !glass_drawn {
                self.d2d_context.Clear(Some(&D2D1_COLOR_F::default()));
            }

            let is_dark = theme.is_dark();

            // 绘制各应用图标与运行状态指示点（含 Hover 弹簧放大、邻居推开、点击微缩与启动弹跳）
            let base_icon_size = self.metrics.icon_size_dip;
            let base_icon_y = ((dip_h - base_icon_size) * 0.5) - 3.5;
            let top_padding = 2.0;
            let icon_bottom = dip_h - 13.0;

            let dot_brush_running = self.d2d_context.CreateSolidColorBrush(
                &if is_dark {
                    D2D1_COLOR_F {
                        r: 0.92,
                        g: 0.92,
                        b: 0.96,
                        a: 0.72,
                    }
                } else {
                    D2D1_COLOR_F {
                        r: 0.18,
                        g: 0.18,
                        b: 0.22,
                        a: 0.65,
                    }
                },
                None,
            )?;
            let dot_brush_active = self.d2d_context.CreateSolidColorBrush(
                &if is_dark {
                    D2D1_COLOR_F {
                        r: 0.25,
                        g: 0.62,
                        b: 1.0,
                        a: 0.98,
                    }
                } else {
                    D2D1_COLOR_F {
                        r: 0.05,
                        g: 0.45,
                        b: 0.95,
                        a: 0.95,
                    }
                },
                None,
            )?;

            if let Some(div_x) = layout.divider_x_dip {
                let divider_brush = self.d2d_context.CreateSolidColorBrush(
                    &if is_dark {
                        D2D1_COLOR_F {
                            r: 1.0,
                            g: 1.0,
                            b: 1.0,
                            a: 0.24,
                        }
                    } else {
                        D2D1_COLOR_F {
                            r: 0.15,
                            g: 0.15,
                            b: 0.18,
                            a: 0.28,
                        }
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

            let tile_rim_brush = self.d2d_context.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: if is_dark { 0.16 } else { 0.35 },
                },
                None,
            )?;

            // 先绘制普通图标，最后绘制正在拖拽的图标（置顶悬浮），位置使用弹簧插值 pos_x
            let mut draw_order: Vec<usize> = (0..items.len())
                .filter(|&i| dragging_idx != Some(i))
                .collect();
            if let Some(di) = dragging_idx
                && di < items.len()
            {
                draw_order.push(di);
            }

            for idx in draw_order {
                let item = &items[idx];
                let s = item.effective_scale();
                let hover_lift = (item.scale.value - 1.0).max(0.0) * 14.0;
                let desired_lift = hover_lift - item.bounce_offset_dip();
                let tile_size = (base_icon_size * s).min(icon_bottom - top_padding);
                let tile_radius = tile_size * 0.225;

                let slot_center_x = item
                    .pos_x
                    .map(|p| p.value)
                    .unwrap_or_else(|| layout.centers_dip.get(idx).copied().unwrap_or(0.0));
                let tile_left = slot_center_x - tile_size * 0.5;
                let rest_top = (base_icon_y - (tile_size - base_icon_size) * 0.5)
                    .max(top_padding)
                    .min(icon_bottom - tile_size);
                let lift_space = rest_top - top_padding;
                // Ease into the remaining headroom so hover and launch bounce stay inside the glass.
                let lift = lift_space * desired_lift / (lift_space + desired_lift).max(f32::EPSILON);
                let tile_top = rest_top - lift;
                let tile_right = tile_left + tile_size;
                let tile_bottom = tile_top + tile_size;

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
                    .FillRoundedRectangle(&inner_shadow, &self.tile_shadow_brush);

                // 图标底板保留用户选择的配色。
                let accent = if item.is_drawer {
                    Some((92, 118, 178))
                } else {
                    self.icon_cache
                        .get(&item.exe_key)
                        .and_then(|c| c.accent_rgb)
                };
                let (top_col, bot_col) = tile_gradient_colors(tile_style, is_dark, accent);
                let gradient_stops = [
                    D2D1_GRADIENT_STOP {
                        position: 0.0,
                        color: top_col,
                    },
                    D2D1_GRADIENT_STOP {
                        position: 1.0,
                        color: bot_col,
                    },
                ];
                let stop_collection = ID2D1RenderTarget::CreateGradientStopCollection(
                    &self.d2d_context,
                    &gradient_stops,
                    D2D1_GAMMA_2_2,
                    D2D1_EXTEND_MODE_CLAMP,
                )?;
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

                // 让原始图标占据更多底板面积。
                let inner_size = tile_size * if item.is_drawer { 0.62 } else { 0.76 };
                let inner_left = slot_center_x - inner_size * 0.5;
                let inner_top = tile_top + (tile_size - inner_size) * 0.5;
                let dest = D2D_RECT_F {
                    left: inner_left,
                    top: inner_top,
                    right: inner_left + inner_size,
                    bottom: inner_top + inner_size,
                };

                if item.is_drawer {
                    let use_light_glyph = match tile_style {
                        IconTileStyle::PearlWhite => false,
                        IconTileStyle::DarkSlate => true,
                        IconTileStyle::AutoAccent => is_dark,
                    };
                    let dot_brush = self.d2d_context.CreateSolidColorBrush(
                        &D2D1_COLOR_F {
                            r: if use_light_glyph {
                                1.0
                            } else {
                                0.22
                            },
                            g: if use_light_glyph {
                                1.0
                            } else {
                                0.24
                            },
                            b: if use_light_glyph {
                                1.0
                            } else {
                                0.30
                            },
                            a: 0.92,
                        },
                        None,
                    )?;
                    let cell = inner_size * 0.24;
                    let gap = (inner_size - cell * 3.0) * 0.5;
                    let rad = cell * 0.28;
                    for row in 0..3 {
                        for col in 0..3 {
                            let x = inner_left + (col as f32) * (cell + gap);
                            let y = inner_top + (row as f32) * (cell + gap);
                            let r = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: x,
                                    top: y,
                                    right: x + cell,
                                    bottom: y + cell,
                                },
                                radiusX: rad,
                                radiusY: rad,
                            };
                            self.d2d_context.FillRoundedRectangle(&r, &dot_brush);
                        }
                    }
                } else if let Some(cached) = self.icon_cache.get(&item.exe_key) {
                    self.d2d_context.DrawBitmap(
                        &cached.bitmap,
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

            self.d2d_context.EndDraw(None, None)?;
            self.swap_chain.Present(1, DXGI_PRESENT(0)).ok()?;
            Ok(())
        }
    }
}



fn tile_gradient_colors(
    style: IconTileStyle,
    is_dark_glass: bool,
    accent: Option<(u8, u8, u8)>,
) -> (D2D1_COLOR_F, D2D1_COLOR_F) {
    match style {
        IconTileStyle::PearlWhite => (
            D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 0.96,
            },
            D2D1_COLOR_F {
                r: 0.91,
                g: 0.92,
                b: 0.95,
                a: 0.92,
            },
        ),
        IconTileStyle::DarkSlate => (
            D2D1_COLOR_F {
                r: 0.24,
                g: 0.25,
                b: 0.29,
                a: 0.94,
            },
            D2D1_COLOR_F {
                r: 0.15,
                g: 0.16,
                b: 0.19,
                a: 0.92,
            },
        ),
        IconTileStyle::AutoAccent => match accent {
            Some((r, g, b)) => {
                let (r, g, b) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
                let (top, bottom, top_alpha, bottom_alpha) = if is_dark_glass {
                    (0.23, 0.16, 0.76, 0.68)
                } else {
                    (0.88, 0.77, 0.72, 0.64)
                };
                (
                    D2D1_COLOR_F {
                        r: top + r * 0.10,
                        g: top + g * 0.10,
                        b: top + b * 0.10,
                        a: top_alpha,
                    },
                    D2D1_COLOR_F {
                        r: bottom + r * 0.12,
                        g: bottom + g * 0.12,
                        b: bottom + b * 0.12,
                        a: bottom_alpha,
                    },
                )
            }
            None => tile_gradient_colors(
                if is_dark_glass {
                    IconTileStyle::DarkSlate
                } else {
                    IconTileStyle::PearlWhite
                },
                is_dark_glass,
                None,
            ),
        },
    }
}
