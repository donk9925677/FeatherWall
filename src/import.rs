use crate::{
    library::{self, Item},
    settings::Settings,
};
use std::{
    collections::HashSet,
    ffi::OsString,
    fs,
    os::windows::{ffi::OsStringExt, fs::MetadataExt},
    path::{Path, PathBuf},
};
use windows::{
    core::{w, Result, GUID, HSTRING, PWSTR},
    Win32::{
        Foundation::*,
        Storage::FileSystem::*,
        System::{Com::*, Threading::WaitForSingleObject},
        UI::Shell::{Common::COMDLG_FILTERSPEC, *},
    },
};

fn known(id: &GUID) -> Option<PathBuf> {
    unsafe {
        Some(take_path(
            SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None).ok()?,
        ))
    }
}
unsafe fn take_path(text: PWSTR) -> PathBuf {
    let path = PathBuf::from(OsString::from_wide(text.as_wide()));
    CoTaskMemFree(Some(text.0.cast()));
    path
}

pub unsafe fn choose(owner: HWND, folders: bool) -> Result<Vec<PathBuf>> {
    let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
    let mut opts =
        dialog.GetOptions()? | FOS_ALLOWMULTISELECT | FOS_FORCEFILESYSTEM | FOS_DONTADDTORECENT;
    if folders {
        opts |= FOS_PICKFOLDERS;
        dialog.SetTitle(w!("选择自动导入的文件夹（包含子文件夹）"))?;
    } else {
        opts |= FOS_FILEMUSTEXIST;
        dialog.SetTitle(w!("导入照片或视频"))?;
        dialog.SetFileTypes(&[COMDLG_FILTERSPEC{pszName:w!("照片和视频"),pszSpec:w!("*.jpg;*.jpeg;*.jfif;*.png;*.bmp;*.gif;*.tif;*.tiff;*.mp4;*.m4v;*.wmv;*.mov;*.avi;*.mkv;*.webm")}])?;
    }
    dialog.SetOptions(opts)?;
    dialog.Show(owner)?;
    let result = dialog.GetResults()?;
    let mut paths = vec![];
    for n in 0..result.GetCount()? {
        paths.push(take_path(
            result.GetItemAt(n)?.GetDisplayName(SIGDN_FILESYSPATH)?,
        ));
    }
    Ok(paths)
}

pub unsafe fn dropped(drop: HDROP) -> Vec<PathBuf> {
    let mut paths = vec![];
    for n in 0..DragQueryFileW(drop, u32::MAX, None) {
        let mut buf = vec![0; DragQueryFileW(drop, n, None) as usize + 1];
        let len = DragQueryFileW(drop, n, Some(&mut buf)) as usize;
        if len > 0 {
            paths.push(PathBuf::from(OsString::from_wide(&buf[..len])))
        }
    }
    DragFinish(drop);
    paths
}
pub fn roots(cfg: &Settings) -> Vec<PathBuf> {
    let mut dirs = cfg.sources.clone();
    for (on, id) in [
        (cfg.pictures, FOLDERID_Pictures),
        (cfg.videos, FOLDERID_Videos),
    ] {
        if on {
            dirs.extend(known(&id));
        }
    }
    dirs
}
fn kind(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" | "jpg" | "jpeg" | "jfif" | "gif" | "bmp" | "tif" | "tiff" => Some("照片"),
        "mp4" | "m4v" | "mov" | "avi" | "wmv" | "mkv" | "webm" => Some("视频"),
        _ => None,
    }
}
pub fn accept(path: &Path) -> bool {
    path.is_dir() || (path.is_file() && kind(path).is_some())
}
fn key(p: &Path) -> String {
    p.canonicalize()
        .unwrap_or_else(|_| p.to_path_buf())
        .to_string_lossy()
        .to_lowercase()
}
pub fn extend(items: &mut Vec<Item>, dirs: Vec<PathBuf>) {
    let mut seen: HashSet<String> = items
        .iter()
        .flat_map(|i| i.video.iter().chain(i.image.iter()))
        .map(|p| key(p))
        .collect();
    let mut stack = dirs;
    let first = items.len();
    while let Some(p) = stack.pop() {
        let Ok(meta) = p.symlink_metadata() else {
            continue;
        };
        if meta.is_dir() {
            if meta.file_attributes() & (FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_SYSTEM.0)
                != 0
                || !seen.insert(key(&p))
            {
                continue;
            }
            for entry in fs::read_dir(&p).into_iter().flatten().flatten() {
                if let Ok(t) = entry.file_type() {
                    if t.is_dir() || (t.is_file() && kind(&entry.path()).is_some()) {
                        stack.push(entry.path());
                    }
                }
            }
        } else if meta.is_file() {
            let Some(kind) = kind(&p) else { continue };
            if !seen.insert(key(&p)) {
                continue;
            }
            let source = if kind == "视频" {
                Some(library::MediaSource::Video(p.clone()))
            } else {
                Some(library::MediaSource::Photo(p.clone()))
            };
            items.push(Item {
                name: p
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                kind,
                video: (kind == "视频").then(|| p.clone()),
                image: (kind == "照片").then(|| p.clone()),
                source,
                local_item: true,
                workshop_item: false,
                legacy_stamp: None,
                isolation: library::Isolation::Unmanaged,
                project: p,
            });
        }
    }
    items[first..].sort_by_cached_key(|i| i.name.to_lowercase());
}

pub fn collect(cfg: &Settings) -> (Vec<Item>, Option<PathBuf>) {
    let (mut items, engine) = library::scan();
    extend(&mut items, roots(cfg));
    if cfg.workshop_isolation {
        // Avoid treating a watched workshop or vault as a trusted local import.
        let mut restricted: Vec<_> = library::project_dirs()
            .into_iter()
            .filter_map(|p| p.canonicalize().ok())
            .collect();
        if let Some(p) = crate::sandbox::directory(cfg).and_then(|p| p.canonicalize().ok()) {
            restricted.push(p);
        }
        items.retain(|i| {
            !i.local()
                || i.project
                    .canonicalize()
                    .ok()
                    .is_some_and(|p| !restricted.iter().any(|r| p.starts_with(r)))
        });
    }
    (items, engine)
}

#[derive(Default)]
pub struct Watch(Vec<HANDLE>);
impl Watch {
    pub fn new(cfg: &Settings) -> Self {
        let mut out = Self::default();
        if !cfg.watch {
            return out;
        }
        let mut seen = HashSet::new();
        for p in roots(cfg).into_iter().chain(library::project_dirs()) {
            if !p.is_dir() || !seen.insert(key(&p)) {
                continue;
            }
            unsafe {
                if let Ok(h) = FindFirstChangeNotificationW(
                    &HSTRING::from(p.as_os_str()),
                    true,
                    FILE_NOTIFY_CHANGE_FILE_NAME
                        | FILE_NOTIFY_CHANGE_DIR_NAME
                        | FILE_NOTIFY_CHANGE_LAST_WRITE,
                ) {
                    out.0.push(h);
                }
            }
        }
        out
    }
    pub fn changed(&self) -> bool {
        let mut dirty = false;
        for &h in &self.0 {
            unsafe {
                if WaitForSingleObject(h, 0) == WAIT_OBJECT_0 {
                    let _ = FindNextChangeNotification(h);
                    dirty = true;
                }
            }
        }
        dirty
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        for &h in &self.0 {
            unsafe {
                let _ = FindCloseChangeNotification(h);
            }
        }
    }
}

#[test]
fn discover_and_watch() {
    let dir = std::env::temp_dir().join(format!("feather-scan-{}", std::process::id()));
    let sub = dir.join("相册");
    fs::create_dir_all(&sub).unwrap();
    let watch = Watch::new(&Settings {
        sources: vec![dir.clone()],
        pictures: false,
        videos: false,
        ..Default::default()
    });
    for name in ["夏.jpg", "clip.MP4", "note.txt"] {
        fs::write(sub.join(name), b"x").unwrap();
    }
    assert!((0..30).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(20));
        watch.changed()
    }));
    let mut items = vec![];
    extend(
        &mut items,
        vec![dir.clone(), sub.clone(), sub.join("夏.jpg")],
    );
    assert_eq!(items.len(), 2);
    assert_eq!(items.iter().filter(|i| i.video.is_some()).count(), 1);
    drop(watch);
    for name in ["夏.jpg", "clip.MP4", "note.txt"] {
        fs::remove_file(sub.join(name)).unwrap();
    }
    fs::remove_dir(sub).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[test]
#[ignore = "local media folders"]
fn inventory_local() {
    let (all, _) = collect(&Settings::default());
    println!(
        "local photos={}, local videos={}, total={}",
        all.iter().filter(|i| i.kind == "照片").count(),
        all.iter()
            .filter(|i| i.local() && i.video.is_some())
            .count(),
        all.len()
    );
    assert!(all.iter().any(Item::local));
}
