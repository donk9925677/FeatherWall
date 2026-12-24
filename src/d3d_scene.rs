use crate::{
    scene::{
        audio::{AudioSpectrum, SPECTRUM_BINS},
        mat_point, mat_vec,
        particle::{ParticleSim, RenderedParticle},
        text::{self, SceneText},
        AudioVisKind, AudioVisualizerLayer, BlendMode, EffectSpec, LoadedScene, VignettePost,
    },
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
    float4 quad_tl_tr;         // (tl_x, tl_y, tr_x, tr_y) in NDC when use_quad > 0.5
    float4 quad_bl_br;         // (bl_x, bl_y, br_x, br_y) in NDC when use_quad > 0.5
    float4 quad_q;             // (q_tl, q_tr, q_bl, q_br) perspective-correct UV weights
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
    float4 wave_offsets;       // (t_off0, t_off1, t_off2, use_quad)
    float4 sway_params;        // (speed, scale, strength, phase)
    float4 colorkey_params;    // (kr, kg, kb, tol)
    float4 extra_flags;        // (fuzz, has_ck, has_op_mask, godrays_intensity)
    float4 extra_flags2;       // (ck_key_alpha, tex_aspect, pulse_speed, pulse_phase)
    float4 xray_params;        // (mouse_u, mouse_v, radius, feather_or_neg)
    float4 pulse_params;       // (amount, power, bound_lo, bound_hi)
    float4 pulse_low;          // (r, g, b, flags: bit0=color, bit1=alpha, bit2=has_mask)
    float4 pulse_high;         // (r, g, b, blend_mode)
    float4 spin0_geom;         // (cx, cy, size, feather)
    float4 spin0_motion;       // (speed, ratio, angle, phase)
    float4 spin1_geom;         // (cx, cy, size, feather)
    float4 spin1_motion;       // (speed, ratio, angle, phase)
    float4 flow_params;        // (speed, strength, phase_scale, has_flow)
    float4 pulse_audio;        // (audio_level, use_audio_override, 0, 0)
};

cbuffer ProcCB : register(b1) {
    float4 proc_geom;          // (mode: 0=bars, 1=ring, 2=vignette; count_or_scale; spacing_or_offset; shape_or_edge0)
    float4 proc_bounds;        // (lo, hi, edge1, time)
    float4 proc_color;         // (r, g, b, alpha)
    float4 audio_bins[16];     // 64 audio spectrum bins [0..1]
};

Texture2D mainTex : register(t0);
Texture2D maskTex : register(t1);
Texture2D opMaskTex : register(t2);
Texture2D xrayTex : register(t3);
Texture2D waveMask0 : register(t4);
Texture2D waveMask1 : register(t5);
Texture2D waveMask2 : register(t6);
Texture2D pulseMaskTex : register(t7);
Texture2D godraysMaskTex : register(t8);
Texture2D flowMaskTex : register(t9);
SamplerState sampClamp : register(s0);
SamplerState sampWrap : register(s1);

struct VSOut {
    float4 pos : SV_POSITION;
    float3 local_uv_q : TEXCOORD0;
};

VSOut VSMain(uint vid : SV_VertexID) {
    float2 corner;
    if (vid == 0) corner = float2(-1.0,  1.0);
    else if (vid == 1) corner = float2( 1.0,  1.0);
    else if (vid == 2) corner = float2(-1.0, -1.0);
    else corner = float2( 1.0, -1.0);

    float2 lu = float2((corner.x + 1.0) * 0.5, (1.0 - corner.y) * 0.5);
    float2 ndc;
    float q = 1.0;
    if (wave_offsets.w > 0.5) {
        if (vid == 0) { ndc = quad_tl_tr.xy; q = quad_q.x; }
        else if (vid == 1) { ndc = quad_tl_tr.zw; q = quad_q.y; }
        else if (vid == 2) { ndc = quad_bl_br.xy; q = quad_q.z; }
        else { ndc = quad_bl_br.zw; q = quad_q.w; }
    } else {
        ndc = center_aspect_time.xy + corner.x * axes_ndc.xy + corner.y * axes_ndc.zw;
    }

    VSOut o;
    o.pos = float4(ndc, 0.0, 1.0);
    o.local_uv_q = float3(lu * q, q);
    return o;
}

float2 rotate2d(float2 v, float r) {
    float c = cos(r);
    float s = sin(r);
    return float2(v.x * c - v.y * s, v.x * s + v.y * c);
}

float2 apply_local_spin(float2 lu, float4 geom, float4 mot, float t, float tex_aspect) {
    if (abs(mot.x) <= 0.0001 || geom.z <= 0.0001) return lu;
    float2 p = lu - geom.xy;
    p.x *= tex_aspect;
    p = rotate2d(p, mot.z);
    p.x *= mot.y;
    float dist = length(p);
    float feather = max(geom.w, 0.0001);
    float m = 1.0 - smoothstep(geom.z - feather, geom.z + feather + 0.00001, dist);
    if (m <= 0.0001) return lu;
    float2 sp = rotate2d(p, mot.x * t + mot.w * 6.2831853);
    sp.x /= max(mot.y, 0.001);
    sp = rotate2d(sp, -mot.z);
    sp.x /= max(tex_aspect, 0.001);
    sp += geom.xy;
    return lerp(lu, sp, m);
}

float3 we_blend(float mode, float3 a, float3 b, float op) {
    int m = (int)(mode + 0.5);
    if (m == 0) return lerp(a, b, op);
    if (m == 2) return lerp(a, a * b, op);
    if (m == 7) return lerp(a, 1.0 - (1.0 - a) * (1.0 - b), op);
    if (m == 9) return lerp(a, min(a + b, 1.0), op);
    if (m == 30) return lerp(a, max(a.x, max(a.y, a.z)) * b, op);
    if (m == 31) return a + b * op;
    return lerp(a, min(a + b, 1.0), op);
}

float4 PSMain(VSOut i) : SV_TARGET {
    float t = center_aspect_time.w;
    float2 base_uv = i.local_uv_q.xy / max(i.local_uv_q.z, 1e-5);
    float2 lu = base_uv;

    // Localized elliptical UV spin (matches WE built-in effects/spin, e.g. spinning eyes)
    float tex_aspect = max(extra_flags2.y, 0.001);
    lu = apply_local_spin(lu, spin0_geom, spin0_motion, t, tex_aspect);
    lu = apply_local_spin(lu, spin1_geom, spin1_motion, t, tex_aspect);

    // Foliage sway / shake UV displacement (calibrated to Wallpaper Engine foliagesway.frag: subtle ~0.0025x)
    if (sway_params.z > 0.0001) {
        float m = 1.0;
        if (repeat_flags.z > 0.5) {
            m = maskTex.Sample(sampClamp, base_uv).r;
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
        float m = wave0_params.w > 0.5 ? waveMask0.Sample(sampClamp, base_uv).r : 1.0;
        float d = t * wave0_params.x + dot(lu, wave0_dir.xy) * wave0_params.y + wave_offsets.x;
        lu += sin(d) * wave0_dir.zw * wave0_params.z * m;
    }
    if (wave1_params.z > 0.00001) {
        float m = wave1_params.w > 0.5 ? waveMask1.Sample(sampClamp, base_uv).r : 1.0;
        float d = t * wave1_params.x + dot(lu, wave1_dir.xy) * wave1_params.y + wave_offsets.y;
        lu += sin(d) * wave1_dir.zw * wave1_params.z * m;
    }
    if (wave2_params.z > 0.00001) {
        float m = wave2_params.w > 0.5 ? waveMask2.Sample(sampClamp, base_uv).r : 1.0;
        float d = t * wave2_params.x + dot(lu, wave2_dir.xy) * wave2_params.y + wave_offsets.z;
        lu += sin(d) * wave2_dir.zw * wave2_params.z * m;
    }

    // Scroll + repeat
    bool scrolling = (abs(uv_dv_scroll.z) > 0.00001 || abs(uv_dv_scroll.w) > 0.00001);
    float2 suv = lu;
    if (scrolling) {
        suv = frac(lu * repeat_flags.xy + float2(uv_dv_scroll.z, uv_dv_scroll.w) * t);
    }

    float2 uv = uv_origin_du.xy + suv.x * uv_origin_du.zw + suv.y * uv_dv_scroll.xy;
    float4 c = scrolling ? mainTex.Sample(sampWrap, uv) : mainTex.Sample(sampClamp, uv);

    // WaterFlow dual-cycle UV advection (matches WE waterflow.frag)
    if (flow_params.w > 0.5) {
        float2 flowCol = flowMaskTex.Sample(sampClamp, base_uv).rg;
        float2 flowDir = (flowCol - 0.498) * 2.0;
        float flowAmt = saturate(length(flowDir));
        if (flowAmt > 0.002) {
            float phase = flow_params.z > 0.001
                ? frac(sin(dot(floor(base_uv * 64.0 * flow_params.z), float2(12.9898, 78.233))) * 43758.5453)
                : 0.0;
            float cyc0 = frac(t * flow_params.x + phase);
            float cyc1 = frac(t * flow_params.x + phase + 0.5);
            float blend = abs(2.0 * cyc0 - 1.0);
            float2 off0 = flowDir * flow_params.y * 0.06 * (cyc0 - 0.5);
            float2 off1 = flowDir * flow_params.y * 0.06 * (cyc1 - 0.5);
            float4 f0 = mainTex.Sample(sampClamp, uv + off0);
            float4 f1 = mainTex.Sample(sampClamp, uv + off1);
            c = lerp(f0, f1, blend);
        }
    }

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
        float ma = opMaskTex.Sample(sampClamp, base_uv).r;
        c.a *= ma;
    }

    // Subtle godrays / shine highlight (strictly respects scene's raythreshold!)
    if (extra_flags.w > 0.001) {
        float lum = dot(c.rgb, float3(0.299, 0.587, 0.114));
        float thr = clamp(xray_params.w > 0.0 ? 0.80 : abs(xray_params.w), 0.35, 0.96);
        float bright = smoothstep(thr, min(thr + 0.16, 1.0), lum);
        float ray = 0.5 + 0.5 * sin(lu.x * 8.0 - lu.y * 3.5 + t * 0.45);
        float beam = ray * ray * extra_flags.w * bright;
        float m = 1.0;
        if (repeat_flags.w > 0.5) {
            m = godraysMaskTex.Sample(sampClamp, base_uv).r;
        }
        c.rgb += beam * m * float3(1.0, 0.96, 0.88);
    }

    // Interactive X-Ray reveal circle: blends xrayTex onto mainTex around desktop cursor
    if (xray_params.z > 0.001) {
        float2 d = base_uv - xray_params.xy;
        d.y *= center_aspect_time.z;
        float dist = length(d);
        float reveal = 1.0 - smoothstep(xray_params.z, xray_params.z + max(xray_params.w, 0.01), dist);
        float4 xc = xrayTex.Sample(sampClamp, base_uv);
        c = lerp(c, xc, reveal * xc.a);
    }

    // Pulse color / alpha modulation (matches Wallpaper Engine pulse.frag with optional mask)
    int pflags = (int)(pulse_low.w + 0.5);
    if (pflags > 0 && pulse_params.x > 0.001) {
        float pv;
        if (pulse_audio.y > 0.5) {
            pv = smoothstep(pulse_params.z, max(pulse_params.w, pulse_params.z + 0.001), pulse_audio.x) * pulse_params.x;
            pv = pow(max(pv, 0.0), max(pulse_params.y, 0.05));
        } else {
            float wave = sin(t * extra_flags2.z + (extra_flags2.w - 1.5707963)) * 0.5 + 0.5;
            pv = smoothstep(pulse_params.z, max(pulse_params.w, pulse_params.z + 0.001), wave) * pulse_params.x;
            pv = pow(max(pv, 0.0), max(pulse_params.y, 0.05));
        }
        float4 modc = c;
        if ((pflags & 1) != 0) {
            modc.rgb = we_blend(pulse_high.w, c.rgb * pulse_low.rgb, c.rgb * pulse_high.rgb, pv);
        }
        if ((pflags & 2) != 0) {
            modc.a *= saturate(pv);
        }
        float pm = ((pflags & 4) != 0) ? pulseMaskTex.Sample(sampClamp, base_uv).r : 1.0;
        c = lerp(c, modc, pm);
    }

    float a = c.a * color_alpha.w;
    c.rgb *= color_alpha.rgb;
    return float4(max(c.rgb, 0.0), saturate(a));
}

float4 PSSimple(VSOut i) : SV_TARGET {
    float2 lu = i.local_uv_q.xy / max(i.local_uv_q.z, 1e-5);
    float2 uv = uv_origin_du.xy + lu.x * uv_origin_du.zw + lu.y * uv_dv_scroll.xy;
    float4 c = mainTex.Sample(sampClamp, uv);
    c.rgb *= color_alpha.rgb;
    c.a *= color_alpha.w;
    return float4(max(c.rgb, 0.0), saturate(c.a));
}

float read_bin(int idx) {
    idx = clamp(idx, 0, 63);
    float4 v = audio_bins[idx >> 2];
    int rem = idx & 3;
    if (rem == 0) return v.x;
    if (rem == 1) return v.y;
    if (rem == 2) return v.z;
    return v.w;
}

float4 PSProc(VSOut i) : SV_TARGET {
    float2 lu = i.local_uv_q.xy / max(i.local_uv_q.z, 1e-5);
    int mode = (int)(proc_geom.x + 0.5);
    if (mode == 0) {
        int shape = (int)(proc_geom.w + 0.5);
        float count = max(proc_geom.y, 1.0);
        float spacing = clamp(proc_geom.z, 0.0, 0.85);
        float u = lu.x;
        float h = 1.0 - lu.y;
        if (shape == 1) { h = lu.y; }
        else if (shape == 2) { u = lu.y; h = lu.x; }
        else if (shape == 3) { u = lu.y; h = 1.0 - lu.x; }
        else if (shape == 4 || shape == 5) {
            float2 d = lu - 0.5;
            u = frac(atan2(d.y, d.x) / 6.2831853 + 1.0);
            float rad = length(d) * 2.0;
            h = (shape == 4) ? (1.0 - rad) : (rad - 0.45) / 0.55;
        } else if (shape == 6 || shape == 8) {
            u = lu.y;
            h = abs(lu.x - 0.5) * 2.0;
        } else if (shape == 7 || shape == 9) {
            u = lu.x;
            h = abs(lu.y - 0.5) * 2.0;
        }
        float cell = u * count;
        float f = frac(cell);
        if (f < spacing * 0.5 || f > 1.0 - spacing * 0.5) return float4(0, 0, 0, 0);
        int bi = (int)floor(u * 63.99);
        float amp = read_bin(bi);
        float bar_h = lerp(proc_bounds.x, max(proc_bounds.y, proc_bounds.x + 0.02), amp);
        if (h < 0.0 || h > bar_h) return float4(0, 0, 0, 0);
        return float4(proc_color.rgb, proc_color.a);
    } else if (mode == 1) {
        float2 d = lu - 0.5;
        float dist = length(d);
        float ang = frac(atan2(d.y, d.x) / 6.2831853 + proc_bounds.w * 0.05 * proc_geom.w + 1.0);
        float amp = read_bin((int)floor(ang * 63.99));
        float target_r = proc_geom.y + amp * 0.12;
        float band = 1.0 - smoothstep(proc_geom.z * 0.5, proc_geom.z * 1.5, abs(dist - target_r));
        float a = band * proc_color.a * (0.25 + 0.75 * amp);
        return float4(proc_color.rgb, saturate(a));
    } else {
        float2 d = (lu - 0.5) * float2(1.0, center_aspect_time.z);
        float rad = length(d) * proc_geom.y - proc_geom.z;
        float v = smoothstep(proc_geom.w, max(proc_bounds.z, proc_geom.w + 0.01), rad);
        return float4(proc_color.rgb, saturate(v * proc_color.a));
    }
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct LayerCB {
    center_aspect_time: [f32; 4],
    axes_ndc: [f32; 4],
    quad_tl_tr: [f32; 4],
    quad_bl_br: [f32; 4],
    quad_q: [f32; 4],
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
    wave_offsets: [f32; 4],
    sway_params: [f32; 4],
    colorkey_params: [f32; 4],
    extra_flags: [f32; 4],
    extra_flags2: [f32; 4],
    xray_params: [f32; 4],
    pulse_params: [f32; 4],
    pulse_low: [f32; 4],
    pulse_high: [f32; 4],
    spin0_geom: [f32; 4],
    spin0_motion: [f32; 4],
    spin1_geom: [f32; 4],
    spin1_motion: [f32; 4],
    flow_params: [f32; 4],
    pulse_audio: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ProcCB {
    proc_geom: [f32; 4],
    proc_bounds: [f32; 4],
    proc_color: [f32; 4],
    audio_bins: [[f32; 4]; 16],
}

struct GpuWave {
    speed: f32,
    scale: f32,
    amp: f32,
    time_offset: f32,
    dir: [f32; 4], // (dir_x, dir_y, perp_x, perp_y)
    mask: Option<ID3D11ShaderResourceView>,
}

struct GpuPulse {
    speed: f32,
    phase: f32,
    amount: f32,
    bounds: [f32; 2],
    power: f32,
    tint_low: [f32; 3],
    tint_high: [f32; 3],
    blend_mode: i32,
    pulse_alpha: bool,
    pulse_color: bool,
    mask: Option<ID3D11ShaderResourceView>,
    audio_range: Option<[f32; 2]>,
}

#[derive(Clone, Copy)]
struct GpuLocalSpin {
    center: [f32; 2],
    size: f32,
    feather: f32,
    speed: f32,
    ratio: f32,
    angle: f32,
    phase: f32,
}

struct GpuLayer {
    draw_order: usize,
    srv: ID3D11ShaderResourceView,
    sway_mask: Option<ID3D11ShaderResourceView>,
    godrays_mask: Option<ID3D11ShaderResourceView>,
    flow_mask: Option<ID3D11ShaderResourceView>,
    op_mask: Option<ID3D11ShaderResourceView>,
    xray_srv: Option<ID3D11ShaderResourceView>,
    tex_w: f32,
    tex_h: f32,
    frames: Vec<SpriteFrame>,
    total_anim_sec: f32,
    origin: [f32; 2],
    half_x: [f32; 2],
    half_y: [f32; 2],
    corners_world: Option<[[f32; 2]; 4]>,
    alpha: f32,
    color: [f32; 3],
    brightness: f32,
    parallax_depth: [f32; 2],
    blend: BlendMode,
    scroll: Option<(f32, f32, f32, f32)>,
    waves: Vec<GpuWave>,
    flow: Option<(f32, f32, f32)>,
    sway: Option<(f32, f32, f32, f32, bool)>,
    spin_speed: f32,
    local_spins: Vec<GpuLocalSpin>,
    pulse: Option<GpuPulse>,
    godrays: Option<(f32, f32, bool)>,
    colorkey: Option<([f32; 3], f32, f32, f32)>,
    xray: Option<(f32, f32)>,
}

struct GpuParticleSystem {
    draw_order: usize,
    srv: ID3D11ShaderResourceView,
    blend: BlendMode,
    sim: ParticleSim,
    scratch: Vec<RenderedParticle>,
}

struct GpuTextLayer {
    draw_order: usize,
    spec: SceneText,
    last_str: String,
    srv: Option<ID3D11ShaderResourceView>,
    bw: f32,
    bh: f32,
}

#[derive(Clone, Copy)]
enum DrawItem {
    Layer(usize),
    Particle(usize),
    Text(usize),
    Visualizer(usize),
    Vignette(usize),
}

unsafe fn upload_rgba_srv(
    device: &ID3D11Device,
    tex: &DecodedTex,
) -> Result<ID3D11ShaderResourceView> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: tex.width.max(1),
        Height: tex.height.max(1),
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
        SysMemPitch: tex.width.max(1) * 4,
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
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    ps_simple: ID3D11PixelShader,
    ps_proc: ID3D11PixelShader,
    cb: ID3D11Buffer,
    proc_cb: ID3D11Buffer,
    samp_clamp: ID3D11SamplerState,
    samp_wrap: ID3D11SamplerState,
    blend_alpha: ID3D11BlendState,
    blend_add: ID3D11BlendState,
    blend_opaque: ID3D11BlendState,
    raster: ID3D11RasterizerState,
    white_srv: ID3D11ShaderResourceView,
    layers: Vec<GpuLayer>,
    particles: Vec<GpuParticleSystem>,
    texts: Vec<GpuTextLayer>,
    visualizers: Vec<AudioVisualizerLayer>,
    vignettes: Vec<VignettePost>,
    draw_order: Vec<DrawItem>,
    audio_spec: Option<AudioSpectrum>,
    last_bins: [f32; SPECTRUM_BINS],
    proj_width: f32,
    proj_height: f32,
    clear_color: [f32; 4],
    parallax_enabled: bool,
    parallax_amount: f32,
    parallax_mouse: f32,
    has_xray: bool,
    has_mouse_particles: bool,
    fit: FitMode,
    effects_enabled: bool,
    pub has_animation: bool,
    pub summary: String,
    elapsed_paused: f32,
    last_tick: Instant,
    last_sim_t: f32,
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
        let ps_simple_code = compile_shader(s!("PSSimple"), s!("ps_4_0"))?;
        let ps_proc_code = compile_shader(s!("PSProc"), s!("ps_4_0"))?;

        let mut vs = None;
        d3d.device
            .CreateVertexShader(&vs_code, None, Some(&mut vs))?;
        let vs = vs.ok_or(E_FAIL)?;

        let mut ps = None;
        d3d.device
            .CreatePixelShader(&ps_code, None, Some(&mut ps))?;
        let ps = ps.ok_or(E_FAIL)?;

        let mut ps_simple = None;
        d3d.device
            .CreatePixelShader(&ps_simple_code, None, Some(&mut ps_simple))?;
        let ps_simple = ps_simple.ok_or(E_FAIL)?;

        let mut ps_proc = None;
        d3d.device
            .CreatePixelShader(&ps_proc_code, None, Some(&mut ps_proc))?;
        let ps_proc = ps_proc.ok_or(E_FAIL)?;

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

        let pcb_desc = D3D11_BUFFER_DESC {
            ByteWidth: ((std::mem::size_of::<ProcCB>() + 15) & !15) as u32,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
            StructureByteStride: 0,
        };
        let mut proc_cb = None;
        d3d.device.CreateBuffer(&pcb_desc, None, Some(&mut proc_cb))?;
        let proc_cb = proc_cb.ok_or(E_FAIL)?;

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
            scene.animated_layers > 0
                || scene.has_xray
                || scene.texts.iter().any(|t| t.is_dynamic())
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
        let uses_audio_spectrum = scene.uses_audio_spectrum;

        let mut layers = Vec::with_capacity(scene.layers.len());
        for l in scene.layers {
            let Ok(srv) = upload_rgba_srv(&d3d.device, &l.texture) else {
                continue;
            };
            let mut sway_mask = None;
            let mut godrays_mask = None;
            let mut flow_mask = None;
            let mut op_mask = None;
            let mut xray_srv = None;
            let mut scroll = None;
            let mut waves: Vec<GpuWave> = Vec::new();
            let mut flow = None;
            let mut sway = None;
            let spin_speed = l.anim_spin;
            let mut local_spins: Vec<GpuLocalSpin> = Vec::new();
            let mut pulse = None;
            let mut godrays = None;
            let mut colorkey = None;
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
                        time_offset,
                    } => {
                        if waves.len() < 3 {
                            let mask_srv = mask.and_then(|m| upload_rgba_srv(&d3d.device, &m).ok());
                            let (sin_d, cos_d) = direction.sin_cos();
                            let dx = -sin_d;
                            let dy = cos_d;
                            let amp = (strength * strength).min(0.08);
                            waves.push(GpuWave {
                                speed,
                                scale,
                                amp,
                                time_offset,
                                dir: [dx, dy, dy, -dx],
                                mask: mask_srv,
                            });
                        }
                    }
                    EffectSpec::WaterFlow {
                        speed,
                        strength,
                        phase_scale,
                        flow_mask: fm,
                    } => {
                        if let Ok(s) = upload_rgba_srv(&d3d.device, &fm) {
                            flow_mask = Some(s);
                            flow = Some((speed, strength, phase_scale));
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
                            sway_mask = upload_rgba_srv(&d3d.device, &m).ok();
                            sway_mask.is_some()
                        } else {
                            false
                        };
                        sway = Some((speed, scale, strength, phase, has_m));
                    }
                    EffectSpec::Spin {
                        speed,
                        center,
                        size,
                        feather,
                        ratio,
                        angle,
                        phase,
                    } => {
                        if local_spins.len() < 2 {
                            local_spins.push(GpuLocalSpin {
                                center,
                                size,
                                feather,
                                speed,
                                ratio,
                                angle,
                                phase,
                            });
                        }
                    }
                    EffectSpec::Pulse {
                        speed,
                        phase,
                        amount,
                        bounds,
                        power,
                        tint_low,
                        tint_high,
                        blend_mode,
                        pulse_alpha,
                        pulse_color,
                        mask,
                        audio_range,
                    } => {
                        if pulse.is_none() {
                            let mask_srv = mask.and_then(|m| upload_rgba_srv(&d3d.device, &m).ok());
                            pulse = Some(GpuPulse {
                                speed,
                                phase,
                                amount,
                                bounds,
                                power,
                                tint_low,
                                tint_high,
                                blend_mode,
                                pulse_alpha,
                                pulse_color,
                                mask: mask_srv,
                                audio_range,
                            });
                        }
                    }
                    EffectSpec::GodRays {
                        intensity,
                        threshold,
                        mask,
                    } => {
                        let has_m = if let Some(m) = mask {
                            godrays_mask = upload_rgba_srv(&d3d.device, &m).ok();
                            godrays_mask.is_some()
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
                    EffectSpec::OpacityMask { mask, .. } => {
                        op_mask = upload_rgba_srv(&d3d.device, &mask).ok();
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
                draw_order: l.draw_order,
                srv,
                sway_mask,
                godrays_mask,
                flow_mask,
                op_mask,
                xray_srv,
                tex_w: l.texture.width.max(1) as f32,
                tex_h: l.texture.height.max(1) as f32,
                frames: l.texture.frames,
                total_anim_sec,
                origin: l.origin,
                half_x: l.half_x,
                half_y: l.half_y,
                corners_world: l.corners_world,
                alpha: l.alpha,
                color: l.color,
                brightness: l.brightness,
                parallax_depth: l.parallax_depth,
                blend: l.blend,
                scroll,
                waves,
                flow,
                sway,
                spin_speed,
                local_spins,
                pulse,
                godrays,
                colorkey,
                xray,
            });
            // Note: CPU pixel buffer of `l.texture` is dropped here, keeping RAM very low!
        }

        let mut particles = Vec::with_capacity(scene.particles.len());
        let mut has_mouse_particles = false;
        for (pi, ps_cfg) in scene.particles.into_iter().enumerate() {
            let Ok(srv) = upload_rgba_srv(&d3d.device, &ps_cfg.texture) else {
                continue;
            };
            has_mouse_particles |= ps_cfg.follow_mouse;
            let draw_order = ps_cfg.draw_order;
            let blend = ps_cfg.blend.clone();
            let sim = ParticleSim::new(ps_cfg, 0x517cc1b7 + pi as u64);
            particles.push(GpuParticleSystem {
                draw_order,
                srv,
                blend,
                sim,
                scratch: Vec::with_capacity(64),
            });
        }

        let mut texts = Vec::with_capacity(scene.texts.len());
        for tspec in scene.texts {
            let draw_order = tspec.draw_order;
            texts.push(GpuTextLayer {
                draw_order,
                spec: tspec,
                last_str: String::new(),
                srv: None,
                bw: 0.0,
                bh: 0.0,
            });
        }

        let visualizers = scene.visualizers;
        let vignettes = scene.vignettes;

        let mut keyed: Vec<(usize, DrawItem)> = Vec::new();
        for (i, l) in layers.iter().enumerate() {
            keyed.push((l.draw_order, DrawItem::Layer(i)));
        }
        for (i, p) in particles.iter().enumerate() {
            keyed.push((p.draw_order, DrawItem::Particle(i)));
        }
        for (i, t) in texts.iter().enumerate() {
            keyed.push((t.draw_order, DrawItem::Text(i)));
        }
        for (i, v) in visualizers.iter().enumerate() {
            keyed.push((v.draw_order, DrawItem::Visualizer(i)));
        }
        for (i, v) in vignettes.iter().enumerate() {
            keyed.push((v.draw_order, DrawItem::Vignette(i)));
        }
        keyed.sort_by_key(|(order, _)| *order);
        let draw_order: Vec<DrawItem> = keyed.into_iter().map(|(_, item)| item).collect();

        if layers.is_empty() && particles.is_empty() && texts.is_empty() {
            return Err(E_FAIL.into());
        }

        let audio_spec = if uses_audio_spectrum && effects_enabled {
            Some(AudioSpectrum::start())
        } else {
            None
        };

        let now = Instant::now();
        let mut renderer = Self {
            d3d,
            vs,
            ps,
            ps_simple,
            ps_proc,
            cb,
            proc_cb,
            samp_clamp,
            samp_wrap,
            blend_alpha,
            blend_add,
            blend_opaque,
            raster,
            white_srv,
            layers,
            particles,
            texts,
            visualizers,
            vignettes,
            draw_order,
            audio_spec,
            last_bins: [0.0; SPECTRUM_BINS],
            proj_width,
            proj_height,
            clear_color,
            parallax_enabled,
            parallax_amount,
            parallax_mouse,
            has_xray,
            has_mouse_particles,
            fit,
            effects_enabled,
            has_animation,
            summary,
            elapsed_paused: 0.0,
            last_tick: now,
            last_sim_t: 0.0,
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
            let has_dyn_text = self.texts.iter().any(|t| t.spec.is_dynamic());
            let has_fx = self.layers.iter().any(|l| {
                l.scroll.is_some()
                    || !l.waves.is_empty()
                    || l.flow.is_some()
                    || l.sway.is_some()
                    || l.spin_speed.abs() > 0.001
                    || !l.local_spins.is_empty()
                    || l.pulse.is_some()
                    || l.godrays.is_some()
            });
            self.has_animation = has_sprites
                || self.has_xray
                || has_dyn_text
                || (enabled
                    && (has_fx
                        || self.parallax_enabled
                        || !self.particles.is_empty()
                        || !self.visualizers.is_empty()));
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

        if self.parallax_enabled || self.has_xray || self.has_mouse_particles {
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt).is_ok() {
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
        let mut rem = t.clamp(0.0, 10.0);
        while rem > 0.001 {
            let dt = rem.min(1.0 / 30.0);
            for ps in &mut self.particles {
                ps.sim.step(dt, None);
            }
            rem -= dt;
        }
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
        let fx = self.effects_enabled;

        if let Some(spec) = &self.audio_spec {
            self.last_bins = spec.snapshot();
        }
        let bins = self.last_bins;

        let sim_dt = (t - self.last_sim_t).clamp(0.0, 0.25);
        self.last_sim_t = t;
        let mouse_world = if self.mouse_uv[0] >= 0.0 && self.mouse_uv[1] >= 0.0 {
            let mx_px = self.mouse_uv[0] * w;
            let my_px = self.mouse_uv[1] * h;
            Some([
                (mx_px - off_x) / sx_fit.max(1e-4),
                self.proj_height - (my_px - off_y) / sy_fit.max(1e-4),
            ])
        } else {
            None
        };
        if fx && sim_dt > 1e-4 {
            let sub_steps = ((sim_dt / 0.05).ceil() as usize).clamp(1, 8);
            let step_dt = sim_dt / sub_steps as f32;
            for ps in &mut self.particles {
                for _ in 0..sub_steps {
                    ps.sim.step(step_dt, mouse_world);
                }
            }
        }

        for tl in &mut self.texts {
            let cur = tl.spec.evaluate_string();
            if cur != tl.last_str || tl.srv.is_none() {
                tl.last_str = cur;
                if let Some((tex, bw, bh)) = text::rasterize_text(
                    &tl.last_str,
                    tl.spec.font_bytes.as_deref(),
                    &tl.spec.font_fallback,
                    tl.spec.point_size,
                ) {
                    if let Ok(srv) = upload_rgba_srv(&self.d3d.device, &tex) {
                        tl.srv = Some(srv);
                        tl.bw = bw;
                        tl.bh = bh;
                    }
                }
            }
        }

        let mut cur_ps = 0u8;
        for item in self.draw_order.clone() {
            match item {
                DrawItem::Layer(li) => {
                    if cur_ps != 0 {
                        ctx.PSSetShader(&self.ps, None);
                        cur_ps = 0;
                    }
                    let layer = &self.layers[li];
            let det = layer.half_x[0] * layer.half_y[1] - layer.half_x[1] * layer.half_y[0];
            if layer.corners_world.is_none() && det.abs() < 0.25 {
                continue;
            }

            let mut px = off_x + layer.origin[0] * sx_fit;
            let mut py = off_y + (self.proj_height - layer.origin[1]) * sy_fit;
            let mut p_dx = 0.0f32;
            let mut p_dy = 0.0f32;
            if self.parallax_enabled {
                let shift = 28.0 * self.parallax_amount * self.parallax_mouse;
                p_dx = -self.mouse_smooth[0] * shift * layer.parallax_depth[0];
                p_dy = -self.mouse_smooth[1] * shift * layer.parallax_depth[1];
                px += p_dx;
                py += p_dy;
            }

            let cx_ndc = (px / w) * 2.0 - 1.0;
            let cy_ndc = 1.0 - (py / h) * 2.0;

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

            let (use_quad, quad_tl_tr, quad_bl_br, quad_q) = if let Some(cw) = layer.corners_world {
                let to_ndc = |pt: [f32; 2]| -> [f32; 2] {
                    let x = off_x + pt[0] * sx_fit + p_dx;
                    let y = off_y + (self.proj_height - pt[1]) * sy_fit + p_dy;
                    [(x / w) * 2.0 - 1.0, 1.0 - (y / h) * 2.0]
                };
                // cw order: [TL, TR, BR, BL]
                let p0 = to_ndc(cw[0]);
                let p1 = to_ndc(cw[1]);
                let p2 = to_ndc(cw[2]);
                let p3 = to_ndc(cw[3]);
                // Compute perspective-correct projective weights q for the 4 corners via diagonal intersection.
                let q = quad_projective_q(p0, p1, p2, p3);
                (
                    1.0f32,
                    [p0[0], p0[1], p1[0], p1[1]],
                    [p3[0], p3[1], p2[0], p2[1]],
                    [q[0], q[1], q[3], q[2]], // [TL, TR, BL, BR]
                )
            } else {
                (0.0f32, [0.0; 4], [0.0; 4], [1.0; 4])
            };

            // Select active sprite frame if animated spritesheet
            let (u0, v0, du_x, du_y, dv_x, dv_y) =
                if !layer.frames.is_empty() && layer.total_anim_sec > 0.0 {
                    let mut rem = t % layer.total_anim_sec;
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
            let wave_slot = |idx: usize| -> ([f32; 4], [f32; 4], f32, &ID3D11ShaderResourceView) {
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
                            wv.time_offset,
                            wv.mask.as_ref().unwrap_or(&self.white_srv),
                        );
                    }
                }
                ([0.0; 4], [0.0; 4], 0.0, &self.white_srv)
            };
            let (w0_p, w0_d, w0_off, w0_srv) = wave_slot(0);
            let (w1_p, w1_d, w1_off, w1_srv) = wave_slot(1);
            let (w2_p, w2_d, w2_off, w2_srv) = wave_slot(2);
            let (s_spd, s_scl, s_str, s_phs, s_mask) = if fx {
                layer.sway.unwrap_or((0.0, 0.0, 0.0, 0.0, false))
            } else {
                (0.0, 0.0, 0.0, 0.0, false)
            };
            let (p_spd, p_phase, pulse_params, pulse_low, pulse_high, pulse_audio, p_srv) =
                if fx {
                    if let Some(pu) = &layer.pulse {
                        let mut pf = 0u32;
                        if pu.pulse_color {
                            pf |= 1;
                        }
                        if pu.pulse_alpha {
                            pf |= 2;
                        }
                        if pu.mask.is_some() {
                            pf |= 4;
                        }
                        let p_aud = if let Some([f0, f1]) = pu.audio_range {
                            let i0 = (f0 as usize).min(SPECTRUM_BINS - 1);
                            let i1 = (f1 as usize).clamp(i0, SPECTRUM_BINS - 1);
                            let mut acc = 0.0f32;
                            for bi in i0..=i1 {
                                acc += bins[bi];
                            }
                            let avg = acc / ((i1 - i0 + 1) as f32);
                            [avg, 1.0, 0.0, 0.0]
                        } else {
                            [0.0; 4]
                        };
                        (
                            pu.speed,
                            pu.phase,
                            [pu.amount, pu.power, pu.bounds[0], pu.bounds[1]],
                            [pu.tint_low[0], pu.tint_low[1], pu.tint_low[2], pf as f32],
                            [pu.tint_high[0], pu.tint_high[1], pu.tint_high[2], pu.blend_mode as f32],
                            p_aud,
                            pu.mask.as_ref().unwrap_or(&self.white_srv),
                        )
                    } else {
                        (0.0, 0.0, [0.0; 4], [1.0, 1.0, 1.0, 0.0], [1.0, 1.0, 1.0, 9.0], [0.0; 4], &self.white_srv)
                    }
                } else {
                    (0.0, 0.0, [0.0; 4], [1.0, 1.0, 1.0, 0.0], [1.0, 1.0, 1.0, 9.0], [0.0; 4], &self.white_srv)
                };
            let spin_slot = |idx: usize| -> ([f32; 4], [f32; 4]) {
                if fx {
                    if let Some(sp) = layer.local_spins.get(idx) {
                        return (
                            [sp.center[0], sp.center[1], sp.size, sp.feather],
                            [sp.speed, sp.ratio, sp.angle, sp.phase],
                        );
                    }
                }
                ([0.0; 4], [0.0; 4])
            };
            let (spin0_geom, spin0_motion) = spin_slot(0);
            let (spin1_geom, spin1_motion) = spin_slot(1);
            let (ck_col, ck_tol, ck_fuzz, ck_alpha, has_ck) = match layer.colorkey {
                Some((c, tol, fz, ka)) => (c, tol, fz, ka, 1.0),
                None => ([0.0, 0.0, 0.0], 0.0, 0.0, 0.0, 0.0),
            };
            let (godrays_int, godrays_thr, g_mask) = if fx {
                layer.godrays.unwrap_or((0.0, 0.80, false))
            } else {
                (0.0, 0.80, false)
            };
            let (xr_r, xr_f) = layer.xray.unwrap_or((0.0, 0.0));
            let xr_w = if xr_r > 0.001 { xr_f } else { -godrays_thr };
            let (flow_params, f_srv) = if fx {
                if let (Some((fs, fstr, fps)), Some(fm)) = (layer.flow, layer.flow_mask.as_ref()) {
                    ([fs, fstr, fps, 1.0], fm)
                } else {
                    ([0.0; 4], &self.white_srv)
                }
            } else {
                ([0.0; 4], &self.white_srv)
            };
            let cb_data = LayerCB {
                center_aspect_time: [cx_ndc, cy_ndc, aspect_y_over_x, t],
                axes_ndc,
                quad_tl_tr,
                quad_bl_br,
                quad_q,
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
                wave_offsets: [w0_off, w1_off, w2_off, use_quad],
                sway_params: [s_spd, s_scl, s_str, s_phs],
                colorkey_params: [ck_col[0], ck_col[1], ck_col[2], ck_tol],
                extra_flags: [
                    ck_fuzz,
                    has_ck,
                    if layer.op_mask.is_some() { 1.0 } else { 0.0 },
                    godrays_int,
                ],
                extra_flags2: [ck_alpha, layer.tex_w / layer.tex_h.max(1.0), p_spd, p_phase],
                xray_params: [self.mouse_uv[0], self.mouse_uv[1], xr_r, xr_w],
                pulse_params,
                pulse_low,
                pulse_high,
                spin0_geom,
                spin0_motion,
                spin1_geom,
                spin1_motion,
                flow_params,
                pulse_audio,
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
                BlendMode::Normal
                    if has_ck < 0.5
                        && layer.op_mask.is_none()
                        && layer.xray.is_none()
                        && layer.alpha >= 0.99 =>
                {
                    &self.blend_opaque
                }
                _ => &self.blend_alpha,
            };
            ctx.OMSetBlendState(bs, None, 0xFFFF_FFFF);

            let m_srv = layer.sway_mask.as_ref().unwrap_or(&self.white_srv);
            let g_srv = layer.godrays_mask.as_ref().unwrap_or(&self.white_srv);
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
                    Some(p_srv.clone()),
                    Some(g_srv.clone()),
                    Some(f_srv.clone()),
                ]),
            );
            ctx.Draw(4, 0);
                }
                DrawItem::Particle(pi) => {
                    if !fx {
                        continue;
                    }
                    if cur_ps != 1 {
                        ctx.PSSetShader(&self.ps_simple, None);
                        cur_ps = 1;
                    }
                    let ps = &mut self.particles[pi];
                    ps.sim.collect_quads(&mut ps.scratch);
                    if ps.scratch.is_empty() {
                        continue;
                    }
                    let bs = match ps.blend {
                        BlendMode::Additive => &self.blend_add,
                        BlendMode::Normal => &self.blend_opaque,
                        BlendMode::Translucent => &self.blend_alpha,
                    };
                    ctx.OMSetBlendState(bs, None, 0xFFFF_FFFF);
                    ctx.PSSetShaderResources(0, Some(&[Some(ps.srv.clone())]));
                    for q in &ps.scratch {
                        let qpx = off_x + q.world_pos[0] * sx_fit;
                        let qpy = off_y + (self.proj_height - q.world_pos[1]) * sy_fit;
                        let cb_data = LayerCB {
                            center_aspect_time: [
                                (qpx / w) * 2.0 - 1.0,
                                1.0 - (qpy / h) * 2.0,
                                aspect_y_over_x,
                                t,
                            ],
                            axes_ndc: [
                                (q.half_x[0] * sx_fit) * 2.0 / w,
                                (q.half_x[1] * sy_fit) * 2.0 / h,
                                (q.half_y[0] * sx_fit) * 2.0 / w,
                                (q.half_y[1] * sy_fit) * 2.0 / h,
                            ],
                            uv_origin_du: [q.uv[0], q.uv[1], q.uv[2], q.uv[3]],
                            uv_dv_scroll: [q.uv[4], q.uv[5], 0.0, 0.0],
                            color_alpha: q.color,
                            ..Default::default()
                        };
                        ctx.UpdateSubresource(&self.cb, 0, None, (&cb_data as *const LayerCB).cast(), 0, 0);
                        ctx.Draw(4, 0);
                    }
                }
                DrawItem::Text(ti) => {
                    let tl = &self.texts[ti];
                    let Some(srv) = tl.srv.as_ref() else {
                        continue;
                    };
                    if cur_ps != 1 {
                        ctx.PSSetShader(&self.ps_simple, None);
                        cur_ps = 1;
                    }
                    let dx_align = match tl.spec.h_align {
                        -1 => tl.bw * 0.5,
                        1 => -tl.bw * 0.5,
                        _ => 0.0,
                    };
                    let dy_align = match tl.spec.v_align {
                        -1 => -tl.bh * 0.5,
                        1 => tl.bh * 0.5,
                        _ => 0.0,
                    };
                    let orig = mat_point(tl.spec.world, [dx_align, dy_align]);
                    let hx = mat_vec(tl.spec.world, [tl.bw * 0.5, 0.0]);
                    let hy = mat_vec(tl.spec.world, [0.0, tl.bh * 0.5]);
                    let tpx = off_x + orig[0] * sx_fit;
                    let tpy = off_y + (self.proj_height - orig[1]) * sy_fit;
                    let (use_quad, quad_tl_tr, quad_bl_br, quad_q) = if let Some(cw) = tl.spec.corners_world {
                        let to_ndc = |pt: [f32; 2]| -> [f32; 2] {
                            let x = off_x + pt[0] * sx_fit;
                            let y = off_y + (self.proj_height - pt[1]) * sy_fit;
                            [(x / w) * 2.0 - 1.0, 1.0 - (y / h) * 2.0]
                        };
                        let (p0, p1, p2, p3) = (to_ndc(cw[0]), to_ndc(cw[1]), to_ndc(cw[2]), to_ndc(cw[3]));
                        let q = quad_projective_q(p0, p1, p2, p3);
                        (1.0f32, [p0[0], p0[1], p1[0], p1[1]], [p3[0], p3[1], p2[0], p2[1]], [q[0], q[1], q[3], q[2]])
                    } else {
                        (0.0f32, [0.0; 4], [0.0; 4], [1.0; 4])
                    };
                    let cb_data = LayerCB {
                        center_aspect_time: [(tpx / w) * 2.0 - 1.0, 1.0 - (tpy / h) * 2.0, aspect_y_over_x, t],
                        axes_ndc: [
                            (hx[0] * sx_fit) * 2.0 / w,
                            (hx[1] * sy_fit) * 2.0 / h,
                            (hy[0] * sx_fit) * 2.0 / w,
                            (hy[1] * sy_fit) * 2.0 / h,
                        ],
                        quad_tl_tr,
                        quad_bl_br,
                        quad_q,
                        uv_origin_du: [0.0, 0.0, 1.0, 0.0],
                        uv_dv_scroll: [0.0, 1.0, 0.0, 0.0],
                        color_alpha: [tl.spec.color[0], tl.spec.color[1], tl.spec.color[2], tl.spec.alpha],
                        wave_offsets: [0.0, 0.0, 0.0, use_quad],
                        ..Default::default()
                    };
                    ctx.OMSetBlendState(&self.blend_alpha, None, 0xFFFF_FFFF);
                    ctx.PSSetShaderResources(0, Some(&[Some(srv.clone())]));
                    ctx.UpdateSubresource(&self.cb, 0, None, (&cb_data as *const LayerCB).cast(), 0, 0);
                    ctx.Draw(4, 0);
                }
                DrawItem::Visualizer(vi) => {
                    if !fx {
                        continue;
                    }
                    let vis = &self.visualizers[vi];
                    if cur_ps != 2 {
                        ctx.PSSetShader(&self.ps_proc, None);
                        ctx.PSSetConstantBuffers(1, Some(&[Some(self.proc_cb.clone())]));
                        cur_ps = 2;
                    }
                    let vpx = off_x + vis.origin[0] * sx_fit;
                    let vpy = off_y + (self.proj_height - vis.origin[1]) * sy_fit;
                    let cb_data = LayerCB {
                        center_aspect_time: [(vpx / w) * 2.0 - 1.0, 1.0 - (vpy / h) * 2.0, aspect_y_over_x, t],
                        axes_ndc: [
                            (vis.half_x[0] * sx_fit) * 2.0 / w,
                            (vis.half_x[1] * sy_fit) * 2.0 / h,
                            (vis.half_y[0] * sx_fit) * 2.0 / w,
                            (vis.half_y[1] * sy_fit) * 2.0 / h,
                        ],
                        ..Default::default()
                    };
                    let mut ab = [[0.0f32; 4]; 16];
                    for k in 0..16 {
                        ab[k] = [bins[k * 4], bins[k * 4 + 1], bins[k * 4 + 2], bins[k * 4 + 3]];
                    }
                    let (p_geom, p_bounds, bs) = match vis.kind {
                        AudioVisKind::Bars { bar_count, spacing, bounds, shape } => (
                            [0.0, bar_count as f32, spacing, shape as f32],
                            [bounds[0], bounds[1], 0.0, t],
                            &self.blend_alpha,
                        ),
                        AudioVisKind::Ring { radius, thickness, speed } => (
                            [1.0, radius, thickness, speed],
                            [0.0, 1.0, 0.0, t],
                            &self.blend_add,
                        ),
                    };
                    let pcb = ProcCB {
                        proc_geom: p_geom,
                        proc_bounds: p_bounds,
                        proc_color: [vis.color[0], vis.color[1], vis.color[2], vis.alpha],
                        audio_bins: ab,
                    };
                    ctx.OMSetBlendState(bs, None, 0xFFFF_FFFF);
                    ctx.UpdateSubresource(&self.cb, 0, None, (&cb_data as *const LayerCB).cast(), 0, 0);
                    ctx.UpdateSubresource(&self.proc_cb, 0, None, (&pcb as *const ProcCB).cast(), 0, 0);
                    ctx.Draw(4, 0);
                }
                DrawItem::Vignette(gi) => {
                    let vig = &self.vignettes[gi];
                    if cur_ps != 2 {
                        ctx.PSSetShader(&self.ps_proc, None);
                        ctx.PSSetConstantBuffers(1, Some(&[Some(self.proc_cb.clone())]));
                        cur_ps = 2;
                    }
                    let cb_data = LayerCB {
                        center_aspect_time: [0.0, 0.0, aspect_y_over_x, t],
                        axes_ndc: [1.0, 0.0, 0.0, 1.0],
                        ..Default::default()
                    };
                    let pcb = ProcCB {
                        proc_geom: [2.0, vig.scale, vig.offset, vig.edge0],
                        proc_bounds: [0.0, 1.0, vig.edge1, t],
                        proc_color: [vig.color[0], vig.color[1], vig.color[2], vig.alpha],
                        audio_bins: [[0.0; 4]; 16],
                    };
                    ctx.OMSetBlendState(&self.blend_alpha, None, 0xFFFF_FFFF);
                    ctx.UpdateSubresource(&self.cb, 0, None, (&cb_data as *const LayerCB).cast(), 0, 0);
                    ctx.UpdateSubresource(&self.proc_cb, 0, None, (&pcb as *const ProcCB).cast(), 0, 0);
                    ctx.Draw(4, 0);
                }
            }
        }

        Ok(())
    }
}

/// Compute projective homogeneous `q` weights at the 4 vertices `[TL, TR, BR, BL]` of a convex quad
/// so linearly interpolating `(u*q, v*q, q)` across the two triangles yields exact perspective mapping.
fn quad_projective_q(p0: [f32; 2], p1: [f32; 2], p2: [f32; 2], p3: [f32; 2]) -> [f32; 4] {
    let ax = p2[0] - p0[0];
    let ay = p2[1] - p0[1];
    let bx = p3[0] - p1[0];
    let by = p3[1] - p1[1];
    let cross = ax * by - ay * bx;
    if cross.abs() < 1e-6 {
        return [1.0; 4];
    }
    let cx = p0[0] - p1[0];
    let cy = p0[1] - p1[1];
    let s = (ax * cy - ay * cx) / cross;
    let t = (bx * cy - by * cx) / cross;
    if !(0.01..0.99).contains(&s) || !(0.01..0.99).contains(&t) {
        return [1.0; 4];
    }
    let q0 = 1.0 / (1.0 - t);
    let q1 = 1.0 / (1.0 - s);
    let q2 = 1.0 / t;
    let q3 = 1.0 / s;
    if [q0, q1, q2, q3].iter().all(|v| v.is_finite() && *v > 0.0) {
        [q0, q1, q2, q3]
    } else {
        [1.0; 4]
    }
}
