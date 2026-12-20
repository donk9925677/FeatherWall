//! Interactive QA uses the production message loop, worker threads and GPU.
//! Only the opt-in --ui-apply check temporarily mounts a muted video.
use super::*;
use std::time::Duration;
pub(super) const TIMER: usize = 90;
pub(super) fn mode() -> Option<bool> {
    match std::env::args().nth(1).as_deref() {
        Some("--ui-stress") => Some(true),
        Some(
            "--ui-cold"
            | "--ui-tray"
            | "--ui-apply"
            | "--ui-scroll"
            | "--ui-isolated-apply"
            | "--ui-isolated-scene",
        ) => Some(false),
        _ => None,
    }
}
fn report(s: String) {
    if let Some(p) = std::env::var_os("FEATHERWALL_QA") {
        let _ = fs::write(PathBuf::from(p), s);
    }
}
pub(super) fn fail(s: &str) {
    report(serde_json::json!({"failed":s}).to_string())
}
pub(super) struct Trial {
    stress: bool,
    begun: Instant,
    times: Vec<f64>,
    events: Vec<f64>,
    resize: Vec<f64>,
    first: f64,
    called: Option<Instant>,
    hardware: bool,
    step: usize,
    clicks: usize,
    frames: usize,
    painted: usize,
    waiting: Option<LPARAM>,
    last: usize,
    quiet: usize,
}
impl Trial {
    pub(super) fn new(stress: bool) -> Self {
        Self {
            stress,
            begun: Instant::now(),
            times: vec![],
            events: vec![],
            resize: vec![],
            first: 0.,
            called: None,
            hardware: false,
            step: 0,
            clicks: 0,
            frames: 0,
            painted: 0,
            waiting: None,
            last: 0,
            quiet: 0,
        }
    }
    pub(super) fn frame(&mut self, elapsed: Duration, draws: usize, hw: bool) {
        let ms = elapsed.as_secs_f64() * 1000.;
        self.hardware = hw;
        if self.frames == 0 {
            self.first = ms;
        } else if self.stress && self.step >= 50 && self.step <= 62 {
            self.resize.push(ms);
        } else if self.step > 0 {
            self.times.push(ms);
        }
        self.frames += 1;
        self.painted += draws;
    }
    pub(super) fn click(&mut self) {
        self.clicks += 1;
        if let Some(t) = self.called.take() {
            self.events.push(t.elapsed().as_secs_f64() * 1000.);
        }
    }
}
pub(super) unsafe fn start(hwnd: HWND) {
    let tray = std::env::args().nth(1).as_deref() == Some("--ui-tray");
    SetTimer(hwnd, TIMER, if tray { 2200 } else { 38 }, None);
}
fn stats(v: &mut [f64]) -> serde_json::Value {
    v.sort_by(f64::total_cmp);
    let val = |p: usize| {
        v.get(v.len().saturating_sub(1) * p / 100)
            .copied()
            .unwrap_or(0.)
    };
    serde_json::json!({"count":v.len(),"median":val(50),"p95":val(95),"max":val(100)})
}
pub(super) unsafe fn step(app: &mut App) {
    if matches!(
        std::env::args().nth(1).as_deref(),
        Some("--ui-apply" | "--ui-isolated-apply" | "--ui-isolated-scene")
    ) {
        check_apply(app);
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("--ui-tray") {
        let _ = KillTimer(app.window, TIMER);
        if !app.background {
            app.hide();
            if !app.tray || !app.background || app.gpu.is_some() {
                PostQuitMessage(6);
                return;
            }
            SetTimer(app.window, TIMER, 33000, None);
        } else {
            let _ = PostMessageW(app.window, WM_CLOSE, WPARAM(1), LPARAM(0));
        }
        return;
    }
    let Some(mut t) = app.bench.take() else {
        return;
    };
    let h = app.window;
    let send = |m, w, l| {
        let _ = PostMessageW(h, m, WPARAM(w), LPARAM(l));
    };
    let finish = |t: &mut Trial, err: &str| {
        let _ = KillTimer(h, TIMER);
        report(serde_json::json!({"fail":err,"hardware":t.hardware,"first_commit_ms":t.first,
            "interaction_submit_ms":stats(&mut t.times),"release_dispatch_ms":stats(&mut t.events),
            "resize_submit_ms":stats(&mut t.resize),"clicks":t.clicks,"step":t.step,"commits":t.frames,
            "surfaces_drawn":t.painted,"quiet_commits":t.quiet,"visible":IsWindowVisible(h).as_bool(),
            "wallpapers":app.items.len(),"thumb_failures":app.failed.len(),"motion":app.anim_enabled()}).to_string());
        send(WM_CLOSE, 1, 0);
    };
    if t.begun.elapsed().as_secs() > 26 {
        finish(&mut t, "timeout");
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("--ui-scroll") {
        // Minimizing releases the GPU by design. Wait for a visible frame
        // instead of sampling a device that no longer exists.
        let Some(device) = app.gpu.as_ref().filter(|_| !app.background) else {
            app.bench = Some(t);
            return;
        };
        // Alternate repeated overscroll with reversals before the curve settles.
        if t.step >= 96 {
            let ok = t.last > 15 && app.prefs_scroll == 0 && t.frames >= 60;
            finish(&mut t, if ok { "" } else { "missing scroll motion" });
            return;
        }
        if (12..76).contains(&t.step) {
            let delta = device.offset_from_goal(PREFS_PAGE, Instant::now());
            if delta.abs() > app.px(3) {
                t.last += 1;
            }
            for hit in &app.scroll_hits {
                let x = (hit.rect.left + hit.rect.right) / 2;
                let y = (hit.rect.top + hit.rect.bottom) / 2 + delta;
                if hit.enabled
                    && y >= app.px(PREFS_TOP + 10)
                    && y < app.height - 5
                    && app.hit_at(x, y) != Some(hit.action)
                {
                    finish(&mut t, "scroll hit mismatch");
                    return;
                }
            }
            send(
                WM_MOUSEWHEEL,
                if (t.step - 12) % 16 < 8 {
                    0xff880000
                } else {
                    0x780000
                },
                0,
            );
        }
        t.step += 1;
    } else if !t.stress {
        if t.begun.elapsed().as_millis() > 850 {
            finish(&mut t, "");
            return;
        }
    } else if t.step == 0
        && (app.scanning || app.indices.len() < 6 || t.begun.elapsed().as_millis() < 1200)
    {
        // Wait for the genuine asynchronous first page.
    } else if let Some(p) = t.waiting.take() {
        t.called = Some(Instant::now());
        send(WM_LBUTTONUP, 0, p.0);
        t.step += 1;
    } else if t.step < 50 {
        let a = match t.step {
            0..=19 => Action::SelectCard((t.step + 1) % 6),
            20..=29 => Action::ToggleDrawer,
            30 | 32 | 34 | 36 | 38 => Action::OpenPrefs,
            31 | 33 | 35 | 37 | 39 => Action::ClosePrefs,
            40..=43 => Action::NavTab([1, 2, 3, 0][t.step - 40]),
            44 => Action::OpenPrefs,
            45..=48 => {
                send(
                    WM_MOUSEWHEEL,
                    if t.step < 47 { 0xff880000 } else { 0x780000 },
                    0,
                );
                t.step += 1;
                app.bench = Some(t);
                return;
            }
            _ => Action::ClosePrefs,
        };
        let Some(r) = app
            .hits
            .iter()
            .find(|hit| hit.action == a && hit.enabled)
            .map(|v| v.rect)
        else {
            finish(&mut t, &format!("missing {a:?}"));
            return;
        };
        let xy = (((r.top + r.bottom) / 2) << 16 | ((r.left + r.right) / 2)) as isize;
        send(WM_MOUSEMOVE, 0, xy);
        send(WM_LBUTTONDOWN, 1, xy);
        t.waiting = Some(LPARAM(xy));
    } else if t.step < 62 {
        let w = app.px(1040 + (t.step % 6) as i32 * 36);
        let height = app.px(700 + (t.step % 6) as i32 * 12);
        t.step += 1;
        let _ = SetWindowPos(
            h,
            None,
            0,
            0,
            w,
            height,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOZORDER,
        );
    } else {
        if t.step == 83 {
            t.last = t.frames;
        }
        if t.step >= 100 {
            t.quiet = t.frames.saturating_sub(t.last);
            let ok = t.clicks == 46;
            finish(&mut t, if ok { "" } else { "click count" });
            return;
        }
        t.step += 1;
    }
    app.bench = Some(t);
}

// Drive actual button hit testing, then let the normal desktop monitor run.
// No test surface, no modification to user preferences or system wallpaper.
unsafe fn check_apply(app: &mut App) {
    let scene = std::env::args().nth(1).as_deref() == Some("--ui-isolated-scene");
    let h = app.window;
    let Some(t) = app.bench.as_ref() else { return };
    let step = t.step;
    let elapsed = t.begun.elapsed();
    let close = |error: &str| {
        if !error.is_empty() {
            fail(error)
        }
        let _ = KillTimer(h, TIMER);
        let _ = PostMessageW(h, WM_CLOSE, WPARAM(1), LPARAM(0));
    };
    if elapsed.as_secs() > 50 {
        close("apply timeout");
        return;
    }
    if step == 0 && (app.scanning || elapsed.as_millis() < 1100) {
        return;
    }
    if step > 0 && t.clicks != step.min(3) {
        close("click missed");
        return;
    }
    let a = match step {
        0 => {
            app.settings.muted = true;
            app.settings.covered = false;
            Action::NavTab(if scene { 2 } else { 1 })
        }
        1 => {
            if app.settings.workshop_isolation {
                let Some(pos) = app
                    .indices
                    .iter()
                    .enumerate()
                    .filter(|(_, i)| {
                        let item = &app.items[**i];
                        item.workshop()
                            && matches!(item.isolation, Isolation::Pending | Isolation::Verified)
                            && item.playable()
                            && if scene {
                                matches!(item.source, Some(MediaSource::Scene { .. }))
                                    && std::env::var("FEATHERWALL_TEST_SCENE_ID")
                                        .ok()
                                        .map_or(true, |wanted| {
                                            item.project
                                                .parent()
                                                .and_then(std::path::Path::file_name)
                                                .is_some_and(|p| p == wanted.as_str())
                                        })
                            } else {
                                matches!(item.source, Some(MediaSource::Video(_)))
                            }
                    })
                    .min_by_key(|(_, i)| {
                        app.items[**i]
                            .video
                            .as_ref()
                            .and_then(|p| fs::metadata(p).ok())
                            .map(|m| m.len())
                            .unwrap_or(u64::MAX)
                    })
                    .map(|(p, _)| p)
                else {
                    close("no eligible isolated media");
                    return;
                };
                if pos < app.start() || pos >= app.start() + app.page_size() {
                    app.index = pos;
                    app.load_page();
                    return;
                }
                let slot = pos - app.start();
                let a = Action::SelectCard(slot);
                // Use the same native hit rectangle and mouse dispatch as the ordinary test.
                if let Some(hit) = app.hits.iter().find(|hit| hit.action == a && hit.enabled) {
                    let r = hit.rect;
                    let xy = LPARAM(
                        (((r.top + r.bottom) / 2) << 16 | ((r.left + r.right) / 2)) as isize,
                    );
                    for (msg, buttons) in
                        [(WM_MOUSEMOVE, 0), (WM_LBUTTONDOWN, 1), (WM_LBUTTONUP, 0)]
                    {
                        let _ = PostMessageW(h, msg, WPARAM(buttons), xy);
                    }
                    app.bench.as_mut().unwrap().step += 1;
                    SetTimer(h, TIMER, 180, None);
                    return;
                }
                close("missing isolated media hit");
                return;
            }
            let Some(slot) = app
                .indices
                .iter()
                .skip(app.start())
                .take(app.page_size())
                .position(|&idx| {
                    let item = &app.items[idx];
                    !item.local() && matches!(item.source, Some(MediaSource::Video(_)))
                })
            else {
                close("no Steam video on first page");
                return;
            };
            Action::SelectCard(slot)
        }
        2 => {
            if !app.selected().is_some_and(|i| {
                !i.local()
                    && if scene {
                        matches!(i.source, Some(MediaSource::Scene { .. }))
                    } else {
                        matches!(i.source, Some(MediaSource::Video(_)))
                    }
            }) {
                close("selection changed");
                return;
            }
            Action::ApplyPrimary
        }
        3 => {
            if app.isolation_job.is_some() {
                return;
            }
            if app.player.is_none() {
                close("apply failed");
                return;
            }
            app.hide();
            if !app.background {
                close("tray failed");
                return;
            }
            app.bench.as_mut().unwrap().step = 4;
            SetTimer(h, TIMER, if scene { 10500 } else { 33500 }, None);
            return;
        }
        _ => {
            let Some(player) = app.player.as_ref() else {
                close("playback stopped");
                return;
            };
            let s = player.status();
            let isolation_ok = !app.settings.workshop_isolation
                || app.selected().is_some_and(|item| {
                    player.isolated
                        && item.isolation == Isolation::Verified
                        && item.source.as_ref() == Some(&player.source)
                        && crate::sandbox::verify(item, &app.settings).is_ok()
                });
            let mounted = desktop::locate_target(false).is_some_and(|target| {
                FindWindowExW(
                    target.host,
                    None,
                    w!("FeatherWall.Surface"),
                    w!("FeatherWall.Wallpaper"),
                )
                .is_ok_and(|win| {
                    let mut pid = 0;
                    GetWindowThreadProcessId(win, Some(&mut pid));
                    pid == std::process::id() && IsWindowVisible(win).as_bool()
                })
            });
            let ok = mounted
                && s.playing
                && isolation_ok
                && if scene {
                    player.frames() > 2
                } else {
                    s.position_sec > 2. || s.loops > 0
                };
            report(
                serde_json::json!({"mounted":mounted,"playing":s.playing,"engine":s.engine,
                "position":s.position_sec,"loops":s.loops,"frames":player.frames(),"scene":scene,"conflict":s.conflict.is_some(),
                "isolated":app.settings.workshop_isolation&&isolation_ok,"passed":ok})
                .to_string(),
            );
            app.stop();
            close("");
            return;
        }
    };
    let Some(hit) = app.hits.iter().find(|hit| hit.action == a && hit.enabled) else {
        close("missing action");
        return;
    };
    let r = hit.rect;
    let xy = LPARAM((((r.top + r.bottom) / 2) << 16 | ((r.left + r.right) / 2)) as isize);
    for (msg, buttons) in [(WM_MOUSEMOVE, 0), (WM_LBUTTONDOWN, 1), (WM_LBUTTONUP, 0)] {
        let _ = PostMessageW(h, msg, WPARAM(buttons), xy);
    }
    app.bench.as_mut().unwrap().step += 1;
    SetTimer(h, TIMER, 180, None);
}
