use crate::{dpi, settings::FitMode};
use std::{
    path::{Path, PathBuf},
    ptr,
};
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::{
        Foundation::GlobalFree,
        Graphics::{Gdi::HDC, GdiPlus::*},
        System::{
            Com::StructuredStorage::CreateStreamOnHGlobal,
            Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE},
            Registry::{RegOpenKeyExW, RegSetValueExW, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ},
        },
        UI::WindowsAndMessaging::*,
    },
};

// GDI+ borrows the scan lines until GdipDisposeImage, including cloned bitmaps.
pub struct Picture(*mut GpImage, #[allow(dead_code)] Vec<u8>);

impl Picture {
    pub unsafe fn shell_thumb(path: &Path, edge: i32) -> Option<Self> {
        use windows::Win32::{Foundation::SIZE, Graphics::Gdi::DeleteObject, UI::Shell::*};
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None).ok()?;
        let bitmap = factory
            .GetImage(
                SIZE { cx: edge, cy: edge },
                SIIGBF_THUMBNAILONLY | SIIGBF_RESIZETOFIT,
            )
            .ok()?;
        let mut ptr = ptr::null_mut();
        let ok = GdipCreateBitmapFromHBITMAP(bitmap, None, &mut ptr) == Ok;
        let _ = DeleteObject(bitmap);
        ok.then(|| Self(ptr.cast(), vec![]))
    }

    pub unsafe fn from_bgra(w: u32, h: u32, pixels: Vec<u8>) -> Option<Self> {
        let expected = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
        if w == 0 || h == 0 || pixels.len() < expected {
            return None;
        }
        let mut bmp = ptr::null_mut();
        const ARGB32: i32 = 0x26200a;
        if GdipCreateBitmapFromScan0(
            w as i32,
            h as i32,
            (w * 4) as i32,
            ARGB32,
            Some(pixels.as_ptr()),
            &mut bmp,
        ) != Ok
        {
            return None;
        }
        Some(Self(bmp.cast(), pixels))
    }

    #[allow(dead_code)]
    pub unsafe fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.is_empty() {
            return None;
        }
        let hglobal = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).ok()?;
        let locked = GlobalLock(hglobal);
        if locked.is_null() {
            let _ = GlobalFree(hglobal);
            return None;
        }
        ptr::copy_nonoverlapping(bytes.as_ptr(), locked.cast(), bytes.len());
        let _ = GlobalUnlock(hglobal);
        let stream = match CreateStreamOnHGlobal(hglobal, true) {
            std::result::Result::Ok(s) => s,
            Err(_) => {
                let _ = GlobalFree(hglobal);
                return None;
            }
        };
        let mut image = ptr::null_mut();
        if GdipLoadImageFromStream(&stream, &mut image) != Ok || image.is_null() {
            return None;
        }
        // Detach from IStream by cloning into owned scan0 bitmap
        let raw = Self(image, vec![]);
        let (w, h) = raw.dimensions();
        raw.scaled(w.max(h))
    }

    pub unsafe fn dimensions(&self) -> (i32, i32) {
        let (mut x, mut y) = (0, 0);
        GdipGetImageWidth(self.0, &mut x);
        GdipGetImageHeight(self.0, &mut y);
        (x as i32, y as i32)
    }

    // Render into owned storage, releasing file handles and large frame buffers.
    pub unsafe fn scaled(&self, edge: i32) -> Option<Self> {
        let (iw, ih) = self.dimensions();
        if iw < 1 || ih < 1 {
            return None;
        }
        let scale = (edge as f64 / iw.max(ih) as f64).min(1.);
        let (w, h) = (
            ((iw as f64 * scale) as i32).max(1),
            ((ih as f64 * scale) as i32).max(1),
        );
        let mut bmp = ptr::null_mut();
        if GdipCreateBitmapFromScan0(w, h, 0, 0x26200a, None, &mut bmp) != Ok {
            return None;
        }
        let out = Self(bmp.cast(), vec![]);
        let mut g = ptr::null_mut();
        if GdipGetImageGraphicsContext(out.0, &mut g) != Ok {
            return None;
        }
        GdipSetInterpolationMode(g, InterpolationModeHighQualityBicubic);
        GdipSetPixelOffsetMode(g, PixelOffsetModeHighQuality);
        let ok = GdipDrawImageRectI(g, self.0, 0, 0, w, h) == Ok;
        GdipDeleteGraphics(g);
        ok.then_some(out)
    }

    /// Render to exact target physical desktop dimensions per FitMode (Cover / Contain / Stretch).
    pub unsafe fn fitted(&self, target_w: i32, target_h: i32, fit: FitMode) -> Option<Self> {
        let (iw, ih) = self.dimensions();
        if iw < 1 || ih < 1 || target_w < 1 || target_h < 1 {
            return None;
        }
        let mut bmp = ptr::null_mut();
        if GdipCreateBitmapFromScan0(target_w, target_h, 0, 0x26200a, None, &mut bmp) != Ok {
            return None;
        }
        let out = Self(bmp.cast(), vec![]);
        let mut g = ptr::null_mut();
        if GdipGetImageGraphicsContext(out.0, &mut g) != Ok {
            return None;
        }
        let _ = GdipGraphicsClear(g, 0xFF0E1117);
        GdipSetInterpolationMode(g, InterpolationModeHighQualityBicubic);
        GdipSetPixelOffsetMode(g, PixelOffsetModeHighQuality);

        let (dx, dy, dw, dh) = match fit {
            FitMode::Stretch => (0, 0, target_w, target_h),
            FitMode::Contain => {
                let scale = (target_w as f64 / iw as f64).min(target_h as f64 / ih as f64);
                let dw = (iw as f64 * scale).round() as i32;
                let dh = (ih as f64 * scale).round() as i32;
                ((target_w - dw) / 2, (target_h - dh) / 2, dw, dh)
            }
            FitMode::Cover => {
                let scale = (target_w as f64 / iw as f64).max(target_h as f64 / ih as f64);
                let dw = (iw as f64 * scale).round() as i32;
                let dh = (ih as f64 * scale).round() as i32;
                ((target_w - dw) / 2, (target_h - dh) / 2, dw, dh)
            }
        };

        let ok = GdipDrawImageRectI(g, self.0, dx, dy, dw, dh) == Ok;
        GdipDeleteGraphics(g);
        ok.then_some(out)
    }

    pub unsafe fn frame(path: &Path) -> Option<Self> {
        Self::frame_while(path, || true)
    }
    pub unsafe fn frame_while(path: &Path, current: impl Fn() -> bool) -> Option<Self> {
        if !current() {
            return None;
        }
        let first = Self::frame_at(path, 0)?;
        if !dark(&first.1) {
            return Some(first);
        }
        for at in [12_000_000, 20_000_000, 4_000_000, 40_000_000, 60_000_000] {
            if !current() {
                return None;
            }
            if let Some(img) = Self::frame_at(path, at) {
                if !dark(&img.1) {
                    return Some(img);
                }
            }
        }
        Some(first)
    }
    unsafe fn frame_at(path: &Path, at: i64) -> Option<Self> {
        use windows::Win32::Media::MediaFoundation::*;
        MFStartup(MF_VERSION, 0).ok()?;
        struct Session;
        impl Drop for Session {
            fn drop(&mut self) {
                unsafe {
                    let _ = MFShutdown();
                }
            }
        }
        let _session = Session;
        let mut opts = None;
        MFCreateAttributes(&mut opts, 1).ok()?;
        let opts = opts?;
        opts.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)
            .ok()?;
        let name = HSTRING::from(path.as_os_str());
        // A local byte stream avoids URI parsing and URL broker requirements.
        let reader = MFCreateFile(
            MF_ACCESSMODE_READ,
            MF_OPENMODE_FAIL_IF_NOT_EXIST,
            MF_FILEFLAGS_NONE,
            &name,
        )
        .and_then(|stream| MFCreateSourceReaderFromByteStream(&stream, &opts))
        .or_else(|_| MFCreateSourceReaderFromURL(&name, &opts))
        .ok()?;
        let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        reader
            .SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)
            .ok()?;
        reader.SetStreamSelection(stream, true).ok()?;
        let rgb = MFCreateMediaType().ok()?;
        rgb.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).ok()?;
        rgb.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32).ok()?;
        reader.SetCurrentMediaType(stream, None, &rgb).ok()?;
        if at > 0 {
            reader
                .SetCurrentPosition(
                    &windows::core::GUID::zeroed(),
                    &windows::core::PROPVARIANT::from(at),
                )
                .ok()?;
        }
        let mut sample = None;
        for _ in 0..8 {
            let mut flags = 0;
            reader
                .ReadSample(stream, 0, None, Some(&mut flags), None, Some(&mut sample))
                .ok()?;
            if sample.is_some() {
                break;
            }
            if flags & 3 != 0 {
                return None;
            }
        }
        let layout = reader.GetCurrentMediaType(stream).ok()?;
        if layout.GetGUID(&MF_MT_SUBTYPE).ok()? != MFVideoFormat_RGB32 {
            return None;
        }
        let size = layout.GetUINT64(&MF_MT_FRAME_SIZE).ok()?;
        let (w, h) = ((size >> 32) as i32, size as i32);
        if !(1..=8192).contains(&w) || !(1..=8192).contains(&h) {
            return None;
        }
        let stride = layout
            .GetUINT32(&MF_MT_DEFAULT_STRIDE)
            .unwrap_or((w * 4) as u32) as i32;
        let length = stride.unsigned_abs().checked_mul(h as u32)?;
        if stride.unsigned_abs() < (w * 4) as u32 || length > 256 * 1024 * 1024 {
            return None;
        }
        let buffer = sample?.ConvertToContiguousBuffer().ok()?;
        let mut data = ptr::null_mut();
        let mut bytes = 0;
        buffer.Lock(&mut data, None, Some(&mut bytes)).ok()?;
        let pixels = if bytes >= length && !data.is_null() {
            Some(std::slice::from_raw_parts(data, length as usize).to_vec())
        } else {
            None
        };
        let _ = buffer.Unlock();
        let pixels = pixels?;
        let offset = if stride < 0 {
            length - stride.unsigned_abs()
        } else {
            0
        };
        let first = pixels.as_ptr().add(offset as usize);
        let mut bmp = ptr::null_mut();
        const RGB32: i32 = 0x22009;
        if GdipCreateBitmapFromScan0(w, h, stride, RGB32, Some(first), &mut bmp) != Ok {
            return None;
        }
        Some(Self(bmp.cast(), pixels))
    }

    pub unsafe fn open(path: &Path) -> Option<Self> {
        let mut image = ptr::null_mut();
        let name = HSTRING::from(path.as_os_str());
        if GdipLoadImageFromFile(&name, &mut image) != Ok {
            return None;
        }
        Some(Self(image, Vec::new()))
    }

    pub unsafe fn draw(&self, dc: HDC, x: i32, y: i32, w: i32, h: i32) {
        let (mut iw, mut ih) = (0, 0);
        GdipGetImageWidth(self.0, &mut iw);
        GdipGetImageHeight(self.0, &mut ih);
        if iw == 0 || ih == 0 {
            return;
        }
        let scale = (w as f64 / iw as f64).min(h as f64 / ih as f64);
        let (dw, dh) = ((iw as f64 * scale) as i32, (ih as f64 * scale) as i32);
        let mut g = ptr::null_mut();
        if GdipCreateFromHDC(dc, &mut g) == Ok {
            GdipSetInterpolationMode(g, InterpolationModeHighQualityBicubic);
            GdipDrawImageRectI(g, self.0, x + (w - dw) / 2, y + (h - dh) / 2, dw, dh);
            GdipDeleteGraphics(g);
        }
    }

    pub unsafe fn save(&self, path: &Path) -> bool {
        let bmp = windows::core::GUID::from_u128(0x557cf400_1a04_11d3_9a73_0000f81ef32e);
        GdipSaveImageToFile(self.0, &HSTRING::from(path.as_os_str()), &bmp, ptr::null()) == Ok
    }

    pub unsafe fn select_gif_frame(&self, n: u32) -> bool {
        let time = windows::core::GUID::from_u128(0x6aedbd6d_3fb5_418a_83a6_7f45229dc872);
        let mut count = 0;
        GdipImageGetFrameCount(self.0, &time, &mut count) == Ok
            && count > 1
            && GdipImageSelectActiveFrame(self.0, &time, ((n * count) / 5).clamp(1, count - 1))
                == Ok
    }

    /// Save at true physical desktop resolution per FitMode and set Windows wallpaper.
    pub unsafe fn apply_fit(&self, fit: FitMode) -> bool {
        let Some(root) = std::env::var_os("LOCALAPPDATA") else {
            return false;
        };
        let dir = Path::new(&root).join("FeatherWall");
        if std::fs::create_dir_all(&dir).is_err() {
            return false;
        }
        let (pw, ph) = dpi::primary_size();
        let fitted = self.fitted(pw, ph, fit);
        let target = fitted.as_ref().unwrap_or(self);
        let path = dir.join("still.bmp");
        if !target.save(&path) {
            return false;
        }
        set_fill_wallpaper_style();
        let name = HSTRING::from(path.as_os_str());
        SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            Some(PCWSTR(name.as_ptr()).0.cast_mut().cast()),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
        .is_ok()
    }
}

unsafe fn set_fill_wallpaper_style() {
    use windows::Win32::System::Registry::RegCloseKey;
    let mut key = windows::Win32::System::Registry::HKEY::default();
    if RegOpenKeyExW(
        HKEY_CURRENT_USER,
        w!("Control Panel\\Desktop"),
        0,
        KEY_SET_VALUE,
        &mut key,
    )
    .is_ok()
    {
        let style: Vec<u16> = "10\0".encode_utf16().collect();
        let tile: Vec<u16> = "0\0".encode_utf16().collect();
        let _ = RegSetValueExW(
            key,
            w!("WallpaperStyle"),
            0,
            REG_SZ,
            Some(std::slice::from_raw_parts(
                style.as_ptr().cast(),
                style.len() * 2,
            )),
        );
        let _ = RegSetValueExW(
            key,
            w!("TileWallpaper"),
            0,
            REG_SZ,
            Some(std::slice::from_raw_parts(
                tile.as_ptr().cast(),
                tile.len() * 2,
            )),
        );
        let _ = RegCloseKey(key);
    }
}

#[allow(dead_code)]
pub unsafe fn current_wallpaper() -> Option<PathBuf> {
    let mut buf = [0u16; 1024];
    if SystemParametersInfoW(
        SPI_GETDESKWALLPAPER,
        buf.len() as u32,
        Some(buf.as_mut_ptr().cast()),
        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
    )
    .is_ok()
    {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        if end > 0 {
            return Some(PathBuf::from(String::from_utf16_lossy(&buf[..end])));
        }
    }
    None
}

impl Drop for Picture {
    fn drop(&mut self) {
        unsafe {
            GdipDisposeImage(self.0);
        }
    }
}

pub(crate) fn dark(bytes: &[u8]) -> bool {
    let mut light = 0usize;
    let mut total = 0usize;
    for b in bytes.chunks_exact(4).step_by((bytes.len() / 16384).max(1)) {
        total += 1;
        if b[0].max(b[1]).max(b[2]) > 24 {
            light += 1;
        }
    }
    total == 0 || light * 100 < total
}
#[test]
fn black_frame_detection() {
    assert!(dark(&[0, 0, 0, 255].repeat(100)));
    assert!(!dark(&[42, 25, 90, 255].repeat(100)));
}
