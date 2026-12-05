use windows::Win32::Foundation::{E_FAIL, E_NOTIMPL, HWND, POINT, RECT};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_BUFFER_DESC,
    D3D11_COMPARISON_NEVER, D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_SAMPLER_DESC,
    D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_VIEWPORT,
    ID3D11Buffer, ID3D11Device, ID3D11DeviceContext, ID3D11PixelShader, ID3D11RenderTargetView,
    ID3D11SamplerState, ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, IDXGIDevice, IDXGIOutput1,
    IDXGIOutputDuplication,
};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
};
use windows::core::{Error, Interface, PCSTR, Result, s};

const SHADER: &[u8] = include_bytes!("liquid_glass.hlsl");

pub(super) struct LiquidGlass {
    context: ID3D11DeviceContext,
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    constants: ID3D11Buffer,
    capture: Option<DesktopBand>,
}

impl LiquidGlass {
    pub fn new(device: &ID3D11Device) -> Result<Self> {
        unsafe {
            let vertex_code = compile(s!("vertex"), s!("vs_5_0"))?;
            let pixel_code = compile(s!("glass"), s!("ps_5_0"))?;
            let mut vertex = None;
            let mut pixel = None;
            let mut sampler = None;
            let mut constants = None;
            device.CreateVertexShader(blob_bytes(&vertex_code), None, Some(&mut vertex))?;
            device.CreatePixelShader(blob_bytes(&pixel_code), None, Some(&mut pixel))?;
            device.CreateSamplerState(
                &D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    ComparisonFunc: D3D11_COMPARISON_NEVER,
                    MaxLOD: f32::MAX,
                    ..Default::default()
                },
                Some(&mut sampler),
            )?;
            device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: size_of::<[f32; 8]>() as u32,
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut constants),
            )?;
            Ok(Self {
                context: device.GetImmediateContext()?,
                vertex: vertex.ok_or(E_FAIL)?,
                pixel: pixel.ok_or(E_FAIL)?,
                sampler: sampler.ok_or(E_FAIL)?,
                constants: constants.ok_or(E_FAIL)?,
                capture: None,
            })
        }
    }

    pub fn start(&mut self, device: &ID3D11Device, hwnd: HWND, top: i32) -> Result<()> {
        if self.capture.is_none() {
            self.capture = Some(DesktopBand::new(device, hwnd, top)?);
        }
        Ok(())
    }

    pub fn stop(&mut self) {
        self.capture = None;
    }

    pub fn update(&mut self) -> Option<bool> {
        let capture = self.capture.as_mut()?;
        match capture.update(&self.context) {
            Ok(new_frame) => Some(new_frame),
            Err(error) => {
                eprintln!("EasyDesk glass background: {error}");
                self.stop();
                None
            }
        }
    }

    pub fn draw(&self, target: &ID3D11RenderTargetView, radius: f32, dpi: u32) -> bool {
        let Some(capture) = self.capture.as_ref().filter(|capture| capture.ready) else {
            return false;
        };
        let mut bounds = RECT::default();
        if unsafe { GetWindowRect(capture.hwnd, &mut bounds) }.is_err() {
            return false;
        }
        let width = bounds.right - bounds.left;
        let height = bounds.bottom - bounds.top;
        let scale = dpi as f32 / 96.0;
        let constants = [
            width as f32,
            height as f32,
            (capture.region.right - capture.region.left) as f32,
            (capture.region.bottom - capture.region.top) as f32,
            (bounds.left - capture.region.left) as f32,
            (bounds.top - capture.region.top) as f32,
            radius * scale,
            scale,
        ];
        unsafe {
            let ctx = &self.context;
            ctx.ClearRenderTargetView(target, &[0.0; 4]);
            ctx.UpdateSubresource(&self.constants, 0, None, constants.as_ptr().cast(), 0, 0);
            ctx.RSSetState(None);
            ctx.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: width as f32,
                Height: height as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            ctx.IASetInputLayout(None);
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.VSSetShader(&self.vertex, None);
            ctx.PSSetShader(&self.pixel, None);
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            ctx.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            ctx.PSSetShaderResources(0, Some(&[Some(capture.view.clone())]));
            ctx.OMSetBlendState(None, None, u32::MAX);
            ctx.OMSetRenderTargets(Some(&[Some(target.clone())]), None);
            ctx.Draw(3, 0);
            ctx.OMSetRenderTargets(None, None);
            ctx.PSSetShaderResources(0, Some(&[None]));
        }
        true
    }
}

struct DesktopBand {
    hwnd: HWND,
    duplication: IDXGIOutputDuplication,
    output: RECT,
    region: RECT,
    texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
    ready: bool,
}

impl DesktopBand {
    fn new(device: &ID3D11Device, hwnd: HWND, top: i32) -> Result<Self> {
        unsafe {
            let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
            let dxgi: IDXGIDevice = device.cast()?;
            let adapter = dxgi.GetAdapter()?;
            let mut index = 0;
            let (output, desc) = loop {
                let output = adapter.EnumOutputs(index)?;
                let desc = output.GetDesc()?;
                if desc.Monitor == monitor {
                    break (output.cast::<IDXGIOutput1>()?, desc);
                }
                index += 1;
            };
            if !matches!(
                desc.Rotation,
                DXGI_MODE_ROTATION_IDENTITY | DXGI_MODE_ROTATION_UNSPECIFIED
            ) {
                return Err(E_NOTIMPL.into());
            }

            let duplication = output.DuplicateOutput(device)?;
            let screen = desc.DesktopCoordinates;
            let region = RECT {
                top: (top - 220).clamp(screen.top, screen.bottom - 1),
                ..screen
            };
            let mut texture = None;
            device.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: (region.right - region.left) as u32,
                    Height: (region.bottom - region.top) as u32,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut texture),
            )?;
            let texture = texture.ok_or(E_FAIL)?;
            let mut view = None;
            device.CreateShaderResourceView(&texture, None, Some(&mut view))?;
            let view = view.ok_or(E_FAIL)?;

            // Exclude this window so the lens can sample the desktop without feeding back.
            SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)?;
            Ok(Self {
                hwnd,
                duplication,
                output: screen,
                region,
                texture,
                view,
                ready: false,
            })
        }
    }

    fn update(&mut self, context: &ID3D11DeviceContext) -> Result<bool> {
        unsafe {
            let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut frame = None;
            match self
                .duplication
                .AcquireNextFrame(0, &mut frame_info, &mut frame)
            {
                Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(false),
                status => status?,
            }
            let result = (|| {
                if self.ready && frame_info.LastPresentTime == 0 {
                    return Ok(false);
                }
                let frame: ID3D11Texture2D = frame.ok_or(E_FAIL)?.cast()?;
                context.CopySubresourceRegion(
                    &self.texture,
                    0,
                    0,
                    0,
                    0,
                    &frame,
                    0,
                    Some(&D3D11_BOX {
                        left: (self.region.left - self.output.left) as u32,
                        right: (self.region.right - self.output.left) as u32,
                        top: (self.region.top - self.output.top) as u32,
                        bottom: (self.region.bottom - self.output.top) as u32,
                        front: 0,
                        back: 1,
                    }),
                );
                self.ready = true;
                Ok(true)
            })();
            let released = self.duplication.ReleaseFrame();
            result.and_then(|new_frame| released.map(|()| new_frame))
        }
    }
}

impl Drop for DesktopBand {
    fn drop(&mut self) {
        unsafe {
            let _ = SetWindowDisplayAffinity(self.hwnd, WDA_NONE);
        }
    }
}

fn compile(entry: PCSTR, target: PCSTR) -> Result<ID3DBlob> {
    unsafe {
        let mut code = None;
        let mut errors = None;
        D3DCompile(
            SHADER.as_ptr().cast(),
            SHADER.len(),
            s!("liquid_glass.hlsl"),
            None,
            None,
            entry,
            target,
            0,
            0,
            &mut code,
            Some(&mut errors),
        )
        .map_err(|error| match errors {
            Some(blob) => Error::new(
                error.code(),
                String::from_utf8_lossy(blob_bytes(&blob)).trim_end_matches('\0'),
            ),
            None => error,
        })?;
        code.ok_or_else(|| E_FAIL.into())
    }
}

unsafe fn blob_bytes(blob: &ID3DBlob) -> &[u8] {
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize()) }
}
