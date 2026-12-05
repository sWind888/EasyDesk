use std::cell::RefCell;
use windows::Win32::Graphics::Direct2D::{
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1CreateFactory, ID2D1Device, ID2D1Factory1,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory, IDWriteFactory,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIDevice, IDXGIDevice3, IDXGIFactory2,
};
use windows::core::{Interface, Result};

/// 全进程共享的单一 D3D11 + DXGI + Direct2D + DirectWrite 设备上下文，
/// 供 Dock、应用展开栏、设置页、缩略图预览与文件夹堆栈共同复用，大幅降低私有提交内存与冷启动开销。
#[derive(Clone)]
pub struct SharedGpu {
    pub d3d_device: ID3D11Device,
    pub dxgi_device: IDXGIDevice,
    pub dxgi_factory: IDXGIFactory2,
    pub d2d_factory: ID2D1Factory1,
    pub d2d_device: ID2D1Device,
    pub dwrite_factory: IDWriteFactory,
}

thread_local! {
    static SHARED_GPU: RefCell<Option<SharedGpu>> = const { RefCell::new(None) };
}

pub fn shared_gpu() -> Result<SharedGpu> {
    if let Some(existing) = SHARED_GPU.with(|s| s.borrow().clone()) {
        return Ok(existing);
    }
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
        let dxgi_factory: IDXGIFactory2 = CreateDXGIFactory1()?;
        let d2d_factory: ID2D1Factory1 =
            D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let d2d_device = d2d_factory.CreateDevice(&dxgi_device)?;
        let dwrite_factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;

        let gpu = SharedGpu {
            d3d_device,
            dxgi_device,
            dxgi_factory,
            d2d_factory,
            d2d_device,
            dwrite_factory,
        };
        SHARED_GPU.with(|s| {
            *s.borrow_mut() = Some(gpu.clone());
        });
        Ok(gpu)
    }
}

pub fn trim_shared_gpu() {
    SHARED_GPU.with(|s| {
        if let Some(gpu) = s.borrow().as_ref() {
            unsafe {
                if let Ok(dxgi3) = gpu.d3d_device.cast::<IDXGIDevice3>() {
                    dxgi3.Trim();
                }
                gpu.d2d_device.ClearResources(0);
            }
        }
    });
}

pub fn release_shared_gpu() {
    SHARED_GPU.with(|slot| drop(slot.borrow_mut().take()));
}
