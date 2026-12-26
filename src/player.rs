use crate::{
    budget::Budget,
    d3d_scene::SceneRenderer,
    desktop::{self, Surface},
    dpi,
    library::{Item, MediaSource},
    sandbox_media::Remote,
    scene,
    settings::{FitMode, Settings},
    video::{AudioLoop, VideoEngine},
    web::WebWallpaper,
};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

pub enum ActiveBackend {
    Sandbox(Remote),
    Video(VideoEngine),
    Scene {
        renderer: SceneRenderer,
        audio: Option<AudioLoop>,
    },
    Web(WebWallpaper),
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct PlaybackStatus {
    pub engine: String,
    pub resolution: (u32, u32),
    pub playing: bool,
    pub paused_user: bool,
    pub paused_cover: bool,
    pub position_sec: f64,
    pub frames: u64,
    pub loops: u32,
    pub has_audio: bool,
    pub cpu_pct: Option<f64>,
    pub conflict: Option<String>,
}

pub struct Player {
    backend: ActiveBackend,
    surface: Surface,
    pub source: MediaSource,
    pub isolated: bool,
    pub trusted_legacy: Option<Item>,
    pub paused: bool,
    pub hidden: bool,
    pub cpu: Option<f64>,
    pub conflict: Option<String>,
    meter: Option<Budget>,
    born: Instant,
    last_render: Instant,
    last_conflict_check: Instant,
    started: bool,
    pub test: bool,
    pub pause_covered: bool,
    level: u8,
    fps_cap: u8,
    pub saver: bool,
    pub simulate_cover: bool,
}

impl Player {
    pub unsafe fn open(
        source: MediaSource,
        shared_assets: Option<PathBuf>,
        test: bool,
        cfg: &Settings,
    ) -> std::result::Result<Self, String> {
        Self::open_inner(source, shared_assets, test, cfg, false)
    }

    pub unsafe fn open_isolated(
        source: MediaSource,
        test: bool,
        cfg: &Settings,
    ) -> std::result::Result<Self, String> {
        Self::open_inner(source, None, test, cfg, true)
    }

    unsafe fn open_inner(
        source: MediaSource,
        shared_assets: Option<PathBuf>,
        test: bool,
        cfg: &Settings,
        isolated: bool,
    ) -> std::result::Result<Self, String> {
        let (pw, ph) = if test {
            (1920, 1080)
        } else {
            dpi::primary_size()
        };
        let surface =
            Surface::create(test, pw, ph).map_err(|e| format!("无法创建桌面渲染窗口: {e}"))?;
        let w = surface.width as u32;
        let h = surface.height as u32;
        let level = if test { 0 } else { cfg.level() };
        let force_mute = test || cfg.muted;
        let fit = cfg.fit();
        let fps_cap = cfg.fps_cap.max(15);

        let backend = if isolated {
            ActiveBackend::Sandbox(Remote::open(&source, cfg, w, h, test)?)
        } else {
            match &source {
                MediaSource::Video(path) => {
                    // In desktop mode, use DirectHwnd zero-CPU hardware直出! In test mode, allow pixel readback FrameServer.
                    let engine = VideoEngine::open(
                        path,
                        surface.hwnd,
                        w,
                        h,
                        level,
                        force_mute,
                        fit,
                        fps_cap,
                        test,
                    )?;
                    ActiveBackend::Video(engine)
                }
                MediaSource::Scene {
                    dir, scene_file, ..
                } => {
                    // Cap oversized 7K textures to screen/2560px to slash RAM & CPU load dramatically
                    let max_edge = w.max(h).clamp(1920, 2560);
                    let loaded =
                        scene::load_scene(dir, scene_file, shared_assets.clone(), 96, max_edge)?;
                    let audio = loaded.sounds.first().and_then(|snd| {
                        let cached =
                            scene::extract_scene_audio(dir, &snd.entry_path, shared_assets)?;
                        AudioLoop::open(&cached, snd.volume, level, force_mute).ok()
                    });
                    let renderer =
                        SceneRenderer::new(surface.hwnd, w, h, loaded, fit, cfg.scene_effects)
                            .map_err(|e| format!("D3D11 场景渲染器初始化失败: {e}"))?;
                    ActiveBackend::Scene { renderer, audio }
                }
                MediaSource::Web { dir, html_file } => {
                    let web =
                        WebWallpaper::open(dir, html_file, surface.hwnd, w, h, level, force_mute)?;
                    ActiveBackend::Web(web)
                }
                MediaSource::Photo(_) => {
                    return Err("照片请直接使用静态壁纸应用".into());
                }
            }
        };

        let conflict = if test {
            None
        } else {
            desktop::detect_conflict()
        };
        let now = Instant::now();
        let mut player = Self {
            backend,
            surface,
            source,
            isolated,
            trusted_legacy: None,
            paused: false,
            hidden: false,
            cpu: None,
            conflict,
            meter: None,
            born: now,
            last_render: now,
            last_conflict_check: now,
            started: false,
            test,
            pause_covered: cfg.covered,
            level,
            fps_cap,
            saver: cfg.compact,
            simulate_cover: false,
        };
        // Expose desktop surface immediately for DirectHwnd video, Scene, and Web!
        if matches!(
            player.backend,
            ActiveBackend::Scene { .. } | ActiveBackend::Web(_)
        ) || matches!(&player.backend, ActiveBackend::Video(v) if !v.needs_fast_timer())
        {
            player.started = true;
            player.surface.show();
        }
        Ok(player)
    }

    pub fn needs_fast_timer(&self) -> bool {
        match &self.backend {
            ActiveBackend::Sandbox(_) => false,
            ActiveBackend::Video(v) => v.needs_fast_timer(),
            ActiveBackend::Scene { renderer, .. } => renderer.has_animation,
            ActiveBackend::Web(_) => false,
        }
    }

    pub fn render_interval_ms(&self) -> u32 {
        (1000 / self.fps_cap.max(15) as u32).clamp(16, 67)
    }

    pub unsafe fn set_fit(&mut self, fit: FitMode) {
        match &mut self.backend {
            ActiveBackend::Sandbox(r) => r.set_fit(fit),
            ActiveBackend::Video(v) => v.set_fit(fit),
            ActiveBackend::Scene { renderer, .. } => renderer.set_fit(fit),
            ActiveBackend::Web(_) => {}
        }
    }

    pub unsafe fn set_scene_effects(&mut self, enabled: bool) {
        if let ActiveBackend::Sandbox(r) = &self.backend {
            r.set_fx(enabled);
        }
        if let ActiveBackend::Scene { renderer, .. } = &mut self.backend {
            renderer.set_effects_enabled(enabled);
        }
    }

    pub fn set_fps_cap(&mut self, fps: u8) {
        self.fps_cap = fps.max(15);
        if let ActiveBackend::Sandbox(r) = &self.backend {
            r.set_fps(self.fps_cap);
        }
        if let ActiveBackend::Video(v) = &mut self.backend {
            v.set_fps_cap(self.fps_cap);
        }
    }

    pub fn audio(&self) -> bool {
        match &self.backend {
            ActiveBackend::Sandbox(r) => r.audio(),
            ActiveBackend::Video(v) => v.has_audio(),
            ActiveBackend::Scene { audio, .. } => audio.is_some(),
            ActiveBackend::Web(_) => true,
        }
    }

    pub unsafe fn volume(&mut self, level: u8, muted: bool) -> windows::core::Result<()> {
        self.level = if muted { 0 } else { level };
        let force_mute = self.test || muted;
        match &mut self.backend {
            ActiveBackend::Sandbox(r) => {
                r.set_volume(self.level, force_mute);
                Ok(())
            }
            ActiveBackend::Video(v) => v.set_volume(self.level, force_mute),
            ActiveBackend::Scene { audio, .. } => {
                if let Some(a) = audio {
                    a.set_volume(self.level, force_mute)?;
                }
                Ok(())
            }
            ActiveBackend::Web(w) => {
                w.set_volume(self.level, force_mute);
                Ok(())
            }
        }
    }

    /// Lightweight per-frame pump (only active when `needs_fast_timer()` is true, throttled to `fps_cap`).
    pub unsafe fn step_render(&mut self) -> std::result::Result<(), String> {
        if !self.surface.valid() {
            return Err("桌面渲染窗口已失效".into());
        }
        let effectively_paused = self.hidden || self.paused;
        let min_step =
            Duration::from_millis((1000 / self.fps_cap.max(15) as u64).saturating_sub(2));
        match &mut self.backend {
            ActiveBackend::Sandbox(r) => r.tick(&self.surface, effectively_paused)?,
            ActiveBackend::Video(v) => {
                let presented = v.tick(effectively_paused)?;
                if presented && !self.started {
                    self.started = true;
                    self.surface.show();
                }
            }
            ActiveBackend::Scene { renderer, audio } => {
                if let Some(a) = audio {
                    a.set_paused(effectively_paused);
                }
                if !effectively_paused && self.last_render.elapsed() >= min_step {
                    self.last_render = Instant::now();
                    renderer
                        .tick(false)
                        .map_err(|e| format!("场景帧渲染失败: {e}"))?;
                }
            }
            ActiveBackend::Web(w) => {
                let _ = w.tick(effectively_paused)?;
            }
        }
        Ok(())
    }

    /// Low-frequency (1 Hz) lifecycle, occlusion, infrequent conflict check (every 30s), and CPU monitor.
    pub unsafe fn tick(&mut self) -> std::result::Result<(), String> {
        if !self.surface.valid() {
            return Err("桌面渲染窗口已失效".into());
        }

        if !self.started {
            if self.isolated {
                self.step_render()?;
            } else {
                let _ = self.step_render();
            }
            if self.playing() || self.frames() > 0 {
                self.started = true;
                self.surface.show();
                if self.saver {
                    release_idle_pages();
                }
            } else if self.born.elapsed() > Duration::from_secs(12) {
                return Err("媒体初始化超时，未能输出画面".into());
            } else {
                return Ok(());
            }
        }

        self.hidden = self.pause_covered
            && if self.test {
                self.simulate_cover && self.born.elapsed().as_secs() >= 4
            } else {
                desktop::covered_for_window(self.surface.hwnd)
            };

        let effectively_paused = self.hidden || self.paused;

        // Only re-scan system processes every 30s while actively visible -> avoids periodic scans while occluded/paused.
        if !self.test
            && !effectively_paused
            && self.last_conflict_check.elapsed() >= Duration::from_secs(30)
        {
            self.conflict = desktop::detect_conflict();
            self.last_conflict_check = Instant::now();
        }

        match &mut self.backend {
            ActiveBackend::Sandbox(r) => r.tick(&self.surface, effectively_paused)?,
            ActiveBackend::Video(v) => {
                let _ = v.tick(effectively_paused)?;
            }
            ActiveBackend::Scene { renderer, audio } => {
                if let Some(a) = audio {
                    a.set_paused(effectively_paused);
                }
                if effectively_paused {
                    let _ = renderer.tick(true);
                } else {
                    let _ = renderer
                        .tick(false)
                        .map_err(|e| format!("场景渲染异常: {e}"))?;
                }
            }
            ActiveBackend::Web(w) => {
                w.tick(effectively_paused)?;
            }
        }

        if effectively_paused {
            self.meter = None;
            self.cpu = None;
        } else {
            if self.meter.is_none() {
                self.meter = match &self.backend {
                    ActiveBackend::Sandbox(r) => Budget::with_child(Some(r.process_handle())),
                    _ => Budget::new(),
                };
            }
            if let Some(v) = self.meter.as_mut().and_then(Budget::sample) {
                self.cpu = Some(v);
            }
        }
        Ok(())
    }

    pub fn toggle(&mut self) {
        self.paused = !self.paused;
        self.meter = None;
    }

    pub unsafe fn playing(&self) -> bool {
        if self.paused || self.hidden {
            return false;
        }
        match &self.backend {
            ActiveBackend::Sandbox(r) => r.playing(),
            ActiveBackend::Video(v) => v.is_playing(),
            ActiveBackend::Scene { renderer, .. } => renderer.frames_rendered > 0,
            ActiveBackend::Web(w) => w.is_ready(),
        }
    }

    pub unsafe fn position_sec(&self) -> f64 {
        match &self.backend {
            ActiveBackend::Sandbox(r) => r.position(),
            ActiveBackend::Video(v) => v.position_sec(),
            ActiveBackend::Scene { renderer, .. } => renderer.elapsed_sec(),
            ActiveBackend::Web(_) => self.born.elapsed().as_secs_f64(),
        }
    }

    pub fn frames(&self) -> u64 {
        match &self.backend {
            ActiveBackend::Sandbox(r) => r.frames(),
            ActiveBackend::Video(v) => v.frames_presented(),
            ActiveBackend::Scene { renderer, .. } => renderer.frames_rendered,
            ActiveBackend::Web(w) => u64::from(w.is_ready()),
        }
    }

    pub fn loops(&self) -> u32 {
        match &self.backend {
            ActiveBackend::Sandbox(r) => r.loops(),
            ActiveBackend::Video(v) => v.loops(),
            _ => 0,
        }
    }

    pub fn engine_label(&self) -> String {
        match &self.backend {
            ActiveBackend::Sandbox(_) => "AppContainer 受限媒体".into(),
            ActiveBackend::Video(v) => v.backend_name().to_string(),
            ActiveBackend::Scene { renderer, .. } => format!("独立场景({})", renderer.summary),
            ActiveBackend::Web(_) => "独立网页(WebView2)".to_string(),
        }
    }

    pub fn resolution(&self) -> (u32, u32) {
        (self.surface.width as u32, self.surface.height as u32)
    }

    pub unsafe fn status(&self) -> PlaybackStatus {
        PlaybackStatus {
            engine: self.engine_label(),
            resolution: self.resolution(),
            playing: self.playing(),
            paused_user: self.paused,
            paused_cover: self.hidden,
            position_sec: self.position_sec(),
            frames: self.frames(),
            loops: self.loops(),
            has_audio: self.audio(),
            cpu_pct: self.cpu,
            conflict: self.conflict.clone(),
        }
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub unsafe fn capture_bgra(&mut self) -> Option<(u32, u32, Vec<u8>)> {
        match &mut self.backend {
            ActiveBackend::Sandbox(_) => None,
            ActiveBackend::Video(v) => v.capture_bgra(),
            ActiveBackend::Scene { renderer, .. } => renderer.capture_bgra().ok(),
            ActiveBackend::Web(_) => None,
        }
    }

    pub unsafe fn between_loops(&self) -> bool {
        false
    }
}

pub unsafe fn release_idle_pages() {
    use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
    let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
}
