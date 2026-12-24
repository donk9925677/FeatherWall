//! Wallpaper Engine 2D particle system parser and lightweight CPU simulator.
use crate::{
    pkg::AssetSource,
    scene::{BlendMode, Mat2D, mat_point, mat_vec, parse_vec3, val_f32, val_i32},
    tex::{self, DecodedTex},
};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub enum EmitterShape {
    Sphere {
        origin: [f32; 2],
        dist_min: f32,
        dist_max: f32,
        directions: [f32; 2],
        sign: [f32; 2],
    },
    Box {
        origin: [f32; 2],
        dist_min: [f32; 2],
        dist_max: [f32; 2],
        directions: [f32; 2],
    },
}

#[derive(Clone, Debug)]
pub struct ParticleEmitterCfg {
    pub shape: EmitterShape,
    pub rate: f32,
    pub instantaneous: u32,
}

#[derive(Clone, Debug)]
pub struct ParticleSystem {
    pub draw_order: usize,
    pub texture: DecodedTex,
    pub blend: BlendMode,
    pub overbright: f32,
    pub world: Mat2D,
    pub follow_mouse: bool,
    pub max_count: usize,
    pub start_time: f32,
    pub trail_length: f32, // > 0 for spritetrail / rope
    pub alpha_scale: f32,
    pub color_override: Option<[f32; 3]>,
    pub size_scale: f32,
    pub speed_scale: f32,
    pub life_scale: f32,
    pub rate_scale: f32,
    pub emitters: Vec<ParticleEmitterCfg>,
    // Initializers
    pub life_min: f32,
    pub life_max: f32,
    pub size_min: f32,
    pub size_max: f32,
    pub size_exp: f32,
    pub alpha_min: f32,
    pub alpha_max: f32,
    pub color_min: [f32; 3],
    pub color_max: [f32; 3],
    pub vel_min: [f32; 2],
    pub vel_max: [f32; 2],
    pub turb_vel: Option<(f32, f32, f32, f32)>, // (speed_min, speed_max, scale, offset)
    pub rot_min: f32,
    pub rot_max: f32,
    pub ang_vel_min: f32,
    pub ang_vel_max: f32,
    // Operators
    pub drag: f32,
    pub gravity: [f32; 2],
    pub ang_drag: f32,
    pub ang_force: f32,
    pub fade_in: f32,
    pub fade_out: f32,
    pub size_change: Option<(f32, f32, f32, f32)>, // (start_t, end_t, start_v, end_v)
    pub color_change: Option<(f32, f32, [f32; 3], [f32; 3])>,
    pub osc_alpha: Option<(f32, f32, f32, f32)>, // (freq_min, freq_max, scale_min, scale_max)
    pub osc_size: Option<(f32, f32, f32, f32)>,
    pub osc_pos: Option<(f32, f32, f32, f32, [f32; 2])>, // (freq_min, freq_max, scale_min, scale_max, mask)
    pub turbulence: Option<(f32, f32, f32, f32, [f32; 2])>, // (speed_min, speed_max, scale, timescale, mask)
    pub attract: Option<([f32; 2], f32, f32)>, // (origin, scale, threshold)
}

#[derive(Clone, Copy, Debug)]
pub struct Particle {
    pub pos: [f32; 2], // local to particle system
    pub vel: [f32; 2],
    pub age: f32,
    pub life: f32,
    pub base_size: f32,
    pub base_alpha: f32,
    pub base_color: [f32; 3],
    pub rot: f32,
    pub ang_vel: f32,
    pub seed: f32,
    pub osc_freq: f32,
    pub osc_phase: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct RenderedParticle {
    pub world_pos: [f32; 2],
    pub half_x: [f32; 2],
    pub half_y: [f32; 2],
    pub color: [f32; 4],
    pub uv: [f32; 6], // (u0, v0, du_x, du_y, dv_x, dv_y)
}

pub struct ParticleSim {
    pub cfg: ParticleSystem,
    pub particles: Vec<Particle>,
    emit_accum: Vec<f32>,
    did_burst: bool,
    rng: u64,
    time: f32,
    last_mouse_world: Option<[f32; 2]>,
}

impl ParticleSim {
    pub fn new(cfg: ParticleSystem, seed: u64) -> Self {
        let n_emit = cfg.emitters.len();
        let cap = cfg.max_count;
        let mut sim = Self {
            cfg,
            particles: Vec::with_capacity(cap.min(256)),
            emit_accum: vec![0.0; n_emit],
            did_burst: false,
            rng: seed ^ 0x9e37_79b9_7f4a_7c15,
            time: 0.0,
            last_mouse_world: None,
        };
        if !sim.cfg.follow_mouse {
            let warm = sim.cfg.start_time.clamp(0.0, 12.0);
            let steps = (warm / 0.05).round() as usize;
            for _ in 0..steps {
                sim.step(0.05, None);
            }
            // If starttime==0 and system has steady emitters, pre-warm briefly so t=0 isn't empty.
            if steps == 0 && sim.cfg.emitters.iter().any(|e| e.rate > 0.0) {
                for _ in 0..24 {
                    sim.step(0.05, None);
                }
            }
        }
        sim
    }

    #[inline]
    fn next_f32(&mut self) -> f32 {
        self.rng = self
            .rng
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.rng >> 40) as u32) as f32 / ((1u32 << 24) as f32)
    }

    #[inline]
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        let a = lo.min(hi);
        let b = lo.max(hi);
        a + (b - a) * self.next_f32()
    }

    fn spawn_one(&mut self, shape: &EmitterShape, mouse_local: Option<[f32; 2]>) {
        if self.particles.len() >= self.cfg.max_count {
            return;
        }
        let pos = if let Some(ml) = mouse_local {
            let a = self.range(0.0, std::f32::consts::TAU);
            let r = self.range(0.0, 14.0);
            [ml[0] + a.cos() * r, ml[1] + a.sin() * r]
        } else {
            match *shape {
                EmitterShape::Sphere {
                    origin,
                    dist_min,
                    dist_max,
                    directions,
                    sign,
                } => {
                    let a = self.range(0.0, std::f32::consts::TAU);
                    let r = self.range(dist_min, dist_max.max(dist_min));
                    let mut dx = a.cos() * r * directions[0];
                    let mut dy = a.sin() * r * directions[1];
                    if sign[0] > 0.5 {
                        dx = dx.abs();
                    } else if sign[0] < -0.5 {
                        dx = -dx.abs();
                    }
                    if sign[1] > 0.5 {
                        dy = dy.abs();
                    } else if sign[1] < -0.5 {
                        dy = -dy.abs();
                    }
                    [origin[0] + dx, origin[1] + dy]
                }
                EmitterShape::Box {
                    origin,
                    dist_min,
                    dist_max,
                    directions,
                } => {
                    let rx = self.range(-1.0, 1.0);
                    let ry = self.range(-1.0, 1.0);
                    let sx = if rx >= 0.0 { 1.0 } else { -1.0 };
                    let sy = if ry >= 0.0 { 1.0 } else { -1.0 };
                    let dx = sx * (dist_min[0] + (dist_max[0] - dist_min[0]).max(0.0) * rx.abs())
                        * directions[0];
                    let dy = sy * (dist_min[1] + (dist_max[1] - dist_min[1]).max(0.0) * ry.abs())
                        * directions[1];
                    [origin[0] + dx, origin[1] + dy]
                }
            }
        };

        let life = (self.range(self.cfg.life_min, self.cfg.life_max) * self.cfg.life_scale)
            .clamp(0.15, 60.0);
        let u = self.next_f32().powf(self.cfg.size_exp.max(0.1));
        let base_size = ((self.cfg.size_min + (self.cfg.size_max - self.cfg.size_min) * u)
            * self.cfg.size_scale)
            .clamp(1.0, 1400.0);
        let base_alpha =
            (self.range(self.cfg.alpha_min, self.cfg.alpha_max) * self.cfg.alpha_scale)
                .clamp(0.0, 2.0);
        let base_color = if let Some(co) = self.cfg.color_override {
            co
        } else {
            let t = self.next_f32();
            [
                self.cfg.color_min[0] + (self.cfg.color_max[0] - self.cfg.color_min[0]) * t,
                self.cfg.color_min[1] + (self.cfg.color_max[1] - self.cfg.color_min[1]) * t,
                self.cfg.color_min[2] + (self.cfg.color_max[2] - self.cfg.color_min[2]) * t,
            ]
        };

        let mut vx = self.range(self.cfg.vel_min[0], self.cfg.vel_max[0]);
        let mut vy = self.range(self.cfg.vel_min[1], self.cfg.vel_max[1]);
        if let Some((smin, smax, scale, offset)) = self.cfg.turb_vel {
            let ang = (pos[0] * scale * 0.01 + pos[1] * scale * 0.01 + self.time * 0.7 + offset)
                .sin()
                * std::f32::consts::PI
                + self.range(-0.9, 0.9);
            let spd = self.range(smin, smax);
            vx += ang.cos() * spd;
            vy += ang.sin() * spd;
        }
        vx *= self.cfg.speed_scale;
        vy *= self.cfg.speed_scale;

        let rot = self.range(self.cfg.rot_min, self.cfg.rot_max);
        let ang_vel = self.range(self.cfg.ang_vel_min, self.cfg.ang_vel_max) * self.cfg.speed_scale;
        let seed = self.next_f32();
        let osc_phase = self.range(0.0, std::f32::consts::TAU);
        let osc_freq = if let Some((f0, f1, _, _)) = self.cfg.osc_alpha {
            self.range(f0, f1)
        } else if let Some((f0, f1, _, _, _)) = self.cfg.osc_pos {
            self.range(f0, f1)
        } else {
            1.0
        };

        self.particles.push(Particle {
            pos,
            vel: [vx, vy],
            age: 0.0,
            life,
            base_size,
            base_alpha,
            base_color,
            rot,
            ang_vel,
            seed,
            osc_freq,
            osc_phase,
        });
    }

    pub fn step(&mut self, dt: f32, mouse_world: Option<[f32; 2]>) {
        let dt = dt.clamp(0.0, 0.1);
        if dt <= 1e-5 {
            return;
        }
        self.time += dt;

        // Determine mouse local coords if follow_mouse
        let mut mouse_local = None;
        let mut should_emit = !self.cfg.follow_mouse;
        if self.cfg.follow_mouse {
            if let Some(mw) = mouse_world {
                let moved = self
                    .last_mouse_world
                    .is_some_and(|p| (p[0] - mw[0]).hypot(p[1] - mw[1]) > 2.5);
                self.last_mouse_world = Some(mw);
                if moved {
                    // Inverse affine transform world -> local
                    let m = self.cfg.world;
                    let det = m[0] * m[4] - m[1] * m[3];
                    if det.abs() > 1e-5 {
                        let dx = mw[0] - m[2];
                        let dy = mw[1] - m[5];
                        mouse_local = Some([
                            (dx * m[4] - dy * m[1]) / det,
                            (m[0] * dy - m[3] * dx) / det,
                        ]);
                        should_emit = true;
                    }
                }
            }
        }

        // Emit new particles
        if should_emit {
            let emitters = self.cfg.emitters.clone();
            for (idx, em) in emitters.iter().enumerate() {
                if !self.did_burst && em.instantaneous > 0 {
                    let count = (em.instantaneous as usize).min(self.cfg.max_count);
                    for _ in 0..count {
                        self.spawn_one(&em.shape, mouse_local);
                    }
                }
                let rate = (em.rate * self.cfg.rate_scale).max(0.0);
                if rate > 0.0 {
                    self.emit_accum[idx] += rate * dt;
                    let to_spawn = (self.emit_accum[idx].floor() as usize).min(24);
                    self.emit_accum[idx] -= to_spawn as f32;
                    for _ in 0..to_spawn {
                        self.spawn_one(&em.shape, mouse_local);
                    }
                }
            }
            self.did_burst = true;
        }

        // Update living particles
        let drag_factor = (1.0 - self.cfg.drag * dt).clamp(0.0, 1.0);
        let ang_drag = (1.0 - self.cfg.ang_drag * dt).clamp(0.0, 1.0);
        let gx = self.cfg.gravity[0] * self.cfg.speed_scale;
        let gy = self.cfg.gravity[1] * self.cfg.speed_scale;
        let spd_s = self.cfg.speed_scale;
        let turb = self.cfg.turbulence;
        let osc_p = self.cfg.osc_pos;
        let attract = self.cfg.attract;
        let ang_f = self.cfg.ang_force;
        let t_now = self.time;

        let mut i = 0;
        while i < self.particles.len() {
            let p = &mut self.particles[i];
            p.age += dt;
            if p.age >= p.life {
                self.particles.swap_remove(i);
                continue;
            }
            p.vel[0] = (p.vel[0] + gx * dt) * drag_factor;
            p.vel[1] = (p.vel[1] + gy * dt) * drag_factor;

            if let Some((smin, smax, scale, tscale, mask)) = turb {
                let spd = (smin + (smax - smin) * p.seed) * spd_s * 0.35;
                let ph = t_now * (0.6 + tscale * 0.04) + p.osc_phase;
                let nx = (p.pos[1] * scale * 0.5 + ph).sin() * mask[0];
                let ny = (p.pos[0] * scale * 0.5 + ph * 1.17).cos() * mask[1];
                p.vel[0] += nx * spd * dt;
                p.vel[1] += ny * spd * dt;
            }
            if let Some((orig, scale, threshold)) = attract {
                let dx = orig[0] - p.pos[0];
                let dy = orig[1] - p.pos[1];
                let dist = dx.hypot(dy);
                if dist > 1.0 && (threshold <= 0.0 || dist < threshold * 4.0) {
                    let f = (scale * spd_s * dt) / dist.max(12.0);
                    p.vel[0] += (dx / dist) * f;
                    p.vel[1] += (dy / dist) * f;
                }
            }

            p.pos[0] += p.vel[0] * dt;
            p.pos[1] += p.vel[1] * dt;

            if let Some((_, _, smin, smax, mask)) = osc_p {
                let amp = smin + (smax - smin) * p.seed;
                let w = (t_now * p.osc_freq * std::f32::consts::TAU + p.osc_phase).cos();
                p.pos[0] += w * amp * mask[0] * dt * 0.8;
                p.pos[1] += w * amp * mask[1] * dt * 0.8;
            }

            p.ang_vel = (p.ang_vel + ang_f * dt) * ang_drag;
            p.rot += p.ang_vel * dt;
            i += 1;
        }
    }

    pub fn collect_quads(&self, out: &mut Vec<RenderedParticle>) {
        out.clear();
        let cfg = &self.cfg;
        let frames = &cfg.texture.frames;
        let tw = cfg.texture.width.max(1) as f32;
        let th = cfg.texture.height.max(1) as f32;
        let total_anim: f32 = frames.iter().map(|f| f.frametime.max(0.01)).sum();

        // Extract unit orientation basis (rotation + reflection) from cfg.world, stripping scale magnitude.
        // In Wallpaper Engine (common_particles.h), particle billboard tangents use camera orientation
        // vectors in inverse-model space, so object.scale scales emitter coordinates/velocities rather
        // than multiplying each sprite's pixel size.
        let col_x = [cfg.world[0], cfg.world[3]];
        let col_y = [cfg.world[1], cfg.world[4]];
        let sx_len = col_x[0].hypot(col_x[1]).max(1e-5);
        let sy_len = col_y[0].hypot(col_y[1]).max(1e-5);
        let basis_x = [col_x[0] / sx_len, col_x[1] / sx_len];
        let basis_y = [col_y[0] / sy_len, col_y[1] / sy_len];

        for p in &self.particles {
            let u = (p.age / p.life).clamp(0.0, 1.0);
            let mut alpha = p.base_alpha;
            if cfg.fade_in > 1e-4 && u < cfg.fade_in {
                alpha *= u / cfg.fade_in;
            }
            if cfg.fade_out < 0.9999 && u > cfg.fade_out {
                alpha *= ((1.0 - u) / (1.0 - cfg.fade_out).max(1e-4)).clamp(0.0, 1.0);
            }
            if let Some((_, _, smin, smax)) = cfg.osc_alpha {
                let w = 0.5 + 0.5 * (self.time * p.osc_freq + p.osc_phase).sin();
                alpha *= smin + (smax - smin) * w;
            }
            if alpha <= 0.004 {
                continue;
            }

            let mut size = p.base_size;
            if let Some((st, et, sv, ev)) = cfg.size_change {
                let k = if u <= st {
                    sv
                } else if u >= et {
                    ev
                } else {
                    sv + (ev - sv) * ((u - st) / (et - st).max(1e-4))
                };
                size *= k.max(0.0);
            }
            if let Some((fmin, fmax, smin, smax)) = cfg.osc_size {
                let f = fmin + (fmax - fmin) * p.seed;
                let w = 0.5 + 0.5 * (self.time * f + p.osc_phase).sin();
                size *= smin + (smax - smin) * w;
            }
            if size <= 0.5 {
                continue;
            }

            let mut col = p.base_color;
            if let Some((st, et, sc, ec)) = cfg.color_change {
                let t = if u <= st {
                    0.0
                } else if u >= et {
                    1.0
                } else {
                    (u - st) / (et - st).max(1e-4)
                };
                for c in 0..3 {
                    col[c] *= sc[c] + (ec[c] - sc[c]) * t;
                }
            }
            for c in 0..3 {
                col[c] *= cfg.overbright;
            }

            let (uv, texture_ratio) = if !frames.is_empty() && total_anim > 0.0 {
                let mut rem = (p.age + p.seed * total_anim) % total_anim;
                let mut chosen = &frames[0];
                for f in frames {
                    if rem <= f.frametime {
                        chosen = f;
                        break;
                    }
                    rem -= f.frametime;
                }
                let fw = chosen.width_x.hypot(chosen.width_y).max(1.0);
                let fh = chosen.height_x.hypot(chosen.height_y).max(1.0);
                (
                    [
                        chosen.x / tw,
                        chosen.y / th,
                        chosen.width_x / tw,
                        chosen.width_y / th,
                        chosen.height_x / tw,
                        chosen.height_y / th,
                    ],
                    (fh / fw).clamp(0.1, 10.0),
                )
            } else {
                ([0.0, 0.0, 1.0, 0.0, 0.0, 1.0], (th / tw).clamp(0.1, 10.0))
            };

            let world_pos = mat_point(cfg.world, p.pos);
            let half_w = size * 0.5;
            let half_h = half_w * texture_ratio;
            let (half_x, half_y) = if cfg.trail_length > 1e-4 {
                let wvel = mat_vec(cfg.world, p.vel);
                let wspd = wvel[0].hypot(wvel[1]);
                if wspd > 1.0 {
                    let dx = wvel[0] / wspd;
                    let dy = wvel[1] / wspd;
                    let len = (half_h + wspd * cfg.trail_length * 0.65).clamp(half_h, half_h * 10.0);
                    ([-dy * half_w, dx * half_w], [dx * len, dy * len])
                } else {
                    (
                        [basis_x[0] * half_w, basis_x[1] * half_w],
                        [basis_y[0] * half_h, basis_y[1] * half_h],
                    )
                }
            } else {
                let (s, c) = p.rot.sin_cos();
                let lx = [c * half_w, s * half_w];
                let ly = [-s * half_h, c * half_h];
                (
                    [
                        basis_x[0] * lx[0] + basis_y[0] * lx[1],
                        basis_x[1] * lx[0] + basis_y[1] * lx[1],
                    ],
                    [
                        basis_x[0] * ly[0] + basis_y[0] * ly[1],
                        basis_x[1] * ly[0] + basis_y[1] * ly[1],
                    ],
                )
            };

            out.push(RenderedParticle {
                world_pos,
                half_x,
                half_y,
                color: [col[0], col[1], col[2], alpha.clamp(0.0, 1.0)],
                uv,
            });
        }
    }
}

fn parse_color255(v: &Value, default: [f32; 3]) -> [f32; 3] {
    let raw = parse_vec3(v, [default[0] * 255.0, default[1] * 255.0, default[2] * 255.0]);
    if raw[0] > 1.01 || raw[1] > 1.01 || raw[2] > 1.01 {
        [
            (raw[0] / 255.0).clamp(0.0, 1.0),
            (raw[1] / 255.0).clamp(0.0, 1.0),
            (raw[2] / 255.0).clamp(0.0, 1.0),
        ]
    } else {
        [
            raw[0].clamp(0.0, 1.0),
            raw[1].clamp(0.0, 1.0),
            raw[2].clamp(0.0, 1.0),
        ]
    }
}

fn parse_dist_vec2(v: &Value, default: [f32; 2]) -> [f32; 2] {
    if let Some(n) = v.as_f64() {
        return [n as f32, n as f32];
    }
    let p = parse_vec3(v, [default[0], default[1], 0.0]);
    [p[0], p[1]]
}

pub unsafe fn load_particle_object(
    src: &AssetSource,
    obj: &Value,
    world: Mat2D,
    draw_order: usize,
    tex_cache: &mut HashMap<String, DecodedTex>,
) -> Option<ParticleSystem> {
    let pref = obj["particle"].as_str()?;
    if pref.is_empty() {
        return None;
    }
    let pjson: Value = src
        .read_text(pref)
        .and_then(|s| serde_json::from_str(&s).ok())?;

    let mat_ref = pjson["material"].as_str()?;
    let mat_json: Value = src
        .read_text(mat_ref)
        .and_then(|s| serde_json::from_str(&s).ok())?;
    let pass0 = mat_json["passes"].as_array()?.first()?;
    let tex_name = pass0["textures"]
        .as_array()?
        .first()?
        .as_str()?
        .to_string();
    let refract = val_i32(&pass0["combos"]["REFRACT"], 0) != 0;
    // Skip screen-space refraction particles (`REFRACT=1`), which rely on sampling `_rt_FullFrameBuffer`
    // via a normal map (e.g. glass raindrops / puddle wave splashes); drawing their raw map without
    // framebuffer refraction produces distracting solid/greenish squares.
    if refract {
        return None;
    }

    let texture = if let Some(cached) = tex_cache.get(&tex_name) {
        cached.clone()
    } else {
        let raw = crate::scene::resolve_tex_bytes(src, &tex_name)?;
        let decoded = tex::decode_tex(&raw).ok()?;
        if tex_cache.len() < 48 {
            tex_cache.insert(tex_name.clone(), decoded.clone());
        }
        decoded
    };

    let blend = match pass0["blending"]
        .as_str()
        .unwrap_or("translucent")
        .to_ascii_lowercase()
        .as_str()
    {
        "additive" => BlendMode::Additive,
        "normal" => BlendMode::Normal,
        _ => BlendMode::Translucent,
    };
    let overbright = val_f32(&pass0["constantshadervalues"]["ui_editor_properties_overbright"], 1.0)
        .clamp(0.2, 2.5);

    let io = &obj["instanceoverride"];
    let alpha_scale = val_f32(&io["alpha"], 1.0).clamp(0.0, 2.5);
    let size_scale = val_f32(&io["size"], 1.0).clamp(0.05, 8.0);
    let speed_scale = val_f32(&io["speed"], 1.0).clamp(0.05, 6.0);
    let life_scale = val_f32(&io["lifetime"], 1.0).clamp(0.05, 6.0);
    let rate_scale = val_f32(&io["rate"], 1.0).clamp(0.0, 10.0);
    let count_scale = val_f32(&io["count"], 1.0).clamp(0.02, 10.0);
    let color_override = io.get("colorn").and_then(|v| {
        if v.is_null() {
            None
        } else {
            Some(parse_color255(v, [1.0, 1.0, 1.0]))
        }
    });

    let raw_max = val_f32(&pjson["maxcount"], 40.0).max(1.0);
    let max_count = ((raw_max * count_scale).ceil() as usize).clamp(1, 320);
    let start_time = val_f32(&pjson["starttime"], 0.0).clamp(0.0, 15.0);

    let follow_mouse = pjson["controlpoint"]
        .as_array()
        .is_some_and(|cps| {
            cps.first().is_some_and(|cp| {
                val_i32(&cp["flags"], 0) & 1 != 0 || cp["locktopointer"].as_bool() == Some(true)
            })
        });

    let mut emitters = Vec::new();
    if let Some(arr) = pjson["emitter"].as_array() {
        for em in arr {
            let name = em["name"].as_str().unwrap_or("").to_ascii_lowercase();
            let rate = val_f32(&em["rate"], 10.0).clamp(0.0, 200.0);
            let instantaneous = val_i32(&em["instantaneous"], 0).max(0) as u32;
            let orig3 = parse_vec3(&em["origin"], [0.0, 0.0, 0.0]);
            let dirs3 = parse_vec3(&em["directions"], [1.0, 1.0, 0.0]);
            let shape = if name.contains("box") {
                EmitterShape::Box {
                    origin: [orig3[0], orig3[1]],
                    dist_min: parse_dist_vec2(&em["distancemin"], [0.0, 0.0]),
                    dist_max: parse_dist_vec2(&em["distancemax"], [256.0, 256.0]),
                    directions: [dirs3[0], dirs3[1]],
                }
            } else {
                let sign3 = parse_vec3(&em["sign"], [0.0, 0.0, 0.0]);
                EmitterShape::Sphere {
                    origin: [orig3[0], orig3[1]],
                    dist_min: val_f32(&em["distancemin"], 0.0),
                    dist_max: val_f32(&em["distancemax"], 64.0),
                    directions: [dirs3[0], dirs3[1]],
                    sign: [sign3[0], sign3[1]],
                }
            };
            emitters.push(ParticleEmitterCfg {
                shape,
                rate,
                instantaneous,
            });
        }
    }
    if emitters.is_empty() {
        return None;
    }

    let mut life_min = 2.0f32;
    let mut life_max = 4.0f32;
    let mut size_min = 16.0f32;
    let mut size_max = 32.0f32;
    let mut size_exp = 1.0f32;
    let mut alpha_min = 1.0f32;
    let mut alpha_max = 1.0f32;
    let mut color_min = [1.0f32, 1.0, 1.0];
    let mut color_max = [1.0f32, 1.0, 1.0];
    let mut vel_min = [0.0f32, 0.0];
    let mut vel_max = [0.0f32, 0.0];
    let mut turb_vel = None;
    let mut rot_min = 0.0f32;
    let mut rot_max = 0.0f32;
    let mut ang_vel_min = 0.0f32;
    let mut ang_vel_max = 0.0f32;

    if let Some(arr) = pjson["initializer"].as_array() {
        for init in arr {
            match init["name"].as_str().unwrap_or("").to_ascii_lowercase().as_str() {
                "lifetimerandom" => {
                    life_min = val_f32(&init["min"], 1.0);
                    life_max = val_f32(&init["max"], life_min.max(2.0));
                }
                "sizerandom" => {
                    size_min = val_f32(&init["min"], 10.0);
                    size_max = val_f32(&init["max"], size_min.max(20.0));
                    size_exp = val_f32(&init["exponent"], 1.0);
                }
                "alpharandom" => {
                    alpha_min = val_f32(&init["min"], 0.5);
                    alpha_max = val_f32(&init["max"], 1.0);
                }
                "colorrandom" => {
                    color_min = parse_color255(&init["min"], [1.0, 1.0, 1.0]);
                    color_max = parse_color255(&init["max"], color_min);
                }
                "velocityrandom" => {
                    let lo = parse_vec3(&init["min"], [0.0, 0.0, 0.0]);
                    let hi = parse_vec3(&init["max"], lo);
                    vel_min = [lo[0], lo[1]];
                    vel_max = [hi[0], hi[1]];
                }
                "turbulentvelocityrandom" => {
                    let smin = val_f32(&init["speedmin"], 40.0);
                    let smax = val_f32(&init["speedmax"], smin.max(100.0));
                    let scale = val_f32(&init["scale"], 0.5);
                    let offset = val_f32(&init["offset"], 0.0);
                    turb_vel = Some((smin, smax, scale, offset));
                }
                "rotationrandom" => {
                    let lo = parse_vec3(&init["min"], [0.0, 0.0, 0.0]);
                    let hi = parse_vec3(&init["max"], [0.0, 0.0, std::f32::consts::TAU]);
                    rot_min = lo[2];
                    rot_max = hi[2];
                }
                "angularvelocityrandom" => {
                    let lo = parse_vec3(&init["min"], [0.0, 0.0, -1.0]);
                    let hi = parse_vec3(&init["max"], [0.0, 0.0, 1.0]);
                    ang_vel_min = lo[2];
                    ang_vel_max = hi[2];
                }
                _ => {}
            }
        }
    }

    let mut drag = 0.0f32;
    let mut gravity = [0.0f32, 0.0];
    let mut ang_drag = 0.0f32;
    let mut ang_force = 0.0f32;
    let mut fade_in = 0.0f32;
    let mut fade_out = 1.0f32;
    let mut size_change = None;
    let mut color_change = None;
    let mut osc_alpha = None;
    let mut osc_size = None;
    let mut osc_pos = None;
    let mut turbulence = None;
    let mut attract = None;

    if let Some(arr) = pjson["operator"].as_array() {
        for op in arr {
            match op["name"].as_str().unwrap_or("").to_ascii_lowercase().as_str() {
                "movement" => {
                    drag = val_f32(&op["drag"], 0.0).clamp(0.0, 10.0);
                    let g = parse_vec3(&op["gravity"], [0.0, 0.0, 0.0]);
                    gravity = [g[0], g[1]];
                }
                "angularmovement" => {
                    ang_drag = val_f32(&op["drag"], 0.0).clamp(0.0, 10.0);
                    ang_force = parse_vec3(&op["force"], [0.0, 0.0, 0.0])[2];
                }
                "alphafade" => {
                    fade_in = val_f32(&op["fadeintime"], 0.5).clamp(0.0, 1.0);
                    fade_out = val_f32(&op["fadeouttime"], 0.5).clamp(0.0, 1.0);
                }
                "sizechange" => {
                    size_change = Some((
                        val_f32(&op["starttime"], 0.0).clamp(0.0, 1.0),
                        val_f32(&op["endtime"], 1.0).clamp(0.0, 1.0),
                        val_f32(&op["startvalue"], 1.0),
                        val_f32(&op["endvalue"], 0.0),
                    ));
                }
                "colorchange" => {
                    color_change = Some((
                        val_f32(&op["starttime"], 0.0).clamp(0.0, 1.0),
                        val_f32(&op["endtime"], 1.0).clamp(0.0, 1.0),
                        parse_color255(&op["startvalue"], [1.0, 1.0, 1.0]),
                        parse_color255(&op["endvalue"], [1.0, 1.0, 1.0]),
                    ));
                }
                "oscillatealpha" => {
                    osc_alpha = Some((
                        val_f32(&op["frequencymin"], 1.0),
                        val_f32(&op["frequencymax"], 4.0),
                        val_f32(&op["scalemin"], 0.0),
                        val_f32(&op["scalemax"], 1.0),
                    ));
                }
                "oscillatesize" => {
                    osc_size = Some((
                        val_f32(&op["frequencymin"], 1.0),
                        val_f32(&op["frequencymax"], 4.0),
                        val_f32(&op["scalemin"], 0.8),
                        val_f32(&op["scalemax"], 1.2),
                    ));
                }
                "oscillateposition" => {
                    let m = parse_vec3(&op["mask"], [1.0, 1.0, 0.0]);
                    osc_pos = Some((
                        val_f32(&op["frequencymin"], 0.5),
                        val_f32(&op["frequencymax"], 1.5),
                        val_f32(&op["scalemin"], 10.0),
                        val_f32(&op["scalemax"], 30.0),
                        [m[0], m[1]],
                    ));
                }
                "turbulence" => {
                    let m = parse_vec3(&op["mask"], [1.0, 1.0, 0.0]);
                    turbulence = Some((
                        val_f32(&op["speedmin"], 20.0),
                        val_f32(&op["speedmax"], 80.0),
                        val_f32(&op["scale"], 0.01),
                        val_f32(&op["timescale"], 1.0),
                        [m[0], m[1]],
                    ));
                }
                "controlpointattract" => {
                    let o = parse_vec3(&op["origin"], [0.0, 0.0, 0.0]);
                    attract = Some((
                        [o[0], o[1]],
                        val_f32(&op["scale"], 0.0),
                        val_f32(&op["threshold"], 0.0),
                    ));
                }
                _ => {}
            }
        }
    }

    let trail_length = pjson["renderer"]
        .as_array()
        .and_then(|arr| arr.first())
        .map(|r| {
            let rn = r["name"].as_str().unwrap_or("").to_ascii_lowercase();
            if rn.contains("trail") || rn.contains("rope") {
                val_f32(&r["length"], 0.05).clamp(0.005, 0.5)
            } else {
                0.0
            }
        })
        .unwrap_or(0.0);

    Some(ParticleSystem {
        draw_order,
        texture,
        blend,
        overbright,
        world,
        follow_mouse,
        max_count,
        start_time,
        trail_length,
        alpha_scale,
        color_override,
        size_scale,
        speed_scale,
        life_scale,
        rate_scale,
        emitters,
        life_min,
        life_max,
        size_min,
        size_max,
        size_exp,
        alpha_min,
        alpha_max,
        color_min,
        color_max,
        vel_min,
        vel_max,
        turb_vel,
        rot_min,
        rot_max,
        ang_vel_min,
        ang_vel_max,
        drag,
        gravity,
        ang_drag,
        ang_force,
        fade_in,
        fade_out,
        size_change,
        color_change,
        osc_alpha,
        osc_size,
        osc_pos,
        turbulence,
        attract,
    })
}
