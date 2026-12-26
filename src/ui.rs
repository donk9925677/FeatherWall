use crate::{
    desktop, dpi,
    gpu::{Entry, Gpu, Image, Layer, R},
    icons::Icon,
    import,
    library::{self, Isolation, Item, MediaSource},
    picture::Picture,
    player::{self, Player},
    scene,
    settings::{FitMode, LayoutMode, Settings},
    theme::{self, Palette},
};
use std::{
    cell::RefCell,
    collections::{BTreeSet, HashMap, VecDeque},
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::Instant,
};
use windows::{
    core::{w, Result, HSTRING},
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{Com::*, LibraryLoader::GetModuleHandleW},
        UI::{
            Controls::*,
            Input::KeyboardAndMouse::{
                ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
            },
            Shell::*,
            WindowsAndMessaging::*,
        },
    },
};

const TRAY: u32 = WM_APP + 1;
const PREFS_PAGE: u32 = 500;
const PREFS_TOP: i32 = 84;
const WM_PREVIEW_READY: u32 = WM_APP + 2;
const WM_LIBRARY_READY: u32 = WM_APP + 3;
const WM_THUMB_READY: u32 = WM_APP + 4;

const SEARCH_ID: usize = 10;

// Tray menu IDs
const MENU_OPEN: usize = 1;
const MENU_PAUSE: usize = 2;
const MENU_MUTE: usize = 3;
const MENU_STOP: usize = 4;
const MENU_CLOSE: usize = 5;

const TIMER_MONITOR: usize = 1;
const TIMER_PROBE: usize = 2;
const TIMER_PROBE_RETRY: usize = 3;
const TIMER_WATCH: usize = 4;
const TIMER_PREVIEW: usize = 5;
const TIMER_RENDER: usize = 6;
const MAX_CARDS: usize = 12;

const BASE_W: i32 = 1280;
const BASE_H: i32 = 800;
const THUMB_CACHE_LIMIT: usize = 48;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToggleId {
    SmoothMotion,
    SceneFx,
    Covered,
    Sleep,
    LowPrio,
    Compact,
    Isolation,
    TrayClose,
    PicDir,
    VidDir,
    Watch,
}

const PERF_TOGGLES: &[(ToggleId, &str, &str, Icon)] = &[
    (
        ToggleId::SceneFx,
        "场景微动特效",
        "开启飘动、水波与光效；关闭则保持静谧原画",
        Icon::Sparkles,
    ),
    (
        ToggleId::Covered,
        "全屏自动暂停",
        "运行全屏游戏或最大化应用时暂停渲染以释放 GPU",
        Icon::Monitor,
    ),
    (
        ToggleId::Sleep,
        "遮挡释放解码器",
        "桌面连续被遮挡 15 秒后休眠，将后台占用降至近零",
        Icon::Gauge,
    ),
    (
        ToggleId::LowPrio,
        "后台低优先级运行",
        "收起主窗口后降低进程优先级，保障前台应用流畅",
        Icon::Layers,
    ),
    (
        ToggleId::Compact,
        "空闲内存自动回收",
        "后台待机与切换壁纸后主动回收多余内存页",
        Icon::Shield,
    ),
    (
        ToggleId::Isolation,
        "新工坊壁纸沙盒",
        "新订阅及更新使用只读沙盒，已有资源保留",
        Icon::Shield,
    ),
    (
        ToggleId::TrayClose,
        "关闭时收至托盘",
        "点击窗口关闭按钮时最小化到系统托盘继续运行",
        Icon::Tray,
    ),
];

const SOURCE_TOGGLES: &[(ToggleId, &str, &str, Icon)] = &[
    (
        ToggleId::PicDir,
        "导入系统图片库",
        "自动扫描当前用户的「图片」目录",
        Icon::Photo,
    ),
    (
        ToggleId::VidDir,
        "导入系统视频库",
        "自动扫描当前用户的「视频」目录",
        Icon::Video,
    ),
    (
        ToggleId::Watch,
        "自动监控目录变更",
        "文件夹内新增或删除壁纸时自动刷新列表",
        Icon::Refresh,
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Search,
    FollowMotion,
    NavTab(usize),
    OpenPrefs,
    ClosePrefs,
    SelectCard(usize),
    PrevPage,
    NextPage,
    ApplyPrimary,
    ApplyStill,
    ToggleFav,
    ToggleLarge,
    TogglePause,
    StopPlay,
    ToggleMute,
    HideToTray,
    RefreshLib,
    ImportFiles,
    ImportFolder,
    ToggleDrawer,
    OpenItemDir,
    ChooseIsolationFolder,
    OpenIsolationFolder,
    SetLayout(u8),
    SetTheme(u8),
    SetAccent(u8),
    SetFit(u8),
    SetFps(u8),
    SetCorner(u8),
    SetDense(bool),
    Toggle(ToggleId),
    RemoveSource(usize),
}

#[derive(Clone, Copy, Debug)]
struct Hit {
    rect: RECT,
    action: Action,
    enabled: bool,
    #[allow(dead_code)]
    layer: u8,
}

struct PreviewJob {
    gen: u64,
    source: MediaSource,
    shared_assets: Option<PathBuf>,
    fit: FitMode,
    large: bool,
    isolated: Option<Settings>,
    legacy: Option<Item>,
}

struct PreviewResult {
    gen: u64,
    width: u32,
    height: u32,
    bgra: Vec<u8>,
    meta: String,
}

struct ScanResult {
    gen: u64,
    items: Vec<Item>,
    shared_assets: Option<PathBuf>,
    conflict: Option<String>,
}

#[derive(Clone, Copy)]
enum IsolationAction {
    Apply,
    Still,
    Preview,
}

struct IsolationResult {
    generation: u64,
    project: PathBuf,
    result: std::result::Result<Item, String>,
}

struct ThumbJob {
    gen: u64,
    key: PathBuf,
    image: Option<PathBuf>,
    video: Option<PathBuf>,
    isolated: Option<Settings>,
    legacy: Option<Item>,
}

struct ThumbResult {
    gen: u64,
    key: PathBuf,
    image: Option<Image>,
}
mod actions;
mod bench;
pub(crate) mod media;
mod view;
use media::*;
const WM_STATIC_READY: u32 = WM_APP + 5;
const WM_ISOLATION_READY: u32 = WM_APP + 6;
const TIMER_REAP: usize = 11;
thread_local! {
    static STATE: RefCell<Option<App>> = const { RefCell::new(None) };
}
unsafe fn make_font(size: i32, weight: i32) -> HFONT {
    CreateFontW(
        -size,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        DEFAULT_CHARSET.0.into(),
        0,
        0,
        CLEARTYPE_QUALITY.0.into(),
        0,
        w!("Microsoft YaHei UI"),
    )
}

fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x + w.max(0),
        bottom: y + h.max(0),
    }
}

fn pt_in(r: RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

fn caption_bg(settings: &Settings, pal: &Palette) -> u32 {
    if settings.layout_mode() == LayoutMode::Workbench {
        pal.sidebar
    } else {
        pal.bg
    }
}

unsafe fn caption(hwnd: HWND) -> String {
    let mut title = [0; 512];
    let n = GetWindowTextW(hwnd, &mut title);
    String::from_utf16_lossy(&title[..n as usize])
}

fn format_mmss(sec: f64) -> String {
    let s = sec.max(0.0) as u64;
    format!("{:02}:{:02}", s / 60, s % 60)
}

pub struct App {
    window: HWND,
    search: HWND,
    items: Vec<Item>,
    shared_assets: Option<PathBuf>,
    indices: Vec<usize>,
    index: usize,
    tab: usize,
    favorites: BTreeSet<PathBuf>,
    player: Option<Player>,
    picture: Option<Image>,
    preview_meta: String,
    thumb_cache: HashMap<PathBuf, Image>,
    failed: HashMap<PathBuf, ()>,
    thumb_order: VecDeque<PathBuf>,
    active: String,
    note: String,
    note_level: u8,
    custom_note: Option<(String, u8)>,
    fonts: [HFONT; 6],
    edit_brush: HBRUSH,

    dpi: u32,
    refresh_hz: u32,
    sys_anim: bool,
    tray: bool,
    settings: Settings,
    watch: import::Watch,
    prefs: bool,
    prefs_scroll: i32,
    prefs_max_scroll: i32,
    large: bool,
    width: i32,
    height: i32,
    background: bool,
    sleeping: Option<(MediaSource, bool, Option<Item>)>,
    blocked: Option<std::time::Instant>,
    refresh_pending: bool,
    scanning: bool,
    scan_gen: Arc<AtomicU64>,
    scan_slot: Arc<Mutex<Option<ScanResult>>>,
    scan_focus: Option<PathBuf>,
    isolation_gen: Arc<AtomicU64>,
    isolation_result: Arc<Mutex<Option<IsolationResult>>>,
    isolation_job: Option<(u64, PathBuf, IsolationAction)>,
    probe: bool,
    initial_frame: bool,
    fast_timer_ms: u32,
    preview_gen: Arc<AtomicU64>,
    preview_slot: Arc<Mutex<Option<PreviewResult>>>,
    preview_tx: Option<mpsc::Sender<PreviewJob>>,
    thumb_gen: Arc<AtomicU64>,
    thumb_queue: Arc<Mutex<VecDeque<ThumbResult>>>,
    thumb_tx: Option<ThumbWorker>,
    last_page_size: usize,
    hits: Vec<Hit>,
    scroll_hits: Vec<Hit>,
    vol_track: RECT,
    preview_rect: RECT,

    hover: Option<Action>,
    hover_vol: bool,
    pressed: Option<Action>,
    focused: Option<Action>,
    search_focused: bool,
    tracking_mouse: bool,
    dragging_vol: bool,
    gpu: Option<Gpu>,
    tray_hicon: HICON,
    size_changed: bool,
    last_size: (i32, i32),
    last_search: Option<RECT>,
    jump: f32,
    heart: bool,
    edge: f32,
    hero: R,
    static_gen: Arc<AtomicU64>,
    static_result: Arc<Mutex<Option<(u64, Image, String)>>>,
    bench: Option<bench::Trial>,
}

fn favorites_file() -> Option<PathBuf> {
    crate::settings::file("favorites.json").ok()
}

impl App {
    fn px(&self, logical: i32) -> i32 {
        dpi::scale(logical, self.dpi)
    }

    fn pal(&self) -> Palette {
        theme::palette(self.settings.theme, self.settings.accent)
    }

    fn rad(&self, logical: i32) -> f32 {
        theme::radius_for(self.settings.corner_style, logical)
    }

    fn anim_enabled(&self) -> bool {
        self.settings.smooth_motion
            && (!self.settings.follow_motion || self.sys_anim)
            && !self.probe
    }

    fn grid_dims(&self) -> (i32, i32) {
        match self.settings.layout_mode() {
            LayoutMode::Workbench => {
                if self.width < self.px(1080) {
                    if self.settings.grid_dense {
                        (3, 3)
                    } else {
                        (2, 3)
                    }
                } else if self.settings.grid_dense {
                    (4, 3)
                } else {
                    (3, 3)
                }
            }
            LayoutMode::Gallery => {
                if self.settings.gallery_drawer {
                    if self.width < self.px(1080) {
                        (2, 3)
                    } else {
                        (3, 3)
                    }
                } else if self.settings.grid_dense {
                    (4, 3)
                } else {
                    (4, 2)
                }
            }
        }
    }

    fn page_size(&self) -> usize {
        let (c, r) = self.grid_dims();
        (c * r).clamp(1, MAX_CARDS as i32) as usize
    }

    fn selected(&self) -> Option<&Item> {
        self.items.get(*self.indices.get(self.index)?)
    }

    fn start(&self) -> usize {
        let ps = self.page_size();
        self.index / ps * ps
    }
    unsafe fn new(window: HWND, probe: bool, settings: Settings, tray_hicon: HICON) -> Result<Self> {
        let dpi = dpi::window_dpi(window);
        let refresh_hz = theme::display_refresh_hz();
        let sys_anim = theme::system_animations_enabled();
        let pal = theme::palette(settings.theme, settings.accent);
        theme::apply_window_chrome(window, pal.dark, caption_bg(&settings, &pal));

        let watch = if probe {
            import::Watch::default()
        } else {
            import::Watch::new(&settings)
        };
        let favorites = favorites_file()
            .and_then(|p| fs::read(p).ok())
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default();

        let fonts = [
            make_font(dpi::scale(12, dpi), 400),
            make_font(dpi::scale(13, dpi), 400),
            make_font(dpi::scale(14, dpi), 400),
            make_font(dpi::scale(14, dpi), 600),
            make_font(dpi::scale(17, dpi), 650),
            make_font(dpi::scale(22, dpi), 700),
        ];
        let edit_brush = CreateSolidBrush(theme::colorref(pal.input_bg));

        let search = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            w!(""),
            WS_CHILD | WS_TABSTOP | WS_CLIPSIBLINGS | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            0,
            0,
            1,
            1,
            window,
            HMENU(SEARCH_ID as _),
            None,
            None,
        )?;
        SendMessageW(search, WM_SETFONT, WPARAM(fonts[2].0 as usize), LPARAM(0));
        SendMessageW(
            search,
            EM_SETCUEBANNER,
            WPARAM(1),
            LPARAM(w!("搜索壁纸…").0 as isize),
        );
        SendMessageW(search, EM_SETMARGINS, WPARAM(3), LPARAM(0x00040004));

        let mut r = RECT::default();
        GetClientRect(window, &mut r)?;

        let preview_gen = Arc::new(AtomicU64::new(0));
        let preview_slot = Arc::new(Mutex::new(None));
        let preview_tx = if probe {
            None
        } else {
            Some(spawn_preview_worker(
                window.0 as usize,
                Arc::clone(&preview_gen),
                Arc::clone(&preview_slot),
            ))
        };

        let thumb_gen = Arc::new(AtomicU64::new(0));
        let thumb_queue = Arc::new(Mutex::new(VecDeque::new()));
        let thumb_tx = if probe {
            None
        } else {
            Some(spawn_thumb_worker(
                window.0 as usize,
                Arc::clone(&thumb_gen),
                Arc::clone(&thumb_queue),
            )?)
        };

        let scan_gen = Arc::new(AtomicU64::new(0));
        let scan_slot = Arc::new(Mutex::new(None));

        let mut app = Self {
            window,
            search,
            items: vec![],
            shared_assets: None,
            indices: vec![],
            index: 0,
            tab: 0,
            favorites,
            player: None,
            picture: None,
            preview_meta: String::new(),
            thumb_cache: HashMap::with_capacity(THUMB_CACHE_LIMIT),
            thumb_order: VecDeque::with_capacity(THUMB_CACHE_LIMIT),
            active: String::new(),
            note: String::new(),
            note_level: 0,
            custom_note: None,
            fonts,
            edit_brush,

            dpi,
            refresh_hz,
            sys_anim,
            tray: false,
            settings,
            watch,
            prefs: false,
            prefs_scroll: 0,
            prefs_max_scroll: 0,
            large: false,
            width: r.right,
            height: r.bottom,
            background: false,
            sleeping: None,
            blocked: None,
            refresh_pending: false,
            scanning: !probe,
            scan_gen,
            scan_slot,
            scan_focus: None,
            isolation_gen: Arc::new(AtomicU64::new(0)),
            isolation_result: Arc::new(Mutex::new(None)),
            isolation_job: None,
            probe,
            initial_frame: true,
            fast_timer_ms: 0,
            preview_gen,
            preview_slot,
            preview_tx,
            thumb_gen,
            thumb_queue,
            thumb_tx,
            last_page_size: 0,
            hits: Vec::with_capacity(64),
            scroll_hits: Vec::new(),
            vol_track: RECT::default(),
            preview_rect: RECT::default(),

            hover: None,
            hover_vol: false,
            pressed: None,
            focused: None,
            search_focused: false,
            tracking_mouse: false,
            dragging_vol: false,
            gpu: None,
            tray_hicon,
            size_changed: true,
            last_size: (0, 0),
            last_search: None,
            failed: HashMap::new(),
            jump: 0.,
            heart: false,
            edge: 0.,
            hero: R::default(),
            static_gen: Arc::new(AtomicU64::new(0)),
            static_result: Arc::new(Mutex::new(None)),
            bench: None,
        };

        if probe {
            // Deterministic synchronous startup for automated smoke tests & probes
            let (items, shared_assets) = import::collect(&app.settings);
            app.items = items;
            app.shared_assets = shared_assets;
            app.reload(None);
            app.sync();
        } else {
            // Instant zero-blocking UI startup (< 5ms): draw dark/light skeleton first, scan in background!

            app.sync();
            app.layout();
            app.start_async_scan(None, true);
            DragAcceptFiles(window, true);
            SetTimer(window, TIMER_WATCH, 3000, None);
        }
        Ok(app)
    }

    unsafe fn start_async_scan(&mut self, focus: Option<PathBuf>, check_conflict: bool) {
        self.scanning = true;
        self.scan_focus = focus;
        let gen = self.scan_gen.fetch_add(1, Ordering::AcqRel) + 1;

        spawn_scan_worker(
            self.window.0 as usize,
            gen,
            self.scan_gen.clone(),
            self.settings.clone(),
            Arc::clone(&self.scan_slot),
            check_conflict,
        );
        self.redraw();
    }

    unsafe fn on_library_ready(&mut self, gen: u64) {
        if gen != self.scan_gen.load(Ordering::Acquire) {
            return;
        }
        let res = self.scan_slot.lock().ok().and_then(|mut g| g.take());
        let Some(r) = res else {
            return;
        };
        if r.gen != self.scan_gen.load(Ordering::Acquire) {
            return;
        }
        self.scanning = false;
        let replaced = self
            .player
            .as_ref()
            .and_then(|p| p.trusted_legacy.as_ref())
            .is_some_and(|old| {
                !r.items.iter().any(|i| {
                    i.project == old.project
                        && i.legacy_stamp == old.legacy_stamp
                        && i.legacy_stamp.is_some()
                })
            });
        if replaced {
            self.stop();
            self.custom_note = Some(("旧工坊资源已更新，下次应用将进入沙盒".into(), 1));
        }
        self.items = r.items;
        self.shared_assets = r.shared_assets;
        if let Some(c) = r.conflict {
            if self.player.is_none() {
                self.custom_note = Some((c, 2));
            }
        }
        let focus = self.scan_focus.take();
        self.reload(focus);
        self.sync();
        self.redraw();
    }

    unsafe fn on_thumb_ready(&mut self, _: u64) {
        let generation = self.thumb_gen.load(Ordering::Acquire);
        let mut changed = false;
        let queue = self
            .thumb_queue
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        for tr in queue {
            if tr.gen != generation {
                continue;
            }
            match tr.image {
                Some(i) => {
                    while self.thumb_order.len() >= THUMB_CACHE_LIMIT {
                        if let Some(k) = self.thumb_order.pop_front() {
                            self.thumb_cache.remove(&k);
                        }
                    }
                    self.thumb_order.push_back(tr.key.clone());
                    self.thumb_cache.insert(tr.key, i);
                }
                None => {
                    self.failed.insert(tr.key, ());
                }
            }
            changed = true;
        }
        if changed && !self.background {
            self.redraw();
        }
    }
    unsafe fn request_page_thumbs(&mut self) {
        let count = self.page_size();
        self.last_page_size = count;
        if self.probe || self.background || self.prefs {
            return;
        }
        let gen = self.thumb_gen.fetch_add(1, Ordering::AcqRel) + 1;
        for &index in self.indices.iter().skip(self.start()).take(count) {
            let i = &self.items[index];
            if matches!(i.isolation, Isolation::Pending | Isolation::Blocked(_)) {
                continue;
            }
            if self.thumb_cache.contains_key(&i.project) || self.failed.contains_key(&i.project) {
                continue;
            }
            if let Some(tx) = &self.thumb_tx {
                tx.send(ThumbJob {
                    gen,
                    key: i.project.clone(),
                    image: i.image.clone(),
                    video: i.video.clone(),
                    isolated: (i.isolation == Isolation::Verified).then(|| self.settings.clone()),
                    legacy: (self.settings.workshop_isolation
                        && i.workshop()
                        && i.isolation == Isolation::Unmanaged)
                        .then(|| i.clone()),
                });
            }
        }
    }
    unsafe fn load_page(&mut self) {
        self.request_page_thumbs();
        self.select();
        self.layout();
    }
    unsafe fn select(&mut self) {
        let _ = KillTimer(self.window, TIMER_PREVIEW);
        self.preview_gen.fetch_add(1, Ordering::AcqRel);
        self.picture = None;
        self.preview_meta.clear();
        if !self.probe && !self.background && !self.prefs && self.selected().is_some() {
            SetTimer(self.window, TIMER_PREVIEW, 115, None);
        }
        self.sync();
        self.redraw();
    }
    unsafe fn page(&mut self, step: isize) {
        let start = self.start();
        let next = start.saturating_add_signed(step * self.page_size() as isize);
        if next < self.indices.len() && next != start {
            self.jump = step as f32;
            self.index = next;
            self.load_page();
        }
    }
    unsafe fn layout(&mut self) {
        self.redraw();
    }
    unsafe fn refresh_theme_chrome(&mut self) {
        let pal = self.pal();
        theme::apply_window_chrome(self.window, pal.dark, caption_bg(&self.settings, &pal));
        let _ = DeleteObject(self.edit_brush);
        self.edit_brush = CreateSolidBrush(theme::colorref(pal.input_bg));
        let _ = InvalidateRect(self.search, None, true);
        self.layout();
    }

    unsafe fn redraw(&self) {
        let _ = InvalidateRect(self.window, None, false);
    }

    fn push_hit(&mut self, r: RECT, action: Action, enabled: bool, layer: u8) {
        if r.right > r.left && r.bottom > r.top {
            self.hits.push(Hit {
                rect: r,
                action,
                enabled,
                layer,
            });
        }
    }

    fn hit_at(&self, x: i32, y: i32) -> Option<Action> {
        if self.prefs && y >= self.px(PREFS_TOP) {
            let delta = self
                .gpu
                .as_ref()
                .map_or(0, |gpu| gpu.offset_from_goal(PREFS_PAGE, Instant::now()));
            return self.scroll_hit(x, y, delta);
        }
        self.hits
            .iter()
            .rev()
            .find(|h| h.enabled && pt_in(h.rect, x, y))
            .map(|h| h.action)
    }

    fn scroll_hit(&self, x: i32, y: i32, delta: i32) -> Option<Action> {
        if y < self.px(PREFS_TOP) || y >= self.height {
            return None;
        }
        self.scroll_hits
            .iter()
            .rev()
            .find(|h| h.enabled && pt_in(h.rect, x, y - delta))
            .map(|h| h.action)
    }

    fn toggle_state(&self, id: ToggleId) -> bool {
        let c = &self.settings;
        match id {
            ToggleId::SmoothMotion => c.smooth_motion,
            ToggleId::PicDir => c.pictures,
            ToggleId::VidDir => c.videos,
            ToggleId::Watch => c.watch,
            ToggleId::SceneFx => c.scene_effects,
            ToggleId::Covered => c.covered,
            ToggleId::Sleep => c.sleep,
            ToggleId::LowPrio => c.low_priority,
            ToggleId::Compact => c.compact,
            ToggleId::Isolation => c.workshop_isolation,
            ToggleId::TrayClose => c.close_to_tray,
        }
    }

    fn primary_cta_label(&self, gallery_drawer: bool) -> &'static str {
        if let Some(item) = self.selected() {
            if self
                .isolation_job
                .as_ref()
                .is_some_and(|(_, p, _)| *p == item.project)
            {
                return "正在检查…";
            }
            match item.isolation {
                Isolation::Pending => return "检查并应用",
                Isolation::Blocked(_) => return "已拦截",
                _ => (),
            }
        }
        match self.selected().and_then(|x| x.source.as_ref()) {
            Some(MediaSource::Photo(_)) => {
                if gallery_drawer {
                    "应用到桌面"
                } else {
                    "应用高清照片"
                }
            }
            Some(MediaSource::Video(_)) | Some(MediaSource::Scene { .. }) => {
                if gallery_drawer {
                    "应用到桌面"
                } else {
                    "应用壁纸"
                }
            }
            Some(MediaSource::Web { .. }) => {
                if gallery_drawer {
                    "应用到桌面"
                } else {
                    "应用网页壁纸"
                }
            }
            None => "无法直接运行",
        }
    }

    fn can_still(&self) -> bool {
        self.selected().is_some_and(|x| {
            !matches!(x.isolation, Isolation::Blocked(_))
                && (x.image.is_some()
                    || x.video.is_some()
                    || matches!(x.source, Some(MediaSource::Scene { .. })))
        })
    }

    fn primary_enabled(&self) -> bool {
        self.selected().is_some_and(|item| {
            item.playable()
                && !self
                    .isolation_job
                    .as_ref()
                    .is_some_and(|(_, p, _)| *p == item.project)
        })
    }

    unsafe fn reload(&mut self, previous: Option<PathBuf>) {
        let q = caption(self.search);
        self.indices = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, i)| {
                let pass = match self.tab {
                    1 => matches!(i.source, Some(MediaSource::Video(_))),
                    2 => matches!(i.source, Some(MediaSource::Scene { .. })),
                    3 => matches!(i.source, Some(MediaSource::Web { .. })),
                    4 => i.kind == "照片",
                    5 => i.local(),
                    6 => self.favorites.contains(&i.project),
                    _ => true,
                };
                pass && library::matches(i, &q)
            })
            .map(|(n, _)| n)
            .collect();
        self.index = self
            .indices
            .iter()
            .position(|&n| Some(&self.items[n].project) == previous.as_ref())
            .unwrap_or(0);
        self.load_page();
    }
    unsafe fn schedule_async_preview(&mut self) {
        let _ = KillTimer(self.window, TIMER_PREVIEW);
        if self.background || self.prefs {
            return;
        }
        let Some(item) = self.selected().cloned() else {
            return;
        };
        let legacy = (self.settings.workshop_isolation
            && item.workshop()
            && item.isolation == Isolation::Unmanaged)
            .then(|| item.clone());
        if matches!(item.isolation, Isolation::Pending | Isolation::Blocked(_)) {
            return;
        }
        // The dock only draws a 76x52 thumbnail. Keep the full-resolution
        // decoder idle until details or the enlarged preview actually need it.
        if self.settings.layout_mode() == LayoutMode::Gallery
            && !self.settings.gallery_drawer
            && !self.large
            && (self.thumb_cache.contains_key(&item.project)
                || (!self.failed.contains_key(&item.project)
                    && (item.image.is_some() || item.video.is_some())))
        {
            return;
        }
        let Some(source) = item.source else {
            return;
        };
        if let Some(tx) = &self.preview_tx {
            let gen = self.preview_gen.fetch_add(1, Ordering::AcqRel) + 1;
            let _ = tx.send(PreviewJob {
                gen,
                source,
                shared_assets: self.shared_assets.clone(),
                fit: self.settings.fit(),
                large: self.large,
                isolated: (item.isolation == Isolation::Verified).then(|| self.settings.clone()),
                legacy,
            });
        }
    }

    unsafe fn on_preview_ready(&mut self, gen: u64) {
        if self.background || self.prefs || gen != self.preview_gen.load(Ordering::Acquire) {
            return;
        }
        let result = self.preview_slot.lock().ok().and_then(|mut g| g.take());
        if let Some(r) = result {
            if r.gen == self.preview_gen.load(Ordering::Acquire) {
                if let Some(pic) = Image::new(r.width, r.height, r.bgra) {
                    self.picture = Some(pic);
                    self.preview_meta = r.meta;

                    self.redraw();
                }
                if self.initial_frame && self.settings.compact {
                    player::release_idle_pages();
                }
                self.initial_frame = false;
            }
        }
    }

    unsafe fn present(&mut self) -> Result<()> {
        if self.background || self.probe || self.width <= 0 || self.height <= 0 {
            return Ok(());
        }
        let before = Instant::now();
        let resize = self.size_changed || self.last_size != (self.width, self.height);
        let first = self.gpu.is_none();
        let layers = self.view();
        let smooth = self.anim_enabled() && !first;
        if first {
            self.gpu = Some(Gpu::new(self.window, self.dpi)?);
        }
        let device = self.gpu.as_mut().unwrap();
        device.present(layers, smooth, resize)?;
        if first {
            device.wait()?;
        }
        if let Some(b) = self.bench.as_mut() {
            b.frame(before.elapsed(), device.draws, device.hardware);
        }
        self.size_changed = false;
        self.last_size = (self.width, self.height);
        self.jump = 0.;
        self.edge = 0.;
        self.heart = false;
        Ok(())
    }
}
unsafe fn alert(parent: HWND, msg: &str) {
    MessageBoxW(
        parent,
        &HSTRING::from(msg),
        w!("轻幕"),
        MB_OK | MB_ICONWARNING,
    );
}

impl Drop for App {
    fn drop(&mut self) {
        unsafe {
            self.gpu = None;
            self.player = None;
            if self.tray {
                self.tray_icon(false);
            }
            for f in self.fonts {
                let _ = DeleteObject(f);
            }
            let _ = DeleteObject(self.edit_brush);
        }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_CTLCOLOREDIT {
        let mut brush = LRESULT(0);
        STATE.with(|c| {
            if let Ok(b) = c.try_borrow() {
                if let Some(a) = b.as_ref() {
                    let pal = a.pal();
                    let hdc = HDC(wp.0 as *mut _);
                    SetTextColor(hdc, theme::colorref(pal.ink));
                    SetBkColor(hdc, theme::colorref(pal.input_bg));
                    brush = LRESULT(a.edit_brush.0 as isize);
                }
            }
        });
        if brush.0 != 0 {
            return brush;
        }
    }
    if msg == WM_ERASEBKGND {
        return LRESULT(1);
    }
    if msg == WM_SETCURSOR && (lp.0 & 0xFFFF) as u32 == HTCLIENT {
        let hand = STATE.with(|c| {
            c.try_borrow().ok().and_then(|b| {
                b.as_ref().map(|a| {
                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    let _ = ScreenToClient(hwnd, &mut pt);
                    a.hover.is_some()
                        || a.hover_vol
                        || (!a.prefs && !a.large && pt_in(a.preview_rect, pt.x, pt.y))
                })
            })
        });
        if hand == Some(true) {
            if let Ok(cur) = LoadCursorW(None, IDC_HAND) {
                SetCursor(cur);
                return LRESULT(1);
            }
        }
    }
    if msg == WM_DESTROY {
        PostQuitMessage(0);
        return LRESULT(0);
    }
    if msg == WM_GETMINMAXINFO {
        let dpi = dpi::window_dpi(hwnd);
        let mi = &mut *(lp.0 as *mut MINMAXINFO);
        mi.ptMinTrackSize = POINT {
            x: dpi::scale(980, dpi),
            y: dpi::scale(680, dpi),
        };
        return LRESULT(0);
    }
    if msg == WM_CLOSE {
        if wp.0 == 0
            && STATE.with(|c| {
                c.try_borrow_mut().is_ok_and(|mut s| {
                    s.as_mut().is_some_and(|a| {
                        if !a.settings.close_to_tray {
                            return false;
                        }
                        a.hide();
                        a.tray
                    })
                })
            })
        {
            return LRESULT(0);
        }
        let _ = DestroyWindow(hwnd);
        return LRESULT(0);
    }

    let handled = STATE.with(|cell| {
        let Ok(mut instance) = cell.try_borrow_mut() else {
            return false;
        };
        let Some(app) = instance.as_mut() else {
            return false;
        };
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                let _ = EndPaint(hwnd, &ps);
                if let Err(error) = app.present() {
                    app.gpu = None;
                    if app.present().is_err() {
                        if app.bench.is_some() {
                            bench::fail(&format!("GPU: {error:?}"));
                        } else {
                            alert(
                                hwnd,
                                &format!("无法创建图形界面，请检查显卡驱动。\n{error}"),
                            );
                        }
                        PostQuitMessage(12);
                    }
                }
            }
            WM_COMMAND => {
                let id = wp.0 & 0xffff;
                let code = (wp.0 >> 16) as u32;
                match id {
                    SEARCH_ID if code == EN_CHANGE => app.reload(None),
                    SEARCH_ID if code == EN_SETFOCUS => {
                        app.search_focused = true;
                        app.focused = None;
                        app.redraw();
                    }
                    SEARCH_ID if code == EN_KILLFOCUS => {
                        app.search_focused = false;
                        app.redraw();
                    }
                    MENU_OPEN => app.restore(),
                    MENU_PAUSE => app.perform(Action::TogglePause),
                    MENU_MUTE => app.perform(Action::ToggleMute),
                    MENU_STOP => app.perform(Action::StopPlay),
                    MENU_CLOSE => {
                        let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(1), LPARAM(0));
                    }
                    _ => (),
                }
            }
            WM_PREVIEW_READY => app.on_preview_ready(wp.0 as u64),
            WM_LIBRARY_READY => app.on_library_ready(wp.0 as u64),
            WM_THUMB_READY => app.on_thumb_ready(wp.0 as u64),
            WM_STATIC_READY => app.finish_static(wp.0 as u64),
            WM_ISOLATION_READY => app.finish_isolation(wp.0 as u64),
            WM_TIMER if wp.0 == bench::TIMER => bench::step(app),
            WM_TIMER if wp.0 == TIMER_REAP => {
                let _ = KillTimer(hwnd, TIMER_REAP);
                app.redraw();
            }
            WM_DPICHANGED => {
                app.dpi = (wp.0 & 65535) as u32;
                app.gpu = None;
                let old = app.fonts[2];
                app.fonts[2] = make_font(app.px(14), 400);
                SendMessageW(
                    app.search,
                    WM_SETFONT,
                    WPARAM(app.fonts[2].0 as _),
                    LPARAM(0),
                );
                let _ = DeleteObject(old);
                let r = *(lp.0 as *const RECT);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
                let mut client = RECT::default();
                let _ = GetClientRect(hwnd, &mut client);
                app.width = client.right;
                app.height = client.bottom;
                app.load_page();
            }
            WM_TIMER if wp.0 == TIMER_PROBE || wp.0 == TIMER_PROBE_RETRY => {
                let code = match app.player.as_ref() {
                    None if app.sleeping.is_some() => 21,
                    None => 0,
                    Some(p) if p.playing() && p.cpu.is_some() => 10 + p.loops().min(9) as i32,
                    Some(p) if wp.0 == TIMER_PROBE && p.between_loops() && p.cpu.is_some() => {
                        let _ = KillTimer(hwnd, TIMER_PROBE);
                        if SetTimer(hwnd, TIMER_PROBE_RETRY, 1500, None) == 0 {
                            PostQuitMessage(6);
                        }
                        return true;
                    }
                    Some(p) if p.cpu.is_none() => 7,
                    Some(p) if p.between_loops() => 8,
                    _ => 6,
                };
                PostQuitMessage(code);
            }
            WM_TIMER if wp.0 == TIMER_WATCH => {
                if app.watch.changed() {
                    if app.background && !app.settings.workshop_isolation {
                        app.refresh_pending = true;
                    } else {
                        app.refresh(None);
                    }
                }
            }
            WM_TIMER if wp.0 == TIMER_PREVIEW => app.schedule_async_preview(),
            WM_TIMER if wp.0 == TIMER_MONITOR => app.update(),
            WM_TIMER if wp.0 == TIMER_RENDER => app.step_render(),
            WM_SIZE => {
                if wp.0 == SIZE_MINIMIZED as usize {
                    app.background();
                } else {
                    app.width = (lp.0 & 65535) as i32;
                    app.height = ((lp.0 >> 16) & 65535) as i32;
                    if app.background {
                        app.foreground();
                    } else {
                        // Zero-stall resize! Only request missing async thumbs if page_size changed.
                        let ps = app.page_size();
                        app.layout();
                        if ps != app.last_page_size && !app.scanning {
                            app.request_page_thumbs();
                        }
                    }
                }
            }
            WM_DROPFILES => app.add(import::dropped(HDROP(wp.0 as _))),
            WM_MOUSEWHEEL => {
                let delta = (wp.0 >> 16) as i16;
                if app.prefs {
                    let old = app.prefs_scroll;
                    let target = old - if delta > 0 { 108 } else { -108 };
                    app.prefs_scroll = target.clamp(0, app.prefs_max_scroll);
                    app.edge = if old == app.prefs_scroll {
                        if delta > 0 {
                            20.
                        } else {
                            -20.
                        }
                    } else {
                        0.
                    };
                    app.hover = None;
                    app.focused = None;
                    app.pressed = None;
                    app.redraw();
                } else if !app.large {
                    app.page(if delta > 0 { -1 } else { 1 });
                }
            }
            WM_MOUSEMOVE => {
                let (x, y) = (
                    (lp.0 & 65535) as i16 as i32,
                    ((lp.0 >> 16) & 65535) as i16 as i32,
                );
                if app.dragging_vol {
                    app.apply_volume_from_x(x);
                } else {
                    if !app.tracking_mouse {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        let _ = TrackMouseEvent(&mut tme);
                        app.tracking_mouse = true;
                    }
                    let new_hover = app.hit_at(x, y);
                    let on_vol = pt_in(app.vol_track, x, y);
                    if new_hover != app.hover || on_vol != app.hover_vol {
                        app.hover = new_hover;
                        app.hover_vol = on_vol;

                        app.redraw();
                    }
                }
            }
            WM_MOUSELEAVE => {
                app.tracking_mouse = false;
                // Leaving the client area does not end a captured press.
                // Mouse-up still has to land on the same enabled target.
                if app.hover.is_some() || app.hover_vol {
                    app.hover = None;
                    app.hover_vol = false;
                    app.redraw();
                }
            }
            WM_CAPTURECHANGED => {
                if app.pressed.take().is_some() || app.dragging_vol {
                    app.dragging_vol = false;
                    app.redraw();
                }
            }
            WM_LBUTTONDOWN => {
                let (x, y) = (
                    (lp.0 & 65535) as i16 as i32,
                    ((lp.0 >> 16) & 65535) as i16 as i32,
                );
                app.focused = None;
                if app.search_focused {
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(hwnd);
                    app.search_focused = false;
                }
                if pt_in(app.vol_track, x, y) {
                    app.dragging_vol = true;

                    let _ = SetCapture(hwnd);
                    app.apply_volume_from_x(x);
                } else if let Some(act) = app.hit_at(x, y) {
                    app.pressed = Some(act);

                    let _ = SetCapture(hwnd);
                    app.redraw();
                }
            }
            WM_LBUTTONUP => {
                let (x, y) = (
                    (lp.0 & 65535) as i16 as i32,
                    ((lp.0 >> 16) & 65535) as i16 as i32,
                );
                let _ = ReleaseCapture();
                app.redraw();
                if app.dragging_vol {
                    app.dragging_vol = false;
                    app.save();
                    app.redraw();
                } else if let Some(prs) = app.pressed.take() {
                    if app.hit_at(x, y) == Some(prs) {
                        app.perform(prs);
                        if let Some(trial) = &mut app.bench {
                            trial.click();
                        }
                    } else {
                        app.redraw();
                    }
                } else if !app.prefs && pt_in(app.preview_rect, x, y) && app.selected().is_some() {
                    app.perform(Action::ToggleLarge);
                }
            }
            WM_DISPLAYCHANGE => {
                app.refresh_hz = theme::display_refresh_hz();
                if let Some(p) = &app.player {
                    let src = p.source.clone();
                    let name = app.active.clone();
                    let isolated = p.isolated;
                    let legacy = p.trusted_legacy.clone();
                    app.play(src, name, isolated, legacy);
                }
            }
            TRAY if lp.0 as u32 == WM_LBUTTONDBLCLK => app.restore(),
            TRAY if lp.0 as u32 == WM_RBUTTONUP => app.menu(),
            _ if msg >= 0xc000 && msg == RegisterWindowMessageW(w!("TaskbarCreated")) => {
                if app.tray {
                    app.tray_icon(true);
                    if !app.tray {
                        app.restore();
                    }
                }
            }
            _ => return false,
        }
        true
    });
    if handled {
        LRESULT(0)
    } else {
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}
pub unsafe fn run(test: Option<&str>) -> Result<i32> {
    let benchmark = bench::mode();
    if benchmark.is_some() {
        std::panic::set_hook(Box::new(|info| bench::fail(&info.to_string())));
    }
    let class = if benchmark.is_some() {
        w!("FeatherWall.Verify.081")
    } else if test.is_some() {
        w!("FeatherWall.Probe.081")
    } else {
        w!("FeatherWall.Engine.081")
    };
    if test.is_none() {
        if let Ok(h) = FindWindowW(class, None) {
            PostMessageW(h, WM_COMMAND, WPARAM(MENU_OPEN), LPARAM(0))?;
            return Ok(0);
        }
    }

    // 1. Load theme BEFORE creating window so hbrBackground matches theme from millisecond 0!
    let scroll_test = std::env::args().nth(1).as_deref() == Some("--ui-scroll");
    let isolation_test = matches!(
        std::env::args().nth(1).as_deref(),
        Some("--ui-isolated-apply" | "--ui-isolated-scene")
    );
    let initial_settings = if isolation_test {
        let Some(parent) = std::env::var_os("FEATHERWALL_ISOLATION_TEST_DIR").map(PathBuf::from)
        else {
            return Err(E_INVALIDARG.into());
        };
        if !parent.is_absolute() {
            return Err(E_INVALIDARG.into());
        }
        Settings {
            workshop_isolation: true,
            isolation_parent: Some(parent),
            watch: false,
            ..Settings::default()
        }
    } else if scroll_test {
        Settings {
            theme: 1,
            workshop_isolation: false,
            ..Settings::default()
        }
    } else if test.is_some() || benchmark.is_some() {
        Settings {
            workshop_isolation: false,
            ..Settings::default()
        }
    } else {
        Settings::load()
    };
    let init_pal = theme::palette(initial_settings.theme, initial_settings.accent);
    let bg_brush = CreateSolidBrush(theme::colorref(init_pal.bg));

    let app_icons = crate::icons::AppIcons::create();
    let fallback_icon = LoadIconW(None, IDI_APPLICATION)?;
    let big_icon = app_icons.as_ref().map_or(fallback_icon, |i| i.big);
    let small_icon = app_icons.as_ref().map_or(fallback_icon, |i| i.small);
    let inst = HINSTANCE(GetModuleHandleW(None)?.0);
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(proc),
        hInstance: inst,
        lpszClassName: class,
        hbrBackground: bg_brush,
        hCursor: LoadCursorW(None, IDC_ARROW)?,
        hIcon: big_icon,
        hIconSm: small_icon,
        ..Default::default()
    };
    if RegisterClassExW(&wc) == 0 {
        let _ = DeleteObject(bg_brush);
        return Err(windows::core::Error::from_win32());
    }
    let style = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN;
    let sys_dpi = dpi::system_dpi();
    let (sw, sh) = dpi::primary_size();
    let mut r = rect(
        0,
        0,
        dpi::scale(BASE_W, sys_dpi).min((sw - 60).max(980)),
        dpi::scale(BASE_H, sys_dpi).min((sh - 96).max(680)),
    );
    AdjustWindowRect(&mut r, style, false)?;
    let hwnd = CreateWindowExW(
        WS_EX_NOREDIRECTIONBITMAP,
        class,
        w!("轻幕 0.8.3  ·  FeatherWall"),
        style,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        r.right - r.left,
        r.bottom - r.top,
        None,
        None,
        inst,
        None,
    )?;
    SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_BIG as usize), LPARAM(big_icon.0 as isize));
    SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_SMALL as usize), LPARAM(small_icon.0 as isize));

    // 2. Cloak window in DWM BEFORE showing so Windows never exposes an unpainted white bitmap!
    if test.is_none() {
        theme::set_window_cloak(hwnd, true);
        theme::apply_window_chrome(
            hwnd,
            init_pal.dark,
            caption_bg(&initial_settings, &init_pal),
        );
    }

    let mut app = App::new(hwnd, test.is_some(), initial_settings, small_icon)?;
    app.prefs = scroll_test;
    if let Some(mode) = test {
        probe(&mut app, mode)?;
    }
    if test.is_none() {
        if let Some(mode) = benchmark {
            app.bench = Some(bench::Trial::new(mode));
        }
        if let Err(e) = app.present() {
            if app.bench.is_some() {
                bench::fail(&format!("{e:?}"));
            }
            return Err(e);
        }
    }
    STATE.with(|cell| *cell.borrow_mut() = Some(app));

    // 3. Paint complete first themed frame while cloaked, flush DWM vsync, then reveal instantaneously!
    if test.is_none() {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = RedrawWindow(
            hwnd,
            None,
            None,
            RDW_INVALIDATE | RDW_UPDATENOW | RDW_ALLCHILDREN,
        );
        theme::flush_dwm();
        theme::set_window_cloak(hwnd, false);
        if benchmark.is_some() {
            bench::start(hwnd);
        }
    }

    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
        if msg.message == WM_KEYDOWN {
            let vk = msg.wParam.0;
            let intercepted = STATE.with(|c| {
                let Ok(mut b) = c.try_borrow_mut() else {
                    return false;
                };
                let Some(a) = b.as_mut() else {
                    return false;
                };
                if vk == 27 {
                    if a.large {
                        a.perform(Action::ToggleLarge);
                        return true;
                    }
                    if a.prefs {
                        a.perform(Action::ClosePrefs);
                        return true;
                    }
                    if a.settings.layout_mode() == LayoutMode::Gallery && a.settings.gallery_drawer
                    {
                        a.perform(Action::ToggleDrawer);
                        return true;
                    }
                } else if !a.search_focused && vk == 9 {
                    let shift = (windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(0x10)
                        & 0x8000u16 as i16)
                        != 0;
                    a.cycle_focus(shift);
                    return true;
                } else if !a.search_focused && (vk == 13 || vk == 32) {
                    if let Some(act) = a.focused {
                        a.perform(act);
                        return true;
                    }
                } else if !a.search_focused && !a.prefs && !a.large && (vk == 37 || vk == 39) {
                    a.page(if vk == 37 { -1 } else { 1 });
                    return true;
                }
                false
            });
            if intercepted {
                continue;
            }
        }
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    STATE.with(|cell| cell.take());
    let _ = DeleteObject(bg_brush);
    drop(app_icons);
    Ok(msg.wParam.0 as i32)
}

unsafe fn probe(app: &mut App, mode: &str) -> Result<()> {
    if mode != "--probe-idle" {
        let chosen = match mode {
            "--probe-scene" => app
                .items
                .iter()
                .find(|i| matches!(i.source, Some(MediaSource::Scene { packed: true, .. })))
                .and_then(|i| i.source.clone()),
            "--probe-web" => app
                .items
                .iter()
                .find(|i| matches!(i.source, Some(MediaSource::Web { .. })))
                .and_then(|i| i.source.clone()),
            _ => app
                .items
                .iter()
                .filter(|i| !i.local())
                .filter_map(|i| match &i.source {
                    Some(MediaSource::Video(p)) => Some((
                        p.metadata().map(|m| m.len()).unwrap_or(u64::MAX),
                        MediaSource::Video(p.clone()),
                    )),
                    _ => None,
                })
                .min_by_key(|(len, _)| *len)
                .map(|(_, s)| s),
        }
        .ok_or(E_FAIL)?;

        let mut player = Player::open(chosen, app.shared_assets.clone(), true, &app.settings)
            .map_err(|_| E_FAIL)?;
        player.simulate_cover = mode == "--probe-sleep";
        app.player = Some(player);
        if SetTimer(app.window, TIMER_MONITOR, 1000, None) == 0 {
            return Err(E_FAIL.into());
        }
        app.update_fast_timer();
    }
    if SetTimer(app.window, TIMER_PROBE, 35000, None) == 0 {
        return Err(E_FAIL.into());
    }
    Ok(())
}
#[test]
#[ignore = "requires a local Steam library and interactive Windows session"]
fn smoke() {
    use windows::Win32::{
        Graphics::GdiPlus::{GdiplusShutdown, GdiplusStartup, GdiplusStartupInput},
        System::Com::*,
    };
    unsafe {
        dpi::enable();
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
        let mut token = 0;
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            ..Default::default()
        };
        assert_eq!(
            GdiplusStartup(&mut token, &input, std::ptr::null_mut()).0,
            0
        );
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            None,
            WS_POPUP,
            0,
            0,
            BASE_W,
            BASE_H,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let mut app = App::new(hwnd, true, Settings::default(), HICON::default()).unwrap();
        assert_eq!(app.indices.len(), app.items.len());
        let failed = PathBuf::from("missing-preview");
        let gen = app.thumb_gen.load(Ordering::Acquire);
        app.thumb_queue.lock().unwrap().extend([
            ThumbResult {
                key: failed.clone(),
                gen,
                image: None,
            },
            ThumbResult {
                key: PathBuf::from("obsolete"),
                gen: gen.wrapping_sub(1),
                image: None,
            },
        ]);
        app.on_thumb_ready(gen);
        assert!(app.failed.contains_key(&failed));
        assert_eq!(app.failed.len(), 1);
        for &(width, height) in &[(980, 660), (1220, 770), (1600, 920)] {
            for mode in 0..=1 {
                for drawer in [false, true] {
                    app.width = app.px(width);
                    app.height = app.px(height);
                    app.settings.layout_mode = mode;
                    app.settings.gallery_drawer = drawer;
                    for prefs in [false, true] {
                        app.prefs = prefs;
                        let tree = app.view();
                        assert!(tree.len() > 4);
                        let mut ids = std::collections::HashSet::new();
                        for layer in &tree {
                            assert!(ids.insert(layer.key), "duplicate layer {}", layer.key);
                        }
                        let assert_clean_hits = |app: &App, tag: &str| {
                            let (w, h) = (app.width, app.height);
                            assert!(app.hits.len() >= 3, "{tag}: expected hits");
                            for (i, a) in app.hits.iter().enumerate() {
                                assert!(
                                    a.rect.left >= 0
                                        && a.rect.top >= 0
                                        && a.rect.right <= w
                                        && a.rect.bottom <= h,
                                    "{tag}: hit {:?} {:?} outside {w}x{h}",
                                    a.action,
                                    a.rect
                                );
                                for b in &app.hits[i + 1..] {
                                    if a.layer != b.layer {
                                        continue;
                                    }
                                    let disjoint = a.rect.right <= b.rect.left
                                        || a.rect.left >= b.rect.right
                                        || a.rect.bottom <= b.rect.top
                                        || a.rect.top >= b.rect.bottom;
                                    assert!(
                                        disjoint,
                                        "{tag}: overlap {:?} ({:?}) vs {:?} ({:?}) at {w}x{h}",
                                        a.action, a.rect, b.action, b.rect
                                    );
                                }
                            }
                        };
                        assert_clean_hits(&app, "native");
                    }
                }
            }
        }
        app.prefs = true;
        app.width = app.px(1200);
        app.height = app.px(750);
        app.settings.sources = vec![PathBuf::from("sample")];
        let mut original = HashMap::new();
        for scroll in [0, 108, 324, 503, 216, 0] {
            app.prefs_scroll = scroll;
            app.edge = if scroll == 0 { 20. } else { 0. };
            let tree = app.view();
            for l in &tree {
                if matches!(l.key, 1 | PREFS_PAGE | 590 | 591) {
                    assert!(l.parent.is_none());
                } else {
                    assert_eq!(l.parent, Some(PREFS_PAGE));
                    assert_eq!(l.bounce, 0.);
                    assert!(!matches!(l.entry, Entry::Up));
                    assert_eq!(*original.entry(l.key).or_insert(l.bounds.1), l.bounds.1);
                }
            }
            let layer = |k| tree.iter().find(|l| l.key == k).unwrap();
            for n in 0..11 {
                let a = layer(530 + n).bounds;
                let b = layer(550 + n).bounds;
                assert_eq!(a.1 + a.3 / 2., b.1 + b.3 / 2.);
            }
        }
        app.prefs = false;

        // 3. Verify video playback still works cleanly
        let special_video = app
            .items
            .iter()
            .find(|i| {
                matches!(&i.source, Some(MediaSource::Video(p)) if p.to_string_lossy().contains('[') || p.to_string_lossy().contains('&'))
            })
            .or_else(|| {
                app.items
                    .iter()
                    .find(|i| matches!(i.source, Some(MediaSource::Video(_))))
            })
            .unwrap();
        let mut vp = Player::open(
            special_video.source.clone().unwrap(),
            app.shared_assets.clone(),
            true,
            &app.settings,
        )
        .unwrap();
        let mut got_frame = false;
        for _ in 0..70 {
            let _ = vp.step_render();
            std::thread::sleep(std::time::Duration::from_millis(35));
            if vp.frames() >= 3 {
                got_frame = true;
                break;
            }
        }
        assert!(
            got_frame,
            "special-char Steam video failed to produce frames"
        );
        drop(vp);

        drop(app);
        DestroyWindow(hwnd).unwrap();
        GdiplusShutdown(token);
        CoUninitialize();
    }
}
