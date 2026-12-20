use super::*;
pub(crate) unsafe fn extract_picture_bgra(pic: &Picture) -> Option<Vec<u8>> {
    let (w, h) = pic.dimensions();
    if w <= 0 || h <= 0 {
        return None;
    }
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    let dc = CreateCompatibleDC(None);
    if dc.is_invalid() {
        return None;
    }
    let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0);
    let out = if let Ok(hbmp) = bmp {
        if !bits.is_null() {
            let old = SelectObject(dc, hbmp);
            pic.draw(dc, 0, 0, w, h);
            SelectObject(dc, old);
            let len = (w as usize) * (h as usize) * 4;
            let mut v = std::slice::from_raw_parts(bits as *const u8, len).to_vec();
            for px in v.chunks_exact_mut(4) {
                px[3] = 255;
            }
            let _ = DeleteObject(hbmp);
            Some(v)
        } else {
            let _ = DeleteObject(hbmp);
            None
        }
    } else {
        None
    };
    let _ = DeleteDC(dc);
    out
}

pub(super) fn spawn_preview_worker(
    hwnd_raw: usize,
    latest_gen: Arc<AtomicU64>,
    slot: Arc<Mutex<Option<PreviewResult>>>,
) -> mpsc::Sender<PreviewJob> {
    let (tx, rx) = mpsc::channel::<PreviewJob>();
    thread::spawn(move || unsafe {
        if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
            return;
        }
        while let Ok(job) = rx.recv() {
            if job.gen != latest_gen.load(Ordering::Acquire) {
                continue;
            }
            if job
                .legacy
                .as_ref()
                .is_some_and(|i| !crate::sandbox::legacy_current(i))
            {
                continue;
            }
            let res: Option<PreviewResult> = if let Some(cfg) = &job.isolated {
                let w = if job.large { 1280 } else { 720 };
                crate::sandbox_media::decode(&job.source, cfg, w, w * 9 / 16, job.fit)
                    .ok()
                    .map(|image| PreviewResult {
                        gen: job.gen,
                        width: image.w,
                        height: image.h,
                        bgra: Arc::unwrap_or_clone(image.bytes),
                        meta: "AppContainer 安全预览".into(),
                    })
            } else {
                match &job.source {
                    MediaSource::Scene {
                        dir, scene_file, ..
                    } => {
                        let max_tex = if job.large { 1600 } else { 1024 };
                        if let Ok(sc) = scene::load_scene(
                            dir,
                            scene_file,
                            job.shared_assets.clone(),
                            96,
                            max_tex,
                        ) {
                            if job.gen != latest_gen.load(Ordering::Acquire) {
                                continue;
                            }
                            let (pw, ph) = (sc.proj_width as u32, sc.proj_height as u32);
                            let rw = if job.large { 1280 } else { 720 };
                            let rh = ((rw as f32 * sc.proj_height / sc.proj_width).round() as u32)
                                .clamp(220, 720);
                            let bgra = scene::render_still_bgra(&sc, rw, rh, job.fit);
                            Some(PreviewResult {
                                gen: job.gen,
                                width: rw,
                                height: rh,
                                bgra,
                                meta: format!("{pw}×{ph}"),
                            })
                        } else {
                            None
                        }
                    }
                    MediaSource::Video(path) => {
                        Picture::frame_while(path, || job.gen == latest_gen.load(Ordering::Acquire))
                            .and_then(|frame| {
                                let (vw, vh) = frame.dimensions();
                                let target_edge = if job.large { 1280 } else { 720 };
                                let scaled = frame.scaled(target_edge)?;
                                let (sw, sh) = scaled.dimensions();
                                let bgra = extract_picture_bgra(&scaled)?;
                                if crate::picture::dark(&bgra) {
                                    return None;
                                }
                                Some(PreviewResult {
                                    gen: job.gen,
                                    width: sw as u32,
                                    height: sh as u32,
                                    bgra,
                                    meta: format!("{vw}×{vh}"),
                                })
                            })
                    }
                    MediaSource::Photo(path) => Picture::open(path).and_then(|photo| {
                        let (w, h) = photo.dimensions();
                        let p = photo.scaled(if job.large { 1920 } else { 920 })?;
                        let (iw, ih) = p.dimensions();
                        Some(PreviewResult {
                            gen: job.gen,
                            width: iw as u32,
                            height: ih as u32,
                            bgra: extract_picture_bgra(&p)?,
                            meta: format!("{w}×{h}"),
                        })
                    }),
                    _ => None,
                }
            };
            if let Some(r) = res {
                if r.gen == latest_gen.load(Ordering::Acquire) {
                    if let Ok(mut guard) = slot.lock() {
                        *guard = Some(r);
                    }
                    let _ = PostMessageW(
                        HWND(hwnd_raw as *mut _),
                        WM_PREVIEW_READY,
                        WPARAM(job.gen as usize),
                        LPARAM(0),
                    );
                }
            }
        }
        CoUninitialize();
    });
    tx
}
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, INFINITE};

pub(super) struct ThumbWorker {
    wake: Arc<OwnedHandle>,
    tx: Option<mpsc::Sender<ThumbJob>>,
}
impl ThumbWorker {
    pub(super) fn send(&self, job: ThumbJob) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(job);
        }
        unsafe {
            let _ = SetEvent(HANDLE(self.wake.as_raw_handle()));
        }
    }
}
impl Drop for ThumbWorker {
    fn drop(&mut self) {
        self.tx.take();
        unsafe {
            let _ = SetEvent(HANDLE(self.wake.as_raw_handle()));
        }
    }
}

unsafe fn decode(job: &ThumbJob, latest: &AtomicU64) -> Option<Image> {
    let current = || job.gen == latest.load(Ordering::Acquire);
    if job
        .legacy
        .as_ref()
        .is_some_and(|i| !crate::sandbox::legacy_current(i))
    {
        return None;
    }
    if let Some(cfg) = &job.isolated {
        if !current() {
            return None;
        }
        let photo = job.image.as_ref().and_then(|p| {
            crate::sandbox_media::decode(
                &MediaSource::Photo(p.clone()),
                cfg,
                384,
                216,
                FitMode::Contain,
            )
            .ok()
        });
        return photo.or_else(|| {
            job.video.as_ref().and_then(|p| {
                crate::sandbox_media::decode(
                    &MediaSource::Video(p.clone()),
                    cfg,
                    384,
                    216,
                    FitMode::Contain,
                )
                .ok()
            })
        });
    }
    let convert = |p: Picture| {
        let (w, h) = p.dimensions();
        Image::new(w as u32, h as u32, extract_picture_bgra(&p)?)
    };
    let mut img = if let Some(pic) = job.image.as_ref().and_then(|p| Picture::open(p)) {
        let mut candidate = pic.scaled(384).and_then(convert);
        for n in 1..=4 {
            if !current() {
                return None;
            }
            if candidate
                .as_ref()
                .is_some_and(|i| !crate::picture::dark(&i.bytes))
                || !pic.select_gif_frame(n)
            {
                break;
            }
            candidate = pic.scaled(384).and_then(convert);
        }
        candidate
    } else {
        job.video
            .as_ref()
            .and_then(|p| Picture::shell_thumb(p, 320))
            .and_then(convert)
    };
    if img.as_ref().is_none_or(|i| crate::picture::dark(&i.bytes)) {
        if let Some(p) = job
            .video
            .as_ref()
            .and_then(|path| Picture::frame_while(path, current))
            .and_then(|p| p.scaled(384))
        {
            let (w, h) = p.dimensions();
            img = Image::new(w as u32, h as u32, extract_picture_bgra(&p)?);
        }
    }
    img.filter(|i| job.video.is_none() || !crate::picture::dark(&i.bytes))
}
// Shell handlers can use STA callbacks. Block on work or COM messages, never poll.
pub(super) unsafe fn spawn_thumb_worker(
    hwnd_raw: usize,
    latest: Arc<AtomicU64>,
    queue: Arc<Mutex<VecDeque<ThumbResult>>>,
) -> Result<ThumbWorker> {
    let (tx, rx) = mpsc::channel::<ThumbJob>();
    let wake = Arc::new(OwnedHandle::from_raw_handle(
        CreateEventW(None, false, false, None)?.0,
    ));
    let signal = wake.clone();
    thread::spawn(move || unsafe {
        let initialized = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let event = [HANDLE(signal.as_raw_handle())];
        loop {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let job = match rx.try_recv() {
                Ok(v) => v,
                Err(mpsc::TryRecvError::Disconnected) => break,
                Err(mpsc::TryRecvError::Empty) => {
                    if MsgWaitForMultipleObjectsEx(
                        Some(&event),
                        INFINITE,
                        QS_ALLINPUT,
                        MWMO_INPUTAVAILABLE,
                    ) == WAIT_FAILED
                    {
                        break;
                    }
                    continue;
                }
            };
            if job.gen != latest.load(Ordering::Acquire) {
                continue;
            }
            let image = if initialized {
                decode(&job, &latest)
            } else {
                None
            };
            if job.gen != latest.load(Ordering::Acquire) {
                continue;
            }
            if let Ok(mut q) = queue.lock() {
                let notify = q.is_empty();
                q.push_back(ThumbResult {
                    gen: job.gen,
                    key: job.key,
                    image,
                });
                drop(q);
                if notify {
                    let _ = PostMessageW(HWND(hwnd_raw as _), WM_THUMB_READY, WPARAM(0), LPARAM(0));
                }
            }
        }
        if initialized {
            CoUninitialize();
        }
    });
    Ok(ThumbWorker { tx: Some(tx), wake })
}
pub(super) fn spawn_scan_worker(
    hwnd_raw: usize,
    gen: u64,
    latest: Arc<AtomicU64>,
    cfg: Settings,
    slot: Arc<Mutex<Option<ScanResult>>>,
    check_conflict: bool,
) {
    thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let (mut items, shared_assets) = import::collect(&cfg);
        if cfg.workshop_isolation {
            crate::sandbox::catalog(&mut items, &cfg, || gen == latest.load(Ordering::Acquire));
        }
        let conflict = if check_conflict {
            desktop::detect_conflict()
        } else {
            None
        };
        if let Ok(mut guard) = slot.lock() {
            if gen != latest.load(Ordering::Acquire) || guard.as_ref().is_some_and(|r| r.gen > gen)
            {
                CoUninitialize();
                return;
            }
            *guard = Some(ScanResult {
                gen,
                items,
                shared_assets,
                conflict,
            });
        }
        let _ = PostMessageW(
            HWND(hwnd_raw as *mut _),
            WM_LIBRARY_READY,
            WPARAM(gen as usize),
            LPARAM(0),
        );
        CoUninitialize();
    });
}
