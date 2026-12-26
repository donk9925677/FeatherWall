//! Reconstruct 2D puppet meshes in their rest pose once at load and read
//! optional MDAT0001 rest-pose attachment transforms.
//! Bone animation and script execution remain separate from this static mapping.
use crate::tex::DecodedTex;

fn word(d: &[u8], pos: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(pos..pos + 4)?.try_into().ok()?))
}

fn f32_at(d: &[u8], pos: usize) -> Option<f32> {
    Some(f32::from_bits(word(d, pos)?))
}

#[derive(Copy, Clone)]
struct Vertex {
    x: f64,
    y: f64,
    u: f64,
    v: f64,
}

#[inline]
fn edge(a: Vertex, b: Vertex, x: f64, y: f64) -> f64 {
    (b.x - a.x) * (y - a.y) - (b.y - a.y) * (x - a.x)
}

// Top-left fill rule so shared edges belong to exactly one triangle.
#[inline]
fn inside_edge(e: f64, a: Vertex, b: Vertex) -> bool {
    e > 0.0 || (e == 0.0 && (a.y < b.y || (a.y == b.y && a.x > b.x)))
}

#[inline]
fn over(dst: &mut [u8], src: [u8; 4]) {
    if src[3] == 0 {
        return;
    }
    if src[3] == 255 || dst[3] == 0 {
        dst.copy_from_slice(&src);
        return;
    }
    let a = src[3] as u32 * 255;
    let b = dst[3] as u32 * (255 - src[3] as u32);
    let ab = a + b;
    for c in 0..3 {
        dst[c] = ((src[c] as u32 * a + dst[c] as u32 * b + ab / 2) / ab) as u8;
    }
    dst[3] = ((ab + 127) / 255) as u8;
}

#[inline]
fn sample_bilinear(rgba: &[u8], w: usize, h: usize, u: f64, v: f64, is_mask: bool) -> [u8; 4] {
    let fx = (u * w as f64 - 0.5).clamp(0.0, (w - 1) as f64);
    let fy = (v * h as f64 - 0.5).clamp(0.0, (h - 1) as f64);
    let x0 = fx.floor() as usize;
    let y0 = fy.floor() as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let tx = fx - x0 as f64;
    let ty = fy - y0 as f64;

    if tx < 1e-6 && ty < 1e-6 {
        let i = (y0 * w + x0) * 4;
        return [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]];
    }

    let w00 = (1.0 - tx) * (1.0 - ty);
    let w10 = tx * (1.0 - ty);
    let w01 = (1.0 - tx) * ty;
    let w11 = tx * ty;

    let i00 = (y0 * w + x0) * 4;
    let i10 = (y0 * w + x1) * 4;
    let i01 = (y1 * w + x0) * 4;
    let i11 = (y1 * w + x1) * 4;

    if is_mask {
        let r = rgba[i00] as f64 * w00
            + rgba[i10] as f64 * w10
            + rgba[i01] as f64 * w01
            + rgba[i11] as f64 * w11;
        let g = r.round().clamp(0.0, 255.0) as u8;
        return [g, g, g, g];
    }

    // Weight RGB by alpha so transparent border texels do not bleed dark halos.
    let a00 = rgba[i00 + 3] as f64 * w00;
    let a10 = rgba[i10 + 3] as f64 * w10;
    let a01 = rgba[i01 + 3] as f64 * w01;
    let a11 = rgba[i11 + 3] as f64 * w11;
    let asum = a00 + a10 + a01 + a11;
    if asum < 0.5 {
        return [0, 0, 0, 0];
    }
    let inv = 1.0 / asum;
    let r = (rgba[i00] as f64 * a00
        + rgba[i10] as f64 * a10
        + rgba[i01] as f64 * a01
        + rgba[i11] as f64 * a11)
        * inv;
    let g = (rgba[i00 + 1] as f64 * a00
        + rgba[i10 + 1] as f64 * a10
        + rgba[i01 + 1] as f64 * a01
        + rgba[i11 + 1] as f64 * a11)
        * inv;
    let b = (rgba[i00 + 2] as f64 * a00
        + rgba[i10 + 2] as f64 * a10
        + rgba[i01 + 2] as f64 * a01
        + rgba[i11 + 2] as f64 * a11)
        * inv;
    [
        r.round().clamp(0.0, 255.0) as u8,
        g.round().clamp(0.0, 255.0) as u8,
        b.round().clamp(0.0, 255.0) as u8,
        asum.round().clamp(0.0, 255.0) as u8,
    ]
}

struct ParsedMesh<'a> {
    raw_verts: &'a [u8],
    indices: &'a [u8],
}

fn parse_mesh(d: &[u8]) -> Option<ParsedMesh<'_>> {
    if !d.starts_with(b"MDLV0023\0")
        || word(d, 9)? != 0x01800009
        || word(d, 13)? != 1
        || word(d, 17)? != 1
    {
        return None;
    }
    let end = 21 + d.get(21..)?.iter().take(4096).position(|&v| v == 0)?;
    // NUL-terminated material reference, 28 bytes of metadata, vertex format and byte count.
    if word(d, end + 29)? != 0x0180000f {
        return None;
    }
    let len = word(d, end.checked_add(33)?)? as usize;
    if len % 80 != 0 || !(240..=65536 * 80).contains(&len) {
        return None;
    }
    let begin = end.checked_add(37)?;
    let stop = begin.checked_add(len)?;
    let raw_verts = d.get(begin..stop)?;
    let idx_len = word(d, stop)? as usize;
    if idx_len % 6 != 0 || !(6..=6 * 200_000).contains(&idx_len) {
        return None;
    }
    let idx_end = stop.checked_add(4)?.checked_add(idx_len)?;
    let indices = d.get(stop.checked_add(4)?..idx_end)?;
    Some(ParsedMesh { raw_verts, indices })
}

/// Reconstructs split/warped 2D puppet meshes into their rest pose in-place.
/// Returns `Ok` / `Some(true)` if modified, `Some(false)` if mesh is identity
/// (no allocation needed), or `None` if unsupported/malformed (leaving `tex` untouched).
pub(super) fn bake(
    d: &[u8],
    tex: &mut DecodedTex,
    [ow, oh]: [f32; 2],
    is_mask: bool,
) -> Option<bool> {
    if !tex.frames.is_empty() {
        return None;
    }
    let mesh = parse_mesh(d)?;
    let (w, h) = (tex.width as usize, tex.height as usize);
    if !(1..=8192).contains(&w)
        || !(1..=8192).contains(&h)
        || w.checked_mul(h)?.checked_mul(4)? != tex.rgba.len()
        || !(ow > 0.0 && oh > 0.0)
    {
        return None;
    }

    let mut vertices = Vec::with_capacity(mesh.raw_verts.len() / 80);
    let mut moved = false;
    for v in mesh.raw_verts.chunks_exact(80) {
        let px = f32_at(v, 0)? as f64;
        let py = f32_at(v, 4)? as f64;
        let nx = 0.5 + px / ow as f64;
        let ny = 0.5 - py / oh as f64;
        let u = f32_at(v, 72)? as f64;
        let tv = f32_at(v, 76)? as f64;
        if ![nx, ny, u, tv].iter().all(|n| (-1.0..=2.0).contains(n)) {
            return None;
        }
        if ((u - nx) * ow as f64).abs() > 0.5 || ((tv - ny) * oh as f64).abs() > 0.5 {
            moved = true;
        }
        vertices.push(Vertex {
            x: nx * w as f64,
            y: ny * h as f64,
            u,
            v: tv,
        });
    }
    if !moved {
        return Some(false);
    }

    let mut out = vec![0u8; tex.rgba.len()];
    let mut budget = (w * h * 12).clamp(65_536, 64_000_000);
    let mut drew = false;
    for tri in mesh.indices.chunks_exact(6) {
        let get_v = |i: usize| vertices.get(u16::from_le_bytes([tri[i], tri[i + 1]]) as usize).copied();
        let (a, mut b, mut c) = (get_v(0)?, get_v(2)?, get_v(4)?);
        let mut area = edge(a, b, c.x, c.y);
        if area.abs() < 1e-8 {
            continue;
        }
        if area < 0.0 {
            std::mem::swap(&mut b, &mut c);
            area = -area;
        }
        let inv_area = 1.0 / area;

        let x0 = (a.x.min(b.x).min(c.x).floor() as isize).clamp(0, w as isize) as usize;
        let y0 = (a.y.min(b.y).min(c.y).floor() as isize).clamp(0, h as isize) as usize;
        let x1 = (a.x.max(b.x).max(c.x).ceil() as isize).clamp(0, w as isize) as usize;
        let y1 = (a.y.max(b.y).max(c.y).ceil() as isize).clamp(0, h as isize) as usize;
        if x0 >= x1 || y0 >= y1 {
            continue;
        }
        budget = budget.checked_sub((x1 - x0) * (y1 - y0))?;

        for j in y0..y1 {
            let py = j as f64 + 0.5;
            for i in x0..x1 {
                let px = i as f64 + 0.5;
                let w0 = edge(b, c, px, py);
                if !inside_edge(w0, b, c) {
                    continue;
                }
                let w1 = edge(c, a, px, py);
                if !inside_edge(w1, c, a) {
                    continue;
                }
                let w2 = edge(a, b, px, py);
                if !inside_edge(w2, a, b) {
                    continue;
                }
                let u = (w0 * a.u + w1 * b.u + w2 * c.u) * inv_area;
                let v = (w0 * a.v + w1 * b.v + w2 * c.v) * inv_area;
                if !(-1e-4..=1.0 + 1e-4).contains(&u) || !(-1e-4..=1.0 + 1e-4).contains(&v) {
                    continue;
                }
                let sample = sample_bilinear(
                    &tex.rgba,
                    w,
                    h,
                    u.clamp(0.0, 1.0),
                    v.clamp(0.0, 1.0),
                    is_mask,
                );
                let dst = (j * w + i) * 4;
                if is_mask {
                    if sample[0] > out[dst] {
                        out[dst..dst + 4].copy_from_slice(&sample);
                    }
                    drew |= sample[0] != 0;
                } else {
                    drew |= sample[3] != 0;
                    over(&mut out[dst..dst + 4], sample);
                }
            }
        }
    }
    if !drew {
        return None;
    }
    tex.rgba = out;
    Some(true)
}

/// Parses an optional `MDAT0001` attachment block from an `.mdl` file and
/// returns the matching attachment's 2D affine transform `[a, b, tx, c, d, ty]`
/// (`x' = a*x + b*y + tx`, `y' = c*x + d*y + ty`) in the parent's local space.
pub(super) fn attachment_transform(d: &[u8], target_name: &str) -> Option<[f32; 6]> {
    if target_name.is_empty() {
        return None;
    }
    const MAGIC: &[u8] = b"MDAT0001\0";
    let start = d.windows(MAGIC.len()).position(|w| w == MAGIC)?;
    let section_end = (word(d, start + MAGIC.len())? as usize).min(d.len());
    let mut pos = start + MAGIC.len() + 4;
    if pos + 4 > section_end {
        return None;
    }
    let count = word(d, pos)? as usize;
    pos += 4;
    if count == 0 || count > 256 {
        return None;
    }
    for _ in 0..count {
        if pos >= section_end {
            return None;
        }
        let end = pos + d.get(pos..section_end)?.iter().position(|&b| b == 0)?;
        let name = std::str::from_utf8(d.get(pos..end)?).ok()?;
        pos = end + 1;
        if pos + 64 > section_end {
            return None;
        }
        let m0 = f32_at(d, pos)?;
        let m1 = f32_at(d, pos + 4)?;
        let m4 = f32_at(d, pos + 16)?;
        let m5 = f32_at(d, pos + 20)?;
        let m12 = f32_at(d, pos + 48)?;
        let m13 = f32_at(d, pos + 52)?;
        pos += 64;
        if name.eq_ignore_ascii_case(target_name) {
            if [m0, m1, m4, m5, m12, m13].iter().all(|v| v.is_finite()) {
                return Some([m0, m4, m12, m1, m5, m13]);
            }
            return None;
        }
    }
    None
}
