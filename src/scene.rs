use crate::{
    pkg::AssetSource,
    settings::FitMode,
    tex::{self, DecodedTex},
};
use serde_json::Value;
mod puppet;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
pub enum BlendMode {
    Normal,
    Translucent,
    Additive,
    Screen,
    Multiply,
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
    },
    Pulse {
        speed: f32,
        min_alpha: f32,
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
    },
    RoundedMask {
        radius: f32,
        size: [f32; 2],
        softness: f32,
        opacity: f32,
    },
    XRay {
        radius: f32,
        feather: f32,
        reveal_tex: Option<DecodedTex>,
    },
}

#[derive(Clone, Debug)]
pub struct SceneLayer {
    pub texture: DecodedTex,
    pub origin: [f32; 2], // geometric center in WE orthogonal coords (bottom-left origin, +Y up)
    pub half_x: [f32; 2], // center -> local +X edge in WE orthogonal coords
    pub half_y: [f32; 2], // center -> local +Y edge in WE orthogonal coords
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
    pub sounds: Vec<SceneSound>,
    pub effect_count: usize,
    pub animated_layers: usize,
    pub has_xray: bool,
}

impl LoadedScene {
    pub fn has_animation(&self) -> bool {
        self.animated_layers > 0
            || self.parallax_enabled
            || self.has_xray
            || self.layers.iter().any(|l| {
                l.effects.iter().any(|e| {
                    matches!(
                        e,
                        EffectSpec::Scroll { .. }
                            | EffectSpec::WaterWaves { .. }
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
        if self.animated_layers > 0 {
            parts.push(format!("{} 动画", self.animated_layers));
        }
        if self.effect_count > 0 {
            parts.push(format!("{} 特效", self.effect_count));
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

fn val_f32(v: &Value, default: f32) -> f32 {
    let u = unwrap_val(v);
    u.as_f64()
        .map(|n| n as f32)
        .or_else(|| u.as_str().and_then(|s| s.trim().parse::<f32>().ok()))
        .filter(|n| n.is_finite())
        .unwrap_or(default)
}

fn val_i64(v: &Value) -> Option<i64> {
    let u = unwrap_val(v);
    u.as_i64()
        .or_else(|| {
            u.as_f64()
                .filter(|n| n.is_finite() && n.fract() == 0.0)
                .map(|n| n as i64)
        })
        .or_else(|| u.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
}

fn val_bool(v: &Value, default: bool) -> bool {
    let u = unwrap_val(v);
    u.as_bool()
        .or_else(|| u.as_i64().map(|n| n != 0))
        .or_else(|| u.as_f64().filter(|n| n.is_finite()).map(|n| n != 0.0))
        .or_else(|| match u.as_str()?.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Some(true),
            "false" | "0" | "no" | "off" => Some(false),
            _ => None,
        })
        .unwrap_or(default)
}

fn val_str<'a>(v: &'a Value) -> Option<&'a str> {
    unwrap_val(v).as_str()
}

fn parse_vec2(v: &Value, default: [f32; 2]) -> [f32; 2] {
    let u = unwrap_val(v);
    if let Some(s) = u.as_str() {
        let mut it = s
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|p| !p.is_empty())
            .filter_map(|p| p.parse::<f32>().ok())
            .filter(|n| n.is_finite());
        let x = it.next().unwrap_or(default[0]);
        let y = it.next().unwrap_or(x);
        return [x, y];
    }
    if let Some(arr) = u.as_array() {
        let x = arr.first().map(|e| val_f32(e, default[0])).unwrap_or(default[0]);
        let y = arr.get(1).map(|e| val_f32(e, default[1])).unwrap_or(x);
        return [x, y];
    }
    if let Some(n) = u.as_f64().filter(|n| n.is_finite()) {
        let f = n as f32;
        return [f, f];
    }
    default
}

fn parse_vec3(v: &Value, default: [f32; 3]) -> [f32; 3] {
    let u = unwrap_val(v);
    if let Some(s) = u.as_str() {
        let mut it = s
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|p| !p.is_empty())
            .filter_map(|p| p.parse::<f32>().ok())
            .filter(|n| n.is_finite());
        let x = it.next().unwrap_or(default[0]);
        let y = it.next().unwrap_or(default[1]);
        let z = it.next().unwrap_or(default[2]);
        return [x, y, z];
    }
    if let Some(arr) = u.as_array() {
        let x = arr.first().map(|e| val_f32(e, default[0])).unwrap_or(default[0]);
        let y = arr.get(1).map(|e| val_f32(e, default[1])).unwrap_or(default[1]);
        let z = arr.get(2).map(|e| val_f32(e, default[2])).unwrap_or(default[2]);
        return [x, y, z];
    }
    if let Some(n) = u.as_f64().filter(|n| n.is_finite()) {
        let f = n as f32;
        return [f, f, f];
    }
    default
}

/// Fast high-quality box downsampler to cap huge textures (e.g. 7600x5224 = 158MB,
/// or 7680x7920 spritesheets = 243MB!) so GPU upload & memory stay ultra lean and fast.
fn downsample_if_huge(tex: &mut DecodedTex, max_edge: u32) {
    if max_edge < 256 {
        return;
    }
    // Keep normal spritesheets (<= 4096) razor sharp; only shrink giant atlas pages.
    let cap = if tex.frames.is_empty() {
        max_edge
    } else {
        max_edge.max(2048)
    };
    while tex.width.max(tex.height) > cap && tex.width >= 2 && tex.height >= 2 {
        let old_w = tex.width;
        let old_h = tex.height;
        let nw = (tex.width / 2).max(1);
        let nh = (tex.height / 2).max(1);
        let sw = old_w as usize;
        let mut out = vec![0u8; (nw as usize) * (nh as usize) * 4];
        for y in 0..nh as usize {
            let sy = y * 2;
            let sy1 = (sy + 1).min(old_h as usize - 1);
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
        if !tex.frames.is_empty() {
            let fx = nw as f32 / old_w as f32;
            let fy = nh as f32 / old_h as f32;
            for f in &mut tex.frames {
                f.x *= fx;
                f.y *= fy;
                f.width_x *= fx;
                f.width_y *= fy;
                f.height_x *= fx;
                f.height_y *= fy;
            }
        }
        tex.width = nw;
        tex.height = nh;
        tex.rgba = out;
    }
}

fn resolve_tex_bytes(src: &AssetSource, raw_name: &str) -> Option<Vec<u8>> {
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

fn solid_effects_safe(obj: &Value, color: [f32; 3], size: [f32; 2], scale: [f32; 2], proj: [f32; 2], alpha: f32) -> bool {
    let Some(list) = obj["effects"].as_array() else {
        return true;
    };
    let mut all_known = true;
    for fx in list {
        if !val_bool(&fx["visible"], true) {
            continue;
        }
        let file = val_str(&fx["file"]).unwrap_or("").to_ascii_lowercase();
        let known = file.contains("opacity")
            || file.contains("tint")
            || file.contains("scroll")
            || file.contains("colorkey")
            || file.contains("rounded_mask")
            || file.contains("blur")
            || file.contains("waterwave")
            || file.contains("waterripple")
            || file.contains("foliagesway")
            || file.contains("shake")
            || file.contains("spin")
            || file.contains("pulse")
            || file.contains("godrays")
            || file.contains("shine")
            || file.contains("xray")
            || file.contains("clipping_mask");
        if !known {
            all_known = false;
            break;
        }
    }
    if all_known {
        return true;
    }
    // Only allow a solid layer with an unsupported effect when it is clearly an opaque full-canvas dark backdrop.
    let lum = 0.299 * color[0] + 0.587 * color[1] + 0.114 * color[2];
    let covers_canvas =
        (size[0] * scale[0]).abs() >= proj[0] * 0.9 && (size[1] * scale[1]).abs() >= proj[1] * 0.9;
    lum < 0.5 && alpha >= 0.95 && covers_canvas
}

fn white_1x1_tex() -> DecodedTex {
    DecodedTex {
        width: 1,
        height: 1,
        rgba: vec![255, 255, 255, 255],
        gif_width: 0,
        gif_height: 0,
        frames: Vec::new(),
    }
}

unsafe fn parse_effects(src: &AssetSource, obj: &Value) -> (Vec<EffectSpec>, f32) {
    let mut out = Vec::new();
    let mut extra_alpha = 1.0f32;
    let Some(list) = obj["effects"].as_array() else {
        return (out, extra_alpha);
    };
    for fx in list {
        if !val_bool(&fx["visible"], true) {
            continue;
        }
        let file = val_str(&fx["file"]).unwrap_or("").to_ascii_lowercase();
        let passes = fx["passes"].as_array();
        let pass0 = passes.and_then(|a| a.first());
        let pass1 = passes.and_then(|a| a.get(1));
        let constants = pass0.map(|p| &p["constantshadervalues"]);
        let constants1 = pass1.map(|p| &p["constantshadervalues"]);
        let texs = pass0.and_then(|p| p["textures"].as_array());

        let find_mask = || -> Option<DecodedTex> {
            let arr = texs?;
            for item in arr.iter().skip(1) {
                if let Some(s) = val_str(item) {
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
            let rx = rep[0].max(0.1);
            let ry = rep[1].max(0.1);
            if sx.abs() > 1e-4 || sy.abs() > 1e-4 || (rx - 1.0).abs() > 1e-3 || (ry - 1.0).abs() > 1e-3 {
                out.push(EffectSpec::Scroll {
                    speed_x: sx,
                    speed_y: sy,
                    repeat_x: rx,
                    repeat_y: ry,
                });
            }
        } else if file.contains("waterwave") || file.contains("waterripple") {
            let c = constants.unwrap_or(&Value::Null);
            let speed = val_f32(&c["speed"], val_f32(&c["animationspeed"], 5.0));
            let scale = val_f32(&c["scale"], val_f32(&c["scrollscale"], 20.0));
            let strength = val_f32(&c["strength"], val_f32(&c["ratio"], 0.1));
            let direction = val_f32(&c["direction"], 0.0);
            let mask = texs
                .and_then(|arr| arr.get(1))
                .and_then(val_str)
                .and_then(|s| load_mask(src, s))
                .or_else(find_mask);
            out.push(EffectSpec::WaterWaves {
                speed: speed.clamp(0.01, 25.0),
                scale: scale.clamp(0.005, 250.0),
                strength: strength.clamp(0.005, 0.5),
                direction,
                mask,
            });
        } else if file.contains("foliagesway") || file.contains("shake") {
            let c = constants.unwrap_or(&Value::Null);
            let speed = val_f32(&c["speeduv"], val_f32(&c["speed"], 2.0));
            let strength = val_f32(&c["strength"], 0.15);
            let scale = val_f32(&c["scale"], 0.08);
            let phase = val_f32(&c["phase"], 0.0);
            out.push(EffectSpec::Sway {
                speed: speed.clamp(0.1, 10.0),
                strength: strength.clamp(0.01, 0.6),
                scale: scale.clamp(0.01, 1.0),
                phase,
                mask: find_mask(),
            });
        } else if file.contains("spin") {
            let c = constants.unwrap_or(&Value::Null);
            let speed = val_f32(&c["speed"], 0.5);
            out.push(EffectSpec::Spin { speed });
        } else if file.contains("pulse") {
            let c = constants.unwrap_or(&Value::Null);
            let speed = val_f32(&c["speed"], 1.5);
            let min_a = parse_vec2(&c["bounds"], [0.5, 1.0])[0].clamp(0.1, 0.95);
            out.push(EffectSpec::Pulse {
                speed,
                min_alpha: min_a,
            });
        } else if file.contains("godrays") || file.contains("shine") {
            let c = constants.unwrap_or(&Value::Null);
            let c1 = constants1.unwrap_or(&Value::Null);
            // In WE's 5-pass godrays/shine effects, raythreshold lives in pass 0 and rayintensity in pass 1.
            let intensity = val_f32(
                &c1["rayintensity"],
                val_f32(&c["rayintensity"], val_f32(&c["intensity"], 0.14)),
            )
            .clamp(0.02, 0.35);
            let threshold = val_f32(&c["raythreshold"], 0.80).clamp(0.3, 0.98);
            out.push(EffectSpec::GodRays {
                intensity,
                threshold,
                mask: find_mask(),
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
            extra_alpha *= val_f32(&c["alpha"], 1.0).clamp(0.0, 1.0);
            if let Some(mask) = find_mask() {
                out.push(EffectSpec::OpacityMask { mask });
            }
        } else if file.contains("rounded_mask") {
            let c = constants.unwrap_or(&Value::Null);
            let radius = val_f32(&c["Radius"], val_f32(&c["radius"], 0.5)).clamp(0.0, 1.0);
            let size = parse_vec2(&c["Size"], parse_vec2(&c["size"], [1.0, 1.0]));
            let softness = val_f32(&c["Softness"], val_f32(&c["softness"], 0.0)).clamp(0.0, 2.0);
            let opacity = val_f32(&c["ui_editor_properties_opacity"], 1.0).clamp(0.0, 1.0);
            out.push(EffectSpec::RoundedMask {
                radius,
                size: [size[0].clamp(0.01, 2.0), size[1].clamp(0.01, 2.0)],
                softness,
                opacity,
            });
        } else if file.contains("xray") {
            let c = constants.unwrap_or(&Value::Null);
            let radius = val_f32(&c["size"], val_f32(&c["radius"], 0.18)).clamp(0.05, 0.6);
            let feather = val_f32(&c["feather"], 0.05).clamp(0.01, 0.3);
            // X-Ray reveal image lives strictly in slot 1 (g_Texture1); slot 2/3 are halo/mask textures.
            let reveal_tex = texs
                .and_then(|arr| arr.get(1))
                .and_then(val_str)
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
    (out, extra_alpha)
}

type Mat2D = [f32; 6]; // [a, b, tx, c, d, ty]: x' = a*x + b*y + tx, y' = c*x + d*y + ty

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

fn mat_point(m: Mat2D, p: [f32; 2]) -> [f32; 2] {
    [m[0] * p[0] + m[1] * p[1] + m[2], m[3] * p[0] + m[4] * p[1] + m[5]]
}

fn mat_vec(m: Mat2D, v: [f32; 2]) -> [f32; 2] {
    [m[0] * v[0] + m[1] * v[1], m[3] * v[0] + m[4] * v[1]]
}

#[derive(Clone, Debug)]
struct ObjTransform {
    local: Mat2D,
    parent: Option<i64>,
    visible: bool,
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
        .any(|o| val_str(&o["image"]).is_some_and(|s| !s.is_empty()));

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
        let id = val_i64(&obj["id"]).unwrap_or(-(idx as i64) - 1);
        let parent = val_i64(&obj["parent"]);
        let default_origin = if parent.is_some() {
            [0.0, 0.0, 0.0]
        } else {
            [proj_width * 0.5, proj_height * 0.5, 0.0]
        };
        let origin3 = parse_vec3(&obj["origin"], default_origin);
        let scale3 = parse_vec3(&obj["scale"], [1.0, 1.0, 1.0]);
        let angles3 = parse_vec3(&obj["angles"], [0.0, 0.0, 0.0]);
        let visible = val_bool(&obj["visible"], true);
        if let Some(img) = val_str(&obj["image"]).filter(|s| !s.is_empty()) {
            obj_images.insert(id, img.to_string());
        }
        if let (Some(pid), Some(att)) = (parent, val_str(&obj["attachment"]).filter(|s| !s.is_empty())) {
            needed_attachments.push((id, pid, att.to_string()));
        }
        transforms.insert(
            id,
            ObjTransform {
                local: mat_from_trs([origin3[0], origin3[1]], [scale3[0], scale3[1]], angles3[2]),
                parent,
                visible,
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
                let puppet_path = val_str(&mj["puppet"])?;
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
    let mut sounds = Vec::new();
    let mut effect_count = 0usize;
    let mut animated_layers = 0usize;
    let mut has_xray = false;
    // Keep source dimensions independent of preview/desktop texture limits.
    let mut tex_cache: HashMap<String, (DecodedTex, f32, f32)> = HashMap::new();

    for (idx, obj) in objects.iter().enumerate() {
        let id = val_i64(&obj["id"]).unwrap_or(-(idx as i64) - 1);
        let (vis, world) = resolve_world_transform(id, &transforms, &attachments, 0);
        if !vis {
            continue;
        }

        if let Some(snd_arr) = obj["sound"].as_array() {
            let vol = val_f32(&obj["volume"], 1.0).clamp(0.0, 1.0);
            for s in snd_arr {
                if let Some(path) = val_str(s) {
                    if !path.is_empty() && !sounds.iter().any(|x: &SceneSound| x.entry_path == path) {
                        sounds.push(SceneSound {
                            entry_path: path.to_string(),
                            volume: vol,
                        });
                    }
                }
            }
        }

        if layers.len() >= max_layers {
            continue;
        }

        let Some(model_ref) = val_str(&obj["image"]) else {
            continue;
        };
        if model_ref.is_empty() {
            continue;
        }
        let low_ref = model_ref.to_ascii_lowercase();
        if low_ref.contains("placeholder") {
            continue;
        }

        let model_json: Option<Value> = src
            .read_text(model_ref)
            .and_then(|s| serde_json::from_str(&s).ok());
        let is_solid = low_ref.contains("solidlayer")
            || model_json
                .as_ref()
                .and_then(|m| m.get("solidlayer"))
                .is_some_and(|v| val_bool(v, false));

        let alpha = val_f32(&obj["alpha"], 1.0).clamp(0.0, 1.0);
        let color = parse_vec3(&obj["color"], [1.0, 1.0, 1.0]);
        let brightness = val_f32(&obj["brightness"], 1.0).clamp(0.0, 4.0);
        let parallax_depth = parse_vec2(&obj["parallaxDepth"], [1.0, 1.0]);
        if alpha <= 0.005 {
            continue;
        }

        let solid_size = parse_vec2(&obj["size"], [256.0, 256.0]);
        let solid_scale = parse_vec2(&obj["scale"], [1.0, 1.0]);
        let (mut texture, orig_w, orig_h, mat_blend, puppet_bytes) = if is_solid {
            if !solid_effects_safe(obj, color, solid_size, solid_scale, [proj_width, proj_height], alpha) {
                continue;
            }
            (white_1x1_tex(), 256.0f32, 256.0f32, None, None)
        } else {
            let mat_ref = model_json
                .as_ref()
                .and_then(|m| val_str(&m["material"]))
                .map(|s| s.to_string())
                .unwrap_or_else(|| {
                    let norm = model_ref.replace('\\', "/");
                    if norm.len() >= 7 && norm[..7].eq_ignore_ascii_case("models/") {
                        format!("materials/{}", &norm[7..])
                    } else {
                        norm
                    }
                });

            let mat_json: Option<Value> = src
                .read_text(&mat_ref)
                .and_then(|s| serde_json::from_str(&s).ok());

            let pass0 = mat_json
                .as_ref()
                .and_then(|m| m["passes"].as_array())
                .and_then(|a| a.first());
            let tex_arr = pass0.and_then(|p| p["textures"].as_array());
            let shader = pass0
                .and_then(|p| val_str(&p["shader"]))
                .map(|s| s.to_ascii_lowercase());
            // Multi-layer `flowimage` materials store a flow vector map in slot 0 rather than albedo.
            if shader.as_deref() == Some("flowimage")
                && tex_arr.is_some_and(|t| t.len() >= 3)
            {
                continue;
            }
            let tex_name = tex_arr
                .and_then(|t| t.first())
                .and_then(val_str)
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
            if tex_name.starts_with("_rt_") || tex_name.to_ascii_lowercase().contains("placeholder")
            {
                continue;
            }

            let (decoded, ow, oh) = if let Some(cached) = tex_cache.get(&tex_name) {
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
            };
            let mb = pass0
                .and_then(|p| val_str(&p["blending"]))
                .map(|s| s.to_ascii_lowercase());
            let pb = model_json
                .as_ref()
                .and_then(|m| val_str(&m["puppet"]))
                .and_then(|path| src.read_bytes(path));
            (decoded, ow, oh, mb, pb)
        };

        let model_w = model_json
            .as_ref()
            .and_then(|m| m.get("width"))
            .map(|v| val_f32(v, orig_w))
            .filter(|v| *v > 0.0);
        let model_h = model_json
            .as_ref()
            .and_then(|m| m.get("height"))
            .map(|v| val_f32(v, orig_h))
            .filter(|v| *v > 0.0);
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
        let puppet_moved = puppet_bytes
            .as_deref()
            .is_some_and(|bytes| puppet::bake(bytes, &mut texture, [orig_w, orig_h], false) == Some(true));

        let alignment = val_str(&obj["alignment"]).unwrap_or("center");
        let align_local = local_alignment_offset(size, alignment);
        let origin = mat_point(world, align_local);
        let half_x = mat_vec(world, [size[0] * 0.5, 0.0]);
        let half_y = mat_vec(world, [0.0, size[1] * 0.5]);

        let mut blend = match mat_blend.as_deref().unwrap_or("translucent") {
            "additive" => BlendMode::Additive,
            "normal" => BlendMode::Normal,
            "screen" => BlendMode::Screen,
            "multiply" => BlendMode::Multiply,
            _ => BlendMode::Translucent,
        };
        if matches!(blend, BlendMode::Translucent) {
            match val_i64(&obj["colorBlendMode"]).unwrap_or(0) {
                2 => blend = BlendMode::Multiply,
                7 => blend = BlendMode::Screen,
                9 | 31 => blend = BlendMode::Additive,
                _ => {}
            }
        }

        let (mut effects, fx_alpha) = parse_effects(&src, obj);
        let alpha = (alpha * fx_alpha).clamp(0.0, 1.0);
        if alpha <= 0.005 {
            continue;
        }
        if puppet_moved {
            if let Some(bytes) = puppet_bytes.as_deref() {
                for fx in &mut effects {
                    let mask = match fx {
                        EffectSpec::WaterWaves { mask, .. }
                        | EffectSpec::Sway { mask, .. }
                        | EffectSpec::GodRays { mask, .. } => mask.as_mut(),
                        EffectSpec::OpacityMask { mask } => Some(mask),
                        _ => None,
                    };
                    if let Some(m) = mask {
                        let _ = puppet::bake(bytes, m, [orig_w, orig_h], true);
                    }
                }
            }
        }
        if effects.iter().any(|e| matches!(e, EffectSpec::XRay { .. })) {
            has_xray = true;
        }
        effect_count += effects.len();
        if !texture.frames.is_empty() {
            animated_layers += 1;
        }

        layers.push(SceneLayer {
            texture,
            origin,
            half_x,
            half_y,
            alpha,
            color,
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
        sounds,
        effect_count,
        animated_layers,
        has_xray,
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

    for layer in &scene.layers {
        let cx = off_x + layer.origin[0] * sx;
        let cy = off_y + (scene.proj_height - layer.origin[1]) * sy;
        let hx_x = layer.half_x[0] * sx;
        let hx_y = -layer.half_x[1] * sy;
        let hy_x = layer.half_y[0] * sx;
        let hy_y = -layer.half_y[1] * sy;
        let det = hx_x * hy_y - hx_y * hy_x;
        if det.abs() < 0.25 {
            continue;
        }
        let inv_det = 1.0 / det;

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

        let ext_x = hx_x.abs() + hy_x.abs();
        let ext_y = hx_y.abs() + hy_y.abs();
        let x_min = ((cx - ext_x).floor() as isize).clamp(0, w as isize) as usize;
        let x_max = ((cx + ext_x).ceil() as isize).clamp(0, w as isize) as usize;
        let y_min = ((cy - ext_y).floor() as isize).clamp(0, h as isize) as usize;
        let y_max = ((cy + ext_y).ceil() as isize).clamp(0, h as isize) as usize;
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
            EffectSpec::OpacityMask { mask } => Some(mask),
            _ => None,
        });
        let rounded_mask = layer.effects.iter().find_map(|e| match e {
            EffectSpec::RoundedMask {
                radius,
                size,
                softness,
                opacity,
            } => Some((*radius, *size, *softness, *opacity)),
            _ => None,
        });
        let scroll_rep = layer.effects.iter().find_map(|e| match e {
            EffectSpec::Scroll {
                repeat_x, repeat_y, ..
            } => Some((*repeat_x, *repeat_y)),
            _ => None,
        });
        let layer_w = layer.half_x[0].hypot(layer.half_x[1]).mul_add(2.0, 0.0).max(1.0);
        let layer_h = layer.half_y[0].hypot(layer.half_y[1]).mul_add(2.0, 0.0).max(1.0);
        let layer_max = layer_w.max(layer_h);
        let opaque_normal = matches!(layer.blend, BlendMode::Normal)
            && colorkey.is_none()
            && op_mask.is_none()
            && rounded_mask.is_none()
            && layer.alpha >= 0.99;

        let tex = &layer.texture;
        if tex.width == 0 || tex.height == 0 {
            continue;
        }

        for py in y_min..y_max {
            let dy = (py as f32 + 0.5) - cy;
            for px in x_min..x_max {
                let dx = (px as f32 + 0.5) - cx;
                let clx = (dx * hy_y - dy * hy_x) * inv_det;
                let cly = (hx_x * dy - hx_y * dx) * inv_det;
                if clx < -1.0 || clx > 1.0 || cly < -1.0 || cly > 1.0 {
                    continue;
                }
                let lu = (clx + 1.0) * 0.5;
                let lv = (1.0 - cly) * 0.5;
                let (su, sv) = if let Some((rx, ry)) = scroll_rep {
                    ((lu * rx).rem_euclid(1.0), (lv * ry).rem_euclid(1.0))
                } else {
                    (lu, lv)
                };
                let u = (u0 + su * du_x + sv * dv_x).clamp(0.0, 0.9999);
                let v = (v0 + su * du_y + sv * dv_y).clamp(0.0, 0.9999);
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
                if let Some((radius, rsz, softness, rm_op)) = rounded_mask {
                    let p_x = ((lu - 0.5) * (layer_w / layer_max)).abs();
                    let p_y = ((lv - 0.5) * (layer_h / layer_max)).abs();
                    let hs_x = (layer_w / layer_max) * rsz[0] * 0.5;
                    let hs_y = (layer_h / layer_max) * rsz[1] * 0.5;
                    let rad = radius.clamp(0.0, 1.0) * hs_x.min(hs_y);
                    let qx = p_x - hs_x + rad;
                    let qy = p_y - hs_y + rad;
                    let d = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - rad;
                    let aa = (softness.max(0.0) * 2.0 + 1.5) / layer_max;
                    let st = ((d + aa) / (aa + 0.0001)).clamp(0.0, 1.0);
                    let rm = 1.0 - st * st * (3.0 - 2.0 * st);
                    a *= 1.0 + (rm - 1.0) * rm_op;
                }

                a *= layer.alpha;
                if !opaque_normal && a <= 0.004 {
                    continue;
                }
                r = (r * layer.color[0] * layer.brightness).clamp(0.0, 1.0);
                g = (g * layer.color[1] * layer.brightness).clamp(0.0, 1.0);
                b = (b * layer.color[2] * layer.brightness).clamp(0.0, 1.0);

                let dst = (py * w + px) * 4;
                match layer.blend {
                    BlendMode::Normal if opaque_normal => {
                        buf[dst] = (b * 255.0) as u8;
                        buf[dst + 1] = (g * 255.0) as u8;
                        buf[dst + 2] = (r * 255.0) as u8;
                    }
                    BlendMode::Additive => {
                        buf[dst] = ((buf[dst] as f32) + b * a * 255.0).min(255.0) as u8;
                        buf[dst + 1] = ((buf[dst + 1] as f32) + g * a * 255.0).min(255.0) as u8;
                        buf[dst + 2] = ((buf[dst + 2] as f32) + r * a * 255.0).min(255.0) as u8;
                    }
                    BlendMode::Screen => {
                        let db = buf[dst] as f32 / 255.0;
                        let dg = buf[dst + 1] as f32 / 255.0;
                        let dr = buf[dst + 2] as f32 / 255.0;
                        let sb = b * a;
                        let sg = g * a;
                        let sr = r * a;
                        buf[dst] = ((db + sb * (1.0 - db)).clamp(0.0, 1.0) * 255.0) as u8;
                        buf[dst + 1] = ((dg + sg * (1.0 - dg)).clamp(0.0, 1.0) * 255.0) as u8;
                        buf[dst + 2] = ((dr + sr * (1.0 - dr)).clamp(0.0, 1.0) * 255.0) as u8;
                    }
                    BlendMode::Multiply => {
                        let db = buf[dst] as f32 / 255.0;
                        let dg = buf[dst + 1] as f32 / 255.0;
                        let dr = buf[dst + 2] as f32 / 255.0;
                        buf[dst] = ((db * (1.0 - a + b * a)).clamp(0.0, 1.0) * 255.0) as u8;
                        buf[dst + 1] = ((dg * (1.0 - a + g * a)).clamp(0.0, 1.0) * 255.0) as u8;
                        buf[dst + 2] = ((dr * (1.0 - a + r * a)).clamp(0.0, 1.0) * 255.0) as u8;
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
            },
        );
        map.insert(
            2,
            ObjTransform {
                local: mat_from_trs([0.0, 0.0], [-1.0, 1.0], 0.0),
                parent: Some(1),
                visible: true,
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
                }],
            }],
            sounds: Vec::new(),
            effect_count: 1,
            animated_layers: 0,
            has_xray: false,
        };
        let bgra = render_still_bgra(&sc, 40, 40, FitMode::Stretch);
        // Left side (x=4) masked out -> black; right side (x=36) visible -> red (BGRA[2]).
        assert!(bgra[(20 * 40 + 4) * 4 + 2] < 10);
        assert!(bgra[(20 * 40 + 36) * 4 + 2] > 240);
    }

    #[test]
    fn wrapped_props_solidlayer_effects_and_blending_unit() {
        // 1. Nested/object-wrapped values, numeric vectors, comma strings, string bools, and IDs.
        let v_nested = serde_json::json!({"user": "prop", "value": {"value": "10, 20 30"}});
        assert_eq!(parse_vec3(&v_nested, [0.0; 3]), [10.0, 20.0, 30.0]);
        assert_eq!(parse_vec3(&serde_json::json!({"value": 2.5}), [1.0; 3]), [2.5, 2.5, 2.5]);
        assert_eq!(parse_vec2(&serde_json::json!([3.0, 4.0]), [1.0; 2]), [3.0, 4.0]);
        assert_eq!(val_i64(&serde_json::json!({"value": "42"})), Some(42));
        assert!(!val_bool(&serde_json::json!({"value": "false"}), true));
        assert!(val_bool(&serde_json::json!({"value": "1"}), false));

        // 2. Solidlayer + wrapped visible/color/scale/parent + opacity alpha + godrays pass1 + scroll repeat.
        let dir = std::env::temp_dir().join(format!("fw-scene-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("models/util")).unwrap();
        std::fs::write(
            dir.join("models/util/solidlayer.json"),
            r#"{"material":"materials/util/solidlayer.json","solidlayer":true}"#,
        )
        .unwrap();
        let scene_json = r#"{
            "general": {
                "orthogonalprojection": {"width": 100, "height": 100},
                "clearcolor": "0.7 0.7 0.7"
            },
            "objects": [
                {
                    "id": 1,
                    "image": {"value": "models/util/solidlayer.json"},
                    "origin": {"value": "50 50 0"},
                    "size": "100 100",
                    "scale": 1,
                    "color": {"value": "0.2 0.0 0.4"},
                    "visible": {"value": true}
                },
                {
                    "id": 2,
                    "image": "models/util/solidlayer.json",
                    "origin": "50 50 0",
                    "size": "60 60",
                    "color": "1 1 1",
                    "effects": [
                        {"file": "effects/opacity/effect.json", "visible": true, "passes": [{"constantshadervalues": {"alpha": 0.5}}]},
                        {"file": "effects/workshop/3083593512/rounded_mask/effect.json", "visible": true, "passes": [{"constantshadervalues": {"Radius": 0.8, "Size": "1 1", "Softness": 0.0, "ui_editor_properties_opacity": 1.0}}]},
                        {"file": "effects/godrays/effect.json", "visible": true, "passes": [{"constantshadervalues": {"raythreshold": 0.6}}, {"constantshadervalues": {"rayintensity": 0.07}}]}
                    ]
                },
                {
                    "id": 3,
                    "image": "models/util/solidlayer.json",
                    "origin": "50 50 0",
                    "size": "80 80",
                    "color": "1 1 1",
                    "effects": [
                        {"file": "effects/workshop/999/custom_audio_bars/effect.json", "visible": true}
                    ]
                },
                {
                    "id": 4,
                    "image": "models/util/solidlayer.json",
                    "origin": "50 50 0",
                    "size": "100 100",
                    "color": "1 0 0",
                    "visible": {"value": false}
                }
            ]
        }"#;
        std::fs::write(dir.join("scene.json"), format!("\u{feff}{scene_json}")).unwrap();
        let sc = unsafe { load_scene(&dir, "scene.json", None, 32, 512).unwrap() };
        let _ = std::fs::remove_dir_all(&dir);
        // Layer 3 (white solid with unknown procedural shader) and Layer 4 (visible=false) must be skipped.
        assert_eq!(sc.layers.len(), 2);
        assert!((sc.layers[1].alpha - 0.5).abs() < 1e-4);
        assert!(sc.layers[1].effects.iter().any(|e| matches!(e, EffectSpec::GodRays { intensity, threshold, .. } if (*intensity - 0.07).abs() < 1e-4 && (*threshold - 0.6).abs() < 1e-4)));
        let bgra = render_still_bgra(&sc, 100, 100, FitMode::Stretch);
        // Corner (2, 2): purple backdrop (0.2, 0.0, 0.4) -> BGRA ~ (102, 0, 51), NOT clearcolor gray (178)!
        let corner = &bgra[(2 * 100 + 2) * 4..(2 * 100 + 2) * 4 + 4];
        assert!(corner[2] > 35 && corner[2] < 70 && corner[1] < 10 && corner[0] > 85);
        // Just inside square box corner (21, 21) is clipped out by RoundedMask -> still purple backdrop!
        let clipped = &bgra[(21 * 100 + 21) * 4..(21 * 100 + 21) * 4 + 4];
        assert!(clipped[1] < 15 && clipped[0] > 85);
        // Center (50, 50) blends white at alpha=0.5 over purple -> bright lavender!
        let center = &bgra[(50 * 100 + 50) * 4..(50 * 100 + 50) * 4 + 4];
        assert!(center[2] > 140 && center[1] > 115 && center[0] > 165);

        // 3. Downsampling giant spritesheet scales frame coordinates proportionally.
        let mut big = DecodedTex {
            width: 512,
            height: 512,
            rgba: vec![200u8; 512 * 512 * 4],
            gif_width: 64,
            gif_height: 64,
            frames: vec![crate::tex::SpriteFrame {
                frametime: 0.1,
                x: 128.0,
                y: 256.0,
                width_x: 64.0,
                width_y: 0.0,
                height_x: 0.0,
                height_y: 64.0,
            }],
        };
        downsample_if_huge(&mut big, 256);
        assert_eq!((big.width, big.height), (512, 512)); // capped at max_edge.max(2048)

        let mut huge = DecodedTex {
            width: 4096,
            height: 4096,
            rgba: vec![200u8; 4096 * 4096 * 4],
            gif_width: 128,
            gif_height: 128,
            frames: vec![crate::tex::SpriteFrame {
                frametime: 0.1,
                x: 1024.0,
                y: 2048.0,
                width_x: 512.0,
                width_y: 0.0,
                height_x: 0.0,
                height_y: 512.0,
            }],
        };
        downsample_if_huge(&mut huge, 1024);
        assert_eq!((huge.width, huge.height), (2048, 2048));
        assert!((huge.frames[0].x - 512.0).abs() < 1e-3);
        assert!((huge.frames[0].y - 1024.0).abs() < 1e-3);
        assert!((huge.frames[0].width_x - 256.0).abs() < 1e-3);

        // 4. Screen & Multiply blend modes + Scroll repeat in render_still_bgra.
        let make_single = |bg: [f32; 3], fg: [u8; 4], blend: BlendMode| LoadedScene {
            proj_width: 20.0,
            proj_height: 20.0,
            clear_color: bg,
            parallax_enabled: false,
            parallax_amount: 0.0,
            parallax_mouse: 0.0,
            layers: vec![SceneLayer {
                texture: DecodedTex {
                    width: 2,
                    height: 1,
                    rgba: [fg[0], fg[1], fg[2], fg[3], fg[0], fg[1], fg[2], fg[3]].to_vec(),
                    gif_width: 0,
                    gif_height: 0,
                    frames: Vec::new(),
                },
                origin: [10.0, 10.0],
                half_x: [10.0, 0.0],
                half_y: [0.0, 10.0],
                alpha: 1.0,
                color: [1.0, 1.0, 1.0],
                brightness: 1.0,
                parallax_depth: [1.0, 1.0],
                blend,
                effects: Vec::new(),
            }],
            sounds: Vec::new(),
            effect_count: 0,
            animated_layers: 0,
            has_xray: false,
        };
        let scr = render_still_bgra(&make_single([0.5, 0.5, 0.5], [128, 128, 128, 255], BlendMode::Screen), 8, 8, FitMode::Stretch);
        // Screen(0.5, 0.5) = 0.75 -> ~191
        assert!((scr[0] as i32 - 191).abs() <= 2);
        let mul = render_still_bgra(&make_single([0.5, 0.5, 0.5], [128, 128, 128, 255], BlendMode::Multiply), 8, 8, FitMode::Stretch);
        // Multiply(0.5, 0.5) = 0.25 -> ~64
        assert!((mul[0] as i32 - 64).abs() <= 2);

        // 5. Multi-layer `flowimage` material (flow map in slot 0) must be skipped so backdrop shows through.
        let dir2 = std::env::temp_dir().join(format!("fw-scene-flow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir2);
        std::fs::create_dir_all(dir2.join("models/util")).unwrap();
        std::fs::create_dir_all(dir2.join("models")).unwrap();
        std::fs::create_dir_all(dir2.join("materials")).unwrap();
        std::fs::write(dir2.join("models/util/solidlayer.json"), r#"{"material":"materials/util/solidlayer.json","solidlayer":true}"#).unwrap();
        std::fs::write(dir2.join("models/flow.json"), r#"{"material":"materials/flow.json"}"#).unwrap();
        std::fs::write(dir2.join("materials/flow.json"), r#"{"passes":[{"shader":"flowimage","blending":"translucent","textures":["flowmask","layer2","layer1","layer0"]}]}"#).unwrap();
        std::fs::write(dir2.join("scene.json"), r#"{
            "general":{"orthogonalprojection":{"width":100,"height":100},"clearcolor":"0 0 0"},
            "objects":[
                {"id":1,"image":"models/util/solidlayer.json","origin":"50 50 0","size":"100 100","color":"0 0.5 1"},
                {"id":2,"image":"models/flow.json","origin":"50 50 0","size":"100 100"}
            ]
        }"#).unwrap();
        let sc2 = unsafe { load_scene(&dir2, "scene.json", None, 32, 512).unwrap() };
        let _ = std::fs::remove_dir_all(&dir2);
        assert_eq!(sc2.layers.len(), 1);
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

            GdiplusShutdown(token);
            CoUninitialize();
        }
    }
}
