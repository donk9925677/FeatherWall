use super::*;
impl App {
    pub(super) unsafe fn apply_volume_from_x(&mut self, x: i32) {
        let tr = self.vol_track;
        let left = tr.left + self.px(6);
        let span = ((tr.right - tr.left) - self.px(12)).max(1);
        let pct = (((x - left) as f32 / span as f32).clamp(0.0, 1.0) * 100.0).round() as u8;
        self.settings.volume = pct;
        self.settings.muted = pct == 0;
        if let Some(p) = self.player.as_mut() {
            let _ = p.volume(self.settings.volume, self.settings.muted);
        }
        if !self.dragging_vol {
            self.save();
        }
        self.sync();
        self.redraw();
    }

    pub(super) unsafe fn update_fast_timer(&mut self) {
        let desired_ms = self
            .player
            .as_ref()
            .filter(|p| p.needs_fast_timer() && !p.paused && !p.hidden)
            .map(|p| p.render_interval_ms())
            .unwrap_or(0);
        if desired_ms != self.fast_timer_ms {
            if self.fast_timer_ms != 0 {
                let _ = KillTimer(self.window, TIMER_RENDER);
            }
            if desired_ms != 0 && SetTimer(self.window, TIMER_RENDER, desired_ms, None) != 0 {
                self.fast_timer_ms = desired_ms;
            } else {
                self.fast_timer_ms = 0;
            }
        }
        // Switch monitor cadence: 150ms when occluded/sleeping so returning to desktop resumes
        // almost instantaneously, and 1000ms while actively visible (or during automated probes).
        let desired_mon = if self.player.is_none() && self.sleeping.is_none() {
            0
        } else if self.probe || self.player.as_ref().is_some_and(|p| p.test) {
            1000
        } else if self.sleeping.is_some()
            || self.player.as_ref().is_some_and(|p| p.hidden && !p.paused)
        {
            150
        } else {
            1000
        };
        if desired_mon != self.monitor_timer_ms {
            if self.monitor_timer_ms != 0 {
                let _ = KillTimer(self.window, TIMER_MONITOR);
            }
            if desired_mon != 0 && SetTimer(self.window, TIMER_MONITOR, desired_mon, None) != 0 {
                self.monitor_timer_ms = desired_mon;
            } else {
                self.monitor_timer_ms = 0;
            }
        }
    }

    pub(super) unsafe fn sync(&mut self) {
        let cfg = &self.settings;
        let (note, level) = if let Some(p) = &self.player {
            let st = p.status();
            let (rw, rh) = st.resolution;
            if st.paused_user {
                (
                    format!("已暂停 · {} ({rw}×{rh}) · {}", st.engine, self.active),
                    1,
                )
            } else if st.paused_cover {
                (format!("全屏窗口遮挡，已暂停节能 · {}", self.active), 1)
            } else {
                let audio_str = if !st.has_audio {
                    "无音轨"
                } else if cfg.level() == 0 {
                    "静音"
                } else {
                    "原声"
                };
                let cpu_str = st
                    .cpu_pct
                    .map(|v| format!("CPU {v:.2}%"))
                    .unwrap_or_else(|| format_mmss(st.position_sec));
                let base = format!(
                    "{} {rw}×{rh} · {audio_str} · {cpu_str} · {}",
                    st.engine, self.active
                );
                if let Some(c) = st.conflict {
                    (format!("{c} | {base}"), 2)
                } else {
                    (base, 0)
                }
            }
        } else if self.sleeping.is_some() {
            (format!("已释放解码器，桌面可见后恢复 · {}", self.active), 1)
        } else if self.isolation_job.is_some() {
            ("正在复制资源并调用 Defender 检查…".into(), 0)
        } else if let Some((msg, lv)) = &self.custom_note {
            (msg.clone(), *lv)
        } else if self.scanning {
            ("正在扫描本机壁纸库…".into(), 0)
        } else {
            ("引擎就绪 · 拖入照片、视频或目录即可导入".into(), 0)
        };

        if self.note != note || self.note_level != level {
            self.note = note;
            self.note_level = level;
            self.redraw();
        }
        self.update_fast_timer();
    }

    pub(super) unsafe fn save(&self) {
        if self.bench.is_none() && !self.probe && self.settings.save().is_err() {
            alert(self.window, "设置未能写入本机。");
        }
    }

    pub(super) unsafe fn refresh(&mut self, focus: Option<PathBuf>) {
        self.thumb_gen.fetch_add(1, Ordering::AcqRel);
        self.preview_gen.fetch_add(1, Ordering::AcqRel);
        self.picture = None;
        self.failed.clear();
        self.thumb_cache.clear();
        self.thumb_order.clear();
        let old = focus.or_else(|| self.selected().map(|i| i.project.clone()));
        self.refresh_pending = false;
        if self.probe {
            (self.items, self.shared_assets) = import::collect(&self.settings);
            self.reload(old);
        } else {
            self.start_async_scan(old, false);
        }
    }

    pub(super) unsafe fn sources_changed(&mut self, focus: Option<PathBuf>) {
        self.save();
        self.watch = import::Watch::new(&self.settings);
        self.refresh(focus);
    }

    pub(super) unsafe fn add(&mut self, paths: Vec<PathBuf>) {
        let mut focus = None;
        let mut valid = false;
        for path in paths.into_iter().filter(|p| import::accept(p)) {
            valid = true;
            if focus.is_none() && path.is_file() {
                focus = Some(path.clone());
            }
            if !self.settings.sources.contains(&path) {
                self.settings.sources.push(path);
            }
        }
        if !valid {
            alert(self.window, "请选择支持的照片、视频或文件夹。");
            return;
        }
        if !self.prefs {
            self.large = false;
            self.tab = 5;
            let _ = SetWindowTextW(self.search, w!(""));
        }
        self.sources_changed(focus);
    }

    pub(super) unsafe fn background(&mut self) {
        self.background = true;

        let _ = KillTimer(self.window, TIMER_PREVIEW);
        if !self.settings.workshop_isolation || !self.settings.watch {
            let _ = KillTimer(self.window, TIMER_WATCH);
        }
        if self.settings.low_priority {
            desktop::set_low_priority(true);
        }
        if self.settings.compact {
            self.thumb_gen.fetch_add(1, Ordering::AcqRel);
            self.preview_gen.fetch_add(1, Ordering::AcqRel);
            self.gpu = None;
            self.picture = None;
            if let Ok(mut slot) = self.preview_slot.lock() {
                slot.take();
            }
            if let Ok(mut q) = self.thumb_queue.lock() {
                q.clear();
            }
            self.thumb_cache.clear();
            self.thumb_order.clear();
            player::release_idle_pages();
        }
    }

    pub(super) unsafe fn foreground(&mut self) {
        self.background = false;
        self.request_page_thumbs();
        self.select();
        desktop::set_low_priority(false);
        if !self.probe {
            SetTimer(self.window, TIMER_WATCH, 3000, None);
        }
        if self.refresh_pending {
            self.refresh(None);
        }
        self.layout();
        self.redraw();
    }

    pub(super) unsafe fn stop(&mut self) {
        self.cancel_isolation();
        self.static_gen.fetch_add(1, Ordering::AcqRel);
        let _ = KillTimer(self.window, TIMER_MONITOR);
        let _ = KillTimer(self.window, TIMER_RENDER);
        self.fast_timer_ms = 0;
        self.monitor_timer_ms = 0;
        self.player = None;
        self.sleeping = None;
        self.blocked = None;
        self.custom_note = desktop::detect_conflict().map(|c| (c, 2));
        self.sync();
        self.layout();
    }

    pub(super) unsafe fn cancel_isolation(&mut self) {
        self.isolation_gen.fetch_add(1, Ordering::AcqRel);
        self.isolation_job = None;
    }

    unsafe fn begin_isolation(&mut self, item: Item, action: IsolationAction) {
        if let Some((_, project, pending)) = &mut self.isolation_job {
            if *project == item.project {
                *pending = action;
                return;
            }
            self.custom_note = Some(("有资源正在检查，请稍后重试".into(), 1));
            self.sync();
            return;
        }
        let generation = self.isolation_gen.fetch_add(1, Ordering::AcqRel) + 1;
        self.isolation_job = Some((generation, item.project.clone(), action));
        self.custom_note = None;
        self.sync();
        let cfg = self.settings.clone();
        let slot = self.isolation_result.clone();
        let latest = self.isolation_gen.clone();
        let hwnd = self.window.0 as usize;
        thread::spawn(move || {
            let result = crate::sandbox::prepare(&item, &cfg);
            if latest.load(Ordering::Acquire) != generation {
                return;
            }
            if let Ok(mut guard) = slot.lock() {
                *guard = Some(IsolationResult {
                    generation,
                    project: item.project,
                    result,
                });
                unsafe {
                    let _ = PostMessageW(
                        HWND(hwnd as _),
                        WM_ISOLATION_READY,
                        WPARAM(generation as usize),
                        LPARAM(0),
                    );
                }
            }
        });
    }

    pub(super) unsafe fn finish_isolation(&mut self, generation: u64) {
        let result = self.isolation_result.lock().ok().and_then(|mut g| {
            if g.as_ref().is_some_and(|r| r.generation == generation) {
                g.take()
            } else {
                None
            }
        });
        let Some(result) = result else { return };
        if result.generation != generation
            || self.isolation_gen.load(Ordering::Acquire) != generation
        {
            return;
        }
        let Some((_, _, action)) = self.isolation_job.take() else {
            return;
        };
        match result.result {
            Ok(item) => {
                let selected = self.selected().is_some_and(|i| i.project == result.project);
                if let Some(old) = self.items.iter_mut().find(|i| i.project == result.project) {
                    *old = item.clone();
                }
                self.failed.remove(&result.project);
                self.request_page_thumbs();
                if selected {
                    self.select();
                    self.custom_note = Some(("已完成隔离复制和 Defender 检查".into(), 0));
                    match action {
                        IsolationAction::Apply => {
                            if let Some(source) = item.source {
                                if matches!(source, MediaSource::Photo(_)) {
                                    self.still()
                                } else {
                                    self.play(source, item.name, true, None)
                                }
                            }
                        }
                        IsolationAction::Still => self.still(),
                        IsolationAction::Preview => {
                            self.schedule_async_preview();
                        }
                    }
                }
            }
            Err(msg) => {
                self.custom_note = Some((msg.clone(), 2));
                if self.bench.is_none() {
                    alert(self.window, &msg)
                } else {
                    bench::fail(&msg)
                }
            }
        }
        self.sync();
        self.redraw();
    }

    pub(super) unsafe fn play(
        &mut self,
        source: MediaSource,
        name: String,
        isolated: bool,
        legacy: Option<Item>,
    ) {
        if legacy
            .as_ref()
            .is_some_and(|i| !crate::sandbox::legacy_current(i))
        {
            self.stop();
            self.refresh(None);
            self.custom_note = Some(("工坊资源已经更新，请重新应用以完成沙盒检查".into(), 1));
            self.sync();
            return;
        }
        self.stop();
        self.custom_note = None;
        let opened = if isolated {
            Player::open_isolated(source, false, &self.settings)
        } else {
            Player::open(source, self.shared_assets.clone(), false, &self.settings)
        };
        match opened {
            Ok(mut player) => {
                player.trusted_legacy = legacy;
                self.active = name;
                self.player = Some(player);
                if SetTimer(self.window, TIMER_MONITOR, 1000, None) == 0 {
                    self.stop();
                    alert(self.window, "无法启动播放监控。");
                    return;
                }
                self.monitor_timer_ms = 1000;
            }
            Err(e) => {
                self.custom_note = Some((format!("无法应用：{e}"), 2));
                self.sync();
                return;
            }
        }
        self.sync();
        self.layout();
    }

    pub(super) unsafe fn still(&mut self) {
        let Some(mut item) = self.selected().cloned() else {
            return;
        };
        if self.settings.workshop_isolation
            && item.workshop()
            && item.isolation == Isolation::Unmanaged
            && !crate::sandbox::legacy_current(&item)
        {
            item.isolation = Isolation::Pending;
        }
        match &item.isolation {
            Isolation::Pending => {
                self.begin_isolation(item, IsolationAction::Still);
                return;
            }
            Isolation::Blocked(reason) => {
                alert(self.window, reason);
                return;
            }
            _ => (),
        }
        if item.isolation == Isolation::Verified {
            if let Err(e) = crate::sandbox::verify(&item, &self.settings) {
                alert(self.window, &e);
                self.refresh(None);
                return;
            }
        }
        let (pw, ph) = dpi::primary_size();
        let fit = self.settings.fit();
        let shared_assets = self.shared_assets.clone();
        let isolated = (item.isolation == Isolation::Verified).then(|| self.settings.clone());
        let legacy = (self.settings.workshop_isolation
            && item.workshop()
            && item.isolation == Isolation::Unmanaged)
            .then(|| item.clone());
        let window = self.window.0 as usize;
        let pending = self.static_result.clone();
        let latest = self.static_gen.clone();
        let gen = latest.fetch_add(1, Ordering::AcqRel) + 1;
        self.custom_note = Some(("正在准备高清桌面背景…".into(), 0));
        self.sync();
        thread::spawn(move || unsafe {
            let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            let result = (|| -> Option<Image> {
                if let Some(cfg) = &isolated {
                    let source = item.source.as_ref()?;
                    return crate::sandbox_media::decode(source, cfg, pw as u32, ph as u32, fit)
                        .ok();
                }
                if legacy
                    .as_ref()
                    .is_some_and(|i| !crate::sandbox::legacy_current(i))
                {
                    return None;
                }
                let pic = match &item.source {
                    Some(MediaSource::Photo(p)) => Picture::open(p),
                    Some(MediaSource::Video(p)) => Picture::frame(p),
                    Some(MediaSource::Scene {
                        dir, scene_file, ..
                    }) => {
                        let sc = scene::load_scene(
                            dir,
                            scene_file,
                            shared_assets,
                            96,
                            pw.max(ph) as u32,
                        )
                        .ok()?;
                        return Image::new(
                            pw as u32,
                            ph as u32,
                            scene::render_still_bgra(&sc, pw as u32, ph as u32, fit),
                        );
                    }
                    _ => item.image.as_deref().and_then(|p| Picture::open(p)),
                }?;
                let (w, h) = pic.dimensions();
                Image::new(w as u32, h as u32, media::extract_picture_bgra(&pic)?)
            })();
            if init {
                CoUninitialize();
            }
            if latest.load(Ordering::Acquire) != gen {
                return;
            }
            if let Ok(mut slot) = pending.lock() {
                if latest.load(Ordering::Acquire) != gen {
                    return;
                }
                *slot = result.map(|image| (gen, image, item.name));
                let _ = PostMessageW(
                    HWND(window as _),
                    WM_STATIC_READY,
                    WPARAM(gen as usize),
                    LPARAM(0),
                );
            }
        });
    }
    pub(super) unsafe fn finish_static(&mut self, gen: u64) {
        if gen != self.static_gen.load(Ordering::Acquire) {
            return;
        }
        let result = self.static_result.lock().ok().and_then(|mut g| g.take());
        let Some((_, img, name)) = result else {
            self.custom_note = Some(("无法提取高清原图，已保留当前桌面".into(), 2));
            self.sync();
            return;
        };
        let Some(pic) = Picture::from_bgra(img.w, img.h, Arc::unwrap_or_clone(img.bytes)) else {
            return;
        };
        if pic.apply_fit(self.settings.fit()) {
            self.stop();
            self.custom_note = Some(
                desktop::detect_conflict()
                    .map(|s| (format!("已写入系统背景，{s}"), 2))
                    .unwrap_or_else(|| (format!("已应用静态壁纸  ·  {name}"), 0)),
            );
        } else {
            self.custom_note = Some(("无法设置系统背景，已保留正在播放的壁纸".into(), 2));
        }
        self.sync();
    }
    pub(super) unsafe fn perform(&mut self, action: Action) {
        let smooth = self.anim_enabled();
        match action {
            Action::FollowMotion => {
                self.settings.follow_motion = !self.settings.follow_motion;
                self.sys_anim = theme::system_animations_enabled();
                self.save();
                self.redraw();
            }
            Action::NavTab(t) => {
                self.prefs = false;
                self.large = false;
                self.tab = t;

                self.reload(None);
                self.redraw();
            }
            Action::Search => {
                self.search_focused = true;
                self.redraw();
            }
            Action::OpenPrefs => {
                self.prefs = true;
                self.large = false;
                self.prefs_scroll = 0;

                self.layout();
                self.redraw();
            }
            Action::ClosePrefs => {
                self.prefs = false;
                self.large = false;

                self.load_page();
                self.redraw();
            }
            Action::SelectCard(n) => {
                let idx = self.start() + n;
                if idx < self.indices.len() {
                    self.index = idx;

                    self.select();
                    self.layout();
                    self.redraw();
                }
            }
            Action::PrevPage => self.page(-1),
            Action::NextPage => self.page(1),
            Action::ApplyPrimary => {
                if let Some(mut i) = self.selected().cloned() {
                    if self.settings.workshop_isolation
                        && i.workshop()
                        && i.isolation == Isolation::Unmanaged
                        && !crate::sandbox::legacy_current(&i)
                    {
                        i.isolation = Isolation::Pending;
                    }
                    match &i.isolation {
                        Isolation::Pending => {
                            self.begin_isolation(i, IsolationAction::Apply);
                            return;
                        }
                        Isolation::Blocked(reason) => {
                            alert(self.window, reason);
                            return;
                        }
                        _ => (),
                    }
                    if i.isolation == Isolation::Verified {
                        if let Err(e) = crate::sandbox::verify(&i, &self.settings) {
                            alert(self.window, &e);
                            self.refresh(None);
                            return;
                        }
                    }
                    let legacy = (self.settings.workshop_isolation
                        && i.workshop()
                        && i.isolation == Isolation::Unmanaged)
                        .then(|| i.clone());
                    match i.source {
                        Some(MediaSource::Photo(_)) => self.still(),
                        Some(src) => {
                            self.play(src, i.name, i.isolation == Isolation::Verified, legacy)
                        }
                        None => {
                            self.custom_note = Some((
                                "此项目缺少可解析媒体，可点击「设为静态」使用预览图。".into(),
                                1,
                            ));
                            self.sync();
                        }
                    }
                }
            }
            Action::ApplyStill => self.still(),
            Action::ToggleFav => {
                if let Some(i) = self.selected().cloned() {
                    let added = self.favorites.insert(i.project.clone());
                    if !added {
                        self.favorites.remove(&i.project);
                    }
                    if added {
                        self.heart = smooth;
                    }
                    if self.bench.is_none()
                        && !self.probe
                        && favorites_file()
                            .and_then(|p| {
                                crate::settings::replace(
                                    &p,
                                    &serde_json::to_vec(&self.favorites).ok()?,
                                )
                                .ok()
                            })
                            .is_none()
                    {
                        alert(self.window, "保存收藏失败。");
                    }
                    self.reload(Some(i.project));
                    self.redraw();
                }
            }
            Action::ToggleLarge => {
                SetTimer(self.window, TIMER_REAP, 460, None);
                self.large = !self.large;
                if self.large {
                    if let Some(item) = self
                        .selected()
                        .cloned()
                        .filter(|i| i.isolation == Isolation::Pending)
                    {
                        self.begin_isolation(item, IsolationAction::Preview);
                    }
                }

                self.select();
                self.layout();
                self.redraw();
            }
            Action::TogglePause => {
                if let Some(p) = &mut self.player {
                    p.toggle();
                    self.update();
                    self.redraw();
                }
            }
            Action::StopPlay => self.stop(),
            Action::ToggleMute => {
                let mut cfg = self.settings.clone();
                cfg.muted = !cfg.muted;
                if !cfg.muted && cfg.volume == 0 {
                    cfg.volume = 15;
                }
                if let Some(p) = self.player.as_mut() {
                    if p.volume(cfg.volume, cfg.muted).is_err() {
                        alert(self.window, "音量调整失败。");
                        return;
                    }
                }
                self.settings = cfg;
                self.save();
                self.sync();
                self.redraw();
            }
            Action::HideToTray => self.hide(),
            Action::RefreshLib => self.refresh(None),
            Action::ImportFiles | Action::ImportFolder => {
                match import::choose(self.window, action == Action::ImportFolder) {
                    Ok(paths) => self.add(paths),
                    Err(e) if e.code() != windows::core::HRESULT(0x800704c7_u32 as i32) => {
                        alert(self.window, &format!("选择失败 {e}"))
                    }
                    _ => (),
                }
            }
            Action::ToggleDrawer => {
                SetTimer(self.window, TIMER_REAP, 460, None);
                self.settings.gallery_drawer = !self.settings.gallery_drawer;
                self.save();

                self.load_page();
                self.redraw();
            }
            Action::OpenItemDir => {
                if let Some(i) = self.selected() {
                    if self.settings.workshop_isolation && i.isolation != Isolation::Unmanaged {
                        if i.isolation != Isolation::Verified {
                            alert(self.window, "此项目尚未完成隔离检查");
                            return;
                        }
                        let path = match &i.source {
                            Some(MediaSource::Video(p) | MediaSource::Photo(p)) => p.parent(),
                            Some(MediaSource::Scene { dir, .. }) => Some(dir.as_path()),
                            _ => None,
                        };
                        if let Some(path) = path {
                            let _ = ShellExecuteW(
                                self.window,
                                w!("open"),
                                &HSTRING::from(path.as_os_str()),
                                None,
                                None,
                                SW_SHOWNORMAL,
                            );
                        }
                        return;
                    }
                    let target = i.project.parent().unwrap_or(&i.project);
                    let _ = ShellExecuteW(
                        self.window,
                        w!("open"),
                        &HSTRING::from(target.as_os_str()),
                        None,
                        None,
                        SW_SHOWNORMAL,
                    );
                }
            }
            Action::ChooseIsolationFolder => {
                if let Ok(paths) = import::choose(self.window, true) {
                    if let Some(parent) = paths.into_iter().next() {
                        let mut next = self.settings.clone();
                        next.isolation_parent = Some(parent);
                        if let Err(e) = crate::sandbox::ensure_root(&next) {
                            alert(self.window, &e);
                            return;
                        }
                        self.cancel_isolation();
                        self.stop();
                        self.settings = next;
                        self.items.retain(|i| i.local());
                        self.reload(None);
                        self.sources_changed(None);
                    }
                }
            }
            Action::OpenIsolationFolder => match crate::sandbox::ensure_root(&self.settings) {
                Ok(path) => {
                    let _ = ShellExecuteW(
                        self.window,
                        w!("open"),
                        &HSTRING::from(path.as_os_str()),
                        None,
                        None,
                        SW_SHOWNORMAL,
                    );
                }
                Err(e) => alert(self.window, &e),
            },
            Action::SetLayout(m) => {
                self.settings.layout_mode = m.min(1);
                self.prefs_scroll = 0;

                self.save();
                self.refresh_theme_chrome();
                if !self.prefs {
                    self.load_page();
                }
            }
            Action::SetTheme(t) => {
                self.settings.theme = t.min(3);
                self.save();
                self.refresh_theme_chrome();
            }
            Action::SetAccent(a) => {
                self.settings.accent = a.min(4);
                self.save();
                self.refresh_theme_chrome();
            }
            Action::SetFit(f) => {
                self.settings.fit_mode = f.min(2);
                if let Some(p) = self.player.as_mut() {
                    p.set_fit(self.settings.fit());
                }
                self.save();

                self.redraw();
                self.redraw();
            }
            Action::SetFps(fps) => {
                self.settings.fps_cap = fps;
                if let Some(p) = self.player.as_mut() {
                    p.set_fps_cap(fps);
                }
                self.save();
                self.sync();

                self.redraw();
            }
            Action::SetCorner(c) => {
                self.settings.corner_style = c.min(2);
                self.save();

                self.redraw();
            }
            Action::SetDense(d) => {
                self.settings.grid_dense = d;
                self.save();

                if self.prefs {
                    self.redraw();
                } else {
                    self.load_page();
                }
            }
            Action::Toggle(tid) => {
                if tid == ToggleId::Isolation {
                    if self.settings.workshop_isolation
                        && MessageBoxW(
                            self.window,
                            w!("关闭后将直接读取工坊资源，并允许网页脚本运行。确定关闭隔离检查？"),
                            w!("关闭工坊保护"),
                            MB_ICONWARNING | MB_YESNO | MB_DEFBUTTON2,
                        ) != IDYES
                    {
                        return;
                    }
                    self.cancel_isolation();
                    self.stop();
                    // Drop old unfiltered results immediately before the async scan.
                    self.items.retain(|i| i.local());
                    self.reload(None);
                    self.settings.workshop_isolation = !self.settings.workshop_isolation;
                    self.sources_changed(None);
                    return;
                }
                let cfg = &mut self.settings;
                match tid {
                    ToggleId::SmoothMotion => cfg.smooth_motion = !cfg.smooth_motion,
                    ToggleId::PicDir => cfg.pictures = !cfg.pictures,
                    ToggleId::VidDir => cfg.videos = !cfg.videos,
                    ToggleId::Watch => cfg.watch = !cfg.watch,
                    ToggleId::SceneFx => cfg.scene_effects = !cfg.scene_effects,
                    ToggleId::Covered => cfg.covered = !cfg.covered,
                    ToggleId::Compact => cfg.compact = !cfg.compact,
                    ToggleId::Sleep => cfg.sleep = !cfg.sleep,
                    ToggleId::TrayClose => cfg.close_to_tray = !cfg.close_to_tray,
                    ToggleId::LowPrio => cfg.low_priority = !cfg.low_priority,
                    ToggleId::Isolation => unreachable!(),
                }
                if let Some(p) = &mut self.player {
                    p.pause_covered = cfg.covered;
                    p.saver = cfg.compact;
                    if tid == ToggleId::SceneFx {
                        p.set_scene_effects(cfg.scene_effects);
                    }
                }

                if matches!(
                    tid,
                    ToggleId::PicDir | ToggleId::VidDir | ToggleId::Watch | ToggleId::Isolation
                ) {
                    self.sources_changed(None);
                } else {
                    self.save();
                    self.sync();
                    self.redraw();
                }
            }
            Action::RemoveSource(idx) => {
                if idx < self.settings.sources.len() {
                    self.settings.sources.remove(idx);
                    self.sources_changed(None);
                }
            }
        }
    }

    pub(super) unsafe fn step_render(&mut self) {
        if let Some(p) = &mut self.player {
            if let Err(err) = p.step_render() {
                if p.test {
                    PostQuitMessage(5);
                    return;
                }
                self.stop();
                self.custom_note = Some((format!("渲染中止：{err}"), 2));
                self.sync();
            }
        }
    }

    pub(super) unsafe fn update(&mut self) {
        if let Some((src, isolated, legacy)) = self.sleeping.clone() {
            if !self.probe
                && (!self.settings.covered || !self.settings.sleep || !desktop::covered())
            {
                self.play(src, self.active.clone(), isolated, legacy);
            }
            return;
        }
        if let Some(p) = &mut self.player {
            if let Err(err) = p.tick() {
                if p.test {
                    PostQuitMessage(5);
                    return;
                }
                self.stop();
                self.restore();
                self.custom_note = Some((format!("播放停止：{err}"), 2));
                self.sync();
                if self.bench.is_some() {
                    bench::fail(&err);
                    PostQuitMessage(5);
                    return;
                }
                alert(self.window, &format!("播放已停止：{err}"));
                return;
            }
            if p.hidden && !p.paused && self.settings.sleep {
                // Keep 15s threshold for automated `--probe-sleep` tests, but in normal desktop use
                // avoid destroying the surface/GPU after just 15s (which caused 2-4s cold-reload stalls
                // whenever returning to desktop). Paused scenes/videos already consume ~0.00% CPU while
                // keeping their last frame immediately visible on the desktop.
                let sleep_secs = if p.test {
                    15
                } else if matches!(p.source, MediaSource::Scene { .. }) {
                    600
                } else {
                    180
                };
                if self
                    .blocked
                    .get_or_insert_with(std::time::Instant::now)
                    .elapsed()
                    .as_secs()
                    >= sleep_secs
                {
                    self.sleeping = Some((p.source.clone(), p.isolated, p.trusted_legacy.clone()));
                    self.player = None;
                    self.blocked = None;
                    if self.settings.compact {
                        player::release_idle_pages();
                    }
                }
            } else {
                self.blocked = None;
            }
            self.sync();
        }
    }

    pub(super) unsafe fn tray_icon(&mut self, add: bool) {
        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: TRAY,
            hIcon: LoadIconW(None, IDI_APPLICATION).unwrap_or_default(),
            ..Default::default()
        };
        for (slot, ch) in data
            .szTip
            .iter_mut()
            .zip("轻幕 0.8.1 · 双击打开，右键控制".encode_utf16())
        {
            *slot = ch;
        }
        let ok = Shell_NotifyIconW(if add { NIM_ADD } else { NIM_DELETE }, &data);
        self.tray = add && ok.as_bool();
    }

    pub(super) unsafe fn hide(&mut self) {
        if !self.tray {
            self.tray_icon(true);
        }
        if self.tray {
            let _ = ShowWindow(self.window, SW_HIDE);
            self.background();
        }
    }

    pub(super) unsafe fn restore(&mut self) {
        self.foreground();
        let _ = ShowWindow(self.window, SW_RESTORE);
        let _ = SetForegroundWindow(self.window);
    }

    pub(super) unsafe fn menu(&mut self) {
        if let Ok(m) = CreatePopupMenu() {
            let _ = AppendMenuW(m, MF_STRING, MENU_OPEN, w!("打开轻幕"));
            if self.player.is_some() {
                let _ = AppendMenuW(m, MF_STRING, MENU_PAUSE, w!("暂停 / 继续"));
                let _ = AppendMenuW(
                    m,
                    MF_STRING,
                    MENU_MUTE,
                    if self.settings.muted {
                        w!("取消静音")
                    } else {
                        w!("静音")
                    },
                );
            }
            if self.player.is_some() || self.sleeping.is_some() {
                let _ = AppendMenuW(m, MF_STRING, MENU_STOP, w!("停止壁纸"));
            }
            let _ = AppendMenuW(m, MF_STRING, MENU_CLOSE, w!("退出"));
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.window);
            let _ = TrackPopupMenu(m, TPM_RIGHTBUTTON, pt.x, pt.y, 0, self.window, None);
            let _ = DestroyMenu(m);
        }
    }

    pub(super) unsafe fn cycle_focus(&mut self, reverse: bool) {
        let enabled_actions: Vec<Action> = self
            .hits
            .iter()
            .filter(|h| h.enabled)
            .map(|h| h.action)
            .collect();
        if enabled_actions.is_empty() {
            self.focused = None;
            return;
        }
        let next = match self
            .focused
            .and_then(|f| enabled_actions.iter().position(|&a| a == f))
        {
            Some(i) if reverse => {
                if i == 0 {
                    enabled_actions.len() - 1
                } else {
                    i - 1
                }
            }
            Some(i) => (i + 1) % enabled_actions.len(),
            None => 0,
        };
        self.focused = Some(enabled_actions[next]);
        self.redraw();
    }
}
