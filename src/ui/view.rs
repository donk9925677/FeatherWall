//! One display list per semantic surface. Bounds and pointer targets use the same DIPs.
use super::*;
const WHITE: u32 = 0xffffffff;
const NAV: [(usize, &str, &str, Icon); 7] = [
    (0, "全部壁纸", "全部", Icon::GridAll),
    (6, "我的收藏", "收藏", Icon::Heart),
    (1, "视频壁纸", "视频", Icon::Video),
    (2, "动态场景", "场景", Icon::Scene),
    (3, "网页壁纸", "网页", Icon::Web),
    (4, "静态照片", "照片", Icon::Photo),
    (5, "本地导入", "本地", Icon::Folder),
];
fn tint(c: u32, a: u8) -> u32 {
    c & 0xffffff | ((a as u32) << 24)
}
fn at(r: R, x: f32, y: f32, w: f32, h: f32) -> R {
    R(r.0 + x, r.1 + y, w, h)
}
fn local(r: R) -> R {
    R(0., 0., r.2, r.3)
}
const PREFS_ORIGIN_Y: f32 = 94.;
const PREFS_VAULT_Y: f32 = 1086.;
const PREFS_VAULT_H: f32 = 78.;
const PREFS_SOURCES_TITLE_Y: f32 = 1176.;
const PREFS_SOURCES_TITLE_H: f32 = 42.;
const PREFS_SOURCE_ROW_Y: f32 = 1230.;
const PREFS_SOURCE_ROW_STEP: f32 = 53.;
const PREFS_SOURCE_ROW_H: f32 = 48.;
const PREFS_BOTTOM_PAD: f32 = 28.;

fn prefs_content_height(source_count: usize) -> f32 {
    if source_count == 0 {
        PREFS_SOURCES_TITLE_Y + PREFS_SOURCES_TITLE_H
    } else {
        PREFS_SOURCE_ROW_Y
            + (source_count - 1) as f32 * PREFS_SOURCE_ROW_STEP
            + PREFS_SOURCE_ROW_H
    }
}

fn prefs_scroll_metrics(source_count: usize, viewport_h_dip: f32) -> (f32, i32) {
    let total = PREFS_ORIGIN_Y + prefs_content_height(source_count) + PREFS_BOTTOM_PAD;
    let max_scroll = (total - viewport_h_dip).max(0.).ceil() as i32;
    (total, max_scroll)
}

fn prefs_scrollbar_rect(w: f32, h: f32, total: f32, scroll: i32, max_scroll: i32) -> Option<R> {
    if max_scroll <= 0 {
        return None;
    }
    let header_h = PREFS_TOP as f32;
    let track_h = (h - header_h).max(1.);
    let scrollable_h = (total - header_h).max(track_h);
    let thumb_h = (track_h * track_h / scrollable_h).clamp(28., track_h);
    let ratio = (scroll as f32 / max_scroll as f32).clamp(0., 1.);
    let thumb_y = header_h + (track_h - thumb_h) * ratio;
    Some(R(w - 10., thumb_y, 5., thumb_h))
}

impl App {
    fn device_rect(&self, r: R) -> RECT {
        let s = self.dpi as f32 / 96.;
        RECT {
            left: (r.0 * s).round() as i32,
            top: (r.1 * s).round() as i32,
            right: ((r.0 + r.2) * s).round() as i32,
            bottom: ((r.1 + r.3) * s).round() as i32,
        }
    }
    fn target(&mut self, r: R, a: Action, enabled: bool) {
        let mut bounds = self.device_rect(r);
        if self.prefs && !matches!(a, Action::ClosePrefs) {
            // Keep unclipped targets while a partly visible row is moving.
            self.scroll_hits.push(Hit {
                rect: bounds,
                action: a,
                enabled,
                layer: 0,
            });
            bounds.top = bounds.top.max(self.px(PREFS_TOP));
        }
        bounds.bottom = bounds.bottom.min(self.height);
        self.push_hit(bounds, a, enabled, 0);
    }
    fn hot(&self, a: Action) -> bool {
        self.hover == Some(a) || self.focused == Some(a)
    }
    fn button(
        &mut self,
        l: &mut Layer,
        r: R,
        a: Action,
        icon: Option<Icon>,
        label: &str,
        primary: bool,
        enabled: bool,
    ) {
        let p = self.pal();
        self.target(at(l.bounds, r.0, r.1, r.2, r.3), a, enabled);
        let (fg, bg) = if !enabled {
            (p.muted, p.panel_alt)
        } else if primary
            && a == Action::ApplyPrimary
            && self.settings.layout_mode() == LayoutMode::Gallery
        {
            (p.cta_text, if self.hot(a) { p.cta_hover } else { p.cta_bg })
        } else if primary {
            (
                p.accent_text,
                if self.hot(a) {
                    p.accent_hover
                } else {
                    p.accent
                },
            )
        } else if matches!(a, Action::RemoveSource(_)) && self.hot(a) {
            (p.danger, p.panel_hover)
        } else if self.pressed == Some(a) {
            (p.ink, p.panel_pressed)
        } else if self.hot(a) {
            (p.ink, p.panel_hover)
        } else if label.is_empty() {
            (p.ink, 0)
        } else {
            (p.ink, p.panel_alt)
        };
        let rad = self.rad(10);
        if bg != 0 {
            l.fill(r, rad, bg);
        }
        if self.focused == Some(a) {
            l.line(r.inset(1.), rad, p.ink, 1.5);
        }
        if let Some(ic) = icon {
            let mut q = r;
            if !label.is_empty() {
                q.2 = 32.;
            }
            l.icon(
                q,
                ic,
                if ic == Icon::HeartFilled {
                    0xfff24b74
                } else {
                    fg
                },
                17,
            );
        }
        if !label.is_empty() {
            let mut q = r;
            if icon.is_some() {
                q.0 += 24.;
                q.2 -= 30.;
            }
            l.text(q, label, fg, if primary { 14 } else { 13 }, 3);
        }
    }
    fn slider(&mut self, l: &mut Layer, r: R) {
        let p = self.pal();
        let m = self.settings.level() == 0;
        self.button(
            l,
            R(r.0, r.1, 32., r.3),
            Action::ToggleMute,
            Some(if m { Icon::VolumeMute } else { Icon::Volume }),
            "",
            false,
            true,
        );
        let track = R(r.0 + 36., r.1, r.2 - 76., r.3);
        self.vol_track = self.device_rect(at(l.bounds, track.0, track.1, track.2, track.3));
        let x = track.0 + 6.;
        let y = track.1 + track.3 / 2.;
        let w = track.2 - 12.;
        let value = w * self.settings.level() as f32 / 100.;
        l.fill(R(x, y - 2., w, 4.), 2., p.border_hover);
        l.fill(R(x, y - 2., value, 4.), 2., p.accent);
        let k = if self.dragging_vol || self.hover_vol {
            8.
        } else {
            6.
        };
        l.fill(R(x + value - k, y - k, k * 2., k * 2.), k, p.ink);
        l.text(
            R(r.0 + r.2 - 38., r.1, 40., r.3),
            format!("{}%", self.settings.level()),
            p.muted,
            11,
            2,
        );
    }
    unsafe fn search_box(&mut self, r: Option<R>) {
        let next = r.map(|r| self.device_rect(r));
        if next == self.last_search {
            return;
        }
        self.last_search = next;
        if let Some(b) = next {
            let _ = SetWindowPos(
                self.search,
                None,
                b.left,
                b.top,
                b.right - b.left,
                b.bottom - b.top,
                SWP_NOZORDER | SWP_SHOWWINDOW | SWP_NOACTIVATE,
            );
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(self.search);
        } else {
            let _ = ShowWindow(self.search, SW_HIDE);
        }
    }
    fn navigation(&mut self, out: &mut Vec<Layer>, w: f32, h: f32, gallery: bool) {
        let p = self.pal();
        let (x, y, cell, bh) = if gallery {
            ((w - 448.) / 2., 19., 64., 34.)
        } else {
            (14., 105., 154., 42.)
        };
        let mut base = Layer::new(
            2,
            if gallery {
                R(x - 5., y - 4., 458., 42.)
            } else {
                R(0., 0., 182., h)
            },
        );
        if gallery {
            base.fill(local(base.bounds), 21., p.panel_alt);
        } else {
            base.fill(local(base.bounds), 0., tint(p.sidebar, 199));
            base.line(R(181., 0., 1., h), 0., p.border_subtle, 1.);
            base.text(R(24., 68., 125., 20.), "壁纸库", p.muted, 12, 1);
            base.fill(R(14., h - 126., 154., 57.), 14., p.panel);
            base.fill(
                R(26., h - 112., 7., 7.),
                4.,
                if self.player.is_some() {
                    p.ok
                } else {
                    p.accent
                },
            );
            base.text(
                R(41., h - 119., 116., 21.),
                if self.player.is_some() {
                    "正在运行"
                } else {
                    "壁纸引擎"
                },
                p.ink,
                12,
                1,
            );
            let stat = self
                .player
                .as_ref()
                .and_then(|a| unsafe { a.status().cpu_pct })
                .map(|v| format!("CPU   {v:.3}%"))
                .unwrap_or_else(|| format!("{}   项资源", self.items.len()));
            base.text(R(26., h - 98., 136., 21.), stat, p.muted, 12, 0);
            self.button(
                &mut base,
                R(14., h - 55., 154., 38.),
                Action::OpenPrefs,
                Some(Icon::Settings),
                "偏好设置",
                false,
                true,
            );
        }
        out.push(base);
        let mut text = Layer::new(
            4,
            if gallery {
                R(x, y, 448., bh)
            } else {
                R(x, y, cell, 320.)
            },
        );
        for (n, (tab, long, short, icon)) in NAV.iter().copied().enumerate() {
            let (dx, dy) = if gallery {
                (cell * n as f32, 0.)
            } else {
                (0., 46. * n as f32)
            };
            let r = R(dx, dy, cell, bh);
            let absolute = R(x + dx, y + dy, cell, bh);
            let action = Action::NavTab(tab);
            self.target(absolute, action, true);
            let selected = self.tab == tab;
            if selected {
                let mut rail = Layer::new(3, absolute);
                rail.entry = Entry::Switch;
                rail.fill(
                    local(absolute),
                    if gallery { 17. } else { 11. },
                    if gallery { p.panel } else { p.nav_active },
                );
                if !gallery {
                    rail.fill(R(1., 12., 3., 18.), 2., p.accent);
                }
                out.push(rail);
            } else if self.hot(action) {
                text.fill(r, 15., p.panel_hover);
            }
            let fg = if selected || self.hot(action) {
                p.ink
            } else {
                p.muted
            };
            if gallery {
                text.text(r, short, fg, 13, if selected { 3 } else { 2 });
            } else {
                text.icon(
                    R(8., dy, 34., bh),
                    icon,
                    if selected { p.accent } else { fg },
                    16,
                );
                text.text(R(46., dy, 100., bh), long, fg, 14, u8::from(selected));
            }
        }
        out.push(text);
    }
    fn cards(&mut self, out: &mut Vec<Layer>, grid: R) {
        let p = self.pal();
        let (cols, rows) = self.grid_dims();
        let (gw, gh) = (grid.2 / cols as f32, grid.3 / rows as f32);
        let (cw, ch) = (gw - 16., gh - 16.);
        let rad = self.rad(14);
        if self.indices.is_empty() && !self.scanning {
            let mut empty = Layer::new(90, grid);
            empty.icon(
                R(0., gh - 42., grid.2, 42.),
                Icon::Search,
                p.muted,
                28,
            );
            empty.text(R(0., gh, grid.2, 36.), "没有匹配的壁纸", p.ink, 18, 3);
            empty.text(
                R(0., gh + 36., grid.2, 28.),
                "换个关键词，或将文件拖到窗口中",
                p.muted,
                13,
                2,
            );
            out.push(empty);
            return;
        }
        let start = self.start();
        for slot in 0..self.page_size() {
            let (col, row) = (slot as i32 % cols, slot as i32 / cols);
            let bounds = R(grid.0 + gw * col as f32, grid.1 + gh * row as f32, gw, gh);
            let card = R(8., 7., cw, ch);
            let id = 100 + slot as u32;
            let mut l = Layer::new(id, bounds);
            let Some(&idx) = self.indices.get(start + slot) else {
                if self.scanning {
                    l.fill(card, rad, p.panel);
                    l.fill(R(9., 8., cw - 2., ch - 42.), rad, p.panel_alt);
                    l.fill(R(21., ch - 19., cw * 0.56, 9.), 4., p.border);
                    out.push(l);
                }
                continue;
            };
            let a = Action::SelectCard(slot);
            let active = start + slot == self.index;
            let hot = self.hot(a);
            let pos = at(bounds, 8., 7., cw, ch);
            self.target(pos, a, true);
            if active {
                self.hero = pos;
            }
            let item = &self.items[idx];
            let thumb = (!matches!(item.isolation, Isolation::Pending | Isolation::Blocked(_)))
                .then(|| self.thumb_cache.get(&item.project))
                .flatten();
            if self.pressed == Some(a) {
                l.scale = 0.97;
            } else if hot {
                l.scale = 1.035;
                l.bounds.1 -= 4.;
            }
            l.entry = if self.jump != 0. {
                Entry::Page(self.jump)
            } else {
                Entry::Fade
            };
            l.shadow(card, rad, if hot { 12 } else { 5 });
            l.fill(card, rad, p.panel);
            let image = R(9., 8., cw - 2., ch - 37.);
            if let Some(pic) = thumb {
                l.image(image, pic, rad - 1., false);
                l.line(image.inset(0.5), rad, p.img_outline, 0.8);
            } else {
                l.fill(image, rad, p.panel_alt);
                let missing = self.failed.contains_key(&item.project)
                    || (item.image.is_none() && item.video.is_none());
                if item.isolation == Isolation::Pending {
                    l.text(image, "待隔离检查", p.muted, 12, 2);
                } else if matches!(item.isolation, Isolation::Blocked(_)) {
                    l.text(image, "安全限制", p.muted, 12, 2);
                } else if missing {
                    let fallback_icon = match &item.source {
                        Some(MediaSource::Video(_)) => Icon::Video,
                        Some(MediaSource::Scene { .. }) => Icon::Scene,
                        Some(MediaSource::Web { .. }) => Icon::Web,
                        _ => Icon::Photo,
                    };
                    if image.3 >= 72. {
                        l.icon(
                            R(image.0, image.1 + image.3 * 0.5 - 26., image.2, 26.),
                            fallback_icon,
                            p.muted,
                            22,
                        );
                        l.text(
                            R(image.0, image.1 + image.3 * 0.5 + 4., image.2, 22.),
                            "暂无预览",
                            p.muted,
                            12,
                            2,
                        );
                    } else {
                        l.text(image, "暂无预览", p.muted, 12, 2);
                    }
                }
            }
            let tag = R(18., 16., 52., 21.);
            l.fill(tag, 7., 0xee141821);
            l.fill(R(24., 24., 5., 5.), 2.5, theme::badge_color(item.kind));
            l.text(R(30., 16., 36., 21.), item.kind, 0xffffffff, 11, 3);
            if self.favorites.contains(&item.project) {
                l.fill(R(cw - 28., 15., 26., 26.), 13., 0xa7111111);
                l.icon(
                    R(cw - 28., 15., 26., 26.),
                    Icon::HeartFilled,
                    0xffff6689,
                    14,
                );
            }
            let ty = ch - 29.;
            l.text(R(20., ty, cw - 42., 35.), &item.name, p.ink, 13, 1);
            if active {
                l.fill(R(cw - 11., ty + 14., 8., 8.), 4., p.accent);
            }
            if active {
                l.line(card.inset(-2.), rad + 2., p.accent_soft, 4.);
            }
            if active || hot {
                l.line(
                    card.inset(-1.),
                    rad + 1.,
                    if active { p.accent } else { p.border_hover },
                    if active { 2.5 } else { 1.2 },
                );
            }
            out.push(l);
        }
    }
    fn fav(&mut self, out: &mut Vec<Layer>, r: R, side: bool) {
        let mut l = Layer::new(if side { 207 } else { 175 }, r);
        let on = self
            .selected()
            .is_some_and(|i| self.favorites.contains(&i.project));
        l.entry = if side { Entry::Side } else { Entry::Dock };
        if self.heart {
            l.entry = Entry::Pop;
            l.bounce = 1.28;
        }
        self.button(
            &mut l,
            local(r),
            Action::ToggleFav,
            Some(if on { Icon::HeartFilled } else { Icon::Heart }),
            "",
            false,
            self.selected().is_some(),
        );
        out.push(l);
    }
    fn detail(&mut self, out: &mut Vec<Layer>, b: R, drawer: bool) {
        let p = self.pal();
        let (w, h) = (b.2, b.3);
        let mut l = Layer::new(201, b);
        l.entry = if drawer { Entry::Side } else { Entry::Up };
        l.shadow(local(b).inset(7.), 20., 10);
        l.fill(local(b).inset(7.), 20., tint(p.panel, 249));
        l.line(local(b).inset(7.5), 20., p.border_subtle, 1.);
        l.text(R(24., 15., w - 104., 36.), "壁纸详情", p.ink, 16, 1);
        if drawer {
            self.button(
                &mut l,
                R(w - 57., 16., 32., 32.),
                Action::ToggleDrawer,
                Some(Icon::Close),
                "",
                false,
                true,
            );
        }
        let picbox = R(22., 62., w - 44., (h - 407.).clamp(90., 265.));
        self.preview_rect = self.device_rect(at(b, picbox.0, picbox.1, picbox.2, picbox.3));
        l.fill(picbox, 12., p.preview_bg);
        if let Some(pic) = self
            .selected()
            .filter(|i| !matches!(i.isolation, Isolation::Pending | Isolation::Blocked(_)))
            .and_then(|it| self.thumb_cache.get(&it.project))
        {
            l.image(picbox, pic, 12., true);
        }
        let mut preview = Layer::new(202, b);
        preview.entry = l.entry;
        if self
            .selected()
            .is_some_and(|i| !matches!(i.isolation, Isolation::Pending | Isolation::Blocked(_)))
        {
            if let Some(pic) = &self.picture {
                preview.fill(picbox, 12., p.preview_bg);
                preview.image(picbox, pic, 12., true);
            }
        }
        preview.fill(
            R(w - 62., picbox.1 + picbox.3 - 36., 30., 28.),
            8.,
            0x9e111318,
        );
        preview.icon(
            R(w - 62., picbox.1 + picbox.3 - 36., 30., 28.),
            Icon::Expand,
            WHITE,
            15,
        );
        let y = picbox.1 + picbox.3 + 11.;
        let title = self.selected().map_or("请选择壁纸", |i| &i.name);
        l.text(R(24., y, w - 95., 28.), title, p.ink, 16, 1);
        let desc = self
            .selected()
            .map_or(String::new(), |i| match &i.isolation {
                Isolation::Blocked(reason) => reason.clone(),
                _ => format!("{}    {}", i.engine_badge(), self.preview_meta),
            });
        l.text(R(24., y + 28., w - 50., 22.), desc, p.muted, 12, 0);
        self.button(
            &mut l,
            R(w - 58., y, 34., 30.),
            Action::OpenItemDir,
            Some(Icon::Folder),
            "",
            false,
            self.selected().is_some(),
        );
        l.text(
            R(24., y + 58., w - 48., 24.),
            format!("画面填充    ·    {}", self.settings.fit().full_label()),
            p.muted,
            12,
            1,
        );
        let sw = (w - 48.) / 3.;
        for n in 0..3u8 {
            let r = R(24. + n as f32 * sw, y + 88., sw - 4., 32.);
            self.button(
                &mut l,
                r,
                Action::SetFit(n),
                None,
                FitMode::from_u8(n).label(),
                self.settings.fit_mode == n,
                true,
            );
        }
        let fx = ToggleId::SceneFx;
        self.button(
            &mut l,
            R(24., y + 130., w - 48., 32.),
            Action::Toggle(fx),
            Some(Icon::Sparkles),
            if self.settings.scene_effects {
                "场景微动    开"
            } else {
                "场景微动    关"
            },
            false,
            true,
        );
        let pause = self.player.as_ref().is_some_and(|p| p.paused);
        self.slider(&mut l, R(22., h - 158., w - 44., 34.));
        for (n, (a, icon)) in [
            (
                Action::TogglePause,
                if pause { Icon::Play } else { Icon::Pause },
            ),
            (Action::StopPlay, Icon::Stop),
            (Action::HideToTray, Icon::Tray),
        ]
        .into_iter()
        .enumerate()
        {
            self.button(
                &mut l,
                R(24. + n as f32 * 42., h - 118., 36., 32.),
                a,
                Some(icon),
                "",
                false,
                n == 2 || self.player.is_some() || self.sleeping.is_some(),
            );
        }
        self.button(
            &mut l,
            R(w - 125., h - 118., 101., 32.),
            Action::ApplyStill,
            None,
            "设为静态",
            false,
            self.can_still(),
        );
        self.button(
            &mut l,
            R(24., h - 73., w - 48., 46.),
            Action::ApplyPrimary,
            None,
            self.primary_cta_label(drawer),
            true,
            self.primary_enabled(),
        );
        out.push(l);
        out.push(preview);
        self.fav(
            out,
            at(b, w - if drawer { 97. } else { 60. }, 16., 32., 32.),
            drawer,
        );
    }
    fn current_image(&self) -> Option<&Image> {
        if self
            .selected()
            .is_some_and(|i| matches!(i.isolation, Isolation::Pending | Isolation::Blocked(_)))
        {
            return None;
        }
        self.picture.as_ref().or_else(|| {
            self.selected()
                .and_then(|i| self.thumb_cache.get(&i.project))
        })
    }
    fn dock(&mut self, out: &mut Vec<Layer>, w: f32, h: f32) {
        let p = self.pal();
        let dw = (w - 76.).min(956.);
        let b = R((w - dw) / 2., h - 115., dw, 96.);
        let mut l = Layer::new(174, b);
        l.entry = Entry::Dock;
        l.shadow(local(b).inset(8.), 26., 16);
        l.fill(local(b).inset(8.), 26., tint(p.dock_bg, 235));
        l.line(local(b).inset(8.5), 26., p.border, 1.);
        let img = R(24., 22., 76., 52.);
        l.fill(img, 10., p.panel_alt);
        if let Some(pic) = self.current_image() {
            l.image(img, pic, 10., false);
        }
        self.preview_rect = self.device_rect(at(b, 24., 22., 76., 52.));
        let end = dw - 566.;
        l.text(
            R(114., 22., end - 120., 26.),
            self.selected().map_or("未选择壁纸", |i| &i.name),
            p.ink,
            15,
            1,
        );
        l.text(
            R(114., 48., end - 120., 25.),
            self.selected().map_or(String::new(), |i| {
                format!(
                    "{}   ·   {}",
                    i.kind,
                    if self.preview_meta.is_empty() {
                        i.engine_badge()
                    } else {
                        &self.preview_meta
                    }
                )
            }),
            p.muted,
            12,
            0,
        );
        self.target(
            at(b, 112., 22., end - 120., 52.),
            Action::ToggleLarge,
            self.selected().is_some(),
        );
        let pause = self.player.as_ref().is_some_and(|p| p.paused);
        self.button(
            &mut l,
            R(end + 42., 28., 40., 40.),
            Action::TogglePause,
            Some(if pause { Icon::Play } else { Icon::Pause }),
            "",
            false,
            self.player.is_some(),
        );
        self.button(
            &mut l,
            R(end + 84., 28., 38., 40.),
            Action::StopPlay,
            Some(Icon::Stop),
            "",
            false,
            self.player.is_some() || self.sleeping.is_some(),
        );
        self.slider(&mut l, R(end + 131., 29., 173., 38.));
        self.button(
            &mut l,
            R(dw - 250., 26., 92., 44.),
            Action::ToggleDrawer,
            Some(Icon::PanelRight),
            "详情",
            false,
            true,
        );
        self.button(
            &mut l,
            R(dw - 148., 26., 124., 44.),
            Action::ApplyPrimary,
            None,
            self.primary_cta_label(false),
            true,
            self.primary_enabled(),
        );
        out.push(l);
        self.fav(out, at(b, end, 28., 38., 40.), false);
    }

    fn preferences(&mut self, out: &mut Vec<Layer>, w: f32, h: f32) {
        let p = self.pal();
        let width = (w - 100.).min(900.);
        let x = (w - width) / 2.;
        let (full, max_scroll) = prefs_scroll_metrics(self.settings.sources.len(), h);
        self.prefs_max_scroll = max_scroll;
        self.prefs_scroll = self.prefs_scroll.clamp(0, self.prefs_max_scroll);
        let y = PREFS_ORIGIN_Y - self.prefs_scroll as f32;
        let mut page = Layer::new(PREFS_PAGE, R(x, y, width, 1072.));
        page.entry = Entry::Up;
        page.bounce = self.edge;
        let rows = [
            (
                "界面布局",
                vec!["工作台", "极简画廊"],
                self.settings.layout_mode,
                0,
            ),
            ("主题", theme::THEME_NAMES.to_vec(), self.settings.theme, 1),
            (
                "强调色",
                theme::ACCENT_NAMES.to_vec(),
                self.settings.accent,
                2,
            ),
            (
                "卡片圆角",
                theme::CORNER_NAMES.to_vec(),
                self.settings.corner_style,
                3,
            ),
            (
                "网格密度",
                vec!["舒展", "紧凑"],
                self.settings.grid_dense as u8,
                4,
            ),
            (
                "画面填充",
                vec!["铺满裁切", "完整适应", "拉伸填满"],
                self.settings.fit_mode,
                5,
            ),
            (
                "壁纸帧率上限",
                vec!["15", "24", "30", "60"],
                theme::FPS_OPTIONS
                    .iter()
                    .position(|v| *v == self.settings.fps_cap)
                    .unwrap_or(2) as u8,
                6,
            ),
        ];
        page.fill(R(0., 0., width, 370.), 18., p.panel);
        page.fill(R(0., 391., width, 8. * 59. + 10.), 18., p.panel);
        page.fill(R(0., 885., width, 187.), 18., p.panel);
        out.push(page);
        let children = out.len();
        let mut labels = Layer::new(501, R(x, y, width, 1100.));
        for (title, names, active, row) in rows {
            let sy = row as f32 * 51. + 15.;
            labels.text(R(24., sy, 170., 34.), title, p.ink, 14, 1);
            let gap = (width - 218.) / names.len() as f32;
            for (n, name) in names.iter().enumerate() {
                let i = n as u8;
                let action = match row {
                    0 => Action::SetLayout(i),
                    1 => Action::SetTheme(i),
                    2 => Action::SetAccent(i),
                    3 => Action::SetCorner(i),
                    4 => Action::SetDense(i != 0),
                    5 => Action::SetFit(i),
                    _ => Action::SetFps([15, 24, 30, 60][n]),
                };
                let r = R(194. + gap * n as f32, sy, gap - 4., 34.);
                let b = at(labels.bounds, r.0, r.1, r.2, r.3);
                self.target(b, action, true);
                if active == i {
                    let mut pill = Layer::new(520 + row, b);
                    pill.entry = Entry::Switch;
                    pill.fill(
                        local(b),
                        10.,
                        if row == 2 { p.accent } else { p.nav_active },
                    );
                    out.push(pill);
                } else if self.hot(action) {
                    labels.fill(r, 10., p.panel_hover);
                }
                if row == 1 {
                    let (_, _, swatch, edge, _, _) = theme::theme_preview_colors(i);
                    labels.fill(R(r.0 + 8., sy + 10., 15., 14.), 4., swatch);
                    labels.line(R(r.0 + 8., sy + 10., 15., 14.), 4., edge, 1.);
                }
                if row == 2 && active != i {
                    labels.fill(
                        R(r.0 + 8., sy + 12., 10., 10.),
                        5.,
                        theme::accent_dot_color(i),
                    );
                }
                labels.text(
                    r,
                    *name,
                    if row == 2 && active == i {
                        p.accent_text
                    } else {
                        p.ink
                    },
                    13,
                    if active == i { 3 } else { 2 },
                );
            }
        }
        let desc = if !self.sys_anim && self.settings.follow_motion {
            "Windows 已关闭动画，点击右侧按钮可使用应用设置"
        } else {
            "合成器处理动效，静止后停止动画"
        };
        let toggles = [(ToggleId::SmoothMotion, "流畅动效", desc, Icon::Sparkles)];
        let mut knobs = vec![];
        for (n, &(id, label, sub, icon)) in toggles
            .iter()
            .chain(PERF_TOGGLES)
            .chain(SOURCE_TOGGLES)
            .enumerate()
        {
            let sy = if n < 8 {
                396. + 59. * n as f32
            } else {
                890. + 59. * (n - 8) as f32
            };
            let a = Action::Toggle(id);
            let on = self.toggle_state(id);
            if n == 0 {
                self.target(R(x + width - 86., y + sy, 80., 57.), a, true);
                self.button(
                    &mut labels,
                    R(width - 202., sy + 11., 110., 34.),
                    Action::FollowMotion,
                    None,
                    if self.settings.follow_motion {
                        "跟随系统"
                    } else {
                        "应用设置"
                    },
                    false,
                    true,
                );
            } else {
                self.target(R(x + 8., y + sy, width - 16., 57.), a, true);
            }
            if self.hot(a) {
                labels.fill(R(7., sy, width - 14., 56.), 12., p.panel_hover);
            }
            labels.icon(R(14., sy, 38., 55.), icon, p.muted, 18);
            labels.text(R(60., sy + 5., width - 170., 25.), label, p.ink, 14, 1);
            labels.text(R(60., sy + 29., width - 170., 21.), sub, p.muted, 12, 0);
            let track = R(width - 74., sy + 16., 44., 25.);
            labels.fill(track, 12.5, p.muted);
            let mut active_track = Layer::new(
                530 + n as u32,
                at(labels.bounds, track.0, track.1, track.2, track.3),
            );
            active_track.entry = Entry::Switch;
            active_track.opacity = if on { 1. } else { 0. };
            active_track.fill(local(active_track.bounds), 12.5, p.accent);
            knobs.push(active_track);
            let mut knob = Layer::new(
                550 + n as u32,
                R(
                    x + track.0 + if on { 21.5 } else { 2.5 },
                    y + sy + 18.5,
                    20.,
                    20.,
                ),
            );
            knob.entry = Entry::Switch;
            if self.pressed == Some(a) {
                knob.scale = 1.12;
            }
            knob.fill(
                local(knob.bounds),
                10.,
                if on { p.accent_text } else { p.bg },
            );
            knobs.push(knob);
        }
        out.push(labels);
        out.extend(knobs);
        let mut vault = Layer::new(572, R(x, y + PREFS_VAULT_Y, width, PREFS_VAULT_H));
        vault.fill(local(vault.bounds), 14., p.panel);
        vault.text(
            R(16., 6., width - 236., 25.),
            "工坊隔离目录 · 自动检查新订阅",
            p.ink,
            14,
            1,
        );
        let location = crate::sandbox::directory(&self.settings)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "无法定位目录".into());
        vault.text(R(16., 35., width - 244., 33.), location, p.muted, 12, 0);
        self.button(
            &mut vault,
            R(width - 212., 21., 96., 36.),
            Action::ChooseIsolationFolder,
            None,
            "更改目录",
            false,
            true,
        );
        self.button(
            &mut vault,
            R(width - 108., 21., 92., 36.),
            Action::OpenIsolationFolder,
            Some(Icon::Folder),
            "打开",
            false,
            true,
        );
        out.push(vault);
        let mut title = Layer::new(
            570,
            R(x, y + PREFS_SOURCES_TITLE_Y, width, PREFS_SOURCES_TITLE_H),
        );
        title.text(R(0., 0., 205., 42.), "自定义来源", p.ink, 15, 1);
        self.button(
            &mut title,
            R(width - 132., 2., 132., 38.),
            Action::ImportFolder,
            Some(Icon::Plus),
            "添加文件夹",
            false,
            true,
        );
        out.push(title);
        for n in 0..self.settings.sources.len() {
            let top = y + PREFS_SOURCE_ROW_Y + n as f32 * PREFS_SOURCE_ROW_STEP;
            if top < -300. || top > h + 384. {
                continue;
            }
            let mut row = Layer::new(1000 + n as u32, R(x, top, width, PREFS_SOURCE_ROW_H));
            row.fill(local(row.bounds), 10., p.panel);
            row.text(
                R(16., 0., width - 90., 48.),
                self.settings.sources[n].to_string_lossy(),
                p.ink,
                13,
                0,
            );
            self.button(
                &mut row,
                R(width - 50., 5., 36., 38.),
                Action::RemoveSource(n),
                Some(Icon::Trash),
                "",
                false,
                true,
            );
            out.push(row);
        }
        // All scrolling content inherits one compositor Y curve, including
        // overscroll. Switches animate only within their own row.
        for child in &mut out[children..] {
            child.parent = Some(PREFS_PAGE);
            child.bounds.0 -= x;
            child.bounds.1 -= y;
        }
        let mut header = Layer::new(590, R(0., 0., w, 83.));
        header.fill(local(header.bounds), 0., p.bg);
        header.fill(R(0., 82., w, 1.), 0., p.border_subtle);
        self.button(
            &mut header,
            R(x, 20., 42., 42.),
            Action::ClosePrefs,
            Some(Icon::Back),
            "",
            false,
            true,
        );
        header.text(R(x + 54., 16., 250., 48.), "偏好设置", p.ink, 22, 1);
        header.text(
            R(x + width - 260., 20., 260., 42.),
            "自动保存    /    滚动查看更多设置",
            p.muted,
            13,
            2,
        );
        out.push(header);
        if let Some(track) = prefs_scrollbar_rect(w, h, full, self.prefs_scroll, max_scroll) {
            let mut scroll = Layer::new(591, track);
            scroll.fill(local(scroll.bounds), 3., p.border_hover);
            out.push(scroll);
        }
    }
    pub(super) unsafe fn view(&mut self) -> Vec<Layer> {
        let p = self.pal();
        let s = self.dpi as f32 / 96.;
        let (w, h) = (self.width as f32 / s, self.height as f32 / s);
        self.hits.clear();
        self.scroll_hits.clear();
        self.vol_track = RECT::default();
        self.preview_rect = RECT::default();
        let mut out = Vec::with_capacity(32);
        let mut bg = Layer::new(1, R(0., 0., w, h));
        bg.fill(local(bg.bounds), 0., tint(p.bg, 222));
        out.push(bg);
        if self.prefs {
            self.search_box(None);
            self.preferences(&mut out, w, h);
            return out;
        }
        let gallery = self.settings.layout_mode() == LayoutMode::Gallery;
        let side = gallery && self.settings.gallery_drawer;
        self.navigation(&mut out, w, h, gallery);
        let mut header = Layer::new(5, R(0., 0., w, 76.));
        header.icon(R(18., 17., 38., 38.), Icon::Layers, p.accent, 25);
        header.text(R(60., 14., 102., 44.), "轻幕", p.ink, 21, 1);
        let mut right = w - 21.;
        for (a, icon) in [
            (Action::OpenPrefs, Icon::Settings),
            (Action::HideToTray, Icon::Tray),
            (Action::ImportFolder, Icon::Folder),
            (Action::ImportFiles, Icon::Import),
            (Action::RefreshLib, Icon::Refresh),
        ] {
            if !gallery && a == Action::OpenPrefs {
                continue;
            }
            right -= 40.;
            self.button(
                &mut header,
                R(right, 17., 36., 38.),
                a,
                Some(icon),
                "",
                false,
                true,
            );
        }
        let left = if gallery { 24. } else { 207. };
        let end = if !gallery || side { w - 355. } else { w - 24. };
        let top = if gallery { 76. } else { 20. };
        let mut meta = Layer::new(
            7,
            R(left, top, end - left, if gallery { 46. } else { 100. }),
        );
        let mw = end - left;
        let search = R(
            0.,
            if gallery { 4. } else { 0. },
            if gallery {
                (mw * 0.4).min(272.)
            } else {
                (mw - 8.).min(302.)
            },
            36.,
        );
        meta.fill(search, 12., p.input_bg);
        meta.line(
            search.inset(0.6),
            12.,
            if self.search_focused {
                p.accent
            } else {
                p.border_hover
            },
            1.,
        );
        meta.icon(R(4., search.1, 32., 36.), Icon::Search, p.muted, 15);
        let editing = self.search_focused && !self.large;
        self.target(R(left, top + search.1, search.2, 36.), Action::Search, true);
        if !editing {
            let q = caption(self.search);
            let empty = q.is_empty();
            meta.text(
                R(36., search.1, search.2 - 48., 36.),
                if empty { "搜索壁纸或 ID" } else { &q },
                if empty { p.muted } else { p.ink },
                13,
                0,
            );
        }
        self.search_box(editing.then_some(R(left + 36., top + search.1 + 6., search.2 - 48., 24.)));
        let my = if gallery { 4. } else { 57. };
        let pages = self.indices.len().div_ceil(self.page_size()).max(1);
        let counter = format!("{} 项", self.indices.len());
        if !gallery {
            meta.text(
                R(0., my, 112., 38.),
                NAV.iter()
                    .find(|n| n.0 == self.tab)
                    .map_or("全部壁纸", |n| n.1),
                p.ink,
                20,
                1,
            );
            meta.text(R(105., my, 90., 38.), &counter, p.muted, 13, 0);
        } else {
            meta.text(R(search.2 + 16., my, 110., 36.), &counter, p.muted, 13, 0);
        }
        self.button(
            &mut meta,
            R(mw - 156., my, 36., 36.),
            Action::PrevPage,
            Some(Icon::ChevronLeft),
            "",
            false,
            self.start() > 0,
        );
        meta.text(
            R(mw - 120., my, 84., 36.),
            format!("{}  /  {}", self.start() / self.page_size() + 1, pages),
            p.muted,
            13,
            2,
        );
        self.button(
            &mut meta,
            R(mw - 36., my, 36., 36.),
            Action::NextPage,
            Some(Icon::ChevronRight),
            "",
            false,
            self.start() + self.page_size() < self.indices.len(),
        );
        out.push(header);
        out.push(meta);
        let bottom = if gallery && !side { h - 120. } else { h - 47. };
        self.cards(
            &mut out,
            R(left - 7., 125., end - left + 15., bottom - 125.),
        );
        if gallery && !side {
            self.dock(&mut out, w, h);
        } else {
            self.detail(&mut out, R(w - 343., 67., 330., h - 107.), side);
        }
        let mut status = Layer::new(180, R(left, h - 37., w - left - 24., 32.));
        status.fill(
            R(1., 12., 7., 7.),
            3.5,
            if self.note_level == 0 { p.ok } else { p.warn },
        );
        status.text(
            R(17., 0., w - left - 41., 31.),
            &self.note,
            if self.note_level == 0 { p.muted } else { p.ink },
            12,
            0,
        );
        out.push(status);
        if self.large {
            self.hits.clear();
            self.vol_track = RECT::default();
            let mut dim = Layer::new(601, R(0., 0., w, h));
            dim.fill(local(dim.bounds), 0., 0xea080a10);
            dim.entry = Entry::Fade;
            out.push(dim);
            let b = R(40., 67., w - 80., h - 107.);
            let mut hero = Layer::new(602, b);
            hero.entry = Entry::Zoom(if self.hero.2 > 0. {
                self.hero
            } else {
                b.inset(90.)
            });
            if let Some(pic) = self.current_image() {
                hero.image(local(b), pic, 12., true);
            } else if let Some(item) = self.selected() {
                let message = match &item.isolation {
                    Isolation::Blocked(reason) => reason.as_str(),
                    Isolation::Pending => "正在等待工坊资源隔离检查…",
                    _ => "正在准备高清预览…",
                };
                hero.text(local(b), message, WHITE, 16, 2);
            }
            self.preview_rect = self.device_rect(b);
            out.push(hero);
            let mut close = Layer::new(603, R(20., 10., w - 40., 48.));
            close.text(
                R(52., 0., w - 145., 46.),
                self.selected().map_or("预览", |i| &i.name),
                WHITE,
                16,
                3,
            );
            self.button(
                &mut close,
                R(w - 88., 3., 42., 42.),
                Action::ToggleLarge,
                Some(Icon::Close),
                "",
                true,
                true,
            );
            out.push(close);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefs_scroll_reaches_bottom_across_sizes_and_sources() {
        for sources in [0usize, 1, 2, 5, 20, 100] {
            for h in [680.0f32, 750.0, 776.0, 776.4, 800.0, 900.0, 1080.0, 1440.0, 2160.0] {
                let (total, max_scroll) = prefs_scroll_metrics(sources, h);
                let y = PREFS_ORIGIN_Y - max_scroll as f32;
                let bottom_edge = y + prefs_content_height(sources);
                if max_scroll > 0 {
                    assert!(
                        bottom_edge <= h - PREFS_BOTTOM_PAD + 0.01,
                        "sources={sources} h={h}: bottom {bottom_edge} clipped past {}",
                        h - PREFS_BOTTOM_PAD
                    );
                    assert!(
                        bottom_edge >= h - PREFS_BOTTOM_PAD - 1.0,
                        "sources={sources} h={h}: excess gap bottom={bottom_edge} h={h}"
                    );
                    let top_thumb = prefs_scrollbar_rect(1280., h, total, 0, max_scroll).unwrap();
                    let mid_thumb =
                        prefs_scrollbar_rect(1280., h, total, max_scroll / 2, max_scroll).unwrap();
                    let bot_thumb =
                        prefs_scrollbar_rect(1280., h, total, max_scroll, max_scroll).unwrap();
                    assert!((top_thumb.1 - PREFS_TOP as f32).abs() < 0.01);
                    assert!(mid_thumb.1 >= top_thumb.1 && mid_thumb.1 <= bot_thumb.1);
                    assert!(
                        (bot_thumb.1 + bot_thumb.3 - h).abs() < 0.05,
                        "sources={sources} h={h}: thumb bottom {} != {h}",
                        bot_thumb.1 + bot_thumb.3
                    );
                    assert!(bot_thumb.3 >= 28. && bot_thumb.3 <= h - PREFS_TOP as f32);
                } else {
                    assert!(
                        bottom_edge + PREFS_BOTTOM_PAD <= h + 0.01,
                        "sources={sources} h={h}: content overflows with max_scroll=0"
                    );
                    assert!(prefs_scrollbar_rect(1280., h, total, 0, max_scroll).is_none());
                }
            }
        }
    }
}
