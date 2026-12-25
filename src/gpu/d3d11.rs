//! The drawing layer on Direct3D 11.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::{offset_of, size_of, size_of_val};

use windows::Win32::Foundation::{HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::{Interface, PCSTR, s};

use super::{ClipRect, Filter, Gpu, GpuError, TextureId, Vertex, VideoTarget, check_size};

/// One pair of shaders draws everything: pixels to clip space, then texture times colour, both premultiplied.
const SHADER: &str = r#"
cbuffer Screen : register(b0) { float2 size; float2 unused; };
Texture2D picture : register(t0);
SamplerState filtering : register(s0);
struct In { float2 pos : POSITION; float2 uv : TEXCOORD0; float4 color : COLOR0; };
struct Out { float4 pos : SV_Position; float2 uv : TEXCOORD0; float4 color : COLOR0; };
Out vs(In v) {
    Out o;
    o.pos = float4(v.pos.x / size.x * 2 - 1, 1 - v.pos.y / size.y * 2, 0, 1);
    o.uv = v.uv;
    o.color = v.color;
    return o;
}
float4 ps(Out v) : SV_Target { return picture.Sample(filtering, v.uv) * v.color; }
"#;

/// Windows' error as ours, with what was being done.
fn failed(what: &str) -> impl FnOnce(windows::core::Error) -> GpuError + '_ {
    move |error| match error.code() {
        DXGI_ERROR_DEVICE_REMOVED | DXGI_ERROR_DEVICE_RESET => GpuError::DeviceLost,
        _ => GpuError::Other(format!("{what}: {error}")),
    }
}

/// The object a successful call filled in.
fn made<T>(what: &str, object: Option<T>) -> Result<T, GpuError> {
    object.ok_or_else(|| GpuError::Other(format!("{what}: Windows returned nothing")))
}

/// Compiles one entry point of [`SHADER`].
fn compile(entry: PCSTR, target: PCSTR) -> Result<Vec<u8>, GpuError> {
    let mut code: Option<ID3DBlob> = None;
    // SAFETY: the source outlives the call, and the blob owns the bytes copied out of it.
    unsafe {
        D3DCompile(SHADER.as_ptr().cast(), SHADER.len(), PCSTR::null(), None, None, entry, target, D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &mut code, None)
            .map_err(failed("compiling a shader"))?;
        let code = made("compiling a shader", code)?;
        Ok(std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize()).to_vec())
    }
}

/// A texture and the view the shader reads it through.
struct Texture {
    texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
}

/// A buffer the CPU rewrites for every draw. It only ever grows.
struct StreamBuffer {
    buffer: Option<ID3D11Buffer>,
    bytes: usize,
    bind: D3D11_BIND_FLAG,
}

impl StreamBuffer {
    fn new(bind: D3D11_BIND_FLAG) -> StreamBuffer {
        StreamBuffer { buffer: None, bytes: 0, bind }
    }

    /// Fills the buffer with `data`, making a larger one when it does not fit.
    fn write<T: Copy>(&mut self, device: &ID3D11Device, context: &ID3D11DeviceContext, data: &[T]) -> windows::core::Result<()> {
        let bytes = size_of_val(data);
        if self.buffer.is_none() || self.bytes < bytes {
            let size = bytes.next_power_of_two().max(4096);
            let desc = D3D11_BUFFER_DESC {
                ByteWidth: size as u32,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: self.bind.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                ..Default::default()
            };
            let mut buffer = None;
            // SAFETY: the description and the result are live locals.
            unsafe { device.CreateBuffer(&desc, None, Some(&mut buffer))? };
            (self.buffer, self.bytes) = (buffer, size);
        }
        let Some(buffer) = &self.buffer else { return Ok(()) };
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: the mapped memory is at least `bytes` long (made so above) and is written before it is unmapped.
        unsafe {
            context.Map(buffer, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))?;
            std::ptr::copy_nonoverlapping(data.as_ptr().cast::<u8>(), mapped.pData.cast::<u8>(), bytes);
            context.Unmap(buffer, 0);
        }
        Ok(())
    }
}

/// The device, and everything on it that does not depend on a window.
pub struct Kit {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    max_side: u32,
    vertex_shader: ID3D11VertexShader,
    pixel_shader: ID3D11PixelShader,
    layout: ID3D11InputLayout,
    blend: ID3D11BlendState,
    rasterizer: ID3D11RasterizerState,
    linear: ID3D11SamplerState,
    nearest: ID3D11SamplerState,
}

/// A window's Direct3D 11 device and swap chain.
pub struct D3d11Gpu {
    kit: Kit,
    swap_chain: IDXGISwapChain1,
    /// The frame being drawn. `None` only while the swap chain is being resized.
    back_buffer: Option<(ID3D11Texture2D, ID3D11RenderTargetView)>,
    size: (u32, u32),
    vertices: StreamBuffer,
    indices: StreamBuffer,
    screen: StreamBuffer,
    textures: HashMap<TextureId, Texture>,
    next_id: u32,
}

impl Kit {
    /// Makes the device. Loading the graphics card's driver takes about 0.2 s, so this is worth starting early.
    pub fn new() -> Result<Kit, GpuError> {
        let (device, context) = make_device()?;
        // SAFETY: plain Direct3D set-up; every pointer is to a live local.
        unsafe {
            let vs = compile(s!("vs"), s!("vs_4_0"))?;
            let ps = compile(s!("ps"), s!("ps_4_0"))?;
            let element = |name, format, offset: usize| D3D11_INPUT_ELEMENT_DESC {
                SemanticName: name,
                Format: format,
                AlignedByteOffset: offset as u32,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                ..Default::default()
            };
            let elements = [
                element(s!("POSITION"), DXGI_FORMAT_R32G32_FLOAT, offset_of!(Vertex, pos)),
                element(s!("TEXCOORD"), DXGI_FORMAT_R32G32_FLOAT, offset_of!(Vertex, uv)),
                element(s!("COLOR"), DXGI_FORMAT_R8G8B8A8_UNORM, offset_of!(Vertex, color)),
            ];
            let (mut vertex_shader, mut pixel_shader, mut layout) = (None, None, None);
            device.CreateVertexShader(&vs, None, Some(&mut vertex_shader)).map_err(failed("making a shader"))?;
            device.CreatePixelShader(&ps, None, Some(&mut pixel_shader)).map_err(failed("making a shader"))?;
            device.CreateInputLayout(&elements, &vs, Some(&mut layout)).map_err(failed("making the vertex layout"))?;

            let mut blend_desc = D3D11_BLEND_DESC::default();
            blend_desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            let mut blend = None;
            device.CreateBlendState(&blend_desc, Some(&mut blend)).map_err(failed("making the blend state"))?;
            let raster_desc = D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                DepthClipEnable: true.into(),
                ScissorEnable: true.into(),
                ..Default::default()
            };
            let mut rasterizer = None;
            device.CreateRasterizerState(&raster_desc, Some(&mut rasterizer)).map_err(failed("making the rasterizer state"))?;
            let sampler = |filter| {
                let desc = D3D11_SAMPLER_DESC {
                    Filter: filter,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    MaxLOD: f32::MAX,
                    ..Default::default()
                };
                let mut state = None;
                device.CreateSamplerState(&desc, Some(&mut state)).map_err(failed("making a sampler"))?;
                made("making a sampler", state)
            };
            // (only enlarging is sharp: shrinking without smoothing would shimmer)
            let (linear, nearest) = (sampler(D3D11_FILTER_MIN_MAG_MIP_LINEAR)?, sampler(D3D11_FILTER_MIN_LINEAR_MAG_POINT_MIP_LINEAR)?);

            let max_side = if device.GetFeatureLevel().0 >= D3D_FEATURE_LEVEL_11_0.0 { 16384 } else { 8192 };
            Ok(Kit {
                vertex_shader: made("making a shader", vertex_shader)?,
                pixel_shader: made("making a shader", pixel_shader)?,
                layout: made("making the vertex layout", layout)?,
                blend: made("making the blend state", blend)?,
                rasterizer: made("making the rasterizer state", rasterizer)?,
                device,
                context,
                max_side,
                linear,
                nearest,
            })
        }
    }
}

impl D3d11Gpu {
    /// Makes the swap chain of a window, `w` by `h` pixels.
    pub fn new(kit: Kit, hwnd: isize, w: u32, h: u32) -> Result<D3d11Gpu, GpuError> {
        let device = &kit.device;
        let size = (w.max(1), h.max(1));
        // SAFETY: plain Direct3D set-up; every pointer is to a live local.
        unsafe {
            let dxgi: IDXGIDevice1 = device.cast().map_err(failed("opening DXGI"))?;
            // (one frame waiting at most: the picture follows the mouse more closely)
            let _ = dxgi.SetMaximumFrameLatency(1);
            let factory: IDXGIFactory2 = dxgi.GetAdapter().and_then(|a| a.GetParent()).map_err(failed("opening DXGI"))?;
            let hwnd = HWND(hwnd as *mut c_void);
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: size.0,
                Height: size.1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                // (stretching would make the picture wobble while the window is resized)
                Scaling: DXGI_SCALING_NONE,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                ..Default::default()
            };
            let swap_chain = factory.CreateSwapChainForHwnd(device, hwnd, &desc, None, None).map_err(failed("making the swap chain"))?;
            // (Alt+Enter would switch to exclusive fullscreen behind the app's back)
            let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);

            let mut gpu = D3d11Gpu {
                kit,
                swap_chain,
                back_buffer: None,
                size,
                vertices: StreamBuffer::new(D3D11_BIND_VERTEX_BUFFER),
                indices: StreamBuffer::new(D3D11_BIND_INDEX_BUFFER),
                screen: StreamBuffer::new(D3D11_BIND_CONSTANT_BUFFER),
                textures: HashMap::new(),
                next_id: 0,
            };
            gpu.open_back_buffer()?;
            Ok(gpu)
        }
    }

    /// Takes the swap chain's drawing surface. In the flip model buffer 0 is always the one to draw next.
    fn open_back_buffer(&mut self) -> Result<(), GpuError> {
        let mut view = None;
        // SAFETY: plain Direct3D calls on live objects.
        let texture = unsafe {
            let texture: ID3D11Texture2D = self.swap_chain.GetBuffer(0).map_err(failed("opening the back buffer"))?;
            self.kit.device.CreateRenderTargetView(&texture, None, Some(&mut view)).map_err(failed("opening the back buffer"))?;
            texture
        };
        self.back_buffer = Some((texture, made("opening the back buffer", view)?));
        Ok(())
    }

    /// The frame being drawn.
    fn frame(&self) -> Result<&(ID3D11Texture2D, ID3D11RenderTargetView), GpuError> {
        self.back_buffer.as_ref().ok_or_else(|| GpuError::Other("the window has no surface".into()))
    }
}

/// The graphics card's device, or Windows' software renderer on a PC where that fails.
fn make_device() -> Result<(ID3D11Device, ID3D11DeviceContext), GpuError> {
    let mut last = None;
    for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        let (mut device, mut context) = (None, None);
        // SAFETY: the results are live locals. SINGLETHREADED must not be passed: mpv decodes on this device from its own thread.
        let result = unsafe {
            D3D11CreateDevice(
                None,
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        };
        match (result, device, context) {
            (Ok(()), Some(device), Some(context)) => {
                // mpv's decoder, in its own thread, turns this lock on when it starts. This thread may be drawing just then, and
                // would leave a lock that it never entered. It is on from the start instead.
                if let Ok(lock) = context.cast::<ID3D11Multithread>() {
                    // SAFETY: the context is alive, and nobody else has it yet.
                    let _ = unsafe { lock.SetMultithreadProtected(true) };
                }
                return Ok((device, context));
            }
            (result, ..) => last = result.err(),
        }
    }
    Err(GpuError::Other(match last {
        Some(error) => format!("no graphics device: {error}"),
        None => "no graphics device".into(),
    }))
}

impl Gpu for D3d11Gpu {
    fn max_texture_side(&self) -> u32 {
        self.kit.max_side
    }

    fn create_texture(&mut self, w: u32, h: u32, rgba: &[u8], mipmaps: bool) -> Result<TextureId, GpuError> {
        check_size(w, h, rgba)?;
        let render_target = if mipmaps { D3D11_BIND_RENDER_TARGET.0 } else { 0 };
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            // (0 asks for every size down to one pixel)
            MipLevels: if mipmaps { 0 } else { 1 },
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | render_target) as u32,
            MiscFlags: if mipmaps { D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32 } else { 0 },
            ..Default::default()
        };
        let data = D3D11_SUBRESOURCE_DATA { pSysMem: rgba.as_ptr().cast(), SysMemPitch: w * 4, SysMemSlicePitch: 0 };
        let (mut texture, mut view) = (None, None);
        // SAFETY: `rgba` holds w * h pixels (checked above) and is read during the calls only.
        let (texture, view) = unsafe {
            // (a texture with mipmaps cannot take its first level here alone: it is uploaded below)
            let initial = (!mipmaps).then_some(&data as *const _);
            self.kit.device.CreateTexture2D(&desc, initial, Some(&mut texture)).map_err(failed("making a texture"))?;
            let texture = made("making a texture", texture)?;
            self.kit.device.CreateShaderResourceView(&texture, None, Some(&mut view)).map_err(failed("making a texture"))?;
            let view = made("making a texture", view)?;
            if mipmaps {
                self.kit.context.UpdateSubresource(&texture, 0, None, rgba.as_ptr().cast(), w * 4, 0);
                self.kit.context.GenerateMips(&view);
            }
            (texture, view)
        };
        self.next_id += 1;
        let id = TextureId(self.next_id);
        self.textures.insert(id, Texture { texture, view });
        Ok(id)
    }

    fn update_texture(&mut self, id: TextureId, x: u32, y: u32, w: u32, h: u32, rgba: &[u8]) -> Result<(), GpuError> {
        check_size(w, h, rgba)?;
        let Some(Texture { texture, .. }) = self.textures.get(&id) else {
            return Err(GpuError::Other("updating a texture that does not exist".into()));
        };
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: the description is a live local.
        unsafe { texture.GetDesc(&mut desc) };
        let inside = |start: u32, length: u32, side: u32| start.checked_add(length).is_some_and(|end| end <= side);
        if !inside(x, w, desc.Width) || !inside(y, h, desc.Height) {
            return Err(GpuError::Other("updating outside a texture".into()));
        }
        let area = D3D11_BOX { left: x, top: y, front: 0, right: x + w, bottom: y + h, back: 1 };
        // SAFETY: the area is inside the texture and `rgba` holds w * h pixels, both checked above.
        unsafe { self.kit.context.UpdateSubresource(texture, 0, Some(&area), rgba.as_ptr().cast(), w * 4, 0) };
        Ok(())
    }

    fn destroy_texture(&mut self, id: TextureId) {
        self.textures.remove(&id);
    }

    fn resize(&mut self, w: u32, h: u32) -> Result<(), GpuError> {
        let size = (w.max(1), h.max(1));
        if size == self.size && self.back_buffer.is_some() {
            return Ok(());
        }
        // Every use of the old surface has to be gone, also in commands still waiting, or Windows refuses the resize.
        self.back_buffer = None;
        // SAFETY: no reference to the old buffers is left.
        unsafe {
            self.kit.context.ClearState();
            self.kit.context.Flush();
            self.swap_chain.ResizeBuffers(0, size.0, size.1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0)).map_err(failed("resizing"))?;
        }
        self.size = size;
        self.open_back_buffer()
    }

    fn begin_frame(&mut self, clear: [f32; 4]) -> Result<(), GpuError> {
        let (_, view) = self.frame()?;
        // SAFETY: the view is alive.
        unsafe { self.kit.context.ClearRenderTargetView(view, &clear) };
        Ok(())
    }

    fn draw(&mut self, tex: TextureId, vertices: &[Vertex], indices: &[u32], clip: Option<ClipRect>, filter: Filter) {
        let (Some(texture), Some((_, target))) = (self.textures.get(&tex), &self.back_buffer) else { return };
        // The card reads vertices by index, unchecked.
        if indices.is_empty() || indices.iter().any(|&i| i as usize >= vertices.len()) {
            return;
        }
        let (w, h) = self.size;
        let context = &self.kit.context;
        let written = self
            .vertices
            .write(&self.kit.device, context, vertices)
            .and_then(|()| self.indices.write(&self.kit.device, context, indices))
            .and_then(|()| self.screen.write(&self.kit.device, context, &[w as f32, h as f32, 0.0, 0.0]));
        if written.is_err() {
            // (a lost device: `present` reports it)
            return;
        }
        let clip = clip.unwrap_or(ClipRect { x: 0, y: 0, w, h });
        let scissor = RECT {
            left: clip.x.min(w) as i32,
            top: clip.y.min(h) as i32,
            right: clip.x.saturating_add(clip.w).min(w) as i32,
            bottom: clip.y.saturating_add(clip.h).min(h) as i32,
        };
        let sampler = match filter {
            Filter::Linear => &self.kit.linear,
            Filter::Nearest => &self.kit.nearest,
        };
        // Everything is set for every draw: mpv draws with the same context and does not put its state back.
        // SAFETY: all objects are alive, and every index was checked against the vertices above.
        unsafe {
            context.IASetInputLayout(&self.kit.layout);
            context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.IASetVertexBuffers(0, 1, Some(&self.vertices.buffer), Some(&(size_of::<Vertex>() as u32)), Some(&0));
            context.IASetIndexBuffer(self.indices.buffer.as_ref(), DXGI_FORMAT_R32_UINT, 0);
            context.VSSetShader(&self.kit.vertex_shader, None);
            context.VSSetConstantBuffers(0, Some(std::slice::from_ref(&self.screen.buffer)));
            context.PSSetShader(&self.kit.pixel_shader, None);
            context.PSSetShaderResources(0, Some(&[Some(texture.view.clone())]));
            context.PSSetSamplers(0, Some(&[Some(sampler.clone())]));
            context.RSSetState(&self.kit.rasterizer);
            let viewport = D3D11_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: w as f32, Height: h as f32, MinDepth: 0.0, MaxDepth: 1.0 };
            context.RSSetViewports(Some(&[viewport]));
            context.RSSetScissorRects(Some(&[scissor]));
            context.OMSetBlendState(&self.kit.blend, None, u32::MAX);
            context.OMSetDepthStencilState(None, 0);
            context.OMSetRenderTargets(Some(&[Some(target.clone())]), None);
            context.DrawIndexed(indices.len() as u32, 0, 0);
        }
    }

    fn video_target(&self) -> VideoTarget {
        let texture = self.back_buffer.as_ref().map_or(std::ptr::null_mut(), |(texture, _)| texture.as_raw());
        VideoTarget::D3d11 { device: self.kit.device.as_raw(), texture }
    }

    fn is_lost(&self) -> bool {
        // SAFETY: takes no pointers, on a live device.
        unsafe { self.kit.device.GetDeviceRemovedReason() }.is_err()
    }

    fn present(&mut self) -> Result<(), GpuError> {
        // SAFETY: the swap chain is alive.
        unsafe { self.swap_chain.Present(1, DXGI_PRESENT(0)) }.ok().map_err(failed("showing a frame"))
    }

    fn read_back(&mut self) -> Result<Vec<u8>, GpuError> {
        let (source, _) = self.frame()?;
        let (w, h) = self.size;
        let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
        // SAFETY: the copy has the source's own description, and each row read is inside the mapped memory.
        unsafe {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            source.GetDesc(&mut desc);
            (desc.Usage, desc.BindFlags, desc.MiscFlags) = (D3D11_USAGE_STAGING, 0, 0);
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let mut copy = None;
            self.kit.device.CreateTexture2D(&desc, None, Some(&mut copy)).map_err(failed("reading a frame"))?;
            let copy = made("reading a frame", copy)?;
            self.kit.context.CopyResource(&copy, source);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.kit.context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).map_err(failed("reading a frame"))?;
            for y in 0..h as usize {
                let row = mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize);
                for bgra in std::slice::from_raw_parts(row, w as usize * 4).chunks_exact(4) {
                    rgba.extend([bgra[2], bgra[1], bgra[0], bgra[3]]);
                }
            }
            self.kit.context.Unmap(&copy, 0);
        }
        Ok(rgba)
    }
}
