use serde_json::Value;
use std::{
    fs,
    path::{Component, Path, PathBuf},
};
use windows::{core::w, Win32::System::Registry::*};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MediaSource {
    Video(PathBuf),
    Photo(PathBuf),
    Scene {
        dir: PathBuf,
        scene_file: String,
        packed: bool,
    },
    Web {
        dir: PathBuf,
        html_file: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Isolation {
    Unmanaged,
    Pending,
    Verified,
    Blocked(String),
}

#[derive(Clone, Debug)]
pub struct Item {
    pub name: String,
    pub kind: &'static str,
    pub project: PathBuf,
    pub video: Option<PathBuf>,
    pub image: Option<PathBuf>,
    pub source: Option<MediaSource>,
    pub local_item: bool,
    pub workshop_item: bool,
    pub legacy_stamp: Option<String>,
    pub isolation: Isolation,
}

impl Item {
    pub fn local(&self) -> bool {
        self.local_item
    }
    pub fn workshop(&self) -> bool {
        self.workshop_item
    }

    pub fn playable(&self) -> bool {
        self.source.is_some() && !matches!(self.isolation, Isolation::Blocked(_))
    }

    pub fn engine_badge(&self) -> &'static str {
        match self.isolation {
            Isolation::Pending => return "待隔离检查",
            Isolation::Verified => return "受限媒体沙盒",
            Isolation::Blocked(_) => return "安全限制",
            Isolation::Unmanaged => (),
        }
        match &self.source {
            Some(MediaSource::Video(_)) => "独立视频引擎",
            Some(MediaSource::Photo(_)) => "高清静态壁纸",
            Some(MediaSource::Scene { .. }) => "独立场景引擎",
            Some(MediaSource::Web { .. }) => "独立网页引擎",
            None => "静态预览",
        }
    }
}

pub fn project_dirs() -> Vec<PathBuf> {
    steam()
        .into_iter()
        .flat_map(|root| libraries(&root))
        .flat_map(|apps| {
            [
                apps.join("workshop/content/431960"),
                apps.join("common/wallpaper_engine/projects/myprojects"),
                apps.join("common/wallpaper_engine/projects/defaultprojects"),
            ]
        })
        .collect()
}

pub fn shared_assets_dir() -> Option<PathBuf> {
    let root = steam()?;
    for apps in libraries(&root) {
        let dir = apps.join("common/wallpaper_engine/assets");
        if dir.is_dir() {
            return Some(dir);
        }
    }
    None
}

fn steam() -> Option<PathBuf> {
    let mut buf = [0u16; 2048];
    let mut size = std::mem::size_of_val(&buf) as u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Valve\\Steam"),
            w!("SteamPath"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
        .ok()
        .ok()?;
    }
    Some(PathBuf::from(String::from_utf16_lossy(
        &buf[..buf.iter().position(|v| *v == 0)?],
    )))
}

fn libraries(root: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![root.join("steamapps")];
    let vdf = fs::read_to_string(dirs[0].join("libraryfolders.vdf")).unwrap_or_default();
    for line in vdf.lines() {
        let mut fields = line.split('"');
        if fields.nth(1) == Some("path") {
            if let Some(path) = fields.nth(1) {
                let dir = PathBuf::from(path.replace("\\\\", "\\")).join("steamapps");
                let key = |p: &Path| p.to_string_lossy().replace('/', "\\").to_lowercase();
                if dir.is_absolute() && !dirs.iter().any(|d| key(d) == key(&dir)) {
                    dirs.push(dir);
                }
            }
        }
    }
    dirs
}

const VIDEO_EXTS: &[&str] = &["mp4", "m4v", "wmv", "mov", "avi", "mkv", "webm"];
const IMAGE_EXTS: &[&str] = &["jpg", "jpeg", "png", "bmp", "gif", "jfif", "tif", "tiff"];

fn asset(dir: &Path, field: &Value, extensions: &[&str]) -> Option<PathBuf> {
    let raw = field.as_str()?;
    let rel = Path::new(raw);
    if raw.contains([':', '\0'])
        || !rel
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    let ext = rel.extension()?.to_str()?;
    if !extensions.iter().any(|s| s.eq_ignore_ascii_case(ext)) {
        return None;
    }
    let path = dir.join(rel);
    (path.is_file()
        && path
            .canonicalize()
            .ok()?
            .starts_with(dir.canonicalize().ok()?))
    .then_some(path)
}

fn find_largest_video(dir: &Path) -> Option<PathBuf> {
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| VIDEO_EXTS.iter().any(|v| v.eq_ignore_ascii_case(e)))
        })
        .max_by_key(|p| p.metadata().map(|m| m.len()).unwrap_or(0))
}

fn safe_rel_name(raw: &str) -> Option<String> {
    let p = Path::new(raw);
    if raw.is_empty()
        || raw.contains([':', '\0'])
        || !p
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    Some(raw.replace('\\', "/"))
}

fn parse(dir: &Path, workshop_root: Option<&Path>) -> Option<Item> {
    let project = dir.join("project.json");
    if project.metadata().ok()?.len() > 8 * 1024 * 1024 {
        return None;
    }
    let json = fs::read_to_string(&project).ok()?;
    let j: Value = serde_json::from_str(json.trim_start_matches('\u{feff}')).ok()?;
    let raw_type = j["type"].as_str().unwrap_or("").to_ascii_lowercase();
    let name: String = j["title"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(dir.file_name()?.to_str()?)
        .chars()
        .filter(|c| !c.is_control())
        .take(180)
        .collect();
    let image = asset(dir, &j["preview"], IMAGE_EXTS);

    let mut kind = match raw_type.as_str() {
        "video" => "视频",
        "web" => "网页",
        "scene" => "场景",
        _ => "其他",
    };
    let mut video = None;
    let mut source = None;

    match kind {
        "视频" => {
            video = asset(dir, &j["file"], VIDEO_EXTS).or_else(|| find_largest_video(dir));
            if let Some(v) = &video {
                source = Some(MediaSource::Video(v.clone()));
            }
        }
        "场景" => {
            let pkg = dir.join("scene.pkg");
            let file_str = j["file"]
                .as_str()
                .and_then(safe_rel_name)
                .unwrap_or_else(|| "scene.json".into());
            if pkg.is_file() {
                source = Some(MediaSource::Scene {
                    dir: dir.to_path_buf(),
                    scene_file: file_str,
                    packed: true,
                });
            } else if dir.join(&file_str).is_file() || dir.join("scene.json").is_file() {
                let sf = if dir.join(&file_str).is_file() {
                    file_str
                } else {
                    "scene.json".into()
                };
                source = Some(MediaSource::Scene {
                    dir: dir.to_path_buf(),
                    scene_file: sf,
                    packed: false,
                });
            }
        }
        "网页" => {
            let html = j["file"]
                .as_str()
                .and_then(safe_rel_name)
                .filter(|f| dir.join(f).is_file())
                .or_else(|| {
                    dir.join("index.html")
                        .is_file()
                        .then(|| "index.html".into())
                });
            if let Some(html_file) = html {
                source = Some(MediaSource::Web {
                    dir: dir.to_path_buf(),
                    html_file,
                });
            }
        }
        _ => {
            // Handle preset / dependency projects and untyped JSON scene defaults (e.g. audiophile/techno)
            if let Some(file_str) = j["file"].as_str().and_then(safe_rel_name) {
                if file_str.to_ascii_lowercase().ends_with(".json") && dir.join(&file_str).is_file()
                {
                    kind = "场景";
                    source = Some(MediaSource::Scene {
                        dir: dir.to_path_buf(),
                        scene_file: file_str,
                        packed: dir.join("scene.pkg").is_file(),
                    });
                } else if let Some(v) = asset(dir, &j["file"], VIDEO_EXTS) {
                    kind = "视频";
                    video = Some(v.clone());
                    source = Some(MediaSource::Video(v));
                }
            }
            if source.is_none() {
                if let (Some(dep), Some(ws)) = (j["dependency"].as_str(), workshop_root) {
                    if dep.chars().all(|c| c.is_ascii_digit()) {
                        let dep_dir = ws.join(dep);
                        if dep_dir.join("scene.pkg").is_file() {
                            kind = "场景";
                            source = Some(MediaSource::Scene {
                                dir: dep_dir,
                                scene_file: "scene.json".into(),
                                packed: true,
                            });
                        } else if let Some(v) = find_largest_video(&dep_dir) {
                            kind = "视频";
                            video = Some(v.clone());
                            source = Some(MediaSource::Video(v));
                        }
                    }
                }
            }
        }
    }

    let workshop_item = workshop_root.is_some_and(|root| {
        dir.parent() == Some(root)
            || match &source {
                Some(MediaSource::Video(p) | MediaSource::Photo(p)) => p.starts_with(root),
                Some(MediaSource::Scene { dir, .. } | MediaSource::Web { dir, .. }) => {
                    dir.starts_with(root)
                }
                None => false,
            }
    });
    Some(Item {
        name,
        kind,
        project,
        video,
        image,
        source,
        local_item: false,
        workshop_item,
        legacy_stamp: None,
        isolation: Isolation::Unmanaged,
    })
}

pub fn scan() -> (Vec<Item>, Option<PathBuf>) {
    let mut items = Vec::new();
    let shared = shared_assets_dir();
    if let Some(root) = steam() {
        for apps in libraries(&root) {
            let engine = apps.join("common/wallpaper_engine");
            let ws_dir = apps.join("workshop/content/431960");
            for (dir, ws_opt) in [
                (ws_dir.clone(), Some(ws_dir.as_path())),
                (engine.join("projects/myprojects"), Some(ws_dir.as_path())),
                (engine.join("projects/defaultprojects"), None),
            ] {
                for e in fs::read_dir(dir).into_iter().flatten().flatten() {
                    if let Some(item) = parse(&e.path(), ws_opt) {
                        items.push(item);
                    }
                }
            }
        }
    }
    items.sort_by_cached_key(|i| {
        let rank = match &i.source {
            Some(MediaSource::Video(_)) => 0,
            Some(MediaSource::Scene { .. }) => 1,
            Some(MediaSource::Web { .. }) => 2,
            Some(MediaSource::Photo(_)) => 3,
            None => 4,
        };
        (rank, i.name.to_lowercase(), i.project.clone())
    });
    items.dedup_by(|a, b| a.project == b.project);
    (items, shared)
}

pub fn matches(i: &Item, query: &str) -> bool {
    query.split_whitespace().all(|s| {
        i.name.to_lowercase().contains(&s.to_lowercase())
            || i.kind.contains(s)
            || i.engine_badge().contains(s)
            || i.project
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|id| id.to_string_lossy().contains(s))
    })
}

#[test]
fn local_project() {
    let dir = std::env::temp_dir().join(format!("fw-test-{}", std::process::id()));
    let _ = fs::create_dir_all(&dir);
    let write = |name: &str, body: &str| fs::write(dir.join(name), body).unwrap();
    write(
        "project.json",
        r#"{"title":"山 Lake","file":"clip.MP4","type":"Video","preview":"../outside.jpg"}"#,
    );
    write("clip.MP4", "");
    let item = parse(&dir, None).unwrap();
    assert!(item.video.is_some() && item.image.is_none());
    assert!(matches!(item.source, Some(MediaSource::Video(_))));
    assert!(matches(&item, "视频 lake 山"));
    assert!(!matches(&item, "场景"));
    assert!(asset(&dir, &Value::from("C:\\bad.mp4"), &["mp4"]).is_none());
    assert!(asset(&dir, &Value::from("..\\clip.MP4"), &["mp4"]).is_none());

    // Scene project test
    write(
        "project.json",
        r#"{"title":"MyScene","file":"scene.json","type":"scene"}"#,
    );
    write("scene.pkg", "PKGV0020");
    let scene_item = parse(&dir, None).unwrap();
    assert_eq!(scene_item.kind, "场景");
    assert!(matches!(
        scene_item.source,
        Some(MediaSource::Scene { packed: true, .. })
    ));

    // Web project test
    write(
        "project.json",
        r#"{"title":"MyWeb","file":"index.html","type":"web"}"#,
    );
    write("index.html", "<html></html>");
    let web_item = parse(&dir, None).unwrap();
    assert_eq!(web_item.kind, "网页");
    assert!(matches!(web_item.source, Some(MediaSource::Web { .. })));

    write("project.json", "{");
    assert!(parse(&dir, None).is_none());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "requires a local Steam library"]
fn inventory() {
    let (items, shared) = scan();
    let mut seen = std::collections::HashSet::new();
    assert!(items
        .iter()
        .all(|i| seen.insert(i.project.canonicalize().unwrap())));
    let videos = items
        .iter()
        .filter(|i| matches!(i.source, Some(MediaSource::Video(_))))
        .count();
    let scenes = items
        .iter()
        .filter(|i| matches!(i.source, Some(MediaSource::Scene { .. })))
        .count();
    let webs = items
        .iter()
        .filter(|i| matches!(i.source, Some(MediaSource::Web { .. })))
        .count();
    println!(
        "total={} videos={} scenes={} webs={} shared_assets={}",
        items.len(),
        videos,
        scenes,
        webs,
        shared.is_some()
    );
    assert!(videos > 0 && scenes > 0 && webs > 0);
}
