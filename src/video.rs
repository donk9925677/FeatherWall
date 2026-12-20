use crate::{d3d_scene::D3dTarget, settings::FitMode};
use std::{
    ffi::c_void,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use windows::{
    core::{Interface, Result, BSTR, GUID, HRESULT, HSTRING, PCWSTR},
    Win32::{
        Foundation::{E_FAIL, FALSE, HWND, RECT, S_OK},
        Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
        Media::MediaFoundation::*,
        System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER},
    },
};

struct MfSession;
impl MfSession {
    unsafe fn start() -> Result<Self> {
        MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET)?;
        Ok(Self)
    }
}
impl Drop for MfSession {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
        }
    }
}

#[derive(Default)]
struct EngineFlags {
    ready: AtomicBool,
    playing: AtomicBool,
    failed: AtomicBool,
    err_code: AtomicU32,
}

#[repr(C)]
struct NotifyVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    event_notify: unsafe extern "system" fn(*mut c_void, u32, usize, u32) -> HRESULT,
}

#[repr(C)]
struct NotifyCom {
    vtbl: *const NotifyVtbl,
    refs: AtomicU32,
    flags: Arc<EngineFlags>,
}

unsafe extern "system" fn notify_qi(
    this: *mut c_void,
    _iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_FAIL;
    }
    *out = this;
    notify_add_ref(this);
    S_OK
}

unsafe extern "system" fn notify_add_ref(this: *mut c_void) -> u32 {
    let me = &*(this as *const NotifyCom);
    me.refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn notify_release(this: *mut c_void) -> u32 {
    let me = &*(this as *const NotifyCom);
    let prev = me.refs.fetch_sub(1, Ordering::AcqRel);
    if prev == 1 {
        drop(Box::from_raw(this as *mut NotifyCom));
        0
    } else {
        prev - 1
    }
}

unsafe extern "system" fn notify_event(
    this: *mut c_void,
    event: u32,
    param1: usize,
    _param2: u32,
) -> HRESULT {
    let me = &*(this as *const NotifyCom);
    match MF_MEDIA_ENGINE_EVENT(event as i32) {
        MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA
        | MF_MEDIA_ENGINE_EVENT_CANPLAY
        | MF_MEDIA_ENGINE_EVENT_CANPLAYTHROUGH => {
            me.flags.ready.store(true, Ordering::Release);
        }
        MF_MEDIA_ENGINE_EVENT_PLAYING => {
            me.flags.ready.store(true, Ordering::Release);
            me.flags.playing.store(true, Ordering::Release);
        }
        MF_MEDIA_ENGINE_EVENT_ERROR => {
            me.flags.err_code.store(param1 as u32, Ordering::Release);
            me.flags.failed.store(true, Ordering::Release);
        }
        _ => {}
    }
    S_OK
}

static NOTIFY_VTBL: NotifyVtbl = NotifyVtbl {
    query_interface: notify_qi,
    add_ref: notify_add_ref,
    release: notify_release,
    event_notify: notify_event,
};

unsafe fn make_notify(flags: Arc<EngineFlags>) -> IMFMediaEngineNotify {
    let raw = Box::into_raw(Box::new(NotifyCom {
        vtbl: &NOTIFY_VTBL,
        refs: AtomicU32::new(1),
        flags,
    })) as *mut c_void;
    IMFMediaEngineNotify::from_raw(raw)
}

/// Bind a local file via Win32 IMFByteStream so special characters (`[`, `]`, `&`, `#`, `%`, spaces, CJK)
/// never break Media Foundation URI parsing!
unsafe fn set_engine_file_source(engine: &IMFMediaEngine, path: &Path) -> Result<()> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .filter(|s| s.chars().all(|c| c.is_ascii_alphanumeric()))
        .unwrap_or("mp4");
    let virtual_url = BSTR::from(format!("file:///featherwall.{ext}"));
    if let Ok(ex) = engine.cast::<IMFMediaEngineEx>() {
        if let Ok(stream) = MFCreateFile(
            MF_ACCESSMODE_READ,
            MF_OPENMODE_FAIL_IF_NOT_EXIST,
            MF_FILEFLAGS_NONE,
            &HSTRING::from(path.as_os_str()),
        ) {
            if ex.SetSourceFromByteStream(&stream, &virtual_url).is_ok() {
                return Ok(());
            }
        }
    }
    // Fallback to percent-encoded file URI
    let abs = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let raw = abs.to_string_lossy();
    let trimmed = raw.strip_prefix(r"\\?\").unwrap_or(&raw).replace('\\', "/");
    let mut uri = String::from("file:///");
    for b in trimmed.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b':' | b'-' | b'_' | b'.' => {
                uri.push(*b as char)
            }
            other => uri.push_str(&format!("%{other:02X}")),
        }
    }
    engine.SetSource(&BSTR::from(uri))
}

fn fit_rects(
    video_w: u32,
    video_h: u32,
    dst_w: u32,
    dst_h: u32,
    fit: FitMode,
) -> (MFVideoNormalizedRect, RECT) {
    let full_src = MFVideoNormalizedRect {
        left: 0.0,
        top: 0.0,
        right: 1.0,
        bottom: 1.0,
    };
    let full_dst = RECT {
        left: 0,
        top: 0,
        right: dst_w as i32,
        bottom: dst_h as i32,
    };
    if video_w == 0 || video_h == 0 || dst_w == 0 || dst_h == 0 || fit == FitMode::Stretch {
        return (full_src, full_dst);
    }
    let va = video_w as f32 / video_h as f32;
    let da = dst_w as f32 / dst_h as f32;
    if (va - da).abs() < 0.002 {
        return (full_src, full_dst);
    }
    match fit {
        FitMode::Cover => {
            if va > da {
                let keep = da / va;
                let m = (1.0 - keep) * 0.5;
                (
                    MFVideoNormalizedRect {
                        left: m,
                        top: 0.0,
                        right: 1.0 - m,
                        bottom: 1.0,
                    },
                    full_dst,
                )
            } else {
                let keep = va / da;
                let m = (1.0 - keep) * 0.5;
                (
                    MFVideoNormalizedRect {
                        left: 0.0,
                        top: m,
                        right: 1.0,
                        bottom: 1.0 - m,
                    },
                    full_dst,
                )
            }
        }
        FitMode::Contain => {
            if va > da {
                let h = (dst_w as f32 / va).round() as i32;
                let top = ((dst_h as i32) - h) / 2;
                (
                    full_src,
                    RECT {
                        left: 0,
                        top,
                        right: dst_w as i32,
                        bottom: top + h,
                    },
                )
            } else {
                let w = (dst_h as f32 * va).round() as i32;
                let left = ((dst_w as i32) - w) / 2;
                (
                    full_src,
                    RECT {
                        left,
                        top: 0,
                        right: left + w,
                        bottom: dst_h as i32,
                    },
                )
            }
        }
        FitMode::Stretch => (full_src, full_dst),
    }
}

/// Detect human-readable codec hint when Windows fails to decode an MP4/video container.
pub fn diagnose_codec_hint(path: &Path) -> Option<String> {
    let mut f = File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let mut buf = vec![0u8; len.min(262_144) as usize];
    let _ = f.read(&mut buf);
    let mut scan = String::from_utf8_lossy(&buf).into_owned();
    if len > 262_144 {
        let tail_len = len.min(524_288) as usize;
        let _ = f.seek(SeekFrom::End(-(tail_len as i64)));
        let mut tbuf = vec![0u8; tail_len];
        let _ = f.read(&mut tbuf);
        scan.push_str(&String::from_utf8_lossy(&tbuf));
    }
    if scan.contains("hvc1") || scan.contains("hev1") {
        Some("此视频为 HEVC (H.265) 编码，本机 Windows 缺少 HEVC 视频扩展解码器".into())
    } else if scan.contains("av01") {
        Some("此视频为 AV1 编码，本机显卡/系统缺少 AV1 视频扩展解码器".into())
    } else if scan.contains("vp09") || scan.contains("vp08") {
        Some("此视频为 VP8/VP9 编码，本机缺少 VP9 视频扩展解码器".into())
    } else {
        None
    }
}

/// Ultra-low-CPU native hardware rendering mode (`MF_MEDIA_ENGINE_PLAYBACK_HWND`).
/// GPU NVDEC + DWM present frames directly with ZERO per-frame CPU timer wakeups!
pub struct DirectHwndVideo {
    _mf: MfSession,
    engine: IMFMediaEngine,
    ex: IMFMediaEngineEx,
    flags: Arc<EngineFlags>,
    width: u32,
    height: u32,
    fit: FitMode,
    native_w: u32,
    native_h: u32,
    stream_applied: bool,
    has_audio: bool,
    last_time: f64,
    pub loops: u32,
}

impl DirectHwndVideo {
    pub unsafe fn open(
        path: &Path,
        hwnd: HWND,
        width: u32,
        height: u32,
        level: u8,
        force_mute: bool,
        fit: FitMode,
    ) -> Result<Self> {
        let mf = MfSession::start()?;
        let mut attrs_opt = None;
        MFCreateAttributes(&mut attrs_opt, 4)?;
        let attrs = attrs_opt.ok_or(E_FAIL)?;

        let flags = Arc::new(EngineFlags::default());
        let cb = make_notify(Arc::clone(&flags));
        attrs.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &cb)?;
        attrs.SetUINT64(&MF_MEDIA_ENGINE_PLAYBACK_HWND, hwnd.0 as usize as u64)?;

        let factory: IMFMediaEngineClassFactory =
            CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
        let engine = factory.CreateInstance(0, &attrs)?;
        let ex: IMFMediaEngineEx = engine.cast()?;

        engine.SetLoop(true)?;
        engine.SetMuted(force_mute || level == 0)?;
        engine.SetVolume((level as f64 / 100.0).clamp(0.0, 1.0))?;
        set_engine_file_source(&engine, path)?;
        engine.Play()?;

        Ok(Self {
            _mf: mf,
            engine,
            ex,
            flags,
            width,
            height,
            fit,
            native_w: 0,
            native_h: 0,
            stream_applied: false,
            has_audio: true,
            last_time: 0.0,
            loops: 0,
        })
    }

    pub unsafe fn apply_fit(&mut self, fit: FitMode) {
        self.fit = fit;
        if self.native_w > 0 && self.native_h > 0 {
            let (src, dst) = fit_rects(self.native_w, self.native_h, self.width, self.height, fit);
            let border = MFARGB {
                rgbBlue: 0,
                rgbGreen: 0,
                rgbRed: 0,
                rgbAlpha: 255,
            };
            let _ = self
                .ex
                .UpdateVideoStream(Some(&src), Some(&dst), Some(&border));
            self.stream_applied = true;
        }
    }

    pub unsafe fn tick(&mut self, paused: bool) -> Result<bool> {
        if self.flags.failed.load(Ordering::Acquire) {
            return Err(E_FAIL.into());
        }
        if paused {
            if !self.engine.IsPaused().as_bool() {
                let _ = self.engine.Pause();
            }
            return Ok(false);
        } else if self.engine.IsPaused().as_bool() {
            let _ = self.engine.Play();
        }

        if self.flags.ready.load(Ordering::Acquire) && !self.stream_applied {
            let (mut vw, mut vh) = (0u32, 0u32);
            if self
                .engine
                .GetNativeVideoSize(Some(&mut vw), Some(&mut vh))
                .is_ok()
                && vw > 0
                && vh > 0
            {
                self.native_w = vw;
                self.native_h = vh;
                self.apply_fit(self.fit);
            }
            self.has_audio = self.engine.HasAudio().as_bool();
        }

        let cur = self.engine.GetCurrentTime();
        if cur.is_finite() {
            if cur + 0.5 < self.last_time && self.last_time > 0.5 {
                self.loops += 1;
            }
            self.last_time = cur;
        }
        Ok(self.flags.playing.load(Ordering::Acquire) || self.stream_applied)
    }

    pub unsafe fn set_volume(&mut self, level: u8, force_mute: bool) -> Result<()> {
        self.engine.SetMuted(force_mute || level == 0)?;
        self.engine
            .SetVolume((level as f64 / 100.0).clamp(0.0, 1.0))
    }

    pub unsafe fn current_time(&self) -> f64 {
        let t = self.engine.GetCurrentTime();
        if t.is_finite() && t >= 0.0 {
            t
        } else {
            0.0
        }
    }

    pub unsafe fn is_playing(&self) -> bool {
        !self.engine.IsPaused().as_bool()
            && !self.flags.failed.load(Ordering::Acquire)
            && (self.flags.playing.load(Ordering::Acquire)
                || self.flags.ready.load(Ordering::Acquire))
    }

    pub fn has_audio(&self) -> bool {
        self.has_audio
    }
}

impl Drop for DirectHwndVideo {
    fn drop(&mut self) {
        unsafe {
            let _ = self.engine.Pause();
            let _ = self.engine.Shutdown();
        }
    }
}

/// D3D11 DXGI Frame-Server hardware video engine (with FPS throttling + pixel readback for tests).
pub struct HardwareVideo {
    _mf: MfSession,
    d3d: D3dTarget,
    _dxgi_mgr: IMFDXGIDeviceManager,
    engine: IMFMediaEngine,
    flags: Arc<EngineFlags>,
    has_audio: bool,
    fit: FitMode,
    fps_cap: u8,
    last_present: Instant,
    pub native_w: u32,
    pub native_h: u32,
    pub frames_presented: u64,
    last_time: f64,
    pub loops: u32,
}

impl HardwareVideo {
    pub unsafe fn open(
        path: &Path,
        hwnd: HWND,
        width: u32,
        height: u32,
        level: u8,
        force_mute: bool,
        fit: FitMode,
        fps_cap: u8,
    ) -> Result<Self> {
        let mf = MfSession::start()?;
        let d3d = D3dTarget::new(hwnd, width, height)?;

        let mut token = 0u32;
        let mut mgr_opt = None;
        MFCreateDXGIDeviceManager(&mut token, &mut mgr_opt)?;
        let dxgi_mgr = mgr_opt.ok_or(E_FAIL)?;
        dxgi_mgr.ResetDevice(&d3d.device, token)?;

        let mut attrs_opt = None;
        MFCreateAttributes(&mut attrs_opt, 4)?;
        let attrs = attrs_opt.ok_or(E_FAIL)?;

        let flags = Arc::new(EngineFlags::default());
        let cb = make_notify(Arc::clone(&flags));
        attrs.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &cb)?;
        attrs.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &dxgi_mgr)?;
        attrs.SetUINT32(
            &MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT,
            DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32,
        )?;

        let factory: IMFMediaEngineClassFactory =
            CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
        let engine = factory.CreateInstance(0, &attrs)?;

        engine.SetLoop(true)?;
        engine.SetMuted(force_mute || level == 0)?;
        engine.SetVolume((level as f64 / 100.0).clamp(0.0, 1.0))?;
        set_engine_file_source(&engine, path)?;
        engine.Play()?;

        Ok(Self {
            _mf: mf,
            d3d,
            _dxgi_mgr: dxgi_mgr,
            engine,
            flags,
            has_audio: true,
            fit,
            fps_cap: fps_cap.max(15),
            last_present: Instant::now() - Duration::from_secs(1),
            native_w: 0,
            native_h: 0,
            frames_presented: 0,
            last_time: 0.0,
            loops: 0,
        })
    }

    pub unsafe fn tick(&mut self, paused: bool) -> Result<bool> {
        if self.flags.failed.load(Ordering::Acquire) {
            return Err(E_FAIL.into());
        }
        if paused {
            if !self.engine.IsPaused().as_bool() {
                let _ = self.engine.Pause();
            }
            return Ok(false);
        } else if self.engine.IsPaused().as_bool() {
            let _ = self.engine.Play();
        }

        if self.native_w == 0 && self.flags.ready.load(Ordering::Acquire) {
            let (mut vw, mut vh) = (0u32, 0u32);
            if self
                .engine
                .GetNativeVideoSize(Some(&mut vw), Some(&mut vh))
                .is_ok()
                && vw > 0
                && vh > 0
            {
                self.native_w = vw;
                self.native_h = vh;
            }
            self.has_audio = self.engine.HasAudio().as_bool();
        }

        // Enforce FPS cap to prevent 60fps 4K polling spikes
        let min_interval =
            Duration::from_millis((1000 / self.fps_cap.max(15) as u64).saturating_sub(2));
        if self.frames_presented > 0 && self.last_present.elapsed() < min_interval {
            return Ok(false);
        }

        if let Ok(pts) = self.engine.OnVideoStreamTick() {
            if pts >= 0 {
                let back = self.d3d.back_buffer()?;
                let (src, dst) = fit_rects(
                    self.native_w,
                    self.native_h,
                    self.d3d.width,
                    self.d3d.height,
                    self.fit,
                );
                let border = MFARGB {
                    rgbBlue: 0,
                    rgbGreen: 0,
                    rgbRed: 0,
                    rgbAlpha: 255,
                };
                if self
                    .engine
                    .TransferVideoFrame(&back, Some(&src), &dst, Some(&border))
                    .is_ok()
                {
                    let _ = self.d3d.present();
                    self.last_present = Instant::now();
                    self.frames_presented += 1;
                    let cur = self.engine.GetCurrentTime();
                    if cur + 0.5 < self.last_time && self.last_time > 0.5 {
                        self.loops += 1;
                    }
                    self.last_time = cur;
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub unsafe fn set_volume(&mut self, level: u8, force_mute: bool) -> Result<()> {
        self.engine.SetMuted(force_mute || level == 0)?;
        self.engine
            .SetVolume((level as f64 / 100.0).clamp(0.0, 1.0))
    }

    pub unsafe fn current_time(&self) -> f64 {
        let t = self.engine.GetCurrentTime();
        if t.is_finite() && t >= 0.0 {
            t
        } else {
            0.0
        }
    }

    pub unsafe fn is_playing(&self) -> bool {
        !self.engine.IsPaused().as_bool() && !self.flags.failed.load(Ordering::Acquire)
    }

    pub fn has_audio(&self) -> bool {
        self.has_audio
    }

    pub unsafe fn capture_bgra(&self) -> Result<(u32, u32, Vec<u8>)> {
        self.d3d.capture_bgra()
    }
}

impl Drop for HardwareVideo {
    fn drop(&mut self) {
        unsafe {
            let _ = self.engine.Pause();
            let _ = self.engine.Shutdown();
        }
    }
}

/// Fallback MFPlay backend with FitMode support.
pub struct MfPlayFallback {
    media: IMFPMediaPlayer,
    has_audio: bool,
    width: u32,
    height: u32,
    fit: FitMode,
    pub loops: u32,
}

impl MfPlayFallback {
    pub unsafe fn open(
        path: &Path,
        hwnd: HWND,
        width: u32,
        height: u32,
        level: u8,
        force_mute: bool,
        fit: FitMode,
    ) -> Result<Self> {
        let mut player = None;
        MFPCreateMediaPlayer(
            PCWSTR::null(),
            false,
            MFP_OPTION_NONE,
            None,
            hwnd,
            Some(&mut player),
        )?;
        let media = player.ok_or(E_FAIL)?;
        let mut item = None;
        media.CreateMediaItemFromURL(&HSTRING::from(path.as_os_str()), true, 0, Some(&mut item))?;
        let item = item.ok_or(E_FAIL)?;
        let (mut video, mut audio) = (FALSE, FALSE);
        item.HasVideo(None, Some(&mut video))?;
        item.HasAudio(None, Some(&mut audio))?;
        if !video.as_bool() {
            return Err(E_FAIL.into());
        }
        media.SetMediaItem(&item)?;
        let ar_mode = if fit == FitMode::Contain { 1 } else { 0 };
        let _ = media.SetAspectRatioMode(ar_mode);
        if audio.as_bool() {
            let _ = media.SetMute(force_mute || level == 0);
            let _ = media.SetVolume((level as f32 / 100.0).clamp(0.0, 1.0));
        }
        media.Play()?;
        Ok(Self {
            media,
            has_audio: audio.as_bool(),
            width,
            height,
            fit,
            loops: 0,
        })
    }

    pub unsafe fn tick(&mut self, paused: bool) -> Result<()> {
        let state = self.media.GetState()?;
        if paused {
            if state == MFP_MEDIAPLAYER_STATE_PLAYING {
                self.media.Pause()?;
            }
        } else if state == MFP_MEDIAPLAYER_STATE_STOPPED || state == MFP_MEDIAPLAYER_STATE_PAUSED {
            if state == MFP_MEDIAPLAYER_STATE_STOPPED {
                self.loops += 1;
            }
            self.media.Play()?;
        } else if state == MFP_MEDIAPLAYER_STATE_PLAYING {
            let mut sz = windows::Win32::Foundation::SIZE::default();
            let mut ar = windows::Win32::Foundation::SIZE::default();
            if self
                .media
                .GetNativeVideoSize(Some(&mut sz), Some(&mut ar))
                .is_ok()
                && sz.cx > 0
                && sz.cy > 0
            {
                let (src, _) = fit_rects(
                    sz.cx as u32,
                    sz.cy as u32,
                    self.width,
                    self.height,
                    self.fit,
                );
                let _ = self.media.SetVideoSourceRect(&src);
            }
            let _ = self.media.UpdateVideo();
        }
        Ok(())
    }

    pub unsafe fn set_volume(&mut self, level: u8, force_mute: bool) -> Result<()> {
        if self.has_audio {
            self.media.SetMute(force_mute || level == 0)?;
            self.media
                .SetVolume((level as f32 / 100.0).clamp(0.0, 1.0))?;
        }
        Ok(())
    }

    pub unsafe fn is_playing(&self) -> bool {
        self.media.GetState() == Ok(MFP_MEDIAPLAYER_STATE_PLAYING)
    }

    pub fn has_audio(&self) -> bool {
        self.has_audio
    }
}

impl Drop for MfPlayFallback {
    fn drop(&mut self) {
        unsafe {
            let _ = self.media.Shutdown();
        }
    }
}

enum VideoBackend {
    DirectHwnd(DirectHwndVideo),
    FrameServer(HardwareVideo),
    MfPlay(MfPlayFallback),
    DirectShow(crate::graph::Graph),
}

/// Self-healing multi-backend video player with runtime async fallback:
/// DirectHwnd (zero-CPU DWM hardware直出) -> D3D11 FrameServer -> MFPlay -> DirectShow.
pub struct VideoEngine {
    inner: VideoBackend,
    path: PathBuf,
    hwnd: HWND,
    width: u32,
    height: u32,
    level: u8,
    force_mute: bool,
    fit: FitMode,
    fps_cap: u8,
}

impl VideoEngine {
    pub unsafe fn open(
        path: &Path,
        hwnd: HWND,
        width: u32,
        height: u32,
        level: u8,
        force_mute: bool,
        fit: FitMode,
        fps_cap: u8,
        prefer_frame_server: bool,
    ) -> std::result::Result<Self, String> {
        let inner = if prefer_frame_server {
            if let Ok(hw) =
                HardwareVideo::open(path, hwnd, width, height, level, force_mute, fit, fps_cap)
            {
                VideoBackend::FrameServer(hw)
            } else if let Ok(dh) =
                DirectHwndVideo::open(path, hwnd, width, height, level, force_mute, fit)
            {
                VideoBackend::DirectHwnd(dh)
            } else if let Ok(mf) =
                MfPlayFallback::open(path, hwnd, width, height, level, force_mute, fit)
            {
                VideoBackend::MfPlay(mf)
            } else if let Ok(ds) =
                crate::graph::Graph::open(path, hwnd, if force_mute { 0 } else { level }, fit)
            {
                VideoBackend::DirectShow(ds)
            } else {
                return Err(diagnose_codec_hint(path)
                    .unwrap_or_else(|| "所有视频解码后端均无法打开此文件".into()));
            }
        } else if let Ok(dh) =
            DirectHwndVideo::open(path, hwnd, width, height, level, force_mute, fit)
        {
            VideoBackend::DirectHwnd(dh)
        } else if let Ok(hw) =
            HardwareVideo::open(path, hwnd, width, height, level, force_mute, fit, fps_cap)
        {
            VideoBackend::FrameServer(hw)
        } else if let Ok(mf) =
            MfPlayFallback::open(path, hwnd, width, height, level, force_mute, fit)
        {
            VideoBackend::MfPlay(mf)
        } else if let Ok(ds) =
            crate::graph::Graph::open(path, hwnd, if force_mute { 0 } else { level }, fit)
        {
            VideoBackend::DirectShow(ds)
        } else {
            return Err(diagnose_codec_hint(path)
                .unwrap_or_else(|| "所有视频解码后端均无法打开此文件".into()));
        };

        Ok(Self {
            inner,
            path: path.to_path_buf(),
            hwnd,
            width,
            height,
            level,
            force_mute,
            fit,
            fps_cap,
        })
    }

    pub fn needs_fast_timer(&self) -> bool {
        matches!(self.inner, VideoBackend::FrameServer(_))
    }

    pub fn backend_name(&self) -> &'static str {
        match self.inner {
            VideoBackend::DirectHwnd(_) => "硬件直出(零拷贝)",
            VideoBackend::FrameServer(_) => "D3D11硬件解码",
            VideoBackend::MfPlay(_) => "MFPlay引擎",
            VideoBackend::DirectShow(_) => "DirectShow引擎",
        }
    }

    pub unsafe fn set_fit(&mut self, fit: FitMode) {
        self.fit = fit;
        match &mut self.inner {
            VideoBackend::DirectHwnd(d) => d.apply_fit(fit),
            VideoBackend::FrameServer(h) => h.fit = fit,
            VideoBackend::MfPlay(m) => m.fit = fit,
            VideoBackend::DirectShow(_) => {}
        }
    }

    pub fn set_fps_cap(&mut self, fps: u8) {
        self.fps_cap = fps.max(15);
        if let VideoBackend::FrameServer(h) = &mut self.inner {
            h.fps_cap = self.fps_cap;
        }
    }

    unsafe fn try_fallback(&mut self) -> std::result::Result<(), String> {
        let stage = match self.inner {
            VideoBackend::DirectHwnd(_) => 0,
            VideoBackend::FrameServer(_) => 1,
            VideoBackend::MfPlay(_) => 2,
            VideoBackend::DirectShow(_) => 3,
        };
        if stage < 1 {
            if let Ok(hw) = HardwareVideo::open(
                &self.path,
                self.hwnd,
                self.width,
                self.height,
                self.level,
                self.force_mute,
                self.fit,
                self.fps_cap,
            ) {
                self.inner = VideoBackend::FrameServer(hw);
                return Ok(());
            }
        }
        if stage < 2 {
            if let Ok(mf) = MfPlayFallback::open(
                &self.path,
                self.hwnd,
                self.width,
                self.height,
                self.level,
                self.force_mute,
                self.fit,
            ) {
                self.inner = VideoBackend::MfPlay(mf);
                return Ok(());
            }
        }
        if stage < 3 {
            if let Ok(ds) = crate::graph::Graph::open(
                &self.path,
                self.hwnd,
                if self.force_mute { 0 } else { self.level },
                self.fit,
            ) {
                self.inner = VideoBackend::DirectShow(ds);
                return Ok(());
            }
        }
        Err(diagnose_codec_hint(&self.path)
            .unwrap_or_else(|| "视频解码失败，可能是编码格式不受当前系统支持".into()))
    }

    pub unsafe fn tick(&mut self, paused: bool) -> std::result::Result<bool, String> {
        let res = match &mut self.inner {
            VideoBackend::DirectHwnd(d) => d.tick(paused),
            VideoBackend::FrameServer(h) => h.tick(paused),
            VideoBackend::MfPlay(m) => m.tick(paused).map(|_| m.is_playing()),
            VideoBackend::DirectShow(g) => (|| -> Result<bool> {
                if g.finished()? {
                    g.rewind()?;
                }
                let st = g.control.GetState(0)?;
                if paused {
                    if st == 2 {
                        g.control.Pause()?;
                    }
                    Ok(false)
                } else {
                    if st != 2 {
                        g.control.Run()?;
                    }
                    Ok(true)
                }
            })(),
        };
        match res {
            Ok(v) => Ok(v),
            Err(_) => {
                // Async decode failure -> seamlessly fall back to next backend!
                self.try_fallback()?;
                Ok(false)
            }
        }
    }

    pub unsafe fn set_volume(&mut self, level: u8, force_mute: bool) -> Result<()> {
        self.level = level;
        self.force_mute = force_mute;
        match &mut self.inner {
            VideoBackend::DirectHwnd(d) => d.set_volume(level, force_mute),
            VideoBackend::FrameServer(h) => h.set_volume(level, force_mute),
            VideoBackend::MfPlay(m) => m.set_volume(level, force_mute),
            VideoBackend::DirectShow(g) => g.volume(if force_mute { 0 } else { level }),
        }
    }

    pub unsafe fn is_playing(&self) -> bool {
        match &self.inner {
            VideoBackend::DirectHwnd(d) => d.is_playing(),
            VideoBackend::FrameServer(h) => h.is_playing(),
            VideoBackend::MfPlay(m) => m.is_playing(),
            VideoBackend::DirectShow(g) => g.control.GetState(0) == Ok(2),
        }
    }

    pub fn has_audio(&self) -> bool {
        match &self.inner {
            VideoBackend::DirectHwnd(d) => d.has_audio(),
            VideoBackend::FrameServer(h) => h.has_audio(),
            VideoBackend::MfPlay(m) => m.has_audio(),
            VideoBackend::DirectShow(g) => g.has_audio(),
        }
    }

    pub unsafe fn position_sec(&self) -> f64 {
        match &self.inner {
            VideoBackend::DirectHwnd(d) => d.current_time(),
            VideoBackend::FrameServer(h) => h.current_time(),
            VideoBackend::MfPlay(_) => 0.0,
            VideoBackend::DirectShow(g) => g.current_position(),
        }
    }

    pub fn frames_presented(&self) -> u64 {
        match &self.inner {
            VideoBackend::FrameServer(h) => h.frames_presented,
            VideoBackend::DirectHwnd(d) => u64::from(d.stream_applied),
            _ => 0,
        }
    }

    pub fn loops(&self) -> u32 {
        match &self.inner {
            VideoBackend::DirectHwnd(d) => d.loops,
            VideoBackend::FrameServer(h) => h.loops,
            VideoBackend::MfPlay(m) => m.loops,
            VideoBackend::DirectShow(_) => 0,
        }
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub unsafe fn capture_bgra(&self) -> Option<(u32, u32, Vec<u8>)> {
        match &self.inner {
            VideoBackend::FrameServer(h) => h.capture_bgra().ok(),
            _ => None,
        }
    }
}

/// Lightweight audio-only looper for Scene wallpapers with background soundtracks (.mp3/.wav/.flac).
pub struct AudioLoop {
    _mf: MfSession,
    engine: IMFMediaEngine,
    base_volume: f32,
}

impl AudioLoop {
    pub unsafe fn open(path: &Path, base_volume: f32, level: u8, force_mute: bool) -> Result<Self> {
        let mf = MfSession::start()?;
        let mut attrs_opt = None;
        MFCreateAttributes(&mut attrs_opt, 2)?;
        let attrs = attrs_opt.ok_or(E_FAIL)?;
        let flags = Arc::new(EngineFlags::default());
        let cb = make_notify(flags);
        attrs.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &cb)?;
        let factory: IMFMediaEngineClassFactory =
            CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
        let engine = factory.CreateInstance(MF_MEDIA_ENGINE_AUDIOONLY.0 as u32, &attrs)?;
        engine.SetLoop(true)?;
        let eff = ((level as f64 / 100.0) * base_volume as f64).clamp(0.0, 1.0);
        engine.SetMuted(force_mute || level == 0)?;
        engine.SetVolume(eff)?;
        set_engine_file_source(&engine, path)?;
        engine.Play()?;
        Ok(Self {
            _mf: mf,
            engine,
            base_volume,
        })
    }

    pub unsafe fn set_paused(&self, paused: bool) {
        if paused {
            let _ = self.engine.Pause();
        } else {
            let _ = self.engine.Play();
        }
    }

    pub unsafe fn set_volume(&self, level: u8, force_mute: bool) -> Result<()> {
        let eff = ((level as f64 / 100.0) * self.base_volume as f64).clamp(0.0, 1.0);
        self.engine.SetMuted(force_mute || level == 0)?;
        self.engine.SetVolume(eff)
    }
}

impl Drop for AudioLoop {
    fn drop(&mut self) {
        unsafe {
            let _ = self.engine.Pause();
            let _ = self.engine.Shutdown();
        }
    }
}
