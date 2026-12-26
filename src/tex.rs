use std::ptr;
use windows::Win32::{
    Foundation::GlobalFree,
    Graphics::GdiPlus::{self, BitmapData, GdipBitmapLockBits, GdipBitmapUnlockBits, GdipDisposeImage, GdipGetImageHeight, GdipGetImageWidth, GdipLoadImageFromStream, GpImage, ImageLockModeRead, Rect},
    System::{
        Com::StructuredStorage::CreateStreamOnHGlobal,
        Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE},
    },
};

#[derive(Clone, Debug)]
pub struct SpriteFrame {
    pub frametime: f32,
    pub x: f32,
    pub y: f32,
    pub width_x: f32,
    pub width_y: f32,
    pub height_x: f32,
    pub height_y: f32,
}

#[derive(Clone, Debug)]
pub struct DecodedTex {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub gif_width: u32,
    pub gif_height: u32,
    pub frames: Vec<SpriteFrame>,
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }
    fn read_bytes(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.pos.checked_add(n).ok_or("TEX 偏移溢出")?;
        if end > self.data.len() {
            return Err("TEX 数据提前结束".into());
        }
        let s = &self.data[self.pos..end];
        self.pos = end;
        Ok(s)
    }
    fn read_cstr(&mut self, max_len: usize) -> Result<String, String> {
        let start = self.pos;
        let limit = (start + max_len).min(self.data.len());
        let mut i = start;
        while i < limit && self.data[i] != 0 {
            i += 1;
        }
        if i >= self.data.len() || self.data[i] != 0 {
            return Err("TEX 头部字符串缺少结束符".into());
        }
        let s = String::from_utf8_lossy(&self.data[start..i]).into_owned();
        self.pos = i + 1;
        Ok(s)
    }
    fn read_u32(&mut self) -> Result<u32, String> {
        let b = self.read_bytes(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn read_i32(&mut self) -> Result<i32, String> {
        Ok(self.read_u32()? as i32)
    }
    fn read_f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_bits(self.read_u32()?))
    }
}

/// Pure-Rust LZ4 block decompression (no external crates required).
pub fn lz4_decompress(src: &[u8], expected_len: usize) -> Result<Vec<u8>, String> {
    if expected_len > 256 * 1024 * 1024 {
        return Err(format!("LZ4 目标尺寸过大: {expected_len}"));
    }
    let mut dst = Vec::with_capacity(expected_len);
    let mut ip = 0usize;
    let src_len = src.len();

    while ip < src_len {
        let token = src[ip] as usize;
        ip += 1;

        let mut lit_len = token >> 4;
        if lit_len == 15 {
            loop {
                if ip >= src_len {
                    return Err("LZ4 字面量长度越界".into());
                }
                let add = src[ip] as usize;
                ip += 1;
                lit_len = lit_len.checked_add(add).ok_or("LZ4 字面量长度溢出")?;
                if add != 255 {
                    break;
                }
            }
        }
        let lit_end = ip.checked_add(lit_len).ok_or("LZ4 字面量偏移溢出")?;
        if lit_end > src_len {
            return Err("LZ4 字面量数据越界".into());
        }
        if dst.len().checked_add(lit_len).is_none_or(|n| n > expected_len.saturating_add(64)) {
            return Err("LZ4 解压长度超过预期".into());
        }
        dst.extend_from_slice(&src[ip..lit_end]);
        ip = lit_end;

        if ip >= src_len {
            break;
        }
        if ip.checked_add(2).is_none_or(|n| n > src_len) {
            return Err("LZ4 偏移量越界".into());
        }
        let offset = (src[ip] as usize) | ((src[ip + 1] as usize) << 8);
        ip += 2;
        if offset == 0 || offset > dst.len() {
            return Err(format!("LZ4 无效回溯偏移: {offset}"));
        }

        let mut match_len = (token & 0x0f) + 4;
        if (token & 0x0f) == 15 {
            loop {
                if ip >= src_len {
                    return Err("LZ4 匹配长度越界".into());
                }
                let add = src[ip] as usize;
                ip += 1;
                match_len = match_len.checked_add(add).ok_or("LZ4 匹配长度溢出")?;
                if add != 255 {
                    break;
                }
            }
        }
        if dst
            .len()
            .checked_add(match_len)
            .is_none_or(|n| n > expected_len.saturating_add(64))
        {
            return Err("LZ4 解压长度超过预期".into());
        }
        let mut match_pos = dst.len() - offset;
        for _ in 0..match_len {
            let byte = dst[match_pos];
            dst.push(byte);
            match_pos += 1;
        }
    }
    if dst.len() < expected_len {
        dst.resize(expected_len, 0);
    } else if dst.len() > expected_len {
        dst.truncate(expected_len);
    }
    Ok(dst)
}

#[inline]
fn rgb565(c: u16) -> (u8, u8, u8) {
    let r = ((c >> 11) & 0x1f) as u8;
    let g = ((c >> 5) & 0x3f) as u8;
    let b = (c & 0x1f) as u8;
    ((r << 3) | (r >> 2), (g << 2) | (g >> 4), (b << 3) | (b >> 2))
}

/// Pure-Rust DXT1 (BC1) block decoder -> RGBA8.
fn decode_dxt1(data: &[u8], w: u32, h: u32) -> Vec<u8> {
    let mut out = vec![0u8; (w * h * 4) as usize];
    let bx = w.div_ceil(4) as usize;
    let by = h.div_ceil(4) as usize;
    let mut off = 0usize;
    for y in 0..by {
        for x in 0..bx {
            if off + 8 > data.len() {
                return out;
            }
            let c0 = u16::from_le_bytes([data[off], data[off + 1]]);
            let c1 = u16::from_le_bytes([data[off + 2], data[off + 3]]);
            let bits = u32::from_le_bytes([data[off + 4], data[off + 5], data[off + 6], data[off + 7]]);
            off += 8;

            let (r0, g0, b0) = rgb565(c0);
            let (r1, g1, b1) = rgb565(c1);
            let palette: [[u8; 4]; 4] = if c0 > c1 {
                [
                    [r0, g0, b0, 255],
                    [r1, g1, b1, 255],
                    [
                        ((2 * r0 as u16 + r1 as u16 + 1) / 3) as u8,
                        ((2 * g0 as u16 + g1 as u16 + 1) / 3) as u8,
                        ((2 * b0 as u16 + b1 as u16 + 1) / 3) as u8,
                        255,
                    ],
                    [
                        ((r0 as u16 + 2 * r1 as u16 + 1) / 3) as u8,
                        ((g0 as u16 + 2 * g1 as u16 + 1) / 3) as u8,
                        ((b0 as u16 + 2 * b1 as u16 + 1) / 3) as u8,
                        255,
                    ],
                ]
            } else {
                [
                    [r0, g0, b0, 255],
                    [r1, g1, b1, 255],
                    [
                        ((r0 as u16 + r1 as u16) / 2) as u8,
                        ((g0 as u16 + g1 as u16) / 2) as u8,
                        ((b0 as u16 + b1 as u16) / 2) as u8,
                        255,
                    ],
                    [0, 0, 0, 0],
                ]
            };

            for py in 0..4usize {
                let dy = y * 4 + py;
                if dy >= h as usize {
                    continue;
                }
                for px in 0..4usize {
                    let dx = x * 4 + px;
                    if dx >= w as usize {
                        continue;
                    }
                    let idx = ((bits >> (2 * (py * 4 + px))) & 3) as usize;
                    let dst = (dy * w as usize + dx) * 4;
                    out[dst..dst + 4].copy_from_slice(&palette[idx]);
                }
            }
        }
    }
    out
}

/// Pure-Rust DXT3 (BC2) block decoder -> RGBA8.
fn decode_dxt3(data: &[u8], w: u32, h: u32) -> Vec<u8> {
    let mut out = vec![0u8; (w as usize) * (h as usize) * 4];
    let bx = w.div_ceil(4) as usize;
    let by = h.div_ceil(4) as usize;
    let mut off = 0usize;
    for y in 0..by {
        for x in 0..bx {
            if off + 16 > data.len() {
                return out;
            }
            let c0 = u16::from_le_bytes([data[off + 8], data[off + 9]]);
            let c1 = u16::from_le_bytes([data[off + 10], data[off + 11]]);
            let cbits = u32::from_le_bytes([
                data[off + 12],
                data[off + 13],
                data[off + 14],
                data[off + 15],
            ]);
            let (r0, g0, b0) = rgb565(c0);
            let (r1, g1, b1) = rgb565(c1);
            let colors: [[u8; 3]; 4] = [
                [r0, g0, b0],
                [r1, g1, b1],
                [
                    ((2 * r0 as u16 + r1 as u16 + 1) / 3) as u8,
                    ((2 * g0 as u16 + g1 as u16 + 1) / 3) as u8,
                    ((2 * b0 as u16 + b1 as u16 + 1) / 3) as u8,
                ],
                [
                    ((r0 as u16 + 2 * r1 as u16 + 1) / 3) as u8,
                    ((g0 as u16 + 2 * g1 as u16 + 1) / 3) as u8,
                    ((b0 as u16 + 2 * b1 as u16 + 1) / 3) as u8,
                ],
            ];
            for py in 0..4usize {
                let dy = y * 4 + py;
                if dy >= h as usize {
                    continue;
                }
                for px in 0..4usize {
                    let dx = x * 4 + px;
                    if dx >= w as usize {
                        continue;
                    }
                    let pix = py * 4 + px;
                    let ab = data[off + pix / 2];
                    let a4 = if (pix & 1) == 0 { ab & 0x0f } else { ab >> 4 };
                    let cidx = ((cbits >> (2 * pix)) & 3) as usize;
                    let dst = (dy * w as usize + dx) * 4;
                    out[dst] = colors[cidx][0];
                    out[dst + 1] = colors[cidx][1];
                    out[dst + 2] = colors[cidx][2];
                    out[dst + 3] = (a4 << 4) | a4;
                }
            }
            off += 16;
        }
    }
    out
}

/// Pure-Rust DXT5 (BC3) block decoder -> RGBA8.
fn decode_dxt5(data: &[u8], w: u32, h: u32) -> Vec<u8> {
    let mut out = vec![0u8; (w * h * 4) as usize];
    let bx = w.div_ceil(4) as usize;
    let by = h.div_ceil(4) as usize;
    let mut off = 0usize;
    for y in 0..by {
        for x in 0..bx {
            if off + 16 > data.len() {
                return out;
            }
            let a0 = data[off];
            let a1 = data[off + 1];
            let mut abits: u64 = 0;
            for i in 0..6 {
                abits |= (data[off + 2 + i] as u64) << (8 * i);
            }
            let mut alphas = [0u8; 8];
            alphas[0] = a0;
            alphas[1] = a1;
            if a0 > a1 {
                for i in 1..7u16 {
                    alphas[(i + 1) as usize] =
                        (((7 - i) * a0 as u16 + i * a1 as u16 + 3) / 7) as u8;
                }
            } else {
                for i in 1..5u16 {
                    alphas[(i + 1) as usize] =
                        (((5 - i) * a0 as u16 + i * a1 as u16 + 2) / 5) as u8;
                }
                alphas[6] = 0;
                alphas[7] = 255;
            }

            let c0 = u16::from_le_bytes([data[off + 8], data[off + 9]]);
            let c1 = u16::from_le_bytes([data[off + 10], data[off + 11]]);
            let cbits = u32::from_le_bytes([
                data[off + 12],
                data[off + 13],
                data[off + 14],
                data[off + 15],
            ]);
            off += 16;

            let (r0, g0, b0) = rgb565(c0);
            let (r1, g1, b1) = rgb565(c1);
            let colors: [[u8; 3]; 4] = [
                [r0, g0, b0],
                [r1, g1, b1],
                [
                    ((2 * r0 as u16 + r1 as u16 + 1) / 3) as u8,
                    ((2 * g0 as u16 + g1 as u16 + 1) / 3) as u8,
                    ((2 * b0 as u16 + b1 as u16 + 1) / 3) as u8,
                ],
                [
                    ((r0 as u16 + 2 * r1 as u16 + 1) / 3) as u8,
                    ((g0 as u16 + 2 * g1 as u16 + 1) / 3) as u8,
                    ((b0 as u16 + 2 * b1 as u16 + 1) / 3) as u8,
                ],
            ];

            for py in 0..4usize {
                let dy = y * 4 + py;
                if dy >= h as usize {
                    continue;
                }
                for px in 0..4usize {
                    let dx = x * 4 + px;
                    if dx >= w as usize {
                        continue;
                    }
                    let pix = py * 4 + px;
                    let cidx = ((cbits >> (2 * pix)) & 3) as usize;
                    let aidx = ((abits >> (3 * pix)) & 7) as usize;
                    let dst = (dy * w as usize + dx) * 4;
                    out[dst] = colors[cidx][0];
                    out[dst + 1] = colors[cidx][1];
                    out[dst + 2] = colors[cidx][2];
                    out[dst + 3] = alphas[aidx];
                }
            }
        }
    }
    out
}

/// Decode in-memory PNG/JPEG/BMP/GIF via GDI+ IStream without touching disk -> RGBA8.
pub unsafe fn decode_image_bytes_rgba(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    if bytes.is_empty() {
        return Err("图像数据为空".into());
    }
    let hglobal = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).map_err(|e| format!("内存分配失败: {e}"))?;
    let locked = GlobalLock(hglobal);
    if locked.is_null() {
        let _ = GlobalFree(hglobal);
        return Err("锁定内存失败".into());
    }
    ptr::copy_nonoverlapping(bytes.as_ptr(), locked.cast(), bytes.len());
    let _ = GlobalUnlock(hglobal);

    let stream = match CreateStreamOnHGlobal(hglobal, true) {
        Ok(s) => s,
        Err(e) => {
            let _ = GlobalFree(hglobal);
            return Err(format!("创建内存流失败: {e}"));
        }
    };

    let mut image = ptr::null_mut();
    if GdipLoadImageFromStream(&stream, &mut image) != GdiPlus::Ok || image.is_null() {
        return Err("GDI+ 无法解码内嵌图片".into());
    }
    struct Guard(*mut GpImage);
    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe {
                let _ = GdipDisposeImage(self.0);
            }
        }
    }
    let _guard = Guard(image);

    let (mut w, mut h) = (0u32, 0u32);
    GdipGetImageWidth(image, &mut w);
    GdipGetImageHeight(image, &mut h);
    if w == 0 || h == 0 || w > 16384 || h > 16384 {
        return Err(format!("图片尺寸异常: {w}x{h}"));
    }

    // PixelFormat32bppARGB = 0x26200A -> memory order on little-endian is B, G, R, A.
    const ARGB32: i32 = 0x26200a;
    let rect = Rect {
        X: 0,
        Y: 0,
        Width: w as i32,
        Height: h as i32,
    };
    let mut bd = BitmapData::default();
    if GdipBitmapLockBits(image.cast(), &rect, ImageLockModeRead.0 as u32, ARGB32, &mut bd) != GdiPlus::Ok {
        return Err("锁定像素数据失败".into());
    }
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    let stride = bd.Stride;
    let scan0 = bd.Scan0 as *const u8;
    for y in 0..h as usize {
        let row_ptr = if stride >= 0 {
            scan0.add(y * stride as usize)
        } else {
            scan0.offset((y as isize) * (stride as isize))
        };
        let src_row = std::slice::from_raw_parts(row_ptr, (w * 4) as usize);
        let dst_row = &mut rgba[y * (w as usize * 4)..(y + 1) * (w as usize * 4)];
        for x in 0..w as usize {
            let s = x * 4;
            dst_row[s] = src_row[s + 2]; // R
            dst_row[s + 1] = src_row[s + 1]; // G
            dst_row[s + 2] = src_row[s]; // B
            dst_row[s + 3] = src_row[s + 3]; // A
        }
    }
    let _ = GdipBitmapUnlockBits(image.cast(), &mut bd);
    Ok((w, h, rgba))
}

fn crop_rgba(src: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let cw = dst_w.min(src_w) as usize;
    let ch = dst_h.min(src_h) as usize;
    let mut out = vec![0u8; cw * ch * 4];
    for y in 0..ch {
        let s = y * (src_w as usize) * 4;
        let d = y * cw * 4;
        out[d..d + cw * 4].copy_from_slice(&src[s..s + cw * 4]);
    }
    out
}

/// Decode a Wallpaper Engine `.tex` binary into RGBA8 pixels + optional TEXS spritesheet frame list.
pub unsafe fn decode_tex(data: &[u8]) -> Result<DecodedTex, String> {
    let mut cur = Cursor::new(data);
    let magic1 = cur.read_cstr(16)?;
    if !magic1.starts_with("TEXV") {
        return Err(format!("无效 TEX 魔数: {magic1}"));
    }
    let magic2 = cur.read_cstr(16)?;
    if !magic2.starts_with("TEXI") {
        return Err(format!("无效 TEXI 头: {magic2}"));
    }
    let format = cur.read_i32()?;
    let flags = cur.read_u32()?;
    let _tex_width = cur.read_u32()?;
    let _tex_height = cur.read_u32()?;
    let img_width = cur.read_u32()?;
    let img_height = cur.read_u32()?;
    let _unk0 = cur.read_u32()?;

    let magic3 = cur.read_cstr(16)?;
    if !magic3.starts_with("TEXB") {
        return Err(format!("无效 TEXB 头: {magic3}"));
    }
    let container_ver: u32 = magic3[4..].parse().unwrap_or(1);
    let image_count = cur.read_u32()?;
    if image_count == 0 || image_count > 64 {
        return Err(format!("TEX 图像数量异常: {image_count}"));
    }
    let mut freeimage_fmt = -1i32;
    if container_ver >= 3 {
        freeimage_fmt = cur.read_i32()?;
    }
    if container_ver >= 4 {
        let is_video_mp4 = cur.read_u32()?;
        if freeimage_fmt == -1 && is_video_mp4 == 1 {
            return Err("TEX 包含内嵌 MP4 流（暂按视频处理）".into());
        }
    }

    let mut first_mip: Option<(u32, u32, Vec<u8>)> = None;

    for img_idx in 0..image_count {
        let mip_count = cur.read_u32()?;
        if mip_count == 0 || mip_count > 32 {
            return Err(format!("TEX mipmap 数量异常: {mip_count}"));
        }
        for mip_idx in 0..mip_count {
            let mw = cur.read_u32()?;
            let mh = cur.read_u32()?;
            let (lz4_flag, decomp_size) = if container_ver >= 2 {
                (cur.read_u32()?, cur.read_u32()? as usize)
            } else {
                (0, 0)
            };
            let byte_count = cur.read_u32()? as usize;
            let raw = cur.read_bytes(byte_count)?;

            if img_idx == 0 && mip_idx == 0 {
                if freeimage_fmt == -1 && (mw == 0 || mh == 0 || mw > 16384 || mh > 16384) {
                    return Err(format!("TEX 尺寸异常: {mw}x{mh}"));
                }
                let bytes = if lz4_flag == 1 && decomp_size > 0 {
                    lz4_decompress(raw, decomp_size)?
                } else {
                    raw.to_vec()
                };
                first_mip = Some((mw, mh, bytes));
            }
        }
    }

    let (mw, mh, payload) = first_mip.ok_or("TEX 未包含有效 mipmap")?;

    // Parse optional TEXS spritesheet frame descriptors at tail (when flags & 4 != 0).
    let mut gif_width = 0u32;
    let mut gif_height = 0u32;
    let mut frames = Vec::new();
    let mut frames_page0 = Vec::new();
    let mut has_other_page = false;
    let is_gif = (flags & 4) != 0;
    if is_gif && cur.remaining() >= 13 {
        if let Ok(magic4) = cur.read_cstr(16) {
            if magic4.starts_with("TEXS") {
                let sver: u32 = magic4[4..].parse().unwrap_or(2);
                if let Ok(fc) = cur.read_u32() {
                    if sver >= 3 {
                        gif_width = cur.read_u32().unwrap_or(0);
                        gif_height = cur.read_u32().unwrap_or(0);
                    }
                    let count = fc.min(4096);
                    for _ in 0..count {
                        let Ok(image_id) = cur.read_i32() else { break };
                        let Ok(frametime) = cur.read_f32() else { break };
                        let (x, y, wx, wy, hx, hy) = if sver >= 2 {
                            let Ok(x) = cur.read_f32() else { break };
                            let Ok(y) = cur.read_f32() else { break };
                            let Ok(wx) = cur.read_f32() else { break };
                            let Ok(wy) = cur.read_f32() else { break };
                            let Ok(hx) = cur.read_f32() else { break };
                            let Ok(hy) = cur.read_f32() else { break };
                            (x, y, wx, wy, hx, hy)
                        } else {
                            let Ok(x) = cur.read_i32() else { break };
                            let Ok(y) = cur.read_i32() else { break };
                            let Ok(wx) = cur.read_i32() else { break };
                            let Ok(wy) = cur.read_i32() else { break };
                            let Ok(hx) = cur.read_i32() else { break };
                            let Ok(hy) = cur.read_i32() else { break };
                            (x as f32, y as f32, wx as f32, wy as f32, hx as f32, hy as f32)
                        };
                        let frame = SpriteFrame {
                            frametime: if frametime.is_finite() && frametime > 0.005 {
                                frametime
                            } else {
                                0.1
                            },
                            x,
                            y,
                            width_x: wx,
                            width_y: wy,
                            height_x: hx,
                            height_y: hy,
                        };
                        if image_id == 0 {
                            frames_page0.push(frame.clone());
                        } else {
                            has_other_page = true;
                        }
                        frames.push(frame);
                    }
                }
            }
        }
    }
    // Since we only decode image_id 0, keep only frames referencing image 0 on multi-page sheets.
    if has_other_page && !frames_page0.is_empty() {
        frames = frames_page0;
    }

    let (dec_w, dec_h, mut rgba) = if freeimage_fmt != -1 {
        decode_image_bytes_rgba(&payload)?
    } else {
        let count = (mw as usize)
            .checked_mul(mh as usize)
            .ok_or("TEX 像素数量溢出")?;
        let expected_rgba = count.checked_mul(4).ok_or("TEX 缓冲尺寸溢出")?;
        if expected_rgba > 256 * 1024 * 1024 {
            return Err(format!("TEX 解码缓冲过大: {mw}x{mh}"));
        }
        match format {
            0 => {
                // RGBA8888
                let mut v = payload;
                if v.len() < expected_rgba {
                    v.resize(expected_rgba, 255);
                } else {
                    v.truncate(expected_rgba);
                }
                (mw, mh, v)
            }
            4 => (mw, mh, decode_dxt5(&payload, mw, mh)),
            6 => (mw, mh, decode_dxt3(&payload, mw, mh)),
            7 => (mw, mh, decode_dxt1(&payload, mw, mh)),
            8 => {
                // RG88
                let mut v = vec![0u8; expected_rgba];
                for i in 0..count {
                    let s = i * 2;
                    let r = *payload.get(s).unwrap_or(&0);
                    let g = *payload.get(s + 1).unwrap_or(&0);
                    v[i * 4] = r;
                    v[i * 4 + 1] = g;
                    v[i * 4 + 2] = 0;
                    v[i * 4 + 3] = 255;
                }
                (mw, mh, v)
            }
            9 => {
                // R8 mask -> put value in R,G,B and A
                let mut v = vec![0u8; expected_rgba];
                for i in 0..count {
                    let g = *payload.get(i).unwrap_or(&0);
                    v[i * 4] = g;
                    v[i * 4 + 1] = g;
                    v[i * 4 + 2] = g;
                    v[i * 4 + 3] = g;
                }
                (mw, mh, v)
            }
            other => return Err(format!("不支持的 TEX 像素格式: {other}")),
        }
    };

    // For normal non-spritesheet textures, crop away power-of-two padding to exact image_width x image_height!
    let (final_w, final_h) = if frames.is_empty()
        && img_width > 0
        && img_height > 0
        && img_width <= dec_w
        && img_height <= dec_h
        && (img_width < dec_w || img_height < dec_h)
    {
        rgba = crop_rgba(&rgba, dec_w, dec_h, img_width, img_height);
        (img_width, img_height)
    } else {
        (dec_w, dec_h)
    };

    Ok(DecodedTex {
        width: final_w,
        height: final_h,
        rgba,
        gif_width,
        gif_height,
        frames,
    })
}

#[test]
fn lz4_and_dxt_unit() {
    // Simple LZ4 block: 5 literals "hello" (token = 0x50)
    let src = [0x50, b'h', b'e', b'l', b'l', b'o'];
    assert_eq!(lz4_decompress(&src, 5).unwrap(), b"hello");

    // Repeated match: "abc" + match(offset=3, len=6) -> "abcabcabc"
    // token = (3 << 4) | 2 = 0x32, literals "abc", offset = 3 (0x03, 0x00)
    let src2 = [0x32, b'a', b'b', b'c', 0x03, 0x00];
    assert_eq!(lz4_decompress(&src2, 9).unwrap(), b"abcabcabc");

    // Single DXT1 block pure red (RGB565 = 0xF800)
    let blk = [0x00, 0xF8, 0x00, 0x00, 0, 0, 0, 0];
    let rgba = decode_dxt1(&blk, 4, 4);
    assert_eq!(rgba.len(), 64);
    assert_eq!(&rgba[0..4], &[255, 0, 0, 255]);

    // Single DXT3 block with explicit alpha nibbles (0x0, 0xF) and pure green (RGB565 = 0x07E0)
    let mut dxt3 = [0u8; 16];
    dxt3[0] = 0xF0; // pixel 0 alpha=0, pixel 1 alpha=255
    dxt3[8..10].copy_from_slice(&0x07E0u16.to_le_bytes());
    let g3 = decode_dxt3(&dxt3, 4, 4);
    assert_eq!(&g3[0..4], &[0, 255, 0, 0]);
    assert_eq!(&g3[4..8], &[0, 255, 0, 255]);
}

#[test]
fn decode_tex_pot_crop_and_multipage_spritesheet_filter() {
    // 1. POT-padded 4x4 RGBA texture with image_width=3, image_height=2 must crop to 3x2.
    let mut buf = Vec::new();
    buf.extend_from_slice(b"TEXV0005\0TEXI0001\0");
    buf.extend_from_slice(&0i32.to_le_bytes()); // RGBA8888
    buf.extend_from_slice(&2u32.to_le_bytes()); // clamp
    buf.extend_from_slice(&4u32.to_le_bytes()); // tex_w
    buf.extend_from_slice(&4u32.to_le_bytes()); // tex_h
    buf.extend_from_slice(&3u32.to_le_bytes()); // img_w
    buf.extend_from_slice(&2u32.to_le_bytes()); // img_h
    buf.extend_from_slice(&0u32.to_le_bytes()); // unk0
    buf.extend_from_slice(b"TEXB0004\0");
    buf.extend_from_slice(&1u32.to_le_bytes()); // image_count
    buf.extend_from_slice(&(-1i32).to_le_bytes()); // freeimage_fmt
    buf.extend_from_slice(&0u32.to_le_bytes()); // is_video_mp4
    buf.extend_from_slice(&1u32.to_le_bytes()); // mip_count
    buf.extend_from_slice(&4u32.to_le_bytes()); // mw
    buf.extend_from_slice(&4u32.to_le_bytes()); // mh
    buf.extend_from_slice(&0u32.to_le_bytes()); // lz4_flag
    buf.extend_from_slice(&0u32.to_le_bytes()); // decomp_size
    let pixels = [10u8, 20, 30, 255].repeat(16);
    buf.extend_from_slice(&(pixels.len() as u32).to_le_bytes());
    buf.extend_from_slice(&pixels);
    let dec = unsafe { decode_tex(&buf).unwrap() };
    assert_eq!((dec.width, dec.height), (3, 2));
    assert_eq!(dec.rgba.len(), 3 * 2 * 4);

    // 2. Multi-page TEXS0003 spritesheet keeps only image_id == 0 frames.
    let mut sp = Vec::new();
    sp.extend_from_slice(b"TEXV0005\0TEXI0001\0");
    sp.extend_from_slice(&0i32.to_le_bytes());
    sp.extend_from_slice(&6u32.to_le_bytes()); // clamp | is_gif
    sp.extend_from_slice(&4u32.to_le_bytes());
    sp.extend_from_slice(&2u32.to_le_bytes());
    sp.extend_from_slice(&4u32.to_le_bytes());
    sp.extend_from_slice(&2u32.to_le_bytes());
    sp.extend_from_slice(&0u32.to_le_bytes());
    sp.extend_from_slice(b"TEXB0004\0");
    sp.extend_from_slice(&2u32.to_le_bytes()); // 2 pages
    sp.extend_from_slice(&(-1i32).to_le_bytes());
    sp.extend_from_slice(&0u32.to_le_bytes());
    for page in 0..2 {
        sp.extend_from_slice(&1u32.to_le_bytes()); // 1 mip
        sp.extend_from_slice(&4u32.to_le_bytes());
        sp.extend_from_slice(&2u32.to_le_bytes());
        sp.extend_from_slice(&0u32.to_le_bytes());
        sp.extend_from_slice(&0u32.to_le_bytes());
        let p = [if page == 0 { 255u8 } else { 0u8 }, 0, 0, 255].repeat(8);
        sp.extend_from_slice(&(p.len() as u32).to_le_bytes());
        sp.extend_from_slice(&p);
    }
    sp.extend_from_slice(b"TEXS0003\0");
    sp.extend_from_slice(&3u32.to_le_bytes()); // 3 frames (2 on page 0, 1 on page 1)
    sp.extend_from_slice(&2u32.to_le_bytes()); // gif_w
    sp.extend_from_slice(&2u32.to_le_bytes()); // gif_h
    for (iid, x, ft) in [(0i32, 0.0f32, 0.05f32), (0, 2.0, f32::NAN), (1, 0.0, 0.05)] {
        sp.extend_from_slice(&iid.to_le_bytes());
        sp.extend_from_slice(&ft.to_le_bytes());
        for f in [x, 0.0f32, 2.0, 0.0, 0.0, 2.0] {
            sp.extend_from_slice(&f.to_le_bytes());
        }
    }
    let sdec = unsafe { decode_tex(&sp).unwrap() };
    assert_eq!(sdec.frames.len(), 2);
    assert_eq!(sdec.frames[0].x, 0.0);
    assert_eq!(sdec.frames[1].x, 2.0);
    assert!((sdec.frames[1].frametime - 0.1).abs() < 1e-5);
}
