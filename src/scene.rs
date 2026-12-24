use crate::{
    pkg::AssetSource,
    settings::FitMode,
    tex::{self, DecodedTex},
};
use serde_json::Value;
pub mod audio;
pub mod particle;
mod puppet;
pub mod text;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};
use windows::Win32::System::SystemInformation::GetLocalTime;

#[derive(Clone, Debug)]
pub enum BlendMode {
    Normal,
    Translucent,
    Additive,
}

#[derive(Clone, Debug)]
pub enum EffectSpec {
    Scroll {
        speed_x: f32,
        speed_y: f32,
        repeat_x: f32,
        repeat_y: f32,
    },
    WaterWaves {
        speed: f32,
        scale: f32,
        strength: f32,
        direction: f32,
        mask: Option<DecodedTex>,
        time_offset: f32,
    },
    WaterFlow {
        speed: f32,
        strength: f32,
        phase_scale: f32,
        flow_mask: DecodedTex,
    },
    Sway {
        speed: f32,
        strength: f32,
        scale: f32,
        phase: f32,
        mask: Option<DecodedTex>,
    },
    Spin {
        speed: f32,
        center: [f32; 2],
        size: f32,
        feather: f32,
        ratio: f32,
        angle: f32,
        phase: f32,
    },
    Pulse {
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
        mask: Option<DecodedTex>,
        audio_range: Option<[f32; 2]>, // (freq_min, freq_max) when AUDIOPROCESSING != 0
    },
    GodRays {
        intensity: f32,
        threshold: f32,
        mask: Option<DecodedTex>,
    },
    ColorKey {
        color: [f32; 3],
        tolerance: f32,
        fuzz: f32,
        key_alpha: f32,
    },
    OpacityMask {
        mask: DecodedTex,
        alpha: f32,
    },
    XRay {
        radius: f32,
        feather: f32,
        reveal_tex: Option<DecodedTex>,
    },
}

#[derive(Clone, Debug)]
pub enum AudioVisKind {
    Bars {
        bar_count: u32,
        spacing: f32,
        bounds: [f32; 2], // (low, high)
        shape: i32,       // 0=Bottom, 1=Top, 2=Left, 3=Right, 4/5=Circle, etc.
    },
    Ring {
        radius: f32,
        thickness: f32,
        speed: f32,
    },
}

#[derive(Clone, Debug)]
pub struct AudioVisualizerLayer {
    pub draw_order: usize,
    pub origin: [f32; 2],
    pub half_x: [f32; 2],
    pub half_y: [f32; 2],
    pub color: [f32; 3],
    pub alpha: f32,
    pub kind: AudioVisKind,
}

#[derive(Clone, Debug)]
pub struct VignettePost {
    pub draw_order: usize,
    pub color: [f32; 3],
    pub alpha: f32,
    pub scale: f32,
    pub offset: f32,
    pub edge0: f32,
    pub edge1: f32,
}

#[derive(Clone, Debug)]
pub struct SceneLayer {
    pub draw_order: usize,
    pub texture: DecodedTex,
    pub origin: [f32; 2], // geometric center in WE orthogonal coords (bottom-left origin, +Y up)
    pub half_x: [f32; 2], // center -> local +X edge in WE orthogonal coords
    pub half_y: [f32; 2], // center -> local +Y edge in WE orthogonal coords
    pub corners_world: Option<[[f32; 2]; 4]>, // optional perspective quad [TL, TR, BR, BL] in WE world coords
    pub anim_spin: f32,                       // optional keyframe Z-rotation speed (rad/s) from angles.animation
    pub alpha: f32,
    pub color: [f32; 3],
    pub brightness: f32,
    pub parallax_depth: [f32; 2],
    pub blend: BlendMode,
    pub effects: Vec<EffectSpec>,
}

#[derive(Clone, Debug)]
pub struct SceneSound {
    pub entry_path: String,
    pub volume: f32,
}

#[derive(Clone, Debug)]
pub struct LoadedScene {
    pub proj_width: f32,
    pub proj_height: f32,
    pub clear_color: [f32; 3],
    pub parallax_enabled: bool,
    pub parallax_amount: f32,
    pub parallax_mouse: f32,
    pub layers: Vec<SceneLayer>,
    pub particles: Vec<particle::ParticleSystem>,
    pub texts: Vec<text::SceneText>,
    pub visualizers: Vec<AudioVisualizerLayer>,
    pub vignettes: Vec<VignettePost>,
    pub sounds: Vec<SceneSound>,
    pub effect_count: usize,
    pub animated_layers: usize,
    pub has_xray: bool,
    pub uses_audio_spectrum: bool,
}

impl LoadedScene {
    pub fn has_animation(&self) -> bool {
        self.animated_layers > 0
            || self.parallax_enabled
            || self.has_xray
            || !self.particles.is_empty()
            || !self.visualizers.is_empty()
            || self.texts.iter().any(|t| t.is_dynamic())
            || self.layers.iter().any(|l| {
                l.anim_spin.abs() > 1e-4
                    ||
                l.effects.iter().any(|e| {
                    matches!(
                        e,
                        EffectSpec::Scroll { .. }
                            | EffectSpec::WaterWaves { .. }
                            | EffectSpec::WaterFlow { .. }
                            | EffectSpec::Sway { .. }
                            | EffectSpec::Spin { .. }
                            | EffectSpec::Pulse { .. }
                            | EffectSpec::GodRays { .. }
                            | EffectSpec::XRay { .. }
                    )
                })
            })
    }

    pub fn summary(&self) -> String {
        let mut parts = vec![format!("{} 图层", self.layers.len())];
        if !self.particles.is_empty() {
            parts.push(format!("{} 粒子", self.particles.len()));
        }
        if !self.texts.is_empty() {
            parts.push(format!("{} 文本", self.texts.len()));
        }
        if self.animated_layers > 0 {
            parts.push(format!("{} 动画", self.animated_layers));
        }
        if self.effect_count > 0 {
            parts.push(format!("{} 特效", self.effect_count));
        }
        if !self.visualizers.is_empty() {
            parts.push("音频频谱".into());
        }
        if !self.sounds.is_empty() {
            parts.push(format!("{} 音轨", self.sounds.len()));
        }
        parts.join(" · ")
    }
}

fn unwrap_val(mut v: &Value) -> &Value {
    for _ in 0..4 {
        if let Some(obj) = v.as_object() {
            if let Some(inner) = obj.get("value") {
                v = inner;
                continue;
            }
        }
        break;
    }
    v
}

pub(crate) fn val_f32(v: &Value, default: f32) -> f32 {
    let u = unwrap_val(v);
    u.as_f64()
        .map(|n| n as f32)
        .or_else(|| u.as_str().and_then(|s| s.trim().parse::<f32>().ok()))
        .unwrap_or(default)
}

pub(crate) fn val_bool(v: &Value, default: bool) -> bool {
    let u = unwrap_val(v);
    u.as_bool()
        .or_else(|| u.as_i64().map(|n| n != 0))
        .unwrap_or(default)
}

fn val_str<'a>(v: &'a Value) -> Option<&'a str> {
    unwrap_val(v).as_str()
}

pub(crate) fn val_i32(v: &Value, default: i32) -> i32 {
    let u = unwrap_val(v);
    u.as_i64()
        .map(|n| n as i32)
        .or_else(|| u.as_f64().map(|n| n as i32))
        .or_else(|| u.as_str().and_then(|s| s.trim().parse::<i32>().ok()))
        .unwrap_or(default)
}

fn parse_angles_spin_speed(v: &Value) -> f32 {
    let Some(anim) = v.as_object().and_then(|o| o.get("animation")) else {
        return 0.0;
    };
    let Some(c2) = anim["c2"].as_array() else {
        return 0.0;
    };
    if c2.len() < 2 {
        return 0.0;
    }
    let fps = val_f32(&anim["options"]["fps"], 30.0).max(0.1);
    let f0 = val_f32(&c2[0]["frame"], 0.0);
    let v0 = val_f32(&c2[0]["value"], 0.0);
    let last = c2.last().unwrap();
    let f1 = val_f32(&last["frame"], 0.0);
    let v1 = val_f32(&last["value"], 0.0);
    let dur = (f1 - f0) / fps;
    if dur > 0.01 && (v1 - v0).abs() > 0.01 {
        (v1 - v0) / dur
    } else {
        0.0
    }
}

fn parse_vec2(v: &Value, default: [f32; 2]) -> [f32; 2] {
    let Some(s) = val_str(v) else {
        return default;
    };
    let mut it = s.split_whitespace().filter_map(|p| p.parse::<f32>().ok());
    let x = it.next().unwrap_or(default[0]);
    let y = it.next().unwrap_or(default[1]);
    [x, y]
}

pub(crate) fn parse_vec3(v: &Value, default: [f32; 3]) -> [f32; 3] {
    let Some(s) = val_str(v) else {
        return default;
    };
    let mut it = s.split_whitespace().filter_map(|p| p.parse::<f32>().ok());
    let x = it.next().unwrap_or(default[0]);
    let y = it.next().unwrap_or(default[1]);
    let z = it.next().unwrap_or(default[2]);
    [x, y, z]
}

/// Evaluate common Wallpaper Engine `engine.timeOfDay` day/night transition scripts
/// (e.g. `START_HOUR = 7; END_HOUR = 18; smoothStep(...)`) against current local clock.
fn eval_time_of_day_script(script: &str) -> Option<f32> {
    if !script.contains("timeOfDay") {
        return None;
    }
    let parse_const = |key: &str| -> Option<f32> {
        let pos = script.find(key)?;
        let after = &script[pos + key.len()..];
        let eq = after.find('=')?;
        let tail = after[eq + 1..].trim_start();
        let end = tail
            .find(|c: char| !c.is_ascii_digit() && c != '.' && c != '-')
            .unwrap_or(tail.len());
        tail[..end].parse::<f32>().ok()
    };
    let start_h = parse_const("START_HOUR").unwrap_or(7.0);
    let end_h = parse_const("END_HOUR").unwrap_or(18.0);
    let st = unsafe { GetLocalTime() };
    let now_h = st.wHour as f32 + st.wMinute as f32 / 60.0 + st.wSecond as f32 / 3600.0;
    let smooth = |edge0: f32, edge1: f32, x: f32| -> f32 {
        if (edge1 - edge0).abs() < 1e-6 {
            return if x >= edge1 { 1.0 } else { 0.0 };
        }
        let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let tod = now_h / 24.0;
    let a = smooth(start_h / 24.0, (start_h - 0.004) / 24.0, tod);
    let b = smooth((end_h - 0.004) / 24.0, end_h / 24.0, tod);
    Some(a.max(b).clamp(0.0, 1.0))
}

/// Evaluate simple 2D rotation scripts attached to `angles` (e.g. `rotationSpeed = 2; value.z = runtime * rotationSpeed * 360`).
fn eval_angles_script_spin(v: &Value) -> f32 {
    let Some(script) = v.as_object().and_then(|o| o.get("script")).and_then(|s| s.as_str()) else {
        return 0.0;
    };
    if !script.contains("runtime") || !script.contains("value.z") {
        return 0.0;
    }
    if let Some(pos) = script.find("rotationSpeed") {
        let after = &script[pos + "rotationSpeed".len()..];
        if let Some(eq) = after.find('=') {
            let tail = after[eq + 1..].trim_start();
            let end = tail
                .find(|c: char| !c.is_ascii_digit() && c != '.' && c != '-')
                .unwrap_or(tail.len());
            if let Ok(spd) = tail[..end].parse::<f32>() {
                return spd * std::f32::consts::TAU;
            }
        }
    }
    0.0
}

fn fast_box_blur_rgba(tex: &mut DecodedTex, radius: usize) {
    let r = radius.clamp(1, 6);
    let (w, h) = (tex.width as usize, tex.height as usize);
    if w < 4 || h < 4 || tex.rgba.len() != w * h * 4 {
        return;
    }
    let mut tmp = vec![0u8; tex.rgba.len()];
    for y in 0..h {
        for x in 0..w {
            let x0 = x.saturating_sub(r);
            let x1 = (x + r).min(w - 1);
            let cnt = (x1 - x0 + 1) as u32;
            let mut sum = [0u32; 4];
            for sx in x0..=x1 {
                let i = (y * w + sx) * 4;
                for c in 0..4 {
                    sum[c] += tex.rgba[i + c] as u32;
                }
            }
            let d = (y * w + x) * 4;
            for c in 0..4 {
                tmp[d + c] = (sum[c] / cnt) as u8;
            }
        }
    }
    for y in 0..h {
        let y0 = y.saturating_sub(r);
        let y1 = (y + r).min(h - 1);
        let cnt = (y1 - y0 + 1) as u32;
        for x in 0..w {
            let mut sum = [0u32; 4];
            for sy in y0..=y1 {
                let i = (sy * w + x) * 4;
                for c in 0..4 {
                    sum[c] += tmp[i + c] as u32;
                }
            }
            let d = (y * w + x) * 4;
            for c in 0..4 {
                tex.rgba[d + c] = (sum[c] / cnt) as u8;
            }
        }
    }
}

/// Fast high-quality box downsampler to cap huge textures (e.g. 7600x5224 = 158MB!)
/// to `max_edge` pixels so GPU upload & memory stay ultra lean and fast.
fn downsample_if_huge(tex: &mut DecodedTex, max_edge: u32) {
    if !tex.frames.is_empty() || max_edge < 256 {
        return;
    }
    while tex.width.max(tex.height) > max_edge && tex.width >= 2 && tex.height >= 2 {
        let nw = (tex.width / 2).max(1);
        let nh = (tex.height / 2).max(1);
        let sw = tex.width as usize;
        let mut out = vec![0u8; (nw as usize) * (nh as usize) * 4];
        for y in 0..nh as usize {
            let sy = y * 2;
            let sy1 = (sy + 1).min(tex.height as usize - 1);
            for x in 0..nw as usize {
                let sx = x * 2;
                let sx1 = (sx + 1).min(sw - 1);
                let i00 = (sy * sw + sx) * 4;
                let i10 = (sy * sw + sx1) * 4;
                let i01 = (sy1 * sw + sx) * 4;
                let i11 = (sy1 * sw + sx1) * 4;
                let dst = (y * nw as usize + x) * 4;
                for c in 0..4 {
                    let sum = tex.rgba[i00 + c] as u16
                        + tex.rgba[i10 + c] as u16
                        + tex.rgba[i01 + c] as u16
                        + tex.rgba[i11 + c] as u16;
                    out[dst + c] = ((sum + 2) >> 2) as u8;
                }
            }
        }
        tex.width = nw;
        tex.height = nh;
        tex.rgba = out;
    }
}

pub(crate) fn resolve_tex_bytes(src: &AssetSource, raw_name: &str) -> Option<Vec<u8>> {
    let clean = raw_name.trim().trim_start_matches(['/', '\\']).replace('\\', "/");
    if clean.is_empty() {
        return None;
    }
    let with_tex = if clean.to_ascii_lowercase().ends_with(".tex") {
        clean.clone()
    } else {
        format!("{clean}.tex")
    };
    let candidates = if with_tex.to_ascii_lowercase().starts_with("materials/") {
        vec![with_tex]
    } else {
        vec![format!("materials/{with_tex}"), with_tex]
    };
    for c in candidates {
        if let Some(b) = src.read_bytes(&c) {
            return Some(b);
        }
    }
    None
}

unsafe fn load_mask(src: &AssetSource, raw_name: &str) -> Option<DecodedTex> {
    let bytes = resolve_tex_bytes(src, raw_name)?;
    let mut t = tex::decode_tex(&bytes).ok()?;
    downsample_if_huge(&mut t, 1280);
    Some(t)
}

type Mat3 = [[f32; 3]; 3];

fn mat3_mul_pt(m: &Mat3, x: f32, y: f32) -> Option<[f32; 2]> {
    let ox = m[0][0] * x + m[0][1] * y + m[0][2];
    let oy = m[1][0] * x + m[1][1] * y + m[1][2];
    let ow = m[2][0] * x + m[2][1] * y + m[2][2];
    if ow.abs() < 1e-6 || !ow.is_finite() {
        return None;
    }
    Some([ox / ow, oy / ow])
}

/// Matches Wallpaper Engine `common_perspective.h::squareToQuad` (p0=TL, p1=TR, p2=BR, p3=BL).
fn square_to_quad(p0: [f32; 2], p1: [f32; 2], p2: [f32; 2], p3: [f32; 2]) -> Mat3 {
    let (dx0, dy0) = (p0[0], p0[1]);
    let (dx1, dy1) = (p1[0], p1[1]);
    let (dx2, dy2) = (p3[0], p3[1]);
    let (dx3, dy3) = (p2[0], p2[1]);

    let diffx1 = dx1 - dx3;
    let diffy1 = dy1 - dy3;
    let diffx2 = dx2 - dx3;
    let diffy2 = dy2 - dy3;
    let det = diffx1 * diffy2 - diffx2 * diffy1;
    let sumx = dx0 - dx1 + dx3 - dx2;
    let sumy = dy0 - dy1 + dy3 - dy2;
    if det.abs() < 1e-8 || (sumx.abs() < 1e-8 && sumy.abs() < 1e-8) {
        [
            [dx1 - dx0, dx3 - dx1, dx0],
            [dy1 - dy0, dy3 - dy1, dy0],
            [0.0, 0.0, 1.0],
        ]
    } else {
        let ovdet = 1.0 / det;
        let g = (sumx * diffy2 - diffx2 * sumy) * ovdet;
        let h = (diffx1 * sumy - sumx * diffy1) * ovdet;
        [
            [dx1 - dx0 + g * dx1, dx2 - dx0 + h * dx2, dx0],
            [dy1 - dy0 + g * dy1, dy2 - dy0 + h * dy2, dy0],
            [g, h, 1.0],
        ]
    }
}

fn extract_perspective(obj: &Value) -> Option<[ [f32; 2]; 4 ]> {
    let list = obj["effects"].as_array()?;
    for fx in list {
        if !val_bool(&fx["visible"], true) {
            continue;
        }
        let file = fx["file"].as_str().unwrap_or("").to_ascii_lowercase();
        if !file.contains("perspective") {
            continue;
        }
        let c = fx["passes"]
            .as_array()
            .and_then(|a| a.first())
            .map(|p| &p["constantshadervalues"])
            .unwrap_or(&Value::Null);
        let p0 = parse_vec2(&c["point0"], [0.0, 0.0]);
        let p1 = parse_vec2(&c["point1"], [1.0, 0.0]);
        let p2 = parse_vec2(&c["point2"], [1.0, 1.0]);
        let p3 = parse_vec2(&c["point3"], [0.0, 1.0]);
        return Some([p0, p1, p2, p3]);
    }
    None
}

fn make_solid_tex(w: u32, h: u32) -> DecodedTex {
    let w = w.clamp(1, 4);
    let h = h.clamp(1, 4);
    DecodedTex {
        width: w,
        height: h,
        rgba: vec![255u8; (w * h * 4) as usize],
        gif_width: 0,
        gif_height: 0,
        frames: Vec::new(),
    }
}

/// Apply static `effects/blend` and `effects/tint` passes in order directly onto a layer's RGBA texture.
/// This preserves day/night blend images (e.g. Bunk) and solid/layer tinting (e.g. Lofi Cafe, Retro Room)
/// with zero runtime GPU overhead.
unsafe fn apply_static_color_effects(src: &AssetSource, obj: &Value, tex: &mut DecodedTex, max_tex_edge: u32) {
    if !tex.frames.is_empty() {
        return;
    }
    let Some(list) = obj["effects"].as_array() else {
        return;
    };
    let has_static_fx = list.iter().any(|fx| {
        if !val_bool(&fx["visible"], true) {
            return false;
        }
        let f = fx["file"].as_str().unwrap_or("").to_ascii_lowercase();
        (f.contains("effects/tint/") || f.ends_with("/tint/effect.json"))
            || (f.contains("effects/blend/") || f.ends_with("/blend/effect.json"))
            || f.contains("effects/blur")
    });
    if !has_static_fx {
        return;
    }

    for fx in list {
        if !val_bool(&fx["visible"], true) {
            continue;
        }
        let file = fx["file"].as_str().unwrap_or("").to_ascii_lowercase();
        let Some(pass0) = fx["passes"].as_array().and_then(|a| a.first()) else {
            continue;
        };
        let c = &pass0["constantshadervalues"];
        let combos = &pass0["combos"];
        let texs = pass0["textures"].as_array();

        if file.contains("effects/blend/") || file.ends_with("/blend/effect.json") {
            // Skip dynamic system media thumbnail blend effects (driven by mediaThumbnailChanged scripts).
            let is_sys_media = pass0["usertextures"].as_array().is_some_and(|arr| {
                arr.iter().any(|u| {
                    u.is_object()
                        && u["name"]
                            .as_str()
                            .is_some_and(|s| s.starts_with("$media"))
                })
            });
            if is_sys_media {
                continue;
            }
            let multiply = if let Some(sc) = c["multiply"].as_object().and_then(|o| o.get("script")).and_then(|v| v.as_str()) {
                let Some(ev) = eval_time_of_day_script(sc) else {
                    continue;
                };
                ev
            } else {
                val_f32(&c["multiply"], 1.0)
            }
            .clamp(0.0, 1.0);
            if multiply <= 0.002 {
                continue;
            }
            let Some(blend_name) = texs.and_then(|a| a.get(1)).and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(raw) = resolve_tex_bytes(src, blend_name) else {
                continue;
            };
            let Ok(mut btex) = tex::decode_tex(&raw) else {
                continue;
            };
            downsample_if_huge(&mut btex, max_tex_edge);

            // If the base texture is a tiny solid placeholder, promote it to the blend texture's size first!
            if tex.width <= 4 && tex.height <= 4 && (btex.width > 4 || btex.height > 4) {
                let fill = [tex.rgba[0], tex.rgba[1], tex.rgba[2], tex.rgba[3]];
                let mut expanded = vec![0u8; (btex.width as usize) * (btex.height as usize) * 4];
                for px in expanded.chunks_exact_mut(4) {
                    px.copy_from_slice(&fill);
                }
                tex.width = btex.width;
                tex.height = btex.height;
                tex.rgba = expanded;
            }

            let alpha_mul = val_f32(&c["alpha"], 1.0).clamp(0.0, 1.0);
            let blend_mode = val_i32(&combos["BLENDMODE"], 2);
            let write_alpha = val_i32(&combos["WRITEALPHA"], 0) != 0;
            let mask = texs
                .and_then(|a| a.get(7))
                .and_then(|v| v.as_str())
                .and_then(|s| load_mask(src, s));

            let (w, h) = (tex.width as usize, tex.height as usize);
            for y in 0..h {
                let v = (y as f32 + 0.5) / h as f32;
                for x in 0..w {
                    let u = (x as f32 + 0.5) / w as f32;
                    let (br, bg, bb, ba) = sample_bilinear(&btex, u, v);
                    let m = mask
                        .as_ref()
                        .map_or(1.0, |mt| sample_bilinear(mt, u, v).0);
                    let op = (multiply * ba * m).clamp(0.0, 1.0);
                    let idx = (y * w + x) * 4;
                    let a_rgb = [
                        tex.rgba[idx] as f32 / 255.0,
                        tex.rgba[idx + 1] as f32 / 255.0,
                        tex.rgba[idx + 2] as f32 / 255.0,
                    ];
                    let out_rgb = apply_we_blend(blend_mode, a_rgb, [br, bg, bb], op);
                    tex.rgba[idx] = (out_rgb[0].clamp(0.0, 1.0) * 255.0).round() as u8;
                    tex.rgba[idx + 1] = (out_rgb[1].clamp(0.0, 1.0) * 255.0).round() as u8;
                    tex.rgba[idx + 2] = (out_rgb[2].clamp(0.0, 1.0) * 255.0).round() as u8;
                    if write_alpha {
                        let oa = (tex.rgba[idx + 3] as f32 / 255.0)
                            + (ba * alpha_mul - tex.rgba[idx + 3] as f32 / 255.0) * (multiply * m);
                        tex.rgba[idx + 3] = (oa.clamp(0.0, 1.0) * 255.0).round() as u8;
                    }
                }
            }
        } else if file.contains("effects/tint/") || file.ends_with("/tint/effect.json") {
            let alpha = if let Some(sc) = c["alpha"].as_object().and_then(|o| o.get("script")).and_then(|v| v.as_str()) {
                let Some(ev) = eval_time_of_day_script(sc) else {
                    continue;
                };
                ev
            } else {
                val_f32(&c["alpha"], 1.0)
            }
            .clamp(0.0, 1.0);
            if alpha <= 0.002 {
                continue;
            }
            let tint_col = parse_vec3(&c["color"], [1.0, 0.0, 0.0]);
            let blend_mode = val_i32(&combos["BLENDMODE"], 30);
            let mask = texs
                .and_then(|a| a.get(1))
                .and_then(|v| v.as_str())
                .and_then(|s| load_mask(src, s));

            let (w, h) = (tex.width as usize, tex.height as usize);
            for y in 0..h {
                let v = (y as f32 + 0.5) / h as f32;
                for x in 0..w {
                    let u = (x as f32 + 0.5) / w as f32;
                    let m = mask
                        .as_ref()
                        .map_or(1.0, |mt| sample_bilinear(mt, u, v).0);
                    let op = (alpha * m).clamp(0.0, 1.0);
                    let idx = (y * w + x) * 4;
                    let a_rgb = [
                        tex.rgba[idx] as f32 / 255.0,
                        tex.rgba[idx + 1] as f32 / 255.0,
                        tex.rgba[idx + 2] as f32 / 255.0,
                    ];
                    let out_rgb = apply_we_blend(blend_mode, a_rgb, tint_col, op);
                    tex.rgba[idx] = (out_rgb[0].clamp(0.0, 1.0) * 255.0).round() as u8;
                    tex.rgba[idx + 1] = (out_rgb[1].clamp(0.0, 1.0) * 255.0).round() as u8;
                    tex.rgba[idx + 2] = (out_rgb[2].clamp(0.0, 1.0) * 255.0).round() as u8;
                    if blend_mode == 0 {
                        tex.rgba[idx + 3] = 255;
                    }
                }
            }
        } else if file.contains("effects/blur") && tex.width <= 1024 && tex.height <= 1024 {
            let sc = parse_vec2(&c["scale"], [1.0, 1.0]);
            let rad = ((sc[0].max(sc[1]) * 1.5).round() as usize).clamp(1, 5);
            fast_box_blur_rgba(tex, rad);
        }
    }
}

fn apply_we_blend(mode: i32, a: [f32; 3], b: [f32; 3], op: f32) -> [f32; 3] {
    let mix = |x: f32, y: f32| x + (y - x) * op;
    match mode {
        0 => [mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2])], // Normal
        1 => [mix(a[0], a[0].min(b[0])), mix(a[1], a[1].min(b[1])), mix(a[2], a[2].min(b[2]))], // Darken
        2 => [mix(a[0], a[0] * b[0]), mix(a[1], a[1] * b[1]), mix(a[2], a[2] * b[2])], // Multiply
        6 => [mix(a[0], a[0].max(b[0])), mix(a[1], a[1].max(b[1])), mix(a[2], a[2].max(b[2]))], // Lighten
        7 => [
            mix(a[0], 1.0 - (1.0 - a[0]) * (1.0 - b[0])),
            mix(a[1], 1.0 - (1.0 - a[1]) * (1.0 - b[1])),
            mix(a[2], 1.0 - (1.0 - a[2]) * (1.0 - b[2])),
        ], // Screen
        9 => [
            mix(a[0], (a[0] + b[0]).min(1.0)),
            mix(a[1], (a[1] + b[1]).min(1.0)),
            mix(a[2], (a[2] + b[2]).min(1.0)),
        ], // Add
        11 => {
            let ov = |x: f32, y: f32| if x < 0.5 { 2.0 * x * y } else { 1.0 - 2.0 * (1.0 - x) * (1.0 - y) };
            [mix(a[0], ov(a[0], b[0])), mix(a[1], ov(a[1], b[1])), mix(a[2], ov(a[2], b[2]))]
        } // Overlay
        30 => {
            let peak = a[0].max(a[1]).max(a[2]);
            [mix(a[0], peak * b[0]), mix(a[1], peak * b[1]), mix(a[2], peak * b[2])]
        } // Tint
        31 => [
            (a[0] + b[0] * op).min(1.0),
            (a[1] + b[1] * op).min(1.0),
            (a[2] + b[2] * op).min(1.0),
        ], // Additive
        _ => [mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2])],
    }
}

unsafe fn parse_effects(src: &AssetSource, obj: &Value) -> Vec<EffectSpec> {
    let mut out = Vec::new();
    let Some(list) = obj["effects"].as_array() else {
        return out;
    };
    for fx in list {
        if !val_bool(&fx["visible"], true) {
            continue;
        }
        let file = fx["file"].as_str().unwrap_or("").to_ascii_lowercase();
        let pass0 = fx["passes"].as_array().and_then(|a| a.first());
        let constants = pass0.map(|p| &p["constantshadervalues"]);
        let combos = pass0.map(|p| &p["combos"]);
        let texs = pass0.and_then(|p| p["textures"].as_array());

        let find_mask = || -> Option<DecodedTex> {
            let arr = texs?;
            for item in arr.iter().skip(1) {
                if let Some(s) = item.as_str() {
                    if let Some(t) = load_mask(src, s) {
                        return Some(t);
                    }
                }
            }
            None
        };

        if file.contains("scroll") {
            let c = constants.unwrap_or(&Value::Null);
            let sx = val_f32(&c["speedx"], 0.05);
            let sy = val_f32(&c["speedy"], 0.0);
            let rep = parse_vec2(&c["repeat"], [1.0, 1.0]);
            if sx.abs() > 1e-4 || sy.abs() > 1e-4 {
                out.push(EffectSpec::Scroll {
                    speed_x: sx,
                    speed_y: sy,
                    repeat_x: rep[0].max(0.1),
                    repeat_y: rep[1].max(0.1),
                });
            }
        } else if file.contains("waterwave") {
            let c = constants.unwrap_or(&Value::Null);
            let speed = val_f32(&c["speed"], 5.0);
            let scale = val_f32(&c["scale"], 200.0);
            let strength = val_f32(&c["strength"], 0.1);
            let direction = val_f32(&c["direction"], 0.0);
            // Slot 1 is opacity mask (g_Texture1); slot 2 is time offset mask (g_Texture2), NOT opacity!
            let mask = texs
                .and_then(|arr| arr.get(1))
                .and_then(|v| v.as_str())
                .and_then(|s| load_mask(src, s));
            let time_offset = texs
                .and_then(|arr| arr.get(2))
                .and_then(|v| v.as_str())
                .and_then(|s| load_mask(src, s))
                .map(|t| {
                    // Sample center pixel for phase offset (matches uniform timeoffset maps like Angled Waves).
                    let cx = (t.width / 2) as usize;
                    let cy = (t.height / 2) as usize;
                    let idx = (cy * t.width as usize + cx) * 4;
                    let r = *t.rgba.get(idx).unwrap_or(&0) as f32 / 255.0;
                    r * std::f32::consts::TAU
                })
                .unwrap_or(0.0);
            out.push(EffectSpec::WaterWaves {
                speed: speed.clamp(0.01, 25.0),
                scale: scale.clamp(0.005, 250.0),
                strength: strength.clamp(0.005, 1.0),
                direction,
                mask,
                time_offset,
            });
        } else if file.contains("waterripple") {
            let c = constants.unwrap_or(&Value::Null);
            let anim_speed = val_f32(&c["animationspeed"], 0.15).clamp(0.01, 2.0);
            let scale = val_f32(&c["scale"], 1.0).clamp(0.1, 10.0);
            let rip_str = val_f32(&c["ripplestrength"], 0.1).clamp(0.005, 0.5);
            let direction = val_f32(&c["scrolldirection"], 0.0);
            // Slot 1 is opacity mask (g_Texture1); slot 2 is waterripplenormal (must NOT be treated as mask).
            let mask = texs
                .and_then(|arr| arr.get(1))
                .and_then(|v| v.as_str())
                .and_then(|s| load_mask(src, s));
            out.push(EffectSpec::WaterWaves {
                speed: (anim_speed * 10.0).clamp(0.2, 12.0),
                scale: (scale * 18.0).clamp(4.0, 120.0),
                strength: (rip_str * 0.55).clamp(0.005, 0.18),
                direction,
                mask,
                time_offset: 0.0,
            });
        } else if file.contains("waterflow") {
            let c = constants.unwrap_or(&Value::Null);
            let speed = val_f32(&c["speed"], 0.1).clamp(0.005, 5.0);
            let strength = val_f32(&c["strength"], 0.5).clamp(0.01, 2.0);
            let phase_scale = val_f32(&c["phasescale"], 2.0).clamp(0.05, 10.0);
            if let Some(flow_mask) = texs
                .and_then(|arr| arr.get(1))
                .and_then(|v| v.as_str())
                .and_then(|s| resolve_tex_bytes(src, s))
                .and_then(|raw| tex::decode_tex_flow_mask(&raw).ok())
                .map(|mut m| {
                    downsample_if_huge(&mut m, 1024);
                    m
                })
            {
                out.push(EffectSpec::WaterFlow {
                    speed,
                    strength,
                    phase_scale,
                    flow_mask,
                });
            }
        } else if file.contains("foliagesway") || file.contains("shake") {
            let c = constants.unwrap_or(&Value::Null);
            let cmb = combos.unwrap_or(&Value::Null);
            if val_i32(&cmb["AUDIOPROCESSING"], 0) != 0 {
                continue;
            }
            let speed = val_f32(&c["speeduv"], val_f32(&c["speed"], 2.0));
            let strength = val_f32(&c["strength"], 0.15);
            let scale = val_f32(&c["scale"], 0.08);
            let phase = val_f32(&c["phase"], 0.0);
            let mask = texs
                .and_then(|arr| arr.get(1))
                .and_then(|v| v.as_str())
                .and_then(|s| load_mask(src, s));
            out.push(EffectSpec::Sway {
                speed: speed.clamp(0.1, 10.0),
                strength: strength.clamp(0.01, 0.6),
                scale: scale.clamp(0.01, 1.0),
                phase,
                mask,
            });
        } else if file.contains("spin") {
            let c = constants.unwrap_or(&Value::Null);
            let speed = val_f32(&c["speed"], 0.5);
            let center = parse_vec2(&c["center"], [0.5, 0.5]);
            let has_size = c.get("size").is_some();
            // Built-in effects/spin/effect.json spins a masked ellipse (default size=0.1);
            // workshop v1 spin shaders omit `size` and spin the entire layer UV around `center`.
            let size = if !has_size && file.contains("workshop/") {
                10.0
            } else {
                val_f32(&c["size"], 0.1).clamp(0.0, 2.0)
            };
            let feather = val_f32(&c["feather"], 0.002).clamp(0.0, 0.5);
            let ratio = val_f32(&c["ratio"], 1.0).clamp(0.05, 10.0);
            let angle = val_f32(&c["angle"], 0.0);
            let phase = val_f32(&c["phase"], 0.0);
            out.push(EffectSpec::Spin {
                speed,
                center,
                size,
                feather,
                ratio,
                angle,
                phase,
            });
        } else if file.contains("pulse") {
            let c = constants.unwrap_or(&Value::Null);
            let cmb = combos.unwrap_or(&Value::Null);
            let audio_proc = val_i32(&cmb["AUDIOPROCESSING"], 0) != 0;
            let audio_range = if audio_proc {
                let fmin = val_f32(&c["frequencymin"], 0.0).clamp(0.0, 63.0);
                let fmax = val_f32(&c["frequencymax"], 8.0).clamp(fmin, 63.0);
                Some([fmin, fmax])
            } else {
                None
            };
            let speed = val_f32(&c["speed"], 3.0).clamp(0.0, 20.0);
            let phase = val_f32(&c["phase"], 0.0);
            let amount = if audio_proc {
                val_f32(&c["audioamount"], val_f32(&c["amount"], 1.0)).clamp(0.0, 2.5)
            } else {
                val_f32(&c["amount"], 1.0).clamp(0.0, 2.0)
            };
            let bounds = if audio_proc {
                parse_vec2(&c["audiobounds"], [0.0, 1.0])
            } else {
                parse_vec2(&c["bounds"], [0.0, 1.0])
            };
            let power = val_f32(&c["power"], 1.0).clamp(0.05, 8.0);
            let tint_low = parse_vec3(&c["tintlow"], [1.0, 1.0, 1.0]);
            let tint_high = parse_vec3(&c["tinthigh"], [1.0, 1.0, 1.0]);
            let blend_mode = val_i32(&cmb["BLENDMODE"], 9);
            let pulse_alpha = val_i32(&cmb["PULSEALPHA"], 0) != 0;
            let pulse_color = val_i32(&cmb["PULSECOLOR"], 1) != 0;
            // In WE pulse.frag: slot 1 is noise, slot 2 is opacity mask!
            let mask = texs
                .and_then(|arr| arr.get(2))
                .and_then(|v| v.as_str())
                .and_then(|s| load_mask(src, s));
            if pulse_alpha || pulse_color {
                out.push(EffectSpec::Pulse {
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
                });
            }
        } else if file.contains("godrays") || file.contains("shine") {
            let c = constants.unwrap_or(&Value::Null);
            let intensity = val_f32(&c["intensity"], 0.14).clamp(0.02, 0.35);
            let threshold = val_f32(&c["raythreshold"], 0.80).clamp(0.3, 0.98);
            let mask = texs
                .and_then(|arr| arr.get(1))
                .and_then(|v| v.as_str())
                .and_then(|s| load_mask(src, s));
            out.push(EffectSpec::GodRays {
                intensity,
                threshold,
                mask,
            });
        } else if file.contains("colorkey") {
            let c = constants.unwrap_or(&Value::Null);
            let color = parse_vec3(&c["color"], parse_vec3(&c["key"], [1.0, 1.0, 1.0]));
            let tolerance = val_f32(&c["tolerance"], 0.1).clamp(0.0, 3.0);
            let fuzz = val_f32(&c["fuzziness"], val_f32(&c["fuzz"], 0.0)).clamp(0.0, 3.0);
            let key_alpha = val_f32(&c["alpha"], 0.0).clamp(0.0, 1.0);
            out.push(EffectSpec::ColorKey {
                color,
                tolerance,
                fuzz,
                key_alpha,
            });
        } else if file.contains("opacity") {
            let c = constants.unwrap_or(&Value::Null);
            let alpha = val_f32(&c["alpha"], 1.0).clamp(0.0, 1.0);
            let mask = texs
                .and_then(|arr| arr.get(1))
                .and_then(|v| v.as_str())
                .and_then(|s| load_mask(src, s))
                .or_else(find_mask);
            if let Some(mask) = mask {
                out.push(EffectSpec::OpacityMask { mask, alpha });
            }
        } else if file.contains("xray") {
            let c = constants.unwrap_or(&Value::Null);
            let radius = val_f32(&c["size"], val_f32(&c["radius"], 0.18)).clamp(0.05, 0.6);
            let feather = val_f32(&c["feather"], 0.05).clamp(0.01, 0.3);
            // X-Ray reveal image lives strictly in slot 1 (g_Texture1); slot 2/3 are halo/mask textures.
            let reveal_tex = texs
                .and_then(|arr| arr.get(1))
                .and_then(|v| v.as_str())
                .and_then(|s| load_mask(src, s));
            if reveal_tex.is_some() {
                out.push(EffectSpec::XRay {
                    radius,
                    feather,
                    reveal_tex,
                });
            }
        }
    }
    out
}

pub(crate) type Mat2D = [f32; 6]; // [a, b, tx, c, d, ty]: x' = a*x + b*y + tx, y' = c*x + d*y + ty

const MAT_IDENTITY: Mat2D = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];

fn mat_from_trs(origin: [f32; 2], scale: [f32; 2], angle_z: f32) -> Mat2D {
    let (s, c) = angle_z.sin_cos();
    [
        c * scale[0],
        -s * scale[1],
        origin[0],
        s * scale[0],
        c * scale[1],
        origin[1],
    ]
}

fn mat_mul(p: Mat2D, c: Mat2D) -> Mat2D {
    [
        p[0] * c[0] + p[1] * c[3],
        p[0] * c[1] + p[1] * c[4],
        p[0] * c[2] + p[1] * c[5] + p[2],
        p[3] * c[0] + p[4] * c[3],
        p[3] * c[1] + p[4] * c[4],
        p[3] * c[2] + p[4] * c[5] + p[5],
    ]
}

pub(crate) fn mat_point(m: Mat2D, p: [f32; 2]) -> [f32; 2] {
    [m[0] * p[0] + m[1] * p[1] + m[2], m[3] * p[0] + m[4] * p[1] + m[5]]
}

pub(crate) fn mat_vec(m: Mat2D, v: [f32; 2]) -> [f32; 2] {
    [m[0] * v[0] + m[1] * v[1], m[3] * v[0] + m[4] * v[1]]
}

#[derive(Clone, Debug)]
struct ObjTransform {
    local: Mat2D,
    parent: Option<i64>,
    visible: bool,
    compose_persp: Option<([f32; 2], Mat3)>, // (compose_size, squareToQuad(p0..p3))
}

fn find_compose_warp(
    id: i64,
    map: &HashMap<i64, ObjTransform>,
    attachments: &HashMap<i64, Mat2D>,
) -> Option<(Mat2D, Mat2D, [f32; 2], Mat3)> {
    // Walk ancestors to see if any ancestor is a composelayer with a perspective effect.
    // Returns (child_to_compose_local, compose_world, compose_size, H).
    let mut chain = Vec::new();
    let mut cur = id;
    for _ in 0..16 {
        let t = map.get(&cur)?;
        chain.push(cur);
        let Some(pid) = t.parent else {
            return None;
        };
        if pid == cur || !map.contains_key(&pid) {
            return None;
        }
        if let Some((csize, h)) = map.get(&pid).and_then(|pt| pt.compose_persp) {
            let (_, comp_world) = resolve_world_transform(pid, map, attachments, 0);
            // Compose child_to_compose_local from pid down to id.
            let mut rel = MAT_IDENTITY;
            for &cid in chain.iter().rev() {
                if let Some(&att) = attachments.get(&cid) {
                    rel = mat_mul(rel, att);
                }
                rel = mat_mul(rel, map[&cid].local);
            }
            return Some((rel, comp_world, csize, h));
        }
        cur = pid;
    }
    None
}

fn resolve_world_transform(
    id: i64,
    map: &HashMap<i64, ObjTransform>,
    attachments: &HashMap<i64, Mat2D>,
    depth: u32,
) -> (bool, Mat2D) {
    let Some(t) = map.get(&id) else {
        return (true, MAT_IDENTITY);
    };
    if !t.visible {
        return (false, t.local);
    }
    if depth > 16 {
        return (true, t.local);
    }
    if let Some(pid) = t.parent {
        if pid != id && map.contains_key(&pid) {
            let (pvis, mut pmat) = resolve_world_transform(pid, map, attachments, depth + 1);
            if !pvis {
                return (false, pmat);
            }
            if let Some(&att) = attachments.get(&id) {
                pmat = mat_mul(pmat, att);
            }
            return (true, mat_mul(pmat, t.local));
        }
    }
    (true, t.local)
}

/// Convert an anchor alignment into the geometric center offset in the object's local +Y-up space.
fn local_alignment_offset(size: [f32; 2], alignment: &str) -> [f32; 2] {
    let a = alignment.to_ascii_lowercase();
    if a.is_empty() || a == "center" {
        return [0.0, 0.0];
    }
    let dx = if a.contains("left") {
        size[0] * 0.5
    } else if a.contains("right") {
        -size[0] * 0.5
    } else {
        0.0
    };
    let dy = if a.contains("bottom") {
        size[1] * 0.5
    } else if a.contains("top") {
        -size[1] * 0.5
    } else {
        0.0
    };
    [dx, dy]
}

/// Load and decode a Wallpaper Engine 2D Scene project (`scene.pkg` or unpacked folder).
/// Caps oversized textures to `max_tex_edge` to keep RAM & CPU ultra low while maintaining razor-sharp HD output.
pub unsafe fn load_scene(
    project_dir: &Path,
    scene_file: &str,
    shared_assets: Option<PathBuf>,
    max_layers: usize,
    max_tex_edge: u32,
) -> Result<LoadedScene, String> {
    let src = AssetSource::open(project_dir, shared_assets)?;
    let scene_json_text = src
        .read_text(scene_file)
        .or_else(|| src.read_text("scene.json"))
        .ok_or_else(|| format!("找不到场景定义文件 {scene_file}"))?;
    let root: Value =
        serde_json::from_str(&scene_json_text).map_err(|e| format!("解析 scene.json 失败: {e}"))?;

    let general = &root["general"];
    let ortho = &general["orthogonalprojection"];
    let has_ortho = ortho.is_object()
        && val_f32(&ortho["width"], 0.0) >= 64.0
        && val_f32(&ortho["height"], 0.0) >= 64.0;
    let objects = root["objects"].as_array().cloned().unwrap_or_default();
    let has_2d_images = objects
        .iter()
        .any(|o| o["image"].as_str().is_some_and(|s| !s.is_empty()));

    // Refuse to stretch 3D weapon/mesh UV maps as a fake wallpaper on pure-3D `.mdl` scenes!
    if !has_ortho && !has_2d_images {
        return Err("此项目为纯 3D 模型场景（不含 2D 正交图层），请点击「设为静态」或选择 2D 场景/视频壁纸".into());
    }

    let proj_width = val_f32(&ortho["width"], 1920.0).max(64.0);
    let proj_height = val_f32(&ortho["height"], 1080.0).max(64.0);
    let clear_color = parse_vec3(&general["clearcolor"], [0.05, 0.05, 0.07]);
    let parallax_enabled = val_bool(&general["cameraparallax"], false);
    let parallax_amount = val_f32(&general["cameraparallaxamount"], 0.5).clamp(0.0, 2.0);
    let parallax_mouse = val_f32(&general["cameraparallaxmouseinfluence"], 0.5).clamp(0.0, 1.0);

    let mut transforms = HashMap::new();
    let mut obj_images: HashMap<i64, String> = HashMap::new();
    let mut needed_attachments: Vec<(i64, i64, String)> = Vec::new();
    for (idx, obj) in objects.iter().enumerate() {
        let id = obj["id"].as_i64().unwrap_or(-(idx as i64) - 1);
        let parent = obj["parent"].as_i64();
        let default_origin = if parent.is_some() {
            [0.0, 0.0, 0.0]
        } else {
            [proj_width * 0.5, proj_height * 0.5, 0.0]
        };
        let origin3 = parse_vec3(&obj["origin"], default_origin);
        let scale3 = parse_vec3(&obj["scale"], [1.0, 1.0, 1.0]);
        let angles3 = parse_vec3(&obj["angles"], [0.0, 0.0, 0.0]);
        let visible = val_bool(&obj["visible"], true);
        let img_low = obj["image"]
            .as_str()
            .unwrap_or("")
            .to_ascii_lowercase();
        let compose_persp = if img_low.contains("composelayer") {
            extract_perspective(obj).map(|pts| {
                let sz = parse_vec2(&obj["size"], [proj_width, proj_height]);
                (sz, square_to_quad(pts[0], pts[1], pts[2], pts[3]))
            })
        } else {
            None
        };
        if let Some(img) = obj["image"].as_str().filter(|s| !s.is_empty()) {
            obj_images.insert(id, img.to_string());
        }
        if let (Some(pid), Some(att)) = (parent, obj["attachment"].as_str().filter(|s| !s.is_empty())) {
            needed_attachments.push((id, pid, att.to_string()));
        }
        transforms.insert(
            id,
            ObjTransform {
                local: mat_from_trs([origin3[0], origin3[1]], [scale3[0], scale3[1]], angles3[2]),
                parent,
                visible,
                compose_persp,
            },
        );
    }

    let mut attachments: HashMap<i64, Mat2D> = HashMap::new();
    if !needed_attachments.is_empty() {
        let mut mdl_cache: HashMap<String, Option<Vec<u8>>> = HashMap::new();
        for (child_id, parent_id, att_name) in needed_attachments {
            let Some(model_ref) = obj_images.get(&parent_id) else {
                continue;
            };
            let mdl_bytes = mdl_cache.entry(model_ref.clone()).or_insert_with(|| {
                let mj: Value = src.read_text(model_ref).and_then(|s| serde_json::from_str(&s).ok())?;
                let puppet_path = mj["puppet"].as_str()?;
                src.read_bytes(puppet_path)
            });
            if let Some(bytes) = mdl_bytes.as_deref() {
                if let Some(m) = puppet::attachment_transform(bytes, &att_name) {
                    attachments.insert(child_id, m);
                }
            }
        }
    }

    let mut layers = Vec::new();
    let mut particles = Vec::new();
    let mut texts = Vec::new();
    let mut visualizers = Vec::new();
    let mut vignettes = Vec::new();
    let mut sounds = Vec::new();
    let mut effect_count = 0usize;
    let mut animated_layers = 0usize;
    let mut has_xray = false;
    let mut uses_audio_spectrum = false;
    // Keep source dimensions independent of preview/desktop texture limits.
    let mut tex_cache: HashMap<String, (DecodedTex, f32, f32)> = HashMap::new();
    let mut particle_tex_cache: HashMap<String, DecodedTex> = HashMap::new();

    for (idx, obj) in objects.iter().enumerate() {
        let id = obj["id"].as_i64().unwrap_or(-(idx as i64) - 1);
        let (vis, world) = resolve_world_transform(id, &transforms, &attachments, 0);
        if !vis {
            continue;
        }

        if let Some(snd_arr) = obj["sound"].as_array() {
            let vol = val_f32(&obj["volume"], 1.0).clamp(0.0, 1.0);
            for s in snd_arr {
                if let Some(path) = s.as_str() {
                    if !path.is_empty() && !sounds.iter().any(|x: &SceneSound| x.entry_path == path) {
                        sounds.push(SceneSound {
                            entry_path: path.to_string(),
                            volume: vol,
                        });
                    }
                }
            }
        }

        // 1) Particle system object
        if obj["particle"].as_str().is_some_and(|s| !s.is_empty()) {
            if particles.len() < 32 {
                if let Some(ps) = particle::load_particle_object(
                    &src,
                    obj,
                    world,
                    idx,
                    &mut particle_tex_cache,
                ) {
                    particles.push(ps);
                }
            }
            continue;
        }

        // 2) Text object (Clock / Date / Weekday / static label)
        if obj.get("text").is_some_and(|v| !v.is_null()) {
            if let Some(mut txt) = text::parse_text_object(&src, obj, world, idx) {
                if let Some((rel, comp_world, comp_size, hmat)) =
                    find_compose_warp(id, &transforms, &attachments)
                {
                    let est_w = (txt.point_size * 3.2 * 6.0).max(64.0);
                    let est_h = (txt.point_size * 3.2 * 1.35).max(32.0);
                    let lc = [
                        [-est_w * 0.5, est_h * 0.5],
                        [est_w * 0.5, est_h * 0.5],
                        [est_w * 0.5, -est_h * 0.5],
                        [-est_w * 0.5, -est_h * 0.5],
                    ];
                    let mut q = [[0.0f32; 2]; 4];
                    let mut ok = true;
                    for (ci, pt) in lc.iter().enumerate() {
                        let cp = mat_point(rel, *pt);
                        let u = 0.5 + cp[0] / comp_size[0].max(1.0);
                        let v = 0.5 - cp[1] / comp_size[1].max(1.0);
                        if let Some(wuv) = mat3_mul_pt(&hmat, u, v) {
                            q[ci] = mat_point(
                                comp_world,
                                [(wuv[0] - 0.5) * comp_size[0], (0.5 - wuv[1]) * comp_size[1]],
                            );
                        } else {
                            ok = false;
                            break;
                        }
                    }
                    if ok {
                        txt.corners_world = Some(q);
                    }
                }
                texts.push(txt);
            }
            continue;
        }

        if layers.len() >= max_layers {
            continue;
        }

        let Some(model_ref) = obj["image"].as_str() else {
            continue;
        };
        if model_ref.is_empty() {
            continue;
        }
        let low_ref = model_ref.to_ascii_lowercase();
        if low_ref.contains("fullscreenlayer") {
            if let Some(fxs) = obj["effects"].as_array() {
                for fx in fxs {
                    if !val_bool(&fx["visible"], true) {
                        continue;
                    }
                    let f = fx["file"].as_str().unwrap_or("").to_ascii_lowercase();
                    let c = fx["passes"]
                        .as_array()
                        .and_then(|a| a.first())
                        .map(|p| &p["constantshadervalues"])
                        .unwrap_or(&Value::Null);
                    if f.contains("vignette") {
                        let alpha = val_f32(&c["Cutout Alpha"], val_f32(&c["alpha"], 0.4)).clamp(0.0, 1.0);
                        if alpha > 0.01 {
                            vignettes.push(VignettePost {
                                draw_order: idx,
                                color: parse_vec3(&c["Cutout Color"], [0.0, 0.0, 0.0]),
                                alpha,
                                scale: val_f32(&c["Cutout Scale"], 3.0).clamp(0.2, 20.0),
                                offset: val_f32(&c["Cutout Offset"], 0.5),
                                edge0: val_f32(&c["Cutout Gradient Value 1 (Fade = 0.1)"], 0.2),
                                edge1: val_f32(&c["Cutout Gradient Value 2 (Fade = 0.9)"], 1.0),
                            });
                        }
                    }
                }
            }
            continue;
        }
        if low_ref.contains("composelayer") {
            if let Some(fxs) = obj["effects"].as_array() {
                let csize = parse_vec2(&obj["size"], [512.0, 512.0]);
                let alignment = obj["alignment"].as_str().unwrap_or("center");
                let align_local = local_alignment_offset(csize, alignment);
                let corig = mat_point(world, align_local);
                let chx = mat_vec(world, [csize[0] * 0.5, 0.0]);
                let chy = mat_vec(world, [0.0, csize[1] * 0.5]);
                for fx in fxs {
                    if !val_bool(&fx["visible"], true) {
                        continue;
                    }
                    let f = fx["file"].as_str().unwrap_or("").to_ascii_lowercase();
                    let pass0 = fx["passes"].as_array().and_then(|a| a.first());
                    let c = pass0.map(|p| &p["constantshadervalues"]).unwrap_or(&Value::Null);
                    let cmb = pass0.map(|p| &p["combos"]).unwrap_or(&Value::Null);
                    if f.contains("audio_bars") {
                        let count = val_i32(&c["Bar Count"], 32).clamp(4, 64) as u32;
                        let spacing = val_f32(&c["Bar Spacing"], 0.15).clamp(0.0, 0.8);
                        let bounds = parse_vec2(
                            &c["Lower/Upper Bar Bounds"],
                            parse_vec2(&c["Bar Bounds"], [0.0, 0.25]),
                        );
                        let color = parse_vec3(&c["Bar Color"], [1.0, 1.0, 1.0]);
                        let alpha = val_f32(
                            &c["ui_editor_properties_opacity"],
                            val_f32(&c["Bar Opacity"], 1.0),
                        )
                        .clamp(0.05, 1.0);
                        let shape = val_i32(&cmb["SHAPE"], 0);
                        visualizers.push(AudioVisualizerLayer {
                            draw_order: idx,
                            origin: corig,
                            half_x: chx,
                            half_y: chy,
                            color,
                            alpha,
                            kind: AudioVisKind::Bars {
                                bar_count: count,
                                spacing,
                                bounds,
                                shape,
                            },
                        });
                        uses_audio_spectrum = true;
                    } else if f.contains("audio_ring") {
                        let color = parse_vec3(&c["color 1"], [0.0, 0.65, 1.0]);
                        let alpha = val_f32(&c["Opacity"], 0.4).clamp(0.05, 1.0);
                        let speed = val_f32(&c["speed"], 1.0);
                        visualizers.push(AudioVisualizerLayer {
                            draw_order: idx,
                            origin: corig,
                            half_x: chx,
                            half_y: chy,
                            color,
                            alpha,
                            kind: AudioVisKind::Ring {
                                radius: 0.36,
                                thickness: 0.04,
                                speed,
                            },
                        });
                        uses_audio_spectrum = true;
                    }
                }
            }
            continue;
        }
        if low_ref.contains("placeholder")
            || low_ref.contains("fullscreenlayer")
            || low_ref.contains("composelayer")
            || low_ref.contains("projectlayer")
        {
            continue;
        }

        let model_json: Option<Value> = src
            .read_text(model_ref)
            .and_then(|s| serde_json::from_str(&s).ok());
        let is_solid = low_ref.contains("solidlayer")
            || model_json
                .as_ref()
                .is_some_and(|m| m["solidlayer"].as_bool() == Some(true));
        let mat_ref = model_json
            .as_ref()
            .and_then(|m| m["material"].as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                if model_ref.starts_with("models/") {
                    model_ref.replacen("models/", "materials/", 1)
                } else {
                    model_ref.to_string()
                }
            });

        let mat_json: Option<Value> = src
            .read_text(&mat_ref)
            .and_then(|s| serde_json::from_str(&s).ok());

        let pass0 = mat_json
            .as_ref()
            .and_then(|m| m["passes"].as_array())
            .and_then(|a| a.first());
        let pass_shader = pass0
            .and_then(|p| p["shader"].as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let pass_texs: Vec<String> = pass0
            .and_then(|p| p["textures"].as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();

        // Multi-layer `flowimage` shader (e.g. defaultprojects/deep_space):
        // textures[0] is the RG flow vector map ("flowmask"), and textures[1..] are stacked
        // translucent layers advected by that flow field at Speed0, Speed1, Speed2...
        if !is_solid
            && pass_shader == "flowimage"
            && pass_texs.len() >= 2
            && (pass_texs[0].to_ascii_lowercase().contains("flow") || pass_texs.len() >= 3)
        {
            let flow_mask = resolve_tex_bytes(&src, &pass_texs[0])
                .and_then(|raw| tex::decode_tex_flow_mask(&raw).ok())
                .map(|mut m| {
                    downsample_if_huge(&mut m, 1024);
                    m
                });
            let c = pass0.map(|p| &p["constantshadervalues"]);
            let default_speed = c.map(|v| val_f32(&v["Speed"], 0.02)).unwrap_or(0.02);
            let amount = c.map(|v| val_f32(&v["Amount"], 1.0)).unwrap_or(1.0);
            let bright = c
                .map(|v| val_f32(&v["Bright"], 1.0))
                .unwrap_or(1.0)
                .clamp(0.0, 4.0);
            let alpha = val_f32(&obj["alpha"], 1.0).clamp(0.0, 1.0);
            let color = parse_vec3(&obj["color"], [1.0, 1.0, 1.0]);
            let brightness = (val_f32(&obj["brightness"], 1.0) * bright).clamp(0.0, 4.0);
            let parallax_depth = parse_vec2(&obj["parallaxDepth"], [1.0, 1.0]);
            if alpha > 0.005 {
                let model_w = model_json
                    .as_ref()
                    .and_then(|m| m["width"].as_f64())
                    .map(|v| v as f32);
                let model_h = model_json
                    .as_ref()
                    .and_then(|m| m["height"].as_f64())
                    .map(|v| v as f32);
                let alignment = obj["alignment"].as_str().unwrap_or("center");
                for (li, tname) in pass_texs[1..].iter().enumerate() {
                    let Some((texture, ow, oh)) = (if let Some(cached) = tex_cache.get(tname) {
                        Some(cached.clone())
                    } else {
                        resolve_tex_bytes(&src, tname)
                            .and_then(|raw| tex::decode_tex(&raw).ok())
                            .map(|mut decoded| {
                                let (ow, oh) = (decoded.width as f32, decoded.height as f32);
                                downsample_if_huge(&mut decoded, max_tex_edge);
                                if tex_cache.len() < 32 {
                                    tex_cache.insert(tname.clone(), (decoded.clone(), ow, oh));
                                }
                                (decoded, ow, oh)
                            })
                    }) else {
                        continue;
                    };
                    let size =
                        parse_vec2(&obj["size"], [model_w.unwrap_or(ow), model_h.unwrap_or(oh)]);
                    let align_local = local_alignment_offset(size, alignment);
                    let origin = mat_point(world, align_local);
                    let half_x = mat_vec(world, [size[0] * 0.5, 0.0]);
                    let half_y = mat_vec(world, [0.0, size[1] * 0.5]);
                    let sp_key = format!("Speed{li}");
                    let speed = c
                        .map(|v| val_f32(&v[&sp_key], default_speed))
                        .unwrap_or(default_speed);
                    let mut layer_effects = Vec::new();
                    if let Some(fm) = flow_mask.clone() {
                        layer_effects.push(EffectSpec::WaterFlow {
                            speed: speed.clamp(0.002, 2.0),
                            strength: (amount * 1.65).clamp(0.05, 3.0),
                            phase_scale: 0.0,
                            flow_mask: fm,
                        });
                    }
                    effect_count += layer_effects.len();
                    layers.push(SceneLayer {
                        draw_order: idx,
                        texture,
                        origin,
                        half_x,
                        half_y,
                        corners_world: None,
                        anim_spin: 0.0,
                        alpha,
                        color,
                        brightness,
                        parallax_depth,
                        blend: BlendMode::Translucent,
                        effects: layer_effects,
                    });
                }
            }
            continue;
        }
        let (mut texture, orig_w, orig_h) = if is_solid {
            // Skip solid layers whose primary purpose is a dynamic album-cover placeholder driven by scripts
            // (e.g. Bunk's Album Cover Automatic where the layer is a solid placeholder with no active media).
            let is_media_placeholder = obj["effects"].as_array().is_some_and(|fxs| {
                fxs.iter().any(|fx| {
                    fx["passes"]
                        .as_array()
                        .and_then(|a| a.first())
                        .and_then(|p| p["usertextures"].as_array())
                        .is_some_and(|ut| {
                            ut.iter().any(|u| {
                                u.is_object()
                                    && u["name"]
                                        .as_str()
                                        .is_some_and(|s| s.starts_with("$media"))
                            })
                        })
                })
            });
            if is_media_placeholder {
                continue;
            }
            let sz = parse_vec2(&obj["size"], [proj_width, proj_height]);
            (make_solid_tex(2, 2), sz[0].max(1.0), sz[1].max(1.0))
        } else {
            let tex_name = pass0
                .and_then(|p| p["textures"].as_array())
                .and_then(|t| t.first())
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .or_else(|| {
                    Path::new(&mat_ref)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .map(|s| s.to_string())
                });
            let Some(tex_name) = tex_name else {
                continue;
            };
            if tex_name.starts_with("_rt_") || tex_name.to_ascii_lowercase().contains("placeholder") {
                continue;
            }

            if let Some(cached) = tex_cache.get(&tex_name) {
                cached.clone()
            } else {
                let Some(raw) = resolve_tex_bytes(&src, &tex_name) else {
                    continue;
                };
                let Ok(mut decoded) = tex::decode_tex(&raw) else {
                    continue;
                };
                let (ow, oh) = (decoded.width as f32, decoded.height as f32);
                downsample_if_huge(&mut decoded, max_tex_edge);
                if tex_cache.len() < 32 {
                    tex_cache.insert(tex_name.clone(), (decoded.clone(), ow, oh));
                }
                (decoded, ow, oh)
            }
        };

        let model_w = model_json
            .as_ref()
            .and_then(|m| m["width"].as_f64())
            .map(|v| v as f32);
        let model_h = model_json
            .as_ref()
            .and_then(|m| m["height"].as_f64())
            .map(|v| v as f32);
        let default_w = if !texture.frames.is_empty() && texture.gif_width > 0 {
            texture.gif_width as f32
        } else {
            model_w.unwrap_or(orig_w)
        };
        let default_h = if !texture.frames.is_empty() && texture.gif_height > 0 {
            texture.gif_height as f32
        } else {
            model_h.unwrap_or(orig_h)
        };
        let size = parse_vec2(&obj["size"], [default_w, default_h]);

        // A material can also be used without its puppet. Only modify this layer's copy.
        let puppet_bytes = model_json
            .as_ref()
            .and_then(|m| m["puppet"].as_str())
            .and_then(|path| src.read_bytes(path));
        let puppet_moved = puppet_bytes
            .as_deref()
            .is_some_and(|bytes| puppet::bake(bytes, &mut texture, [orig_w, orig_h], false) == Some(true));

        let alignment = obj["alignment"].as_str().unwrap_or("center");
        let align_local = local_alignment_offset(size, alignment);
        let origin = mat_point(world, align_local);
        let half_x = mat_vec(world, [size[0] * 0.5, 0.0]);
        let half_y = mat_vec(world, [0.0, size[1] * 0.5]);

        let blend = match pass0
            .and_then(|p| p["blending"].as_str())
            .unwrap_or("translucent")
            .to_ascii_lowercase()
            .as_str()
        {
            "additive" => BlendMode::Additive,
            "normal" => BlendMode::Normal,
            _ => BlendMode::Translucent,
        };

        let alpha = val_f32(&obj["alpha"], 1.0).clamp(0.0, 1.0);
        let color = parse_vec3(&obj["color"], [1.0, 1.0, 1.0]);
        let brightness = val_f32(&obj["brightness"], 1.0).clamp(0.0, 4.0);
        let parallax_depth = parse_vec2(&obj["parallaxDepth"], [1.0, 1.0]);
        if alpha <= 0.005 {
            continue;
        }
        // For solid layers, pre-bake the base `color` into the texture before applying blend/tint effects,
        // so tint/blend operate on the true solid color instead of pure white!
        let mut final_color = color;
        if is_solid && obj["effects"].as_array().is_some_and(|a| !a.is_empty()) {
            for px in texture.rgba.chunks_exact_mut(4) {
                px[0] = (color[0].clamp(0.0, 1.0) * 255.0).round() as u8;
                px[1] = (color[1].clamp(0.0, 1.0) * 255.0).round() as u8;
                px[2] = (color[2].clamp(0.0, 1.0) * 255.0).round() as u8;
                px[3] = 255;
            }
            final_color = [1.0, 1.0, 1.0];
        }
        apply_static_color_effects(&src, obj, &mut texture, max_tex_edge);

        // Compute optional perspective quad corners [TL, TR, BR, BL] in WE world space,
        // from either the layer's own `effects/perspective` or an ancestor `composelayer` with perspective.
        let corners_world = if let Some(pts) = extract_perspective(obj) {
            let mut q = [[0.0f32; 2]; 4];
            for (ci, p) in pts.iter().enumerate() {
                let lx = align_local[0] + (p[0] - 0.5) * size[0];
                let ly = align_local[1] + (0.5 - p[1]) * size[1];
                q[ci] = mat_point(world, [lx, ly]);
            }
            Some(q)
        } else if let Some((rel, comp_world, comp_size, hmat)) =
            find_compose_warp(id, &transforms, &attachments)
        {
            let local_corners = [
                [align_local[0] - size[0] * 0.5, align_local[1] + size[1] * 0.5], // TL
                [align_local[0] + size[0] * 0.5, align_local[1] + size[1] * 0.5], // TR
                [align_local[0] + size[0] * 0.5, align_local[1] - size[1] * 0.5], // BR
                [align_local[0] - size[0] * 0.5, align_local[1] - size[1] * 0.5], // BL
            ];
            let mut ok = true;
            let mut q = [[0.0f32; 2]; 4];
            for (ci, lc) in local_corners.iter().enumerate() {
                let cp = mat_point(rel, *lc);
                let u = 0.5 + cp[0] / comp_size[0].max(1.0);
                let v = 0.5 - cp[1] / comp_size[1].max(1.0);
                if let Some(warped_uv) = mat3_mul_pt(&hmat, u, v) {
                    let wl = [
                        (warped_uv[0] - 0.5) * comp_size[0],
                        (0.5 - warped_uv[1]) * comp_size[1],
                    ];
                    q[ci] = mat_point(comp_world, wl);
                } else {
                    ok = false;
                    break;
                }
            }
            ok.then_some(q)
        } else {
            None
        };

        let mut effects = parse_effects(&src, obj);
        // Legacy 2-texture `flowimage` / `swayimage` base material shaders (e.g. defaultprojects/beach).
        if !is_solid && pass_texs.len() >= 2 {
            let c = pass0.map(|p| &p["constantshadervalues"]);
            if pass_shader == "flowimage" {
                if let Some(mut fm) = resolve_tex_bytes(&src, &pass_texs[1])
                    .and_then(|raw| tex::decode_tex_flow_mask(&raw).ok())
                {
                    downsample_if_huge(&mut fm, 1024);
                    let speed = c.map(|v| val_f32(&v["Speed"], 0.06)).unwrap_or(0.06);
                    let amount = c.map(|v| val_f32(&v["Amount"], 1.0)).unwrap_or(1.0);
                    effects.push(EffectSpec::WaterFlow {
                        speed: speed.clamp(0.002, 2.0),
                        strength: (amount * 1.65).clamp(0.05, 3.0),
                        phase_scale: 0.0,
                        flow_mask: fm,
                    });
                }
            } else if pass_shader == "swayimage" {
                if let Some(mut sm) = resolve_tex_bytes(&src, &pass_texs[1])
                    .and_then(|raw| tex::decode_tex(&raw).ok())
                {
                    downsample_if_huge(&mut sm, 1024);
                    let speed = c.map(|v| val_f32(&v["Speed"], 0.13)).unwrap_or(0.13);
                    let amount = c.map(|v| val_f32(&v["Amount"], 0.25)).unwrap_or(0.25);
                    effects.push(EffectSpec::Sway {
                        speed: (speed * 14.0).clamp(0.4, 8.0),
                        strength: (amount * 0.45).clamp(0.02, 0.5),
                        scale: 4.0,
                        phase: 0.0,
                        mask: Some(sm),
                    });
                }
            }
        }
        if puppet_moved {
            if let Some(bytes) = puppet_bytes.as_deref() {
                for fx in &mut effects {
                    let mask = match fx {
                        EffectSpec::WaterWaves { mask, .. }
                        | EffectSpec::Sway { mask, .. }
                        | EffectSpec::GodRays { mask, .. }
                        | EffectSpec::Pulse { mask, .. } => mask.as_mut(),
                        EffectSpec::OpacityMask { mask, .. } => Some(mask),
                        _ => None,
                    };
                    if let Some(m) = mask {
                        let _ = puppet::bake(bytes, m, [orig_w, orig_h], true);
                    }
                }
            }
        }
        // Combine multiple OpacityMask effects into a single multiplied mask so none overwrite each other.
        let mut combined_op: Option<(DecodedTex, f32)> = None;
        effects.retain(|fx| {
            if let EffectSpec::OpacityMask { mask, alpha: ma } = fx {
                if let Some((dst, dst_a)) = &mut combined_op {
                    *dst_a *= *ma;
                    let (dw, dh) = (dst.width as usize, dst.height as usize);
                    for y in 0..dh {
                        let v = (y as f32 + 0.5) / dh as f32;
                        for x in 0..dw {
                            let u = (x as f32 + 0.5) / dw as f32;
                            let m = sample_bilinear(mask, u, v).0;
                            let idx = (y * dw + x) * 4;
                            let val = ((dst.rgba[idx] as f32) * m).round().clamp(0.0, 255.0) as u8;
                            dst.rgba[idx] = val;
                            dst.rgba[idx + 1] = val;
                            dst.rgba[idx + 2] = val;
                            dst.rgba[idx + 3] = val;
                        }
                    }
                } else {
                    combined_op = Some((mask.clone(), *ma));
                }
                false
            } else {
                true
            }
        });
        if let Some((mut mask, ma)) = combined_op {
            if (ma - 1.0).abs() > 1e-4 {
                for px in mask.rgba.chunks_exact_mut(4) {
                    let v = (px[0] as f32 * ma).round().clamp(0.0, 255.0) as u8;
                    px[0] = v;
                    px[1] = v;
                    px[2] = v;
                    px[3] = v;
                }
            }
            effects.push(EffectSpec::OpacityMask { mask, alpha: 1.0 });
        }
        // Merge multiple Sway masks on the same layer (e.g. Lofi Cafe / Inazuma Shrine) so all painted foliage sways.
        let sway_count = effects
            .iter()
            .filter(|e| matches!(e, EffectSpec::Sway { .. }))
            .count();
        if sway_count > 1 {
            let mut merged_sway: Option<(f32, f32, f32, f32, Option<DecodedTex>)> = None;
            effects.retain(|fx| {
                if let EffectSpec::Sway {
                    speed,
                    strength,
                    scale,
                    phase,
                    mask,
                } = fx
                {
                    if let Some((ms, mstr, msc, _mph, mmask)) = &mut merged_sway {
                        *ms = (*ms + *speed) * 0.5;
                        *mstr = mstr.max(*strength);
                        *msc = (*msc + *scale) * 0.5;
                        match (mmask.as_mut(), mask) {
                            (Some(dst), Some(src_m)) => {
                                let (dw, dh) = (dst.width as usize, dst.height as usize);
                                for y in 0..dh {
                                    let v = (y as f32 + 0.5) / dh as f32;
                                    for x in 0..dw {
                                        let u = (x as f32 + 0.5) / dw as f32;
                                        let val = (sample_bilinear(src_m, u, v).0 * 255.0).round() as u8;
                                        let idx = (y * dw + x) * 4;
                                        if val > dst.rgba[idx] {
                                            dst.rgba[idx] = val;
                                            dst.rgba[idx + 1] = val;
                                            dst.rgba[idx + 2] = val;
                                            dst.rgba[idx + 3] = val;
                                        }
                                    }
                                }
                            }
                            (None, Some(src_m)) => *mmask = Some(src_m.clone()),
                            _ => {}
                        }
                    } else {
                        merged_sway = Some((*speed, *strength, *scale, *phase, mask.clone()));
                    }
                    false
                } else {
                    true
                }
            });
            if let Some((speed, strength, scale, phase, mask)) = merged_sway {
                effects.push(EffectSpec::Sway {
                    speed,
                    strength,
                    scale,
                    phase,
                    mask,
                });
            }
        }
        let mut anim_spin = parse_angles_spin_speed(&obj["angles"]);
        if anim_spin.abs() < 1e-4 {
            anim_spin = eval_angles_script_spin(&obj["angles"]);
        }
        if effects
            .iter()
            .any(|e| matches!(e, EffectSpec::Pulse { audio_range: Some(_), .. }))
        {
            uses_audio_spectrum = true;
        }
        if effects.iter().any(|e| matches!(e, EffectSpec::XRay { .. })) {
            has_xray = true;
        }
        effect_count += effects.len();
        if !texture.frames.is_empty() {
            animated_layers += 1;
        }

        layers.push(SceneLayer {
            draw_order: idx,
            texture,
            origin,
            half_x,
            half_y,
            corners_world,
            anim_spin,
            alpha,
            color: final_color,
            brightness,
            parallax_depth,
            blend,
            effects,
        });
    }

    if layers.is_empty() {
        return Err("场景内未找到可解码的 2D 纹理图层".into());
    }

    if sounds.is_empty() {
        for ext in [".mp3", ".wav", ".flac", ".ogg"] {
            for s in src.list_matching("sounds", ext) {
                sounds.push(SceneSound {
                    entry_path: s,
                    volume: 1.0,
                });
                break;
            }
            if !sounds.is_empty() {
                break;
            }
        }
    }

    Ok(LoadedScene {
        proj_width,
        proj_height,
        clear_color,
        parallax_enabled,
        parallax_amount,
        parallax_mouse,
        layers,
        particles,
        texts,
        visualizers,
        vignettes,
        sounds,
        effect_count,
        animated_layers,
        has_xray,
        uses_audio_spectrum,
    })
}

pub fn extract_scene_audio(
    project_dir: &Path,
    entry_path: &str,
    shared_assets: Option<PathBuf>,
) -> Option<PathBuf> {
    let ext = Path::new(entry_path).extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(ext.as_str(),"mp3"|"wav"|"flac"|"ogg"|"m4a"|"aac"){return None;}
    let src = AssetSource::open(project_dir, shared_assets).ok()?;
    let bytes = src.read_bytes(entry_path)?;
    if bytes.is_empty() {
        return None;
    }
    let root = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("FeatherWall")
        .join("audio-cache");
    let _ = std::fs::create_dir_all(&root);
    use std::hash::{Hash,Hasher};
    let mut id=std::hash::DefaultHasher::new();
    project_dir.hash(&mut id);
    entry_path.hash(&mut id);
    bytes.hash(&mut id);
    let out = root.join(format!("{:016x}.{ext}",id.finish()));
    if std::fs::metadata(&out).map(|m| m.len()).ok() == Some(bytes.len() as u64) {
        return Some(out);
    }
    std::fs::write(&out, &bytes).ok()?;
    Some(out)
}

/// Render a high-resolution static composite into BGRA8 at `out_w x out_h`.
pub fn render_still_bgra(scene: &LoadedScene, out_w: u32, out_h: u32, fit: FitMode) -> Vec<u8> {
    let w = out_w.max(1) as usize;
    let h = out_h.max(1) as usize;
    let mut buf = vec![0u8; w * h * 4];
    let cb = (scene.clear_color[2].clamp(0.0, 1.0) * 255.0) as u8;
    let cg = (scene.clear_color[1].clamp(0.0, 1.0) * 255.0) as u8;
    let cr = (scene.clear_color[0].clamp(0.0, 1.0) * 255.0) as u8;
    for px in buf.chunks_exact_mut(4) {
        px[0] = cb;
        px[1] = cg;
        px[2] = cr;
        px[3] = 255;
    }

    let (sx, sy) = match fit {
        FitMode::Cover => {
            let s = (w as f32 / scene.proj_width).max(h as f32 / scene.proj_height);
            (s, s)
        }
        FitMode::Contain => {
            let s = (w as f32 / scene.proj_width).min(h as f32 / scene.proj_height);
            (s, s)
        }
        FitMode::Stretch => (w as f32 / scene.proj_width, h as f32 / scene.proj_height),
    };
    let off_x = (w as f32 - scene.proj_width * sx) * 0.5;
    let off_y = (h as f32 - scene.proj_height * sy) * 0.5;

    let mut still_extra: Vec<(usize, SceneLayer)> = Vec::new();
    for (pi, ps) in scene.particles.iter().enumerate() {
        let sim = particle::ParticleSim::new(ps.clone(), 0x517cc1b7 + pi as u64);
        let mut quads = Vec::new();
        sim.collect_quads(&mut quads);
        for q in quads.into_iter().take(160) {
            still_extra.push((
                ps.draw_order,
                SceneLayer {
                    draw_order: ps.draw_order,
                    texture: ps.texture.clone(),
                    origin: q.world_pos,
                    half_x: q.half_x,
                    half_y: q.half_y,
                    corners_world: None,
                    anim_spin: 0.0,
                    alpha: q.color[3],
                    color: [q.color[0], q.color[1], q.color[2]],
                    brightness: 1.0,
                    parallax_depth: [0.0, 0.0],
                    blend: ps.blend.clone(),
                    effects: Vec::new(),
                },
            ));
        }
    }
    for txt in &scene.texts {
        let s = txt.evaluate_string();
        if let Some((tex, bw, bh)) = unsafe {
            text::rasterize_text(&s, txt.font_bytes.as_deref(), &txt.font_fallback, txt.point_size)
        } {
            let dx_align = match txt.h_align {
                -1 => bw * 0.5,
                1 => -bw * 0.5,
                _ => 0.0,
            };
            let dy_align = match txt.v_align {
                -1 => -bh * 0.5,
                1 => bh * 0.5,
                _ => 0.0,
            };
            let orig = mat_point(txt.world, [dx_align, dy_align]);
            let hx = mat_vec(txt.world, [bw * 0.5, 0.0]);
            let hy = mat_vec(txt.world, [0.0, bh * 0.5]);
            still_extra.push((
                txt.draw_order,
                SceneLayer {
                    draw_order: txt.draw_order,
                    texture: tex,
                    origin: orig,
                    half_x: hx,
                    half_y: hy,
                    corners_world: txt.corners_world,
                    anim_spin: 0.0,
                    alpha: txt.alpha,
                    color: txt.color,
                    brightness: 1.0,
                    parallax_depth: [0.0, 0.0],
                    blend: BlendMode::Translucent,
                    effects: Vec::new(),
                },
            ));
        }
    }

    let mut draw_list: Vec<&SceneLayer> = scene.layers.iter().collect();
    for (_, l) in &still_extra {
        draw_list.push(l);
    }
    draw_list.sort_by_key(|l| l.draw_order);

    for layer in draw_list {
        let cx = off_x + layer.origin[0] * sx;
        let cy = off_y + (scene.proj_height - layer.origin[1]) * sy;
        // Compute quad corners in output pixel space (TL, TR, BR, BL) and inverse homography if perspective.
        let quad_px = layer.corners_world.map(|cw| {
            cw.map(|pt| [off_x + pt[0] * sx, off_y + (scene.proj_height - pt[1]) * sy])
        });
        let inv_persp = quad_px.and_then(|q| {
            let m = square_to_quad(q[0], q[1], q[2], q[3]);
            invert_mat3(&m)
        });
        let hx_x = layer.half_x[0] * sx;
        let hx_y = -layer.half_x[1] * sy;
        let hy_x = layer.half_y[0] * sx;
        let hy_y = -layer.half_y[1] * sy;
        let det = hx_x * hy_y - hx_y * hy_x;
        if inv_persp.is_none() && det.abs() < 0.25 {
            continue;
        }
        let inv_det = if det.abs() >= 1e-6 { 1.0 / det } else { 0.0 };

        let (u0, v0, du_x, du_y, dv_x, dv_y) = if let Some(f) = layer.texture.frames.first() {
            let tw = layer.texture.width.max(1) as f32;
            let th = layer.texture.height.max(1) as f32;
            (
                f.x / tw,
                f.y / th,
                f.width_x / tw,
                f.width_y / th,
                f.height_x / tw,
                f.height_y / th,
            )
        } else {
            (0.0, 0.0, 1.0, 0.0, 0.0, 1.0)
        };

        let (x_min, x_max, y_min, y_max) = if let Some(q) = quad_px {
            let min_x = q.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min);
            let max_x = q.iter().map(|p| p[0]).fold(f32::NEG_INFINITY, f32::max);
            let min_y = q.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min);
            let max_y = q.iter().map(|p| p[1]).fold(f32::NEG_INFINITY, f32::max);
            (
                (min_x.floor() as isize).clamp(0, w as isize) as usize,
                (max_x.ceil() as isize).clamp(0, w as isize) as usize,
                (min_y.floor() as isize).clamp(0, h as isize) as usize,
                (max_y.ceil() as isize).clamp(0, h as isize) as usize,
            )
        } else {
            let ext_x = hx_x.abs() + hy_x.abs();
            let ext_y = hx_y.abs() + hy_y.abs();
            (
                ((cx - ext_x).floor() as isize).clamp(0, w as isize) as usize,
                ((cx + ext_x).ceil() as isize).clamp(0, w as isize) as usize,
                ((cy - ext_y).floor() as isize).clamp(0, h as isize) as usize,
                ((cy + ext_y).ceil() as isize).clamp(0, h as isize) as usize,
            )
        };
        if x_min >= x_max || y_min >= y_max {
            continue;
        }

        let colorkey = layer.effects.iter().find_map(|e| match e {
            EffectSpec::ColorKey {
                color,
                tolerance,
                fuzz,
                key_alpha,
            } => Some((*color, *tolerance, *fuzz, *key_alpha)),
            _ => None,
        });
        let op_mask = layer.effects.iter().find_map(|e| match e {
            EffectSpec::OpacityMask { mask, .. } => Some(mask),
            _ => None,
        });

        let tex = &layer.texture;
        if tex.width == 0 || tex.height == 0 {
            continue;
        }

        for py in y_min..y_max {
            let dy = (py as f32 + 0.5) - cy;
            for px in x_min..x_max {
                let (lu, lv) = if let Some(im) = inv_persp {
                    let Some([u, v]) = mat3_mul_pt(&im, px as f32 + 0.5, py as f32 + 0.5) else {
                        continue;
                    };
                    if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
                        continue;
                    }
                    (u, v)
                } else {
                    let dx = (px as f32 + 0.5) - cx;
                    let clx = (dx * hy_y - dy * hy_x) * inv_det;
                    let cly = (hx_x * dy - hx_y * dx) * inv_det;
                    if clx < -1.0 || clx > 1.0 || cly < -1.0 || cly > 1.0 {
                        continue;
                    }
                    ((clx + 1.0) * 0.5, (1.0 - cly) * 0.5)
                };
                let u = (u0 + lu * du_x + lv * dv_x).clamp(0.0, 0.9999);
                let v = (v0 + lu * du_y + lv * dv_y).clamp(0.0, 0.9999);
                let (mut r, mut g, mut b, mut a) = sample_bilinear(tex, u, v);

                if let Some((kc, tol, fuzz, key_alpha)) = colorkey {
                    let delta = (r - kc[0]).abs() + (g - kc[1]).abs() + (b - kc[2]).abs();
                    let t = ((delta - tol - 0.001) / (0.001 + fuzz)).clamp(0.0, 1.0);
                    let blend = t * t * (3.0 - 2.0 * t);
                    a *= key_alpha + (1.0 - key_alpha) * blend;
                }
                if let Some(m) = op_mask {
                    let (ma, _, _, _) =
                        sample_bilinear(m, lu.clamp(0.0, 0.9999), lv.clamp(0.0, 0.9999));
                    a *= ma;
                }

                a *= layer.alpha;
                if a <= 0.004 {
                    continue;
                }
                r = (r * layer.color[0] * layer.brightness).clamp(0.0, 1.0);
                g = (g * layer.color[1] * layer.brightness).clamp(0.0, 1.0);
                b = (b * layer.color[2] * layer.brightness).clamp(0.0, 1.0);

                let dst = (py * w + px) * 4;
                match layer.blend {
                    BlendMode::Additive => {
                        buf[dst] = ((buf[dst] as f32) + b * a * 255.0).min(255.0) as u8;
                        buf[dst + 1] = ((buf[dst + 1] as f32) + g * a * 255.0).min(255.0) as u8;
                        buf[dst + 2] = ((buf[dst + 2] as f32) + r * a * 255.0).min(255.0) as u8;
                    }
                    BlendMode::Normal | BlendMode::Translucent => {
                        let inv = 1.0 - a;
                        buf[dst] = (b * 255.0 * a + buf[dst] as f32 * inv).min(255.0) as u8;
                        buf[dst + 1] =
                            (g * 255.0 * a + buf[dst + 1] as f32 * inv).min(255.0) as u8;
                        buf[dst + 2] =
                            (r * 255.0 * a + buf[dst + 2] as f32 * inv).min(255.0) as u8;
                    }
                }
            }
        }
    }
    buf
}

#[inline]
fn invert_mat3(m: &Mat3) -> Option<Mat3> {
    let a00 = m[0][0]; let a01 = m[0][1]; let a02 = m[0][2];
    let a10 = m[1][0]; let a11 = m[1][1]; let a12 = m[1][2];
    let a20 = m[2][0]; let a21 = m[2][1]; let a22 = m[2][2];
    let b01 = a22 * a11 - a12 * a21;
    let b11 = -a22 * a10 + a12 * a20;
    let b21 = a21 * a10 - a11 * a20;
    let det = a00 * b01 + a01 * b11 + a02 * b21;
    if det.abs() < 1e-8 || !det.is_finite() {
        return None;
    }
    let inv = 1.0 / det;
    Some([
        [b01 * inv, (-a22 * a01 + a02 * a21) * inv, (a12 * a01 - a02 * a11) * inv],
        [b11 * inv, (a22 * a00 - a02 * a20) * inv, (-a12 * a00 + a02 * a10) * inv],
        [b21 * inv, (-a21 * a00 + a01 * a20) * inv, (a11 * a00 - a01 * a10) * inv],
    ])
}

#[inline]
fn sample_bilinear(tex: &DecodedTex, u: f32, v: f32) -> (f32, f32, f32, f32) {
    let w = tex.width as i32;
    let h = tex.height as i32;
    let fx = u * (w - 1).max(0) as f32;
    let fy = v * (h - 1).max(0) as f32;
    let x0 = (fx.floor() as i32).clamp(0, w - 1);
    let y0 = (fy.floor() as i32).clamp(0, h - 1);
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;

    let get = |x: i32, y: i32| -> [f32; 4] {
        let i = ((y * w + x) as usize) * 4;
        [
            tex.rgba[i] as f32 / 255.0,
            tex.rgba[i + 1] as f32 / 255.0,
            tex.rgba[i + 2] as f32 / 255.0,
            tex.rgba[i + 3] as f32 / 255.0,
        ]
    };
    let c00 = get(x0, y0);
    let c10 = get(x1, y0);
    let c01 = get(x0, y1);
    let c11 = get(x1, y1);
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let mut out = [0.0f32; 4];
    for ch in 0..4 {
        let top = lerp(c00[ch], c10[ch], tx);
        let bot = lerp(c01[ch], c11[ch], tx);
        out[ch] = lerp(top, bot, ty);
    }
    (out[0], out[1], out[2], out[3])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{d3d_scene::SceneRenderer, desktop::Surface, library};
    use windows::Win32::{
        Graphics::GdiPlus::{GdiplusShutdown, GdiplusStartup, GdiplusStartupInput},
        System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED},
    };

    fn make_mdl(verts: &[([f32; 2], [f32; 2])], tris: &[[u16; 3]], attachment: Option<(&str, [f32; 2])>) -> Vec<u8> {
        let mut d = Vec::new();
        d.extend_from_slice(b"MDLV0023\0");
        d.extend_from_slice(&0x01800009u32.to_le_bytes());
        d.extend_from_slice(&1u32.to_le_bytes());
        d.extend_from_slice(&1u32.to_le_bytes());
        d.extend_from_slice(b"materials/test.json\0");
        d.extend_from_slice(&[0u8; 28]);
        d.extend_from_slice(&0x0180000fu32.to_le_bytes());
        d.extend_from_slice(&((verts.len() * 80) as u32).to_le_bytes());
        for &(pos, uv) in verts {
            let mut v = [0u8; 80];
            v[0..4].copy_from_slice(&pos[0].to_le_bytes());
            v[4..8].copy_from_slice(&pos[1].to_le_bytes());
            v[72..76].copy_from_slice(&uv[0].to_le_bytes());
            v[76..80].copy_from_slice(&uv[1].to_le_bytes());
            d.extend_from_slice(&v);
        }
        d.extend_from_slice(&((tris.len() * 6) as u32).to_le_bytes());
        for t in tris {
            for idx in t {
                d.extend_from_slice(&idx.to_le_bytes());
            }
        }
        if let Some((name, [tx, ty])) = attachment {
            d.extend_from_slice(b"MDAT0001\0");
            let end_pos = d.len() + 4 + 4 + name.len() + 1 + 64;
            d.extend_from_slice(&(end_pos as u32).to_le_bytes());
            d.extend_from_slice(&1u32.to_le_bytes());
            d.extend_from_slice(name.as_bytes());
            d.push(0);
            let mat: [f32; 16] = [
                1.0, 0.0, 0.0, 0.0,
                0.0, 1.0, 0.0, 0.0,
                0.0, 0.0, 1.0, 0.0,
                tx, ty, 0.0, 1.0,
            ];
            for f in mat {
                d.extend_from_slice(&f.to_le_bytes());
            }
        }
        d
    }

    #[test]
    fn puppet_bake_moves_split_island_mask_and_reads_mdat() {
        let (w, h) = (64u32, 64u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        // Source cape island at top-left [4..20, 4..20] = bright red; body at [28..44, 28..44] = blue.
        for y in 4..20 {
            for x in 4..20 {
                let i = ((y * w + x) * 4) as usize;
                rgba[i..i + 4].copy_from_slice(&[240, 20, 20, 255]);
            }
        }
        for y in 28..44 {
            for x in 28..44 {
                let i = ((y * w + x) * 4) as usize;
                rgba[i..i + 4].copy_from_slice(&[20, 40, 220, 255]);
            }
        }
        let mut tex = DecodedTex {
            width: w,
            height: h,
            rgba,
            gif_width: 0,
            gif_height: 0,
            frames: Vec::new(),
        };
        let to_pos = |px: f32, py: f32| [px - 32.0, 32.0 - py];
        let to_uv = |px: f32, py: f32| [px / 64.0, py / 64.0];
        // Move cape from [4..20, 4..20] to [28..44, 14..30] (attaching above body), keep body in place.
        let verts = [
            // Body quad (0..3)
            (to_pos(28.0, 28.0), to_uv(28.0, 28.0)),
            (to_pos(44.0, 28.0), to_uv(44.0, 28.0)),
            (to_pos(44.0, 44.0), to_uv(44.0, 44.0)),
            (to_pos(28.0, 44.0), to_uv(28.0, 44.0)),
            // Cape quad (4..7): destination [28..44, 14..30] sampling UV [4..20, 4..20]
            (to_pos(28.0, 14.0), to_uv(4.0, 4.0)),
            (to_pos(44.0, 14.0), to_uv(20.0, 4.0)),
            (to_pos(44.0, 30.0), to_uv(20.0, 20.0)),
            (to_pos(28.0, 30.0), to_uv(4.0, 20.0)),
        ];
        let tris = [[0, 1, 2], [0, 2, 3], [4, 5, 6], [4, 6, 7]];
        let mdl = make_mdl(&verts, &tris, Some(("Attachment", [-24.5, 321.0])));
        assert_eq!(puppet::bake(&mdl, &mut tex, [64.0, 64.0], false), Some(true));

        let px_at = |t: &DecodedTex, x: u32, y: u32| -> [u8; 4] {
            let i = ((y * t.width + x) * 4) as usize;
            [t.rgba[i], t.rgba[i + 1], t.rgba[i + 2], t.rgba[i + 3]]
        };
        // Old top-left cape slot must now be empty.
        assert_eq!(px_at(&tex, 10, 10)[3], 0);
        // New cape rest-pose slot must be red.
        let cape = px_at(&tex, 35, 20);
        assert!(cape[0] > 200 && cape[1] < 40 && cape[3] > 240);
        // Body must remain blue.
        let body = px_at(&tex, 35, 38);
        assert!(body[2] > 200 && body[0] < 40 && body[3] > 240);

        // Mask painted in source cape slot must also move onto rest-pose cape slot.
        let mut mask = DecodedTex {
            width: 32,
            height: 32,
            rgba: vec![0u8; 32 * 32 * 4],
            gif_width: 0,
            gif_height: 0,
            frames: Vec::new(),
        };
        for y in 2..10 {
            for x in 2..10 {
                let i = ((y * 32 + x) * 4) as usize;
                mask.rgba[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        assert_eq!(puppet::bake(&mdl, &mut mask, [64.0, 64.0], true), Some(true));
        assert_eq!(px_at(&mask, 5, 5)[0], 0);
        assert!(px_at(&mask, 17, 10)[0] > 200);

        // MDAT0001 attachment transform check.
        let att = puppet::attachment_transform(&mdl, "Attachment").unwrap();
        assert!((att[2] - (-24.5)).abs() < 1e-4 && (att[5] - 321.0).abs() < 1e-4);
    }

    #[test]
    fn hierarchy_attachment_alignment_and_opacity_r_channel() {
        let mut map = HashMap::new();
        map.insert(
            1,
            ObjTransform {
                local: mat_from_trs([100.0, 200.0], [1.0, 1.0], 0.0),
                parent: None,
                visible: true,
                compose_persp: None,
            },
        );
        map.insert(
            2,
            ObjTransform {
                local: mat_from_trs([0.0, 0.0], [-1.0, 1.0], 0.0),
                parent: Some(1),
                visible: true,
                compose_persp: None,
            },
        );
        let mut atts = HashMap::new();
        atts.insert(2, [1.0, 0.0, -10.0, 0.0, 1.0, 50.0]);
        let (vis, wmat) = resolve_world_transform(2, &map, &atts, 0);
        assert!(vis);
        let c = mat_point(wmat, local_alignment_offset([40.0, 20.0], "left"));
        // Parent (100,200) + att (-10,50) = (90,250); flipped X turns local +20 into -20 -> (70,250).
        assert!((c[0] - 70.0).abs() < 1e-4 && (c[1] - 250.0).abs() < 1e-4);

        // OpacityMask with alpha=255 everywhere and mask in R channel (0 on left half, 255 on right half).
        let mut mask_rgba = vec![0u8; 4 * 4 * 4];
        for y in 0..4 {
            for x in 0..4 {
                let i = (y * 4 + x) * 4;
                let r = if x >= 2 { 255 } else { 0 };
                mask_rgba[i..i + 4].copy_from_slice(&[r, r, r, 255]);
            }
        }
        let sc = LoadedScene {
            proj_width: 40.0,
            proj_height: 40.0,
            clear_color: [0.0, 0.0, 0.0],
            parallax_enabled: false,
            parallax_amount: 0.0,
            parallax_mouse: 0.0,
            layers: vec![SceneLayer {
                texture: DecodedTex {
                    width: 2,
                    height: 2,
                    rgba: [255, 0, 0, 255].repeat(4),
                    gif_width: 0,
                    gif_height: 0,
                    frames: Vec::new(),
                },
                origin: [20.0, 20.0],
                half_x: [20.0, 0.0],
                half_y: [0.0, 20.0],
                corners_world: None,
                anim_spin: 0.0,
                draw_order: 0,
                alpha: 1.0,
                color: [1.0, 1.0, 1.0],
                brightness: 1.0,
                parallax_depth: [1.0, 1.0],
                blend: BlendMode::Translucent,
                effects: vec![EffectSpec::OpacityMask {
                    mask: DecodedTex {
                        width: 4,
                        height: 4,
                        rgba: mask_rgba,
                        gif_width: 0,
                        gif_height: 0,
                        frames: Vec::new(),
                    },
                    alpha: 1.0,
                }],
            }],
            sounds: Vec::new(),
            particles: Vec::new(),
            texts: Vec::new(),
            visualizers: Vec::new(),
            vignettes: Vec::new(),
            effect_count: 1,
            animated_layers: 0,
            has_xray: false,
            uses_audio_spectrum: false,
        };
        let bgra = render_still_bgra(&sc, 40, 40, FitMode::Stretch);
        // Left side (x=4) masked out -> black; right side (x=36) visible -> red (BGRA[2]).
        assert!(bgra[(20 * 40 + 4) * 4 + 2] < 10);
        assert!(bgra[(20 * 40 + 36) * 4 + 2] > 240);
    }

    #[test]
    fn perspective_homography_and_we_blending() {
        let h = square_to_quad([0.2, 0.1], [0.8, 0.2], [0.9, 0.9], [0.1, 0.8]);
        let p0 = mat3_mul_pt(&h, 0.0, 0.0).unwrap();
        let p1 = mat3_mul_pt(&h, 1.0, 0.0).unwrap();
        let p2 = mat3_mul_pt(&h, 1.0, 1.0).unwrap();
        let p3 = mat3_mul_pt(&h, 0.0, 1.0).unwrap();
        assert!((p0[0] - 0.2).abs() < 1e-4 && (p0[1] - 0.1).abs() < 1e-4);
        assert!((p1[0] - 0.8).abs() < 1e-4 && (p1[1] - 0.2).abs() < 1e-4);
        assert!((p2[0] - 0.9).abs() < 1e-4 && (p2[1] - 0.9).abs() < 1e-4);
        assert!((p3[0] - 0.1).abs() < 1e-4 && (p3[1] - 0.8).abs() < 1e-4);

        let inv = invert_mat3(&h).unwrap();
        let back = mat3_mul_pt(&inv, p2[0], p2[1]).unwrap();
        assert!((back[0] - 1.0).abs() < 1e-4 && (back[1] - 1.0).abs() < 1e-4);

        // BlendTint (mode 30) scales peak channel by tint color.
        let tinted = apply_we_blend(30, [0.5, 0.5, 0.5], [1.0, 0.0, 0.0], 1.0);
        assert!((tinted[0] - 0.5).abs() < 1e-4 && tinted[1].abs() < 1e-4 && tinted[2].abs() < 1e-4);
    }

    #[test]
    fn particle_sim_and_script_evaluators() {
        let cfg = particle::ParticleSystem {
            draw_order: 1,
            texture: DecodedTex {
                width: 4,
                height: 4,
                rgba: vec![255; 64],
                gif_width: 0,
                gif_height: 0,
                frames: Vec::new(),
            },
            blend: BlendMode::Additive,
            overbright: 1.0,
            world: MAT_IDENTITY,
            follow_mouse: false,
            max_count: 32,
            start_time: 1.0,
            trail_length: 0.0,
            alpha_scale: 1.0,
            color_override: None,
            size_scale: 1.0,
            speed_scale: 1.0,
            life_scale: 1.0,
            rate_scale: 1.0,
            emitters: vec![particle::ParticleEmitterCfg {
                shape: particle::EmitterShape::Sphere {
                    origin: [0.0, 0.0],
                    dist_min: 0.0,
                    dist_max: 20.0,
                    directions: [1.0, 1.0],
                    sign: [0.0, 0.0],
                },
                rate: 20.0,
                instantaneous: 0,
            }],
            life_min: 2.0,
            life_max: 3.0,
            size_min: 10.0,
            size_max: 20.0,
            size_exp: 1.0,
            alpha_min: 0.8,
            alpha_max: 1.0,
            color_min: [1.0, 0.5, 0.2],
            color_max: [1.0, 0.8, 0.4],
            vel_min: [0.0, 10.0],
            vel_max: [0.0, 20.0],
            turb_vel: None,
            rot_min: 0.0,
            rot_max: 0.0,
            ang_vel_min: 0.0,
            ang_vel_max: 0.0,
            drag: 0.0,
            gravity: [0.0, 0.0],
            ang_drag: 0.0,
            ang_force: 0.0,
            fade_in: 0.1,
            fade_out: 0.9,
            size_change: None,
            color_change: None,
            osc_alpha: None,
            osc_size: None,
            osc_pos: None,
            turbulence: None,
            attract: None,
        };
        let mut sim = particle::ParticleSim::new(cfg, 42);
        sim.step(0.05, None);
        let mut quads = Vec::new();
        sim.collect_quads(&mut quads);
        assert!(!quads.is_empty(), "pre-warmed particle sim should emit quads");
        // Verify particle billboard size is NOT multiplied by object.scale (mirrors WE common_particles.h).
        sim.cfg.world = [-3.04, 0.0, 500.0, 0.0, 3.04, 500.0];
        let mut scaled_quads = Vec::new();
        sim.collect_quads(&mut scaled_quads);
        assert_eq!(quads.len(), scaled_quads.len());
        for (a, b) in quads.iter().zip(&scaled_quads) {
            let la = a.half_x[0].hypot(a.half_x[1]);
            let lb = b.half_x[0].hypot(b.half_x[1]);
            assert!((la - lb).abs() < 1e-3, "object.scale should not inflate billboard half_x: {la} vs {lb}");
            // Negative X scale should preserve horizontal flip direction.
            assert!(a.half_x[0] * b.half_x[0] <= 0.0, "negative scale.x should flip sprite horizontally");
        }

        let tod = eval_time_of_day_script("const START_HOUR = 7; const END_HOUR = 18; return engine.timeOfDay;");
        assert!(tod.is_some_and(|v| (0.0..=1.0).contains(&v)));

        let ang_v = serde_json::json!({
            "script": "let rotationSpeed = 2; value.z = engine.runtime * rotationSpeed * 360;",
            "value": "0 0 0"
        });
        assert!((eval_angles_script_spin(&ang_v) - 2.0 * std::f32::consts::TAU).abs() < 1e-3);
    }

    fn write_bmp(path: &Path, w: u32, h: u32, bgra: &[u8]) {
        let mut out = Vec::with_capacity(54 + bgra.len());
        out.extend_from_slice(b"BM");
        out.extend_from_slice(&((54 + bgra.len()) as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&54u32.to_le_bytes());
        out.extend_from_slice(&40u32.to_le_bytes());
        out.extend_from_slice(&(w as i32).to_le_bytes());
        out.extend_from_slice(&(-(h as i32)).to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(bgra.len() as u32).to_le_bytes());
        out.extend_from_slice(&[0u8; 16]);
        out.extend_from_slice(bgra);
        let _ = std::fs::write(path, out);
    }

    fn count_red_bgra(bgra: &[u8], w: u32, h: u32, x0: f32, y0: f32, x1: f32, y1: f32) -> usize {
        let mut n = 0usize;
        let ix0 = (x0 * w as f32) as u32;
        let ix1 = ((x1 * w as f32) as u32).min(w);
        let iy0 = (y0 * h as f32) as u32;
        let iy1 = ((y1 * h as f32) as u32).min(h);
        for y in iy0..iy1 {
            for x in ix0..ix1 {
                let i = ((y * w + x) * 4) as usize;
                let (b, g, r) = (bgra[i], bgra[i + 1], bgra[i + 2]);
                if r > 110 && r > g.saturating_add(45) && r > b.saturating_add(45) {
                    n += 1;
                }
            }
        }
        n
    }

    #[test]
    #[ignore = "requires a local Steam library"]
    fn scene_puppet_and_hierarchy_regression() {
        let audit_dir = std::env::var_os("FEATHERWALL_AUDIT_DIR").map(PathBuf::from);
        if let Some(d) = &audit_dir {
            let _ = std::fs::create_dir_all(d);
        }
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let mut token = 0;
            let input = GdiplusStartupInput {
                GdiplusVersion: 1,
                ..Default::default()
            };
            assert_eq!(GdiplusStartup(&mut token, &input, std::ptr::null_mut()).0, 0);

            let (items, shared) = library::scan();
            let find_scene = |target_id: &str| {
                items.iter().find_map(|item| match &item.source {
                    Some(library::MediaSource::Scene { dir, scene_file, .. })
                        if dir.file_name().and_then(|s| s.to_str()) == Some(target_id) =>
                    {
                        Some((dir.clone(), scene_file.clone()))
                    }
                    _ => None,
                })
            };

            // 1. Primary regression: 3720384777 ("救星来耶") cape attached to shoulder/back, NOT top-left behind wing.
            if let Some((dir, sf)) = find_scene("3720384777") {
                for &(rw, rh, max_tex) in &[(720u32, 405u32, 1024u32), (1280, 720, 1600), (1920, 1080, 1920)] {
                    let sc = load_scene(&dir, &sf, shared.clone(), 96, max_tex).unwrap();
                    assert_eq!(sc.layers.len(), 4);
                    let bgra = render_still_bgra(&sc, rw, rh, FitMode::Cover);
                    // Old detached cape zone in top-left sky/wing: x in [0.10..0.43], y in [0.06..0.24].
                    let detached = count_red_bgra(&bgra, rw, rh, 0.10, 0.06, 0.43, 0.24);
                    // Attached cape zone on Homelander's back: x in [0.30..0.60], y in [0.30..0.45].
                    let attached = count_red_bgra(&bgra, rw, rh, 0.30, 0.30, 0.60, 0.45);
                    assert_eq!(detached, 0, "detached red cape pixels at {rw}x{rh}");
                    assert!(attached > (rw * rh / 1000) as usize, "missing attached cape at {rw}x{rh}: {attached}");
                    if let Some(d) = &audit_dir {
                        write_bmp(&d.join(format!("3720384777_still_{rw}x{rh}.bmp")), rw, rh, &bgra);
                    }
                }

                // D3D11 live output across resolutions & timestamps.
                for &(rw, rh) in &[(1280u32, 720u32), (1920, 1080)] {
                    let sc_d3d = load_scene(&dir, &sf, shared.clone(), 96, rw.max(rh)).unwrap();
                    let surf = Surface::create(true, rw as i32, rh as i32).unwrap();
                    let mut ren = SceneRenderer::new(surf.hwnd, rw, rh, sc_d3d, FitMode::Cover, true).unwrap();
                    let mut prev_cap: Option<Vec<u8>> = None;
                    let mut animated_diff = 0usize;
                    for (tag, t) in [("t0", 0.0f32), ("t1", 1.0), ("t25", 2.5), ("t5", 5.0)] {
                        let (cw, ch, cap) = ren.capture_bgra_at(t).unwrap();
                        assert_eq!((cw, ch), (rw, rh));
                        let detached = count_red_bgra(&cap, cw, ch, 0.10, 0.06, 0.43, 0.24);
                        let attached = count_red_bgra(&cap, cw, ch, 0.30, 0.30, 0.60, 0.45);
                        assert_eq!(detached, 0, "D3D11 detached cape at {rw}x{rh} {tag}");
                        assert!(attached > (rw * rh / 1000) as usize, "D3D11 missing cape at {rw}x{rh} {tag}");
                        if let Some(p) = &prev_cap {
                            animated_diff += p.iter().zip(&cap).filter(|(a, b)| a.abs_diff(**b) > 8).count();
                        }
                        prev_cap = Some(cap.clone());
                        if let Some(d) = &audit_dir {
                            if rw == 1280 {
                                write_bmp(&d.join(format!("3720384777_d3d_{tag}_{cw}x{ch}.bmp")), cw, ch, &cap);
                            }
                        }
                    }
                    assert!(animated_diff > 1000, "D3D11 scene did not animate across timestamps");
                }
            }

            // 2. Parent + MDAT attachment + split-island puppet eyelids: 3448290956.
            if let Some((dir, sf)) = find_scene("3448290956") {
                let sc = load_scene(&dir, &sf, shared.clone(), 96, 1600).unwrap();
                assert!(sc.layers.len() >= 18);
                // Face (id=558) should be lifted above hands via MDAT0001 attachment (+321px -> y > 900).
                let face = sc.layers.iter().find(|l| (l.half_x[0].abs() * 2.0 - 1232.0).abs() < 120.0 && l.half_y[1].abs() * 2.0 > 1300.0);
                assert!(face.is_some_and(|f| f.origin[1] > 900.0), "3448290956 face not lifted by MDAT attachment");
                if let Some(d) = &audit_dir {
                    let bgra = render_still_bgra(&sc, 1280, 720, FitMode::Cover);
                    write_bmp(&d.join("3448290956_fixed_1280x720.bmp"), 1280, 720, &bgra);
                }
            }

            // 3. POT-padded puppets + parent hierarchy: 3387894615.
            if let Some((dir, sf)) = find_scene("3387894615") {
                let sc = load_scene(&dir, &sf, shared.clone(), 96, 1600).unwrap();
                assert!(sc.layers.len() >= 20);
                if let Some(d) = &audit_dir {
                    let bgra = render_still_bgra(&sc, 1280, 720, FitMode::Cover);
                    write_bmp(&d.join("3387894615_fixed_1280x720.bmp"), 1280, 720, &bgra);
                }
            }

            // 4. X-Ray slot accuracy: GTA 6 (3747358039) must NOT trigger X-Ray; 3102748954 MUST keep X-Ray.
            if let Some((dir, sf)) = find_scene("3747358039") {
                let sc = load_scene(&dir, &sf, shared.clone(), 96, 1600).unwrap();
                assert!(!sc.has_xray, "3747358039 Cursor Shine should not activate X-Ray reveal");
            }
            if let Some((dir, sf)) = find_scene("3102748954") {
                let sc = load_scene(&dir, &sf, shared.clone(), 96, 1600).unwrap();
                assert!(sc.has_xray, "3102748954 real X-Ray reveal must stay enabled");
            }

            // 5. Parent + alignment + colorkey: 3256230981 & 3250755486.
            for id in ["3256230981", "3250755486", "3803658840", "razer_bedroom"] {
                if let Some((dir, sf)) = find_scene(id) {
                    let sc = load_scene(&dir, &sf, shared.clone(), 96, 1600).unwrap();
                    assert!(!sc.layers.is_empty(), "{id} produced zero layers");
                    let bgra = render_still_bgra(&sc, 640, 360, FitMode::Cover);
                    assert!(!crate::picture::dark(&bgra), "{id} rendered unexpectedly dark");
                }
            }

            // 6. Five-bug regression: Bunk, DEVIOUS GIRL (3x runs for text stability + butterfly scale),
            //    Lofi Cafe, Deep Space (flowimage multi-layer), and Beach (flowimage + swayimage).
            let render_d3d_case = |id: &str, tag: &str, t: f32| -> Option<Vec<u8>> {
                let (dir, sf) = find_scene(id)?;
                let sc = load_scene(&dir, &sf, shared.clone(), 96, 1600).ok()?;
                if id == "deep_space" {
                    assert!(
                        sc.layers.len() >= 4,
                        "deep_space should expand flowimage into galaxy_2_base + 3 galaxy layers, got {}",
                        sc.layers.len()
                    );
                }
                let surf = Surface::create(true, 1280, 720).ok()?;
                let mut ren = SceneRenderer::new(surf.hwnd, 1280, 720, sc, FitMode::Cover, true).ok()?;
                let (cw, ch, cap) = ren.capture_bgra_at(t).ok()?;
                if let Some(d) = &audit_dir {
                    write_bmp(&d.join(format!("{id}_{tag}.bmp")), cw, ch, &cap);
                }
                Some(cap)
            };

            let _ = render_d3d_case("2134765860", "bunk", 2.0);
            let _ = render_d3d_case("2370927443", "lofi_cafe", 2.0);
            let _ = render_d3d_case("deep_space", "deep_space", 2.0);
            let _ = render_d3d_case("beach", "beach", 2.0);
            for run in 1..=3 {
                let cap = render_d3d_case("3621936317", &format!("devious_run{run}"), 6.0);
                assert!(cap.is_some(), "DEVIOUS GIRL run {run} failed to render");
            }

            GdiplusShutdown(token);
            CoUninitialize();
        }
    }
}
