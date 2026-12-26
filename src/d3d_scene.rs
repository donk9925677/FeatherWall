use crate::{
    scene::{BlendMode, EffectSpec, LoadedScene},
    settings::FitMode,
    tex::{DecodedTex, SpriteFrame},
};
use std::{ffi::c_void, time::Instant};
use windows::{
    core::{s, Interface, Result, PCSTR},
    Win32::{
        Foundation::{E_FAIL, HWND, POINT},
        Graphics::{
            Direct3D::{Fxc::D3DCompile, *},
            Direct3D11::*,
            Dxgi::{Common::*, *},
            Gdi::ScreenToClient,
        },
        UI::WindowsAndMessaging::GetCursorPos,
    },
};

pub struct D3dTarget {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub swap_chain: IDXGISwapChain1,
    pub rtv: ID3D11RenderTargetView,
    pub width: u32,
    pub height: u32,
}

impl D3dTarget {
    pub unsafe fn new(hwnd: HWND, width: u32, height: u32) -> Result<Self> {
        let w = width.max(1);
        let h = height.max(1);
        let levels = [
            D3D_FEATURE_LEVEL_11_0,
            D3D_FEATURE_LEVEL_10_1,
            D3D_FEATURE_LEVEL_10_0,
        ];
        let mut device = None;
        let mut context = None;
        let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;

        let hr = D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            None,
            flags,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        );
        if hr.is_err() {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                None,
                flags,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
        }
        let device = device.ok_or(E_FAIL)?;
        let context = context.ok_or(E_FAIL)?;

        if let Ok(mt) = device.cast::<ID3D11Multithread>() {
            let _ = mt.SetMultithreadProtected(true);
        }

        let dxgi_dev: IDXGIDevice = device.cast()?;
        let adapter = dxgi_dev.GetAdapter()?;
        let factory: IDXGIFactory2 = adapter.GetParent()?;

        let mut desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: w,
            Height: h,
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
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            Flags: 0,
        };
        let swap_chain = match factory.CreateSwapChainForHwnd(&device, hwnd, &desc, None, None) {
            Ok(sc) => sc,
            Err(_) => {
                desc.SwapEffect = DXGI_SWAP_EFFECT_DISCARD;
                desc.BufferCount = 1;
                factory.CreateSwapChainForHwnd(&device, hwnd, &desc, None, None)?
            }
        };
        let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);

        let back: ID3D11Texture2D = swap_chain.GetBuffer(0)?;
        let mut rtv = None;
        device.CreateRenderTargetView(&back, None, Some(&mut rtv))?;
        let rtv = rtv.ok_or(E_FAIL)?;

        Ok(Self {
            device,
            context,
            swap_chain,
            rtv,
            width: w,
            height: h,
        })
    }

    pub unsafe fn back_buffer(&self) -> Result<ID3D11Texture2D> {
        self.swap_chain.GetBuffer(0)
    }

    pub unsafe fn present(&self) -> Result<()> {
        let hr = self.swap_chain.Present(0, DXGI_PRESENT(0));
        if hr.is_ok() {
            Ok(())
        } else {
            Err(hr.into())
        }
    }

    pub unsafe fn capture_bgra(&self) -> Result<(u32, u32, Vec<u8>)> {
        let back: ID3D11Texture2D = self.swap_chain.GetBuffer(0)?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        back.GetDesc(&mut desc);
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        desc.MiscFlags = 0;
        let mut staging = None;
        self.device
            .CreateTexture2D(&desc, None, Some(&mut staging))?;
        let staging = staging.ok_or(E_FAIL)?;
        self.context.CopyResource(&staging, &back);

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        self.context
            .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        let w = desc.Width as usize;
        let h = desc.Height as usize;
        let mut out = vec![0u8; w * h * 4];
        let src_ptr = mapped.pData as *const u8;
        let pitch = mapped.RowPitch as usize;
        for y in 0..h {
            let row = std::slice::from_raw_parts(src_ptr.add(y * pitch), w * 4);
            out[y * w * 4..(y + 1) * w * 4].copy_from_slice(row);
        }
        self.context.Unmap(&staging, 0);
        Ok((desc.Width, desc.Height, out))
    }
}

const SCENE_HLSL: &str = r#"
cbuffer LayerCB : register(b0) {
    float4 center_aspect_time; // (cx_ndc, cy_ndc, aspect_y_over_x, time)
    float4 axes_ndc;           // (hx_ndc_x, hx_ndc_y, hy_ndc_x, hy_ndc_y)
    float4 uv_origin_du;       // (u0, v0, du_x, du_y)
    float4 uv_dv_scroll;       // (dv_x, dv_y, scroll_x, scroll_y)
    float4 repeat_flags;       // (repeat_x, repeat_y, has_sway_mask, has_godrays_mask)
    float4 color_alpha;        // (r, g, b, alpha)
    float4 wave0_params;       // (speed, scale, amp, has_mask)
    float4 wave0_dir;          // (dir_x, dir_y, perp_x, perp_y)
    float4 wave1_params;       // (speed, scale, amp, has_mask)
    float4 wave1_dir;          // (dir_x, dir_y, perp_x, perp_y)
    float4 wave2_params;       // (speed, scale, amp, has_mask)
    float4 wave2_dir;          // (dir_x, dir_y, perp_x, perp_y)
    float4 sway_params;        // (speed, scale, strength, phase)
    float4 colorkey_params;    // (kr, kg, kb, tol)
    float4 extra_flags;        // (fuzz, has_ck, has_op_mask, godrays_intensity)
    float4 extra_flags2;       // (ck_key_alpha, godrays_thr, pulse_speed, pulse_min)
    float4 rounded_params;     // (radius, softness, opacity_or_zero, layer_aspect_h_over_w)
    float4 rounded_size;       // (size_x, size_y, blend_mode_ps, 0)  blend_mode_ps: 0=std, 1=screen, 2=multiply
    float4 xray_params;        // (mouse_lu_x, mouse_lu_y, radius, feather)
};

Texture2D mainTex : register(t0);
Texture2D maskTex : register(t1);
Texture2D opMaskTex : register(t2);
Texture2D xrayTex : register(t3);
Texture2D waveMask0 : register(t4);
Texture2D waveMask1 : register(t5);
Texture2D waveMask2 : register(t6);
SamplerState sampClamp : register(s0);
SamplerState sampWrap : register(s1);

struct VSOut {
    float4 pos : SV_POSITION;
    float2 local_uv : TEXCOORD0;
};

VSOut VSMain(uint vid : SV_VertexID) {
    float2 corner;
    if (vid == 0) corner = float2(-1.0,  1.0);
    else if (vid == 1) corner = float2( 1.0,  1.0);
    else if (vid == 2) corner = float2(-1.0, -1.0);
    else corner = float2( 1.0, -1.0);

    float2 lu = float2((corner.x + 1.0) * 0.5, (1.0 - corner.y) * 0.5);
    float2 ndc = center_aspect_time.xy + corner.x * axes_ndc.xy + corner.y * axes_ndc.zw;

    VSOut o;
    o.pos = float4(ndc, 0.0, 1.0);
    o.local_uv = lu;
    return o;
}

float4 PSMain(VSOut i) : SV_TARGET {
    float t = center_aspect_time.w;
    float2 lu = i.local_uv;

    // Foliage sway / shake UV displacement (calibrated to Wallpaper Engine foliagesway.frag: subtle ~0.0025x)
    if (sway_params.z > 0.0001) {
        float m = 1.0;
        if (repeat_flags.z > 0.5) {
            m = maskTex.Sample(sampClamp, lu).r;
        }
        float ph = sway_params.w * 3.14159;
        float w1 = sin(t * sway_params.x * 0.65 + lu.x * 12.0 * max(sway_params.y, 0.05) + ph);
        float w2 = cos(t * sway_params.x * 0.45 + lu.y * 9.0 * max(sway_params.y, 0.05) + ph);
        float amp = sway_params.z * 0.0028 * m;
        lu.x += w1 * amp;
        lu.y += w2 * amp * 0.35;
    }

    // Water waves / ripple UV distortion (matches Wallpaper Engine waterwaves.frag directional wave formula)
    if (wave0_params.z > 0.00001) {
        float m = wave0_params.w > 0.5 ? waveMask0.Sample(sampClamp, i.local_uv).r : 1.0;
        float d = t * wave0_params.x + dot(lu, wave0_dir.xy) * wave0_params.y;
        lu += sin(d) * wave0_dir.zw * wave0_params.z * m;
    }
    if (wave1_params.z > 0.00001) {
        float m = wave1_params.w > 0.5 ? waveMask1.Sample(sampClamp, i.local_uv).r : 1.0;
        float d = t * wave1_params.x + dot(lu, wave1_dir.xy) * wave1_params.y;
        lu += sin(d) * wave1_dir.zw * wave1_params.z * m;
    }
    if (wave2_params.z > 0.00001) {
        float m = wave2_params.w > 0.5 ? waveMask2.Sample(sampClamp, i.local_uv).r : 1.0;
        float d = t * wave2_params.x + dot(lu, wave2_dir.xy) * wave2_params.y;
        lu += sin(d) * wave2_dir.zw * wave2_params.z * m;
    }

    // Scroll + repeat (matches Wallpaper Engine scroll.vert + scroll.frag)
    bool tiling = (abs(uv_dv_scroll.z) > 0.00001 || abs(uv_dv_scroll.w) > 0.00001
        || abs(repeat_flags.x - 1.0) > 0.001 || abs(repeat_flags.y - 1.0) > 0.001);
    float2 suv = lu;
    if (tiling) {
        float2 spd = uv_dv_scroll.zw * abs(uv_dv_scroll.zw);
        suv = frac((lu + spd * t) * repeat_flags.xy);
    }

    float2 uv = uv_origin_du.xy + suv.x * uv_origin_du.zw + suv.y * uv_dv_scroll.xy;
    float4 c = tiling ? mainTex.Sample(sampWrap, uv) : mainTex.Sample(sampClamp, uv);

    // Chroma / colorkey cutout (matches Wallpaper Engine colorkey.frag L1 delta formula)
    if (extra_flags.y > 0.5) {
        float delta = dot(abs(colorkey_params.xyz - c.rgb), float3(1.0, 1.0, 1.0));
        float tol = colorkey_params.w;
        float fuzz = max(extra_flags.x, 0.0);
        float blend = smoothstep(0.001, 0.002 + fuzz, delta - tol);
        c.a *= lerp(extra_flags2.x, 1.0, blend);
    }

    // Opacity mask
    if (extra_flags.z > 0.5) {
        float ma = opMaskTex.Sample(sampClamp, i.local_uv).r;
        c.a *= ma;
    }

    // Rounded rectangle SDF mask (aspect-corrected circular corners)
    if (rounded_params.z > 0.001) {
        float asp = max(rounded_params.w, 0.01);
        float max_dim_inv = asp <= 1.0 ? 1.0 : 1.0 / asp;
        float lw_n = max_dim_inv;
        float lh_n = asp * max_dim_inv;
        float2 p = abs(i.local_uv - 0.5) * float2(lw_n, lh_n);
        float2 hs = float2(lw_n, lh_n) * rounded_size.xy * 0.5;
        float rad = saturate(rounded_params.x) * min(hs.x, hs.y);
        float2 q = p - hs + rad;
        float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - rad;
        float aa = max(rounded_params.y * 0.002 + 0.0015, 0.0005);
        float rm = 1.0 - smoothstep(-aa, 0.0001, d);
        c.a *= lerp(1.0, rm, rounded_params.z);
    }

    // Subtle godrays / shine highlight (strictly respects scene's raythreshold!)
    if (extra_flags.w > 0.001) {
        float lum = dot(c.rgb, float3(0.299, 0.587, 0.114));
        float thr = clamp(extra_flags2.y, 0.35, 0.96);
        float bright = smoothstep(thr, min(thr + 0.16, 1.0), lum);
        float ray = 0.5 + 0.5 * sin(lu.x * 8.0 - lu.y * 3.5 + t * 0.45);
        float beam = ray * ray * extra_flags.w * bright;
        float m = 1.0;
        if (repeat_flags.w > 0.5) {
            m = maskTex.Sample(sampClamp, i.local_uv).r;
        }
        c.rgb += beam * m * float3(1.0, 0.96, 0.88);
    }

    // Interactive X-Ray reveal circle: blends xrayTex onto mainTex around desktop cursor in layer-local UV space
    if (xray_params.z > 0.001) {
        float2 d = i.local_uv - xray_params.xy;
        d.y *= max(rounded_params.w, 0.01);
        float dist = length(d);
        float reveal = 1.0 - smoothstep(xray_params.z, xray_params.z + max(xray_params.w, 0.01), dist);
        float4 xc = xrayTex.Sample(sampClamp, i.local_uv);
        c = lerp(c, xc, reveal * xc.a);
    }

    // Pulse alpha modulation
    float a = saturate(c.a * color_alpha.w);
    if (extra_flags2.z > 0.001) {
        float p = lerp(extra_flags2.w, 1.0, 0.5 + 0.5 * sin(t * extra_flags2.z));
        a = saturate(a * p);
    }

    c.rgb = saturate(c.rgb * color_alpha.rgb);
    if (rounded_size.z > 1.5) {
        // Multiply: dst * lerp(1, src, a)
        return float4(lerp(float3(1.0, 1.0, 1.0), c.rgb, a), a);
    }
    if (rounded_size.z > 0.5) {
        // Screen: dst + (src * a) * (1 - dst)
        return float4(c.rgb * a, a);
    }
    return float4(c.rgb, a);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct LayerCB {
    center_aspect_time: [f32; 4],
    axes_ndc: [f32; 4],
    uv_origin_du: [f32; 4],
    uv_dv_scroll: [f32; 4],
    repeat_flags: [f32; 4],
    color_alpha: [f32; 4],
    wave0_params: [f32; 4],
    wave0_dir: [f32; 4],
    wave1_params: [f32; 4],
    wave1_dir: [f32; 4],
    wave2_params: [f32; 4],
    wave2_dir: [f32; 4],
    sway_params: [f32; 4],
    colorkey_params: [f32; 4],
    extra_flags: [f32; 4],
    extra_flags2: [f32; 4],
    rounded_params: [f32; 4],
    rounded_size: [f32; 4],
    xray_params: [f32; 4],
}

struct GpuWave {
    speed: f32,
    scale: f32,
    amp: f32,
    dir: [f32; 4], // (dir_x, dir_y, perp_x, perp_y)
    mask: Option<ID3D11ShaderResourceView>,
}

struct GpuLayer {
    srv: ID3D11ShaderResourceView,
    effect_mask: Option<ID3D11ShaderResourceView>,
    op_mask: Option<ID3D11ShaderResourceView>,
    xray_srv: Option<ID3D11ShaderResourceView>,
    tex_w: f32,
    tex_h: f32,
    frames: Vec<SpriteFrame>,
    total_anim_sec: f32,
    origin: [f32; 2],
    half_x: [f32; 2],
    half_y: [f32; 2],
    alpha: f32,
    color: [f32; 3],
    brightness: f32,
    parallax_depth: [f32; 2],
    blend: BlendMode,
    scroll: Option<(f32, f32, f32, f32)>,
    waves: Vec<GpuWave>,
    sway: Option<(f32, f32, f32, f32, bool)>,
    spin_speed: f32,
    pulse: Option<(f32, f32)>,
    godrays: Option<(f32, f32, bool)>,
    colorkey: Option<([f32; 3], f32, f32, f32)>,
    rounded_mask: Option<(f32, [f32; 2], f32, f32)>,
    xray: Option<(f32, f32)>,
}

unsafe fn upload_rgba_srv(
    device: &ID3D11Device,
    tex: &DecodedTex,
) -> Result<ID3D11ShaderResourceView> {
    let w = tex.width.max(1);
    let h = tex.height.max(1);
    let expected = (w as usize)
        .checked_mul(h as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or(E_FAIL)?;
    if tex.rgba.len() < expected {
        return Err(E_FAIL.into());
    }
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_IMMUTABLE,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let init = D3D11_SUBRESOURCE_DATA {
        pSysMem: tex.rgba.as_ptr().cast(),
        SysMemPitch: w * 4,
        SysMemSlicePitch: 0,
    };
    let mut t2d = None;
    device.CreateTexture2D(&desc, Some(&init), Some(&mut t2d))?;
    let t2d = t2d.ok_or(E_FAIL)?;
    let mut srv = None;
    device.CreateShaderResourceView(&t2d, None, Some(&mut srv))?;
    srv.ok_or(E_FAIL.into())
}

unsafe fn upload_white_1x1(device: &ID3D11Device) -> Result<ID3D11ShaderResourceView> {
    let pixel = [255u8, 255, 255, 255];
    let desc = D3D11_TEXTURE2D_DESC {
        Width: 1,
        Height: 1,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_IMMUTABLE,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let init = D3D11_SUBRESOURCE_DATA {
        pSysMem: pixel.as_ptr().cast(),
        SysMemPitch: 4,
        SysMemSlicePitch: 0,
    };
    let mut t2d = None;
    device.CreateTexture2D(&desc, Some(&init), Some(&mut t2d))?;
    let t2d = t2d.ok_or(E_FAIL)?;
    let mut srv = None;
    device.CreateShaderResourceView(&t2d, None, Some(&mut srv))?;
    srv.ok_or(E_FAIL.into())
}

unsafe fn compile_shader(entry: PCSTR, target: PCSTR) -> Result<Vec<u8>> {
    let mut blob = None;
    let mut err_blob = None;
    let hr = D3DCompile(
        SCENE_HLSL.as_ptr().cast(),
        SCENE_HLSL.len(),
        s!("scene.hlsl"),
        None,
        None,
        entry,
        target,
        0,
        0,
        &mut blob,
        Some(&mut err_blob),
    );
    if hr.is_err() {
        return Err(E_FAIL.into());
    }
    let blob = blob.ok_or(E_FAIL)?;
    let ptr = blob.GetBufferPointer() as *const u8;
    let len = blob.GetBufferSize();
    Ok(std::slice::from_raw_parts(ptr, len).to_vec())
}

pub struct SceneRenderer {
    d3d: D3dTarget,
    hwnd: HWND,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    cb: ID3D11Buffer,
    samp_clamp: ID3D11SamplerState,
    samp_wrap: ID3D11SamplerState,
    blend_alpha: ID3D11BlendState,
    blend_add: ID3D11BlendState,
    blend_screen: ID3D11BlendState,
    blend_multiply: ID3D11BlendState,
    blend_opaque: ID3D11BlendState,
    raster: ID3D11RasterizerState,
    white_srv: ID3D11ShaderResourceView,
    layers: Vec<GpuLayer>,
    proj_width: f32,
    proj_height: f32,
    clear_color: [f32; 4],
    parallax_enabled: bool,
    parallax_amount: f32,
    parallax_mouse: f32,
    has_xray: bool,
    fit: FitMode,
    effects_enabled: bool,
    pub has_animation: bool,
    pub summary: String,
    elapsed_paused: f32,
    last_tick: Instant,
    mouse_smooth: [f32; 2],
    mouse_uv: [f32; 2],
    pub frames_rendered: u64,
}

impl SceneRenderer {
    pub unsafe fn new(
        hwnd: HWND,
        width: u32,
        height: u32,
        scene: LoadedScene,
        fit: FitMode,
        effects_enabled: bool,
    ) -> Result<Self> {
        let d3d = D3dTarget::new(hwnd, width, height)?;
        let vs_code = compile_shader(s!("VSMain"), s!("vs_4_0"))?;
        let ps_code = compile_shader(s!("PSMain"), s!("ps_4_0"))?;

        let mut vs = None;
        d3d.device
            .CreateVertexShader(&vs_code, None, Some(&mut vs))?;
        let vs = vs.ok_or(E_FAIL)?;

        let mut ps = None;
        d3d.device
            .CreatePixelShader(&ps_code, None, Some(&mut ps))?;
        let ps = ps.ok_or(E_FAIL)?;

        let cb_desc = D3D11_BUFFER_DESC {
            ByteWidth: ((std::mem::size_of::<LayerCB>() + 15) & !15) as u32,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
            StructureByteStride: 0,
        };
        let mut cb = None;
        d3d.device.CreateBuffer(&cb_desc, None, Some(&mut cb))?;
        let cb = cb.ok_or(E_FAIL)?;

        let make_samp = |addr: D3D11_TEXTURE_ADDRESS_MODE| -> Result<ID3D11SamplerState> {
            let sd = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: addr,
                AddressV: addr,
                AddressW: addr,
                MaxAnisotropy: 1,
                ComparisonFunc: D3D11_COMPARISON_NEVER,
                MaxLOD: f32::MAX,
                ..Default::default()
            };
            let mut s = None;
            d3d.device.CreateSamplerState(&sd, Some(&mut s))?;
            s.ok_or(E_FAIL.into())
        };
        let samp_clamp = make_samp(D3D11_TEXTURE_ADDRESS_CLAMP)?;
        let samp_wrap = make_samp(D3D11_TEXTURE_ADDRESS_WRAP)?;

        let make_blend =
            |enable: bool, src_b: D3D11_BLEND, dst_b: D3D11_BLEND| -> Result<ID3D11BlendState> {
                let mut bd = D3D11_BLEND_DESC::default();
                bd.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                    BlendEnable: enable.into(),
                    SrcBlend: src_b,
                    DestBlend: dst_b,
                    BlendOp: D3D11_BLEND_OP_ADD,
                    SrcBlendAlpha: D3D11_BLEND_ONE,
                    DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                    BlendOpAlpha: D3D11_BLEND_OP_ADD,
                    RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
                };
                let mut bs = None;
                d3d.device.CreateBlendState(&bd, Some(&mut bs))?;
                bs.ok_or(E_FAIL.into())
            };
        let blend_alpha = make_blend(true, D3D11_BLEND_SRC_ALPHA, D3D11_BLEND_INV_SRC_ALPHA)?;
        let blend_add = make_blend(true, D3D11_BLEND_SRC_ALPHA, D3D11_BLEND_ONE)?;
        let blend_screen = make_blend(true, D3D11_BLEND_INV_DEST_COLOR, D3D11_BLEND_ONE)?;
        let blend_multiply = make_blend(true, D3D11_BLEND_ZERO, D3D11_BLEND_SRC_COLOR)?;
        let blend_opaque = make_blend(false, D3D11_BLEND_ONE, D3D11_BLEND_ZERO)?;

        let rd = D3D11_RASTERIZER_DESC {
            FillMode: D3D11_FILL_SOLID,
            CullMode: D3D11_CULL_NONE,
            DepthClipEnable: false.into(),
            ..Default::default()
        };
        let mut raster = None;
        d3d.device.CreateRasterizerState(&rd, Some(&mut raster))?;
        let raster = raster.ok_or(E_FAIL)?;

        let white_srv = upload_white_1x1(&d3d.device)?;

        let has_animation = if effects_enabled {
            scene.has_animation()
        } else {
            scene.animated_layers > 0 || scene.has_xray
        };
        let summary = scene.summary();
        let proj_width = scene.proj_width;
        let proj_height = scene.proj_height;
        let clear_color = [
            scene.clear_color[0],
            scene.clear_color[1],
            scene.clear_color[2],
            1.0,
        ];
        let parallax_enabled = scene.parallax_enabled;
        let parallax_amount = scene.parallax_amount;
        let parallax_mouse = scene.parallax_mouse;
        let has_xray = scene.has_xray;

        let mut layers = Vec::with_capacity(scene.layers.len());
        for l in scene.layers {
            let Ok(srv) = upload_rgba_srv(&d3d.device, &l.texture) else {
                continue;
            };
            let mut effect_mask = None;
            let mut op_mask = None;
            let mut xray_srv = None;
            let mut scroll = None;
            let mut waves: Vec<GpuWave> = Vec::new();
            let mut sway = None;
            let mut spin_speed = 0.0f32;
            let mut pulse = None;
            let mut godrays = None;
            let mut colorkey = None;
            let mut rounded_mask = None;
            let mut xray = None;

            for fx in l.effects {
                match fx {
                    EffectSpec::Scroll {
                        speed_x,
                        speed_y,
                        repeat_x,
                        repeat_y,
                    } => scroll = Some((speed_x, speed_y, repeat_x, repeat_y)),
                    EffectSpec::WaterWaves {
                        speed,
                        scale,
                        strength,
                        direction,
                        mask,
                    } => {
                        if waves.len() < 3 {
                            let mask_srv = mask.and_then(|m| upload_rgba_srv(&d3d.device, &m).ok());
                            let (sin_d, cos_d) = direction.sin_cos();
                            let dx = -sin_d;
                            let dy = cos_d;
                            let amp = (strength * strength).min(0.025);
                            waves.push(GpuWave {
                                speed,
                                scale,
                                amp,
                                dir: [dx, dy, dy, -dx],
                                mask: mask_srv,
                            });
                        }
                    }
                    EffectSpec::Sway {
                        speed,
                        strength,
                        scale,
                        phase,
                        mask,
                    } => {
                        let has_m = if let Some(m) = mask {
                            if effect_mask.is_none() {
                                effect_mask = upload_rgba_srv(&d3d.device, &m).ok();
                            }
                            effect_mask.is_some()
                        } else {
                            false
                        };
                        sway = Some((speed, scale, strength, phase, has_m));
                    }
                    EffectSpec::Spin { speed } => spin_speed = speed,
                    EffectSpec::Pulse { speed, min_alpha } => pulse = Some((speed, min_alpha)),
                    EffectSpec::GodRays {
                        intensity,
                        threshold,
                        mask,
                    } => {
                        let has_m = if let Some(m) = mask {
                            if effect_mask.is_none() {
                                effect_mask = upload_rgba_srv(&d3d.device, &m).ok();
                            }
                            effect_mask.is_some()
                        } else {
                            false
                        };
                        godrays = Some((intensity, threshold, has_m));
                    }
                    EffectSpec::ColorKey {
                        color,
                        tolerance,
                        fuzz,
                        key_alpha,
                    } => colorkey = Some((color, tolerance, fuzz, key_alpha)),
                    EffectSpec::OpacityMask { mask } => {
                        op_mask = upload_rgba_srv(&d3d.device, &mask).ok();
                    }
                    EffectSpec::RoundedMask {
                        radius,
                        size,
                        softness,
                        opacity,
                    } => {
                        rounded_mask = Some((radius, size, softness, opacity));
                    }
                    EffectSpec::XRay {
                        radius,
                        feather,
                        reveal_tex,
                    } => {
                        if let Some(rt) = reveal_tex {
                            if let Ok(s) = upload_rgba_srv(&d3d.device, &rt) {
                                xray_srv = Some(s);
                                xray = Some((radius, feather));
                            }
                        }
                    }
                }
            }

            let total_anim_sec: f32 = l.texture.frames.iter().map(|f| f.frametime.max(0.01)).sum();
            layers.push(GpuLayer {
                srv,
                effect_mask,
                op_mask,
                xray_srv,
                tex_w: l.texture.width.max(1) as f32,
                tex_h: l.texture.height.max(1) as f32,
                frames: l.texture.frames,
                total_anim_sec,
                origin: l.origin,
                half_x: l.half_x,
                half_y: l.half_y,
                alpha: l.alpha,
                color: l.color,
                brightness: l.brightness,
                parallax_depth: l.parallax_depth,
                blend: l.blend,
                scroll,
                waves,
                sway,
                spin_speed,
                pulse,
                godrays,
                colorkey,
                rounded_mask,
                xray,
            });
            // Note: CPU pixel buffer of `l.texture` is dropped here, keeping RAM very low!
        }

        if layers.is_empty() {
            return Err(E_FAIL.into());
        }

        let now = Instant::now();
        let mut renderer = Self {
            d3d,
            hwnd,
            vs,
            ps,
            cb,
            samp_clamp,
            samp_wrap,
            blend_alpha,
            blend_add,
            blend_screen,
            blend_multiply,
            blend_opaque,
            raster,
            white_srv,
            layers,
            proj_width,
            proj_height,
            clear_color,
            parallax_enabled,
            parallax_amount,
            parallax_mouse,
            has_xray,
            fit,
            effects_enabled,
            has_animation,
            summary,
            elapsed_paused: 0.0,
            last_tick: now,
            mouse_smooth: [0.0, 0.0],
            mouse_uv: [-10.0, -10.0],
            frames_rendered: 0,
        };
        // Populate both swapchain buffers immediately so neither front nor back buffer is blank.
        renderer.render_at(0.0)?;
        renderer.render_at(0.0)?;
        Ok(renderer)
    }

    pub fn elapsed_sec(&self) -> f64 {
        self.elapsed_paused as f64
    }

    pub unsafe fn set_effects_enabled(&mut self, enabled: bool) {
        if self.effects_enabled != enabled {
            self.effects_enabled = enabled;
            let has_sprites = self.layers.iter().any(|l| !l.frames.is_empty());
            let has_fx = self.layers.iter().any(|l| {
                l.scroll.is_some()
                    || !l.waves.is_empty()
                    || l.sway.is_some()
                    || l.spin_speed.abs() > 0.001
                    || l.pulse.is_some()
                    || l.godrays.is_some()
            });
            self.has_animation =
                has_sprites || self.has_xray || (enabled && (has_fx || self.parallax_enabled));
            let _ = self.render_at(if enabled { self.elapsed_paused } else { 0.0 });
            let _ = self.render_at(if enabled { self.elapsed_paused } else { 0.0 });
        }
    }

    pub unsafe fn set_fit(&mut self, fit: FitMode) {
        if self.fit != fit {
            self.fit = fit;
            let _ = self.render_at(self.elapsed_paused);
            let _ = self.render_at(self.elapsed_paused);
        }
    }

    pub unsafe fn tick(&mut self, paused: bool) -> Result<bool> {
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f32().min(0.2);
        self.last_tick = now;

        if paused {
            return Ok(false);
        }
        // Static multi-layer scenes don't need continuous redraws -> 0.00% CPU!
        if !self.has_animation && self.frames_rendered >= 2 {
            return Ok(false);
        }
        self.elapsed_paused += dt;

        if self.parallax_enabled || self.has_xray {
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt).is_ok() {
                let _ = ScreenToClient(self.hwnd, &mut pt);
                let u = (pt.x as f32 / self.d3d.width.max(1) as f32).clamp(0.0, 1.0);
                let v = (pt.y as f32 / self.d3d.height.max(1) as f32).clamp(0.0, 1.0);
                self.mouse_uv = [u, v];
                let nx = (u - 0.5) * 2.0;
                let ny = (v - 0.5) * 2.0;
                let k = (dt * 6.0).clamp(0.02, 0.35);
                self.mouse_smooth[0] += (nx - self.mouse_smooth[0]) * k;
                self.mouse_smooth[1] += (ny - self.mouse_smooth[1]) * k;
            }
        }

        self.render_at(self.elapsed_paused)?;
        Ok(true)
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub unsafe fn capture_bgra(&mut self) -> Result<(u32, u32, Vec<u8>)> {
        self.capture_bgra_at(self.elapsed_paused)
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub unsafe fn capture_bgra_at(&mut self, t: f32) -> Result<(u32, u32, Vec<u8>)> {
        self.draw_only(t)?;
        let cap = self.d3d.capture_bgra()?;
        self.d3d.present()?;
        Ok(cap)
    }

    pub unsafe fn render_at(&mut self, t: f32) -> Result<()> {
        self.draw_only(t)?;
        self.d3d.present()?;
        self.frames_rendered += 1;
        Ok(())
    }

    unsafe fn draw_only(&mut self, t: f32) -> Result<()> {
        let ctx = &self.d3d.context;
        let w = self.d3d.width as f32;
        let h = self.d3d.height as f32;

        let vp = D3D11_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: w,
            Height: h,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        ctx.OMSetRenderTargets(Some(&[Some(self.d3d.rtv.clone())]), None);
        ctx.RSSetViewports(Some(&[vp]));
        ctx.RSSetState(&self.raster);
        ctx.ClearRenderTargetView(&self.d3d.rtv, &self.clear_color);

        ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
        ctx.IASetInputLayout(None);
        ctx.VSSetShader(&self.vs, None);
        ctx.PSSetShader(&self.ps, None);
        ctx.VSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
        ctx.PSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
        ctx.PSSetSamplers(
            0,
            Some(&[Some(self.samp_clamp.clone()), Some(self.samp_wrap.clone())]),
        );

        // Map WE orthogonal space onto physical viewport per FitMode (Cover/Contain/Stretch)
        let (sx_fit, sy_fit) = match self.fit {
            FitMode::Cover => {
                let s = (w / self.proj_width).max(h / self.proj_height);
                (s, s)
            }
            FitMode::Contain => {
                let s = (w / self.proj_width).min(h / self.proj_height);
                (s, s)
            }
            FitMode::Stretch => (w / self.proj_width, h / self.proj_height),
        };
        let off_x = (w - self.proj_width * sx_fit) * 0.5;
        let off_y = (h - self.proj_height * sy_fit) * 0.5;
        let aspect_y_over_x = h / w.max(1.0);

        for layer in &self.layers {
            let det = layer.half_x[0] * layer.half_y[1] - layer.half_x[1] * layer.half_y[0];
            if det.abs() < 0.25 {
                continue;
            }

            let mut px = off_x + layer.origin[0] * sx_fit;
            let mut py = off_y + (self.proj_height - layer.origin[1]) * sy_fit;
            if self.parallax_enabled {
                let shift = 28.0 * self.parallax_amount * self.parallax_mouse;
                px -= self.mouse_smooth[0] * shift * layer.parallax_depth[0];
                py -= self.mouse_smooth[1] * shift * layer.parallax_depth[1];
            }

            let cx_ndc = (px / w) * 2.0 - 1.0;
            let cy_ndc = 1.0 - (py / h) * 2.0;

            let fx = self.effects_enabled;
            let (mut hx, mut hy) = (layer.half_x, layer.half_y);
            if fx && layer.spin_speed.abs() > 1e-4 {
                let (sin_a, cos_a) = (layer.spin_speed * t).sin_cos();
                hx = [hx[0] * cos_a - hx[1] * sin_a, hx[0] * sin_a + hx[1] * cos_a];
                hy = [hy[0] * cos_a - hy[1] * sin_a, hy[0] * sin_a + hy[1] * cos_a];
            }
            let axes_ndc = [
                (hx[0] * sx_fit) * 2.0 / w,
                (hx[1] * sy_fit) * 2.0 / h,
                (hy[0] * sx_fit) * 2.0 / w,
                (hy[1] * sy_fit) * 2.0 / h,
            ];

            // Select active sprite frame if animated spritesheet
            let (u0, v0, du_x, du_y, dv_x, dv_y) =
                if !layer.frames.is_empty() && layer.total_anim_sec > 0.0 {
                    let mut rem = t.max(0.0) % layer.total_anim_sec;
                    let mut chosen = &layer.frames[0];
                    for f in &layer.frames {
                        if rem <= f.frametime {
                            chosen = f;
                            break;
                        }
                        rem -= f.frametime;
                    }
                    (
                        chosen.x / layer.tex_w,
                        chosen.y / layer.tex_h,
                        chosen.width_x / layer.tex_w,
                        chosen.width_y / layer.tex_h,
                        chosen.height_x / layer.tex_w,
                        chosen.height_y / layer.tex_h,
                    )
                } else {
                    (0.0, 0.0, 1.0, 0.0, 0.0, 1.0)
                };

            let (sx, sy, rx, ry) = if fx {
                layer.scroll.unwrap_or((0.0, 0.0, 1.0, 1.0))
            } else {
                (0.0, 0.0, 1.0, 1.0)
            };
            let wave_slot = |idx: usize| -> ([f32; 4], [f32; 4], &ID3D11ShaderResourceView) {
                if fx {
                    if let Some(wv) = layer.waves.get(idx) {
                        return (
                            [
                                wv.speed,
                                wv.scale,
                                wv.amp,
                                if wv.mask.is_some() { 1.0 } else { 0.0 },
                            ],
                            wv.dir,
                            wv.mask.as_ref().unwrap_or(&self.white_srv),
                        );
                    }
                }
                ([0.0; 4], [0.0; 4], &self.white_srv)
            };
            let (w0_p, w0_d, w0_srv) = wave_slot(0);
            let (w1_p, w1_d, w1_srv) = wave_slot(1);
            let (w2_p, w2_d, w2_srv) = wave_slot(2);
            let (s_spd, s_scl, s_str, s_phs, s_mask) = if fx {
                layer.sway.unwrap_or((0.0, 0.0, 0.0, 0.0, false))
            } else {
                (0.0, 0.0, 0.0, 0.0, false)
            };
            let (p_spd, p_min) = if fx {
                layer.pulse.unwrap_or((0.0, 1.0))
            } else {
                (0.0, 1.0)
            };
            let (ck_col, ck_tol, ck_fuzz, ck_key_alpha, has_ck) = match layer.colorkey {
                Some((c, tol, fz, ka)) => (c, tol, fz, ka, 1.0),
                None => ([0.0, 0.0, 0.0], 0.0, 0.0, 0.0, 0.0),
            };
            let (godrays_int, godrays_thr, g_mask) = if fx {
                layer.godrays.unwrap_or((0.0, 0.80, false))
            } else {
                (0.0, 0.80, false)
            };
            let hx_px = (hx[0] * sx_fit).hypot(hx[1] * sy_fit).max(1.0);
            let hy_px = (hy[0] * sx_fit).hypot(hy[1] * sy_fit).max(1.0);
            let layer_aspect = (hy_px / hx_px).max(0.01);
            let (rm_rad, rm_size, rm_soft, rm_op) = match layer.rounded_mask {
                Some((r, sz, sft, op)) => (r, sz, sft, op),
                None => (0.0, [1.0, 1.0], 0.0, 0.0),
            };
            let ps_blend_mode = match layer.blend {
                BlendMode::Screen => 1.0,
                BlendMode::Multiply => 2.0,
                _ => 0.0,
            };
            let (xr_r, xr_f) = layer.xray.unwrap_or((0.0, 0.0));
            let (xr_lu_x, xr_lu_y) = if xr_r > 0.001 {
                let m_ndc_x = self.mouse_uv[0] * 2.0 - 1.0;
                let m_ndc_y = 1.0 - self.mouse_uv[1] * 2.0;
                let dx_n = m_ndc_x - cx_ndc;
                let dy_n = m_ndc_y - cy_ndc;
                let det_n = axes_ndc[0] * axes_ndc[3] - axes_ndc[1] * axes_ndc[2];
                if det_n.abs() > 1e-6 {
                    let clx = (dx_n * axes_ndc[3] - dy_n * axes_ndc[2]) / det_n;
                    let cly = (axes_ndc[0] * dy_n - axes_ndc[1] * dx_n) / det_n;
                    ((clx + 1.0) * 0.5, (1.0 - cly) * 0.5)
                } else {
                    (-10.0, -10.0)
                }
            } else {
                (-10.0, -10.0)
            };
            let cb_data = LayerCB {
                center_aspect_time: [cx_ndc, cy_ndc, aspect_y_over_x, t],
                axes_ndc,
                uv_origin_du: [u0, v0, du_x, du_y],
                uv_dv_scroll: [dv_x, dv_y, sx, sy],
                repeat_flags: [
                    rx,
                    ry,
                    if s_mask { 1.0 } else { 0.0 },
                    if g_mask { 1.0 } else { 0.0 },
                ],
                color_alpha: [
                    layer.color[0] * layer.brightness,
                    layer.color[1] * layer.brightness,
                    layer.color[2] * layer.brightness,
                    layer.alpha,
                ],
                wave0_params: w0_p,
                wave0_dir: w0_d,
                wave1_params: w1_p,
                wave1_dir: w1_d,
                wave2_params: w2_p,
                wave2_dir: w2_d,
                sway_params: [s_spd, s_scl, s_str, s_phs],
                colorkey_params: [ck_col[0], ck_col[1], ck_col[2], ck_tol],
                extra_flags: [
                    ck_fuzz,
                    has_ck,
                    if layer.op_mask.is_some() { 1.0 } else { 0.0 },
                    godrays_int,
                ],
                extra_flags2: [ck_key_alpha, godrays_thr, p_spd, p_min],
                rounded_params: [rm_rad, rm_soft, rm_op, layer_aspect],
                rounded_size: [rm_size[0], rm_size[1], ps_blend_mode, 0.0],
                xray_params: [xr_lu_x, xr_lu_y, xr_r, xr_f],
            };

            ctx.UpdateSubresource(
                &self.cb,
                0,
                None,
                (&cb_data as *const LayerCB).cast::<c_void>(),
                0,
                0,
            );

            let bs = match layer.blend {
                BlendMode::Additive => &self.blend_add,
                BlendMode::Screen => &self.blend_screen,
                BlendMode::Multiply => &self.blend_multiply,
                BlendMode::Normal
                    if has_ck < 0.5
                        && layer.op_mask.is_none()
                        && layer.rounded_mask.is_none()
                        && layer.xray.is_none()
                        && layer.alpha >= 0.99 =>
                {
                    &self.blend_opaque
                }
                _ => &self.blend_alpha,
            };
            ctx.OMSetBlendState(bs, None, 0xFFFF_FFFF);

            let m_srv = layer.effect_mask.as_ref().unwrap_or(&self.white_srv);
            let o_srv = layer.op_mask.as_ref().unwrap_or(&self.white_srv);
            let x_srv = layer.xray_srv.as_ref().unwrap_or(&self.white_srv);
            ctx.PSSetShaderResources(
                0,
                Some(&[
                    Some(layer.srv.clone()),
                    Some(m_srv.clone()),
                    Some(o_srv.clone()),
                    Some(x_srv.clone()),
                    Some(w0_srv.clone()),
                    Some(w1_srv.clone()),
                    Some(w2_srv.clone()),
                ]),
            );
            ctx.Draw(4, 0);
        }

        Ok(())
    }
}
