//! Broker and AppContainer worker protocol. No untrusted compressed media is
//! decoded by the desktop process. The broker accepts only bounded raw pixels,
//! numeric playback state and a window proven to belong to the child PID.
use crate::{
    appcontainer::{self, Child},
    d3d_scene::SceneRenderer,
    desktop::Surface,
    gpu::Image,
    library::MediaSource,
    picture::Picture,
    settings::{FitMode, Settings},
    video::{AudioLoop, HardwareVideo, VideoEngine},
};
use serde_json::{json, Value};
use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{mpsc, Arc, Mutex},
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::*,
    Graphics::GdiPlus::{GdiplusShutdown, GdiplusStartup, GdiplusStartupInput},
    System::{Com::*, Threading::GetCurrentThreadId},
    UI::WindowsAndMessaging::*,
};
type Result<T> = std::result::Result<T, String>;
const MAX_PIXELS: usize = 16 * 1024 * 1024;

fn source_path(source: &MediaSource) -> Result<&Path> {
    match source {
        MediaSource::Video(p) | MediaSource::Photo(p) => Ok(p),
        MediaSource::Scene { dir, .. } => Ok(dir),
        MediaSource::Web { .. } => Err("沙盒内禁止网页脚本".into()),
    }
}
fn encode_source(source: &MediaSource) -> Result<Value> {
    Ok(match source {
        MediaSource::Video(p) => json!({"kind":"video","path":p}),
        MediaSource::Photo(p) => json!({"kind":"photo","path":p}),
        MediaSource::Scene {
            dir, scene_file, ..
        } => json!({"kind":"scene","path":dir,"scene_file":scene_file}),
        MediaSource::Web { .. } => return Err("沙盒内禁止网页脚本".into()),
    })
}
fn parse_source(value: &Value) -> Option<MediaSource> {
    let path = PathBuf::from(value["path"].as_str()?);
    if !path.is_absolute() {
        return None;
    }
    match value["kind"].as_str()? {
        "video" => Some(MediaSource::Video(path)),
        "photo" => Some(MediaSource::Photo(path)),
        "scene" => {
            let name = value["scene_file"].as_str()?;
            if !crate::sandbox::safe_relative(Path::new(name)) {
                return None;
            }
            Some(MediaSource::Scene {
                dir: path,
                scene_file: name.into(),
                packed: true,
            })
        }
        _ => None,
    }
}

fn validate_dimensions(w: u32, h: u32) -> Option<usize> {
    let n = (w as usize).checked_mul(h as usize)?;
    (w > 0 && h > 0 && w <= 8192 && h <= 8192 && n <= MAX_PIXELS).then_some(n * 4)
}

pub fn decode(source: &MediaSource, cfg: &Settings, w: u32, h: u32, fit: FitMode) -> Result<Image> {
    validate_dimensions(w, h).ok_or("预览尺寸不安全")?;
    let path = source_path(source)?;
    crate::sandbox::verify_input(path, cfg)?;
    unsafe { decode_granted(source, w, h, fit) }
}

unsafe fn decode_granted(source: &MediaSource, w: u32, h: u32, fit: FitMode) -> Result<Image> {
    let mut child = Child::launch(&[source_path(source)?.to_path_buf()])?;
    child.send(
        &json!({"mode":"decode","source":encode_source(source)?,"w":w,"h":h,"fit":fit as u8}),
    )?;
    let mut out = child.take_output()?;
    let (sender, receiver) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut run = || -> Result<Image> {
            let header = appcontainer::read_message(&mut out)?;
            if let Some(error) = header["error"].as_str() {
                return Err(error.chars().take(180).collect());
            }
            let iw = header["w"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or("无效预览宽度")?;
            let ih = header["h"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or("无效预览高度")?;
            let n = validate_dimensions(iw, ih).ok_or("沙盒预览大小超出限制")?;
            if iw > w.max(h) || ih > w.max(h) {
                return Err("预览尺寸超过请求".into());
            }
            let mut bytes = vec![0; n];
            out.read_exact(&mut bytes).map_err(|e| e.to_string())?;
            Image::new(iw, ih, bytes).ok_or("沙盒帧格式异常".into())
        };
        let _ = sender.send(run());
    });
    receiver
        .recv_timeout(Duration::from_secs(45))
        .map_err(|_| "受限预览超时".to_string())?
}

#[derive(Default, Clone)]
struct Status {
    hwnd: usize,
    playing: bool,
    frames: u64,
    loops: u32,
    position: f64,
    audio: bool,
    failed: bool,
    error: Option<String>,
}
impl Status {
    fn from_json(value: &Value) -> Self {
        Self {
            hwnd: value["hwnd"].as_u64().unwrap_or(0) as usize,
            playing: value["playing"].as_bool().unwrap_or(false),
            frames: value["frames"].as_u64().unwrap_or(0),
            loops: value["loops"].as_u64().unwrap_or(0).min(u32::MAX as u64) as u32,
            position: value["position"]
                .as_f64()
                .filter(|p| p.is_finite() && *p >= 0.)
                .unwrap_or(0.),
            audio: value["audio"].as_bool().unwrap_or(false),
            failed: value.get("error").is_some(),
            error: value["error"]
                .as_str()
                .map(|s| s.chars().take(240).collect()),
        }
    }
}

pub struct Remote {
    child: Child,
    commands: mpsc::SyncSender<Value>,
    status: Arc<Mutex<Status>>,
    attached: bool,
    paused: Option<bool>,
    born: Instant,
}
impl Remote {
    pub unsafe fn open(
        source: &MediaSource,
        cfg: &Settings,
        w: u32,
        h: u32,
        test: bool,
    ) -> Result<Self> {
        validate_dimensions(w, h).ok_or("显示分辨率超过沙盒限制")?;
        let path = source_path(source)?;
        crate::sandbox::verify_input(path, cfg)?;
        let mut child = Child::launch(&[path.to_path_buf()])?;
        child.send(
            &json!({"mode":"play","source":encode_source(source)?,"w":w,"h":h,
            "volume":if test{0}else{cfg.level()},"muted":test||cfg.muted,"fit":cfg.fit_mode,
            "fps":cfg.fps_cap,"fx":cfg.scene_effects,"test":test}),
        )?;
        let input = child.input.take().ok_or("缺少沙盒输入")?;
        let mut output = child.take_output()?;
        let (tx, rx) = mpsc::sync_channel(8);
        std::thread::spawn(move || {
            let mut input = input;
            while let Ok(command) = rx.recv() {
                if appcontainer::write_message(&mut input, &command).is_err() {
                    break;
                }
            }
        });
        let status = Arc::new(Mutex::new(Status::default()));
        let slot = status.clone();
        std::thread::spawn(move || {
            while let Ok(value) = appcontainer::read_message(&mut output) {
                let current = Status::from_json(&value);
                let failed = current.failed;
                if let Ok(mut s) = slot.lock() {
                    *s = current;
                }
                if failed {
                    break;
                }
                // A compromised decoder cannot force an unbounded status queue.
                std::thread::sleep(Duration::from_millis(30));
            }
            if let Ok(mut s) = slot.lock() {
                s.failed = true;
                s.playing = false;
            }
        });
        Ok(Self {
            child,
            commands: tx,
            status,
            attached: false,
            paused: None,
            born: Instant::now(),
        })
    }
    fn get(&self) -> Status {
        self.status.lock().map(|s| s.clone()).unwrap_or_default()
    }
    fn command(&self, v: Value) {
        let _ = self.commands.try_send(v);
    }
    pub fn set_fit(&self, fit: FitMode) {
        self.command(json!({"fit":fit as u8}));
    }
    pub fn set_fx(&self, enabled: bool) {
        self.command(json!({"fx":enabled}));
    }
    pub fn set_fps(&self, fps: u8) {
        self.command(json!({"fps":fps}));
    }
    pub fn set_volume(&self, volume: u8, mute: bool) {
        self.command(json!({"volume":volume,"muted":mute}));
    }
    pub fn playing(&self) -> bool {
        let s = self.get();
        self.attached && s.playing && !s.failed && self.child.alive()
    }
    pub fn frames(&self) -> u64 {
        self.get().frames
    }
    pub fn loops(&self) -> u32 {
        self.get().loops
    }
    pub fn position(&self) -> f64 {
        self.get().position
    }
    pub fn audio(&self) -> bool {
        self.get().audio
    }
    pub fn process_handle(&self) -> HANDLE {
        self.child.process_handle()
    }
    pub unsafe fn tick(&mut self, parent: &Surface, pause: bool) -> Result<()> {
        let status = self.get();
        if status.failed || !self.child.alive() {
            return Err(status
                .error
                .unwrap_or_else(|| "沙盒媒体进程已结束或初始化失败".into()));
        }
        if !self.attached && status.hwnd != 0 {
            let hwnd = HWND(status.hwnd as _);
            let mut pid = 0u32;
            if GetWindowThreadProcessId(hwnd, Some(&mut pid)) == 0 || pid != self.child.pid {
                return Err("沙盒窗口来源校验失败".into());
            }
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
            let child_style = (style & !WS_POPUP.0) | WS_CHILD.0;
            SetWindowLongPtrW(hwnd, GWL_STYLE, child_style as isize);
            let _ = SetParent(hwnd, parent.hwnd);
            if GetParent(hwnd).ok() != Some(parent.hwnd) {
                return Err("沙盒窗口挂载未通过校验".into());
            }
            SetWindowPos(
                hwnd,
                HWND_TOP,
                0,
                0,
                parent.width,
                parent.height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
            )
            .map_err(|e| e.to_string())?;
            self.attached = true;
            parent.show();
        }
        if !self.attached && self.born.elapsed() > Duration::from_secs(15) {
            return Err("沙盒窗口启动超时".into());
        }
        if self.paused != Some(pause) {
            if self.commands.try_send(json!({"paused":pause})).is_ok() {
                self.paused = Some(pause);
            }
        }
        Ok(())
    }
}

enum Backend {
    Video(VideoEngine),
    Scene {
        renderer: SceneRenderer,
        audio: Option<AudioLoop>,
    },
}
impl Backend {
    unsafe fn tick(&mut self, paused: bool) -> Result<()> {
        match self {
            Self::Video(video) => {
                video.tick(paused)?;
            }
            Self::Scene { renderer, audio } => {
                if let Some(a) = audio {
                    a.set_paused(paused);
                }
                if !paused {
                    renderer.tick(false).map_err(|e| e.to_string())?;
                }
            }
        }
        Ok(())
    }
    unsafe fn status(&self, hwnd: HWND, paused: bool) -> Value {
        let (playing, frames, loops, position, audio) = match self {
            Self::Video(v) => (
                v.is_playing(),
                v.frames_presented(),
                v.loops(),
                v.position_sec(),
                v.has_audio(),
            ),
            Self::Scene { renderer, audio } => (
                renderer.frames_rendered > 0,
                renderer.frames_rendered,
                0,
                renderer.elapsed_sec(),
                audio.is_some(),
            ),
        };
        json!({"hwnd":hwnd.0 as usize,"playing":playing&&!paused,"frames":frames,"loops":loops,"position":position,"audio":audio})
    }
    fn fast(&self) -> bool {
        match self {
            Self::Video(v) => v.needs_fast_timer(),
            Self::Scene { renderer, .. } => renderer.has_animation,
        }
    }
    unsafe fn apply(
        &mut self,
        command: &Value,
        paused: &mut bool,
        fps: &mut u8,
        volume: &mut u8,
        muted: &mut bool,
    ) {
        if let Some(v) = command["paused"].as_bool() {
            *paused = v;
        }
        if let Some(v) = command["fit"].as_u64() {
            let fit = FitMode::from_u8(v.min(2) as u8);
            match self {
                Self::Video(v) => v.set_fit(fit),
                Self::Scene { renderer, .. } => renderer.set_fit(fit),
            }
        }
        if let Some(v) = command["fx"].as_bool() {
            if let Self::Scene { renderer, .. } = self {
                renderer.set_effects_enabled(v);
            }
        }
        if let Some(v) = command["fps"].as_u64() {
            *fps = (v as u8).clamp(15, 60);
            if let Self::Video(v) = self {
                v.set_fps_cap(*fps);
            }
        }
        if let Some(v) = command["volume"].as_u64() {
            *volume = v.min(100) as u8;
        }
        if let Some(v) = command["muted"].as_bool() {
            *muted = v;
        }
        if command.get("volume").is_some() || command.get("muted").is_some() {
            match self {
                Self::Video(v) => {
                    let _ = v.set_volume(*volume, *muted);
                }
                Self::Scene { audio, .. } => {
                    if let Some(a) = audio {
                        let _ = a.set_volume(*volume, *muted);
                    }
                }
            }
        }
    }
}

unsafe fn decode_worker(source: MediaSource, w: u32, h: u32, fit: FitMode) -> Result<Image> {
    if let MediaSource::Scene {
        dir, scene_file, ..
    } = &source
    {
        let scene = crate::scene::load_scene(dir, scene_file, None, 96, w.max(h).clamp(256, 1920))?;
        return Image::new(w, h, crate::scene::render_still_bgra(&scene, w, h, fit))
            .ok_or("无效场景预览".into());
    }
    let pic = match &source {
        MediaSource::Photo(p) => Picture::open(p).or_else(|| {
            let bytes = std::fs::File::open(p).ok()?.take(64 * 1024 * 1024 + 1);
            let mut stream = bytes;
            let mut buf = Vec::new();
            stream.read_to_end(&mut buf).ok()?;
            if buf.len() > 64 * 1024 * 1024 {
                return None;
            }
            Picture::from_bytes(&buf)
        }),
        MediaSource::Video(p) => {
            if let Some(frame) = Picture::frame(p) {
                Some(frame)
            } else {
                // MediaEngine's hardware frame-server remains inside the same
                // restricted process and reads only the authorized input.
                let surface =
                    Surface::create(true, w as i32, h as i32).map_err(|e| e.to_string())?;
                let mut video =
                    HardwareVideo::open(p, surface.hwnd, w, h, 0, true, FitMode::Contain, 30)
                        .map_err(|e| format!("受限硬件抽帧初始化失败：{e}"))?;
                let start = Instant::now();
                while start.elapsed() < Duration::from_secs(8) {
                    let mut msg = MSG::default();
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    if video.tick(false).map_err(|e| e.to_string())? {
                        let (iw, ih, mut pixels) =
                            video.capture_bgra().map_err(|e| e.to_string())?;
                        if !crate::picture::dark(&pixels) {
                            for px in pixels.chunks_exact_mut(4) {
                                px[3] = 255;
                            }
                            return Image::new(iw, ih, pixels).ok_or("沙盒视频帧异常".into());
                        }
                    }
                    std::thread::sleep(Duration::from_millis(35));
                }
                return Err("沙盒视频在抽帧时间内没有可用画面".into());
            }
        }
        _ => None,
    }
    .ok_or("沙盒内无法解码图片或视频")?;
    let scaled = pic.scaled(w.max(h) as i32).ok_or("无法缩放沙盒预览")?;
    let (iw, ih) = scaled.dimensions();
    validate_dimensions(iw as u32, ih as u32).ok_or("无效输出尺寸")?;
    let pixels = crate::ui::media::extract_picture_bgra(&scaled).ok_or("获取沙盒像素失败")?;
    Image::new(iw as u32, ih as u32, pixels).ok_or("无效媒体像素".into())
}

unsafe fn play_worker(source: MediaSource, w: u32, h: u32, request: &Value) -> Result<()> {
    let surface = Surface::create(true, w as i32, h as i32).map_err(|e| e.to_string())?;
    let mut volume = request["volume"].as_u64().unwrap_or(0).min(100) as u8;
    let mut muted = request["muted"].as_bool().unwrap_or(true);
    let fit = FitMode::from_u8(request["fit"].as_u64().unwrap_or(0).min(2) as u8);
    let mut fps = request["fps"].as_u64().unwrap_or(30).clamp(15, 60) as u8;
    let test = request["test"].as_bool().unwrap_or(false);
    let mut backend = match source {
        MediaSource::Video(path) => Backend::Video(VideoEngine::open(
            &path,
            surface.hwnd,
            w,
            h,
            volume,
            muted,
            fit,
            fps,
            test,
        )?),
        MediaSource::Scene {
            dir, scene_file, ..
        } => {
            let scene =
                crate::scene::load_scene(&dir, &scene_file, None, 96, w.max(h).clamp(1920, 2560))?;
            let audio = scene.sounds.first().and_then(|a| {
                crate::scene::extract_scene_audio(&dir, &a.entry_path, None)
                    .and_then(|p| AudioLoop::open(&p, a.volume, volume, muted).ok())
            });
            let renderer = SceneRenderer::new(
                surface.hwnd,
                w,
                h,
                scene,
                fit,
                request["fx"].as_bool().unwrap_or(true),
            )
            .map_err(|e| e.to_string())?;
            Backend::Scene { renderer, audio }
        }
        _ => return Err("沙盒只支持原生视频和场景动态播放".into()),
    };
    let mut initial = MSG::default();
    let _ = PeekMessageW(&mut initial, None, 0, 0, PM_NOREMOVE);
    let thread_id = GetCurrentThreadId();
    let (tx, rx) = mpsc::sync_channel(8);
    std::thread::spawn(move || {
        let mut input = io::stdin().lock();
        while let Ok(command) = appcontainer::read_message(&mut input) {
            if tx.send(command).is_err() {
                break;
            }
            let _ = unsafe { PostThreadMessageW(thread_id, WM_APP, WPARAM(0), LPARAM(0)) };
        }
        let _ = unsafe { PostThreadMessageW(thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
    });
    let mut output = io::stdout().lock();
    let mut paused = false;
    appcontainer::write_message(&mut output, &backend.status(surface.hwnd, paused))?;
    let mut posted = Instant::now();
    let mut last = Instant::now() - Duration::from_secs(1);
    loop {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            if msg.message == WM_QUIT {
                return Ok(());
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        for command in rx.try_iter() {
            backend.apply(&command, &mut paused, &mut fps, &mut volume, &mut muted);
        }
        let interval = if backend.fast() && !paused {
            1000 / fps as u64
        } else {
            250
        };
        if last.elapsed() >= Duration::from_millis(interval) {
            backend.tick(paused)?;
            last = Instant::now();
        }
        if posted.elapsed() >= Duration::from_millis(750) {
            appcontainer::write_message(&mut output, &backend.status(surface.hwnd, paused))?;
            posted = Instant::now();
        }
        let _ = MsgWaitForMultipleObjectsEx(
            None,
            interval.min(250) as u32,
            QS_ALLINPUT,
            MWMO_INPUTAVAILABLE,
        );
    }
}

pub unsafe fn worker(request: Value) -> i32 {
    let run = || -> Result<()> {
        let source = parse_source(&request["source"]).ok_or("无效输入")?;
        let w = request["w"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or("无效宽度")?;
        let h = request["h"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or("无效高度")?;
        validate_dimensions(w, h).ok_or("媒体尺寸超过安全限制")?;
        crate::dpi::enable();
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(|e| e.to_string())?;
        let mut token = 0;
        if GdiplusStartup(
            &mut token,
            &GdiplusStartupInput {
                GdiplusVersion: 1,
                ..Default::default()
            },
            std::ptr::null_mut(),
        )
        .0 != 0
        {
            CoUninitialize();
            return Err("沙盒图像初始化失败".into());
        }
        let result = (|| match request["mode"].as_str() {
            Some("decode") => {
                let fit = FitMode::from_u8(request["fit"].as_u64().unwrap_or(0).min(2) as u8);
                let img = decode_worker(source, w, h, fit)?;
                let mut output = io::stdout().lock();
                appcontainer::write_message(&mut output, &json!({"w":img.w,"h":img.h}))?;
                output
                    .write_all(&img.bytes)
                    .and_then(|_| output.flush())
                    .map_err(|e| e.to_string())
            }
            Some("play") => play_worker(source, w, h, &request),
            _ => Err("未知沙盒媒体命令".into()),
        })();
        GdiplusShutdown(token);
        CoUninitialize();
        result
    };
    match run() {
        Ok(()) => 0,
        Err(e) => {
            let _ = appcontainer::write_message(&mut io::stdout().lock(), &json!({"error":e}));
            1
        }
    }
}

pub fn media_probe() -> i32 {
    let run = || -> Result<Value> {
        let parent = std::env::var_os("FEATHERWALL_ISOLATION_TEST_DIR")
            .map(PathBuf::from)
            .ok_or("缺少测试隔离目录")?;
        std::fs::create_dir_all(&parent).map_err(|e| e.to_string())?;
        let cfg = Settings {
            isolation_parent: Some(parent),
            workshop_isolation: true,
            watch: false,
            ..Settings::default()
        };
        let (items, _) = crate::library::scan();
        let mut videos: Vec<_> = items
            .iter()
            .filter(|i| i.workshop() && matches!(i.source, Some(MediaSource::Video(_))))
            .collect();
        videos.sort_by_key(|i| {
            i.video
                .as_ref()
                .and_then(|p| std::fs::metadata(p).ok())
                .map(|m| m.len())
                .unwrap_or(u64::MAX)
        });
        let mut ready = None;
        for item in videos.into_iter().take(6) {
            if let Ok(value) = crate::sandbox::prepare(item, &cfg) {
                ready = Some(value);
                break;
            }
        }
        let ready = ready.ok_or("没有可供隔离测试的视频")?;
        let source = ready.source.as_ref().ok_or("缺少视频源")?;
        let frame =
            decode(source, &cfg, 720, 405, FitMode::Contain).map_err(|e| format!("视频：{e}"))?;
        let color = frame
            .bytes
            .chunks_exact(4)
            .filter(|p| p[0] > 12 || p[1] > 12 || p[2] > 12)
            .count();
        if color < 100 {
            return Err("沙盒视频帧为空".into());
        }
        let cover = ready.image.as_ref().ok_or("缺少测试封面")?;
        let image = decode(
            &MediaSource::Photo(cover.clone()),
            &cfg,
            384,
            216,
            FitMode::Contain,
        )
        .map_err(|e| format!("照片：{e}"))?;
        let scene_item = items
            .iter()
            .find(|i| {
                i.project
                    .parent()
                    .and_then(Path::file_name)
                    .is_some_and(|s| s == "3720384777")
            })
            .ok_or("缺少原场景回归资源")?;
        let scene = crate::sandbox::prepare(scene_item, &cfg)?;
        let preview = decode(
            scene.source.as_ref().ok_or("缺少场景")?,
            &cfg,
            720,
            405,
            FitMode::Cover,
        )
        .map_err(|e| format!("场景：{e}"))?;
        let red = preview
            .bytes
            .chunks_exact(4)
            .filter(|p| p[2] > p[1].saturating_add(30) && p[2] > p[0].saturating_add(30))
            .count();
        Ok(
            json!({"passed":red>100,"video_pixels":[frame.w,frame.h],"photo_pixels":[image.w,image.h],
            "scene_pixels":[preview.w,preview.h],"scene_red":red,"worker":"AppContainer"}),
        )
    };
    let result = match run() {
        Ok(v) => v,
        Err(e) => json!({"passed":false,"error":e}),
    };
    if let Some(path) = std::env::var_os("FEATHERWALL_QA") {
        let _ = std::fs::write(path, result.to_string());
    }
    if result["passed"] == true {
        0
    } else {
        1
    }
}
