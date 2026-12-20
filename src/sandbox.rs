//! Local workshop intake. The vault contains checked, independent data copies.
//! This is a file isolation layer, not a Windows process security boundary.
use crate::{
    library::{Isolation, Item, MediaSource},
    pkg::PkgArchive,
    settings::{self, Settings},
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Read, Seek, SeekFrom},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};
use windows::{
    core::HSTRING,
    Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, FILE_ATTRIBUTE_REPARSE_POINT},
};

const MAX_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const RESERVE: u64 = 1024 * 1024 * 1024;
const MAX_FILES: usize = 12_000;
static SERIAL: AtomicU64 = AtomicU64::new(0);
static INTAKE: Mutex<()> = Mutex::new(());
static ROOT_INIT: Mutex<()> = Mutex::new(());
static BASELINE_INIT: Mutex<()> = Mutex::new(());

pub fn directory(cfg: &Settings) -> Option<PathBuf> {
    cfg.isolation_parent
        .as_ref()
        .map(|p| p.join("FeatherWall-Isolation"))
        .or_else(|| settings::file("WorkshopIsolation").ok())
}

fn regular(path: &Path, dir: bool) -> Result<fs::Metadata, String> {
    let info = fs::symlink_metadata(path).map_err(|e| format!("无法读取资源：{e}"))?;
    if info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        || (dir && !info.is_dir())
        || (!dir && !info.is_file())
    {
        return Err("拒绝链接、重解析点或非普通文件".into());
    }
    Ok(info)
}

pub(crate) fn safe_relative(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path.components().all(|part| {
            let Component::Normal(name) = part else {
                return false;
            };
            let Some(name) = name.to_str() else {
                return false;
            };
            let device = name
                .split('.')
                .next()
                .unwrap_or("")
                .trim_end()
                .to_ascii_uppercase();
            !name.ends_with(['.', ' '])
                && !name.contains([':', '\0'])
                && !name.chars().any(char::is_control)
                && !matches!(
                    device.as_str(),
                    "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
                )
                && !(device.len() == 4
                    && (device.starts_with("COM") || device.starts_with("LPT"))
                    && device.as_bytes()[3].is_ascii_digit())
                && !device.ends_with(['¹', '²', '³'])
        })
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn executable(path: &Path) -> bool {
    matches!(
        extension(path).as_str(),
        "exe"
            | "dll"
            | "com"
            | "scr"
            | "msi"
            | "msp"
            | "bat"
            | "cmd"
            | "ps1"
            | "psm1"
            | "vbs"
            | "vbe"
            | "js"
            | "jse"
            | "wsf"
            | "wsh"
            | "hta"
            | "lnk"
            | "url"
            | "cpl"
            | "sys"
            | "reg"
            | "pif"
            | "jar"
            | "chm"
    )
}

fn allowed(path: &Path) -> bool {
    matches!(
        extension(path).as_str(),
        "pkg"
            | "json"
            | "tex"
            | "mdl"
            | "mat"
            | "png"
            | "jpg"
            | "jpeg"
            | "jfif"
            | "gif"
            | "bmp"
            | "tif"
            | "tiff"
            | "dds"
            | "tga"
            | "webp"
            | "mp4"
            | "m4v"
            | "mov"
            | "avi"
            | "wmv"
            | "mkv"
            | "webm"
            | "mp3"
            | "wav"
            | "ogg"
            | "flac"
            | "m4a"
            | "aac"
            | "ttf"
            | "otf"
            | "vert"
            | "frag"
            | "glsl"
            | "hlsl"
            | "txt"
    )
}

#[derive(Clone)]
struct Entry {
    src: PathBuf,
    rel: PathBuf,
    size: u64,
    stamp: u64,
}
impl Entry {
    fn new(src: &Path, rel: PathBuf) -> Result<Self, String> {
        if !safe_relative(&rel) || !allowed(&rel) {
            return Err("不支持的资源路径".into());
        }
        let info = regular(src, false)?;
        Ok(Self {
            src: src.to_path_buf(),
            rel,
            size: info.len(),
            stamp: info.last_write_time(),
        })
    }

    fn signature(&self) -> Value {
        json!([self.src, self.rel, self.size, self.stamp])
    }
}

struct Plan {
    files: Vec<Entry>,
    source: MediaSource,
    preview: Option<PathBuf>,
}
impl Plan {
    fn build(item: &Item) -> Result<Self, String> {
        let mut files = Vec::new();
        let source = match item.source.as_ref() {
            Some(MediaSource::Video(p)) => {
                let rel = Path::new("media")
                    .join("wallpaper")
                    .with_extension(extension(p));
                files.push(Entry::new(p, rel.clone())?);
                MediaSource::Video(rel)
            }
            Some(MediaSource::Photo(p)) => {
                let rel = Path::new("media")
                    .join("wallpaper")
                    .with_extension(extension(p));
                files.push(Entry::new(p, rel.clone())?);
                MediaSource::Photo(rel)
            }
            Some(MediaSource::Scene {
                dir,
                scene_file,
                packed,
            }) => {
                regular(dir, true)?;
                if !safe_relative(Path::new(scene_file))
                    || extension(Path::new(scene_file)) != "json"
                {
                    return Err("场景入口路径不安全".into());
                }
                walk(dir, dir, &mut files, 0)?;
                MediaSource::Scene {
                    dir: PathBuf::from("media"),
                    scene_file: scene_file.clone(),
                    packed: *packed,
                }
            }
            Some(MediaSource::Web { .. }) => {
                return Err("隔离模式禁止运行工坊网页及 JavaScript".into())
            }
            None => return Err("此项目没有可独立播放的媒体".into()),
        };
        let preview = match &item.image {
            Some(p) => {
                let rel = Path::new("cover").with_extension(extension(p));
                files.push(Entry::new(p, rel.clone())?);
                Some(rel)
            }
            None => None,
        };
        // Inspect the rest of a video project's directory without copying irrelevant files.
        if let Some(parent) = item.project.parent() {
            inspect_tree(parent, 0, &mut 0)?;
        }
        files.sort_by(|a, b| a.rel.cmp(&b.rel));
        let mut total = 0u64;
        for f in &files {
            total = total.checked_add(f.size).ok_or("资源尺寸异常")?;
        }
        if files.is_empty() || files.len() > MAX_FILES || total > MAX_BYTES {
            return Err("隔离项目太大，单项上限 4 GiB".into());
        }
        // Reject Windows case-insensitive destination collisions.
        let mut seen = std::collections::HashSet::new();
        if files
            .iter()
            .any(|f| !seen.insert(f.rel.to_string_lossy().to_lowercase()))
        {
            return Err("资源文件名冲突".into());
        }
        Ok(Self {
            files,
            source,
            preview,
        })
    }

    fn signature(&self) -> Value {
        Value::Array(self.files.iter().map(Entry::signature).collect())
    }

    fn snapshot(&self, item: &Item, root: &Path) -> PathBuf {
        let mut h = DefaultHasher::new();
        item.project.hash(&mut h);
        self.signature().to_string().hash(&mut h);
        root.join(format!("item-{:016x}", h.finish()))
    }

    fn ready(&self, item: &Item, path: &Path) -> Item {
        let mut out = item.clone();
        out.source = Some(match &self.source {
            MediaSource::Video(p) => MediaSource::Video(path.join(p)),
            MediaSource::Photo(p) => MediaSource::Photo(path.join(p)),
            MediaSource::Scene {
                dir,
                scene_file,
                packed,
            } => MediaSource::Scene {
                dir: path.join(dir),
                scene_file: scene_file.clone(),
                packed: *packed,
            },
            MediaSource::Web { .. } => unreachable!(),
        });
        out.video = match &out.source {
            Some(MediaSource::Video(p)) => Some(p.clone()),
            _ => None,
        };
        out.image = self.preview.as_ref().map(|p| path.join(p));
        out.isolation = Isolation::Verified;
        out.legacy_stamp = None;
        out
    }
}

fn inspect_tree(dir: &Path, depth: usize, count: &mut usize) -> Result<(), String> {
    if depth > 32 {
        return Err("资源目录过深".into());
    }
    regular(dir, true)?;
    for ent in fs::read_dir(dir).map_err(|e| format!("无法检查项目目录：{e}"))? {
        let path = ent.map_err(|e| e.to_string())?.path();
        *count += 1;
        if *count > MAX_FILES {
            return Err("资源文件数过多".into());
        }
        let info = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        if info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err("安全限制：项目含链接或重解析点".into());
        }
        if executable(&path) {
            return Err("安全限制：项目含可执行文件或脚本".into());
        }
        if info.is_dir() {
            inspect_tree(&path, depth + 1, count)?;
        }
    }
    Ok(())
}

fn walk(base: &Path, dir: &Path, out: &mut Vec<Entry>, depth: usize) -> Result<(), String> {
    if depth > 32 || out.len() > MAX_FILES {
        return Err("资源树超出限制".into());
    }
    regular(dir, true)?;
    for ent in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let p = ent.map_err(|e| e.to_string())?.path();
        let info = fs::symlink_metadata(&p).map_err(|e| e.to_string())?;
        if info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 || executable(&p) {
            return Err("安全限制：场景含链接、可执行文件或脚本".into());
        }
        if info.is_dir() {
            walk(base, &p, out, depth + 1)?;
        } else if allowed(&p) {
            let rel = p.strip_prefix(base).map_err(|_| "资源路径越界")?;
            out.push(Entry::new(&p, Path::new("media").join(rel))?);
        }
        if out.len() > MAX_FILES {
            return Err("文件过多".into());
        }
    }
    Ok(())
}

pub(crate) fn ensure_root(cfg: &Settings) -> Result<PathBuf, String> {
    let root = directory(cfg).ok_or("无法定位隔离目录")?;
    let parent = root.parent().ok_or("无效隔离目录")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let root = parent
        .canonicalize()
        .map_err(|e| e.to_string())?
        .join(root.file_name().ok_or("无效隔离目录")?);
    for original in crate::library::project_dirs() {
        if let Ok(original) = original.canonicalize() {
            if root.starts_with(&original) || original.starts_with(&root) {
                return Err("隔离目录不可放在 Steam 工坊资源内或其上级".into());
            }
        }
    }
    let _lock = ROOT_INIT.lock().map_err(|_| "隔离目录初始化中断")?;
    if !root.exists() {
        fs::create_dir(&root).map_err(|e| format!("无法创建隔离目录：{e}"))?;
    }
    regular(&root, true)?;
    let marker = root.join(".featherwall-vault");
    const MARKER: &[u8] = b"FeatherWall isolation v1\n";
    if !marker.exists() {
        if fs::read_dir(&root)
            .map_err(|e| e.to_string())?
            .next()
            .is_some()
        {
            return Err("该目录已包含其他文件，请选择不同位置".into());
        }
        use std::io::Write;
        OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&marker)
            .and_then(|mut f| f.write_all(MARKER))
            .map_err(|e| e.to_string())?;
    }
    if regular(&marker, false)?.len() != MARKER.len() as u64
        || fs::read(&marker).ok().as_deref() != Some(MARKER)
    {
        return Err("隔离目录标识无效".into());
    }
    Ok(root)
}

fn destination_stamps(plan: &Plan, base: &Path) -> Result<Value, String> {
    regular(base, true)?;
    let mut files = Vec::new();
    for entry in &plan.files {
        let p = base.join(&entry.rel);
        let mut cursor = base.to_path_buf();
        for part in entry.rel.parent().unwrap_or(Path::new("")).components() {
            cursor.push(part.as_os_str());
            regular(&cursor, true)?;
        }
        let info = regular(&p, false)?;
        if info.len() != entry.size {
            return Err("副本不完整".into());
        }
        files.push(json!([entry.rel, info.len(), info.last_write_time()]));
    }
    Ok(Value::Array(files))
}

fn cached(plan: &Plan, item: &Item, root: &Path) -> Option<Item> {
    let path = plan.snapshot(item, root);
    regular(&path, true).ok()?;
    let receipt = path.join("receipt.json");
    if regular(&receipt, false).ok()?.len() > 12 * 1024 * 1024 {
        return None;
    }
    let v: Value = serde_json::from_slice(&fs::read(receipt).ok()?).ok()?;
    if v["version"] != 1
        || v["source"] != plan.signature()
        || v["files"] != destination_stamps(plan, &path).ok()?
        || snapshot_inventory(&path).ok()? != v["files"]
    {
        return None;
    }
    Some(plan.ready(item, &path))
}

fn snapshot_inventory(base: &Path) -> Result<Value, String> {
    fn traverse(
        base: &Path,
        dir: &Path,
        files: &mut Vec<(PathBuf, u64, u64)>,
        depth: usize,
    ) -> Result<(), String> {
        if depth > 36 || files.len() > MAX_FILES {
            return Err("隔离副本结构异常".into());
        }
        regular(dir, true)?;
        for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
            let path = entry.map_err(|e| e.to_string())?.path();
            let relative = path.strip_prefix(base).map_err(|_| "副本路径越界")?;
            let info = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
            if info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
                || !safe_relative(relative)
            {
                return Err("隔离副本发现链接或非法路径".into());
            }
            if info.is_dir() {
                traverse(base, &path, files, depth + 1)?
            } else if relative != Path::new("receipt.json") {
                if !info.is_file() || !allowed(relative) {
                    return Err("隔离副本出现未批准文件".into());
                }
                files.push((relative.to_path_buf(), info.len(), info.last_write_time()));
            }
            if files.len() > MAX_FILES {
                return Err("隔离副本文件数异常".into());
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    traverse(base, base, &mut files, 0)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(json!(files))
}

pub fn verify(item: &Item, cfg: &Settings) -> Result<(), String> {
    if item.isolation != Isolation::Verified {
        return Err("尚未完成隔离检查".into());
    }
    let base = match &item.source {
        Some(MediaSource::Video(p) | MediaSource::Photo(p)) => p.parent().and_then(Path::parent),
        Some(MediaSource::Scene { dir, .. }) => dir.parent(),
        _ => None,
    }
    .ok_or("缺少隔离副本")?;
    let root = ensure_root(cfg)?;
    if base.parent() != Some(root.as_path())
        || !base
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("item-"))
    {
        return Err("副本不属于当前隔离目录".into());
    }
    regular(base, true)?;
    let receipt = base.join("receipt.json");
    if regular(&receipt, false)?.len() > 12 * 1024 * 1024 {
        return Err("隔离记录大小异常".into());
    }
    let v: Value = serde_json::from_slice(&fs::read(receipt).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    if v["version"] != 1 || v["files"] != snapshot_inventory(base)? {
        return Err("隔离副本已经改变，请刷新并重新检查原资源".into());
    }
    Ok(())
}

/// Validate a file or scene directory against its approved snapshot receipt.
/// The media broker uses this before granting a fresh AppContainer SID access.
pub fn verify_input(path: &Path, cfg: &Settings) -> Result<(), String> {
    let root = ensure_root(cfg)?;
    if !path.starts_with(&root) {
        return Err("输入不属于当前隔离库".into());
    }
    let base = path
        .ancestors()
        .find(|p| p.parent() == Some(root.as_path()))
        .ok_or("无效隔离资源")?;
    if !base
        .file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.starts_with("item-"))
    {
        return Err("未检查资源".into());
    }
    regular(base, true)?;
    let receipt = base.join("receipt.json");
    if regular(&receipt, false)?.len() > 12 * 1024 * 1024 {
        return Err("隔离记录异常".into());
    }
    let v: Value = serde_json::from_slice(&fs::read(receipt).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    if v["version"] != 1 || v["files"] != snapshot_inventory(base)? {
        return Err("隔离副本已改变".into());
    }
    let relative = path.strip_prefix(base).map_err(|_| "输入越界")?;
    if relative == Path::new("media") {
        regular(path, true)?;
        return Ok(());
    }
    if !safe_relative(relative)
        || !allowed(relative)
        || !v["files"].as_array().is_some_and(|files| {
            files
                .iter()
                .any(|f| f[0].as_str().map(Path::new) == Some(relative))
        })
    {
        return Err("该文件未获媒体访问授权".into());
    }
    regular(path, false)?;
    Ok(())
}

fn copy_entry(entry: &Entry, root: &Path) -> Result<(), String> {
    let src = regular(&entry.src, false)?;
    if src.len() != entry.size || src.last_write_time() != entry.stamp {
        return Err("工坊尚在下载或更新，请稍后重试".into());
    }
    let mut reader = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .custom_flags(0x00200000)
        .open(&entry.src)
        .map_err(|e| e.to_string())?;
    let opened = reader.metadata().map_err(|e| e.to_string())?;
    if opened.len() != entry.size
        || opened.last_write_time() != entry.stamp
        || opened.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
    {
        return Err("资源在打开时已变化".into());
    }
    let mut header = [0u8; 2];
    if reader.read(&mut header).map_err(|e| e.to_string())? == 2 && header == *b"MZ" {
        return Err("安全限制：发现伪装成媒体的 Windows 程序".into());
    }
    reader.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    let dest = root.join(&entry.rel);
    fs::create_dir_all(dest.parent().ok_or("无效副本路径")?).map_err(|e| e.to_string())?;
    let mut writer = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&dest)
        .map_err(|e| e.to_string())?;
    // Stream only the ordinary data stream. Never copy ADS, ACL or reparse metadata.
    let copied =
        io::copy(&mut reader.take(entry.size + 1), &mut writer).map_err(|e| e.to_string())?;
    let after = regular(&entry.src, false)?;
    if copied != entry.size || after.len() != entry.size || after.last_write_time() != entry.stamp {
        return Err("文件在复制过程中发生变化".into());
    }
    if extension(&dest) == "pkg" {
        let pkg = PkgArchive::open(&dest)?;
        for e in pkg.entries() {
            let name = Path::new(&e.path);
            if !safe_relative(name)
                || (executable(name) && !matches!(extension(name).as_str(), "js"))
            {
                return Err("安全限制：场景包包含越界路径或可执行内容".into());
            }
        }
    }
    Ok(())
}

fn defender() -> Option<PathBuf> {
    let mut versions: Vec<PathBuf> = fs::read_dir(
        PathBuf::from(std::env::var_os("ProgramData")?).join("Microsoft/Windows Defender/Platform"),
    )
    .ok()
    .into_iter()
    .flatten()
    .flatten()
    .map(|e| e.path())
    .collect();
    versions.sort();
    versions.reverse();
    versions
        .into_iter()
        .map(|p| p.join("MpCmdRun.exe"))
        .chain(
            std::env::var_os("ProgramFiles")
                .map(PathBuf::from)
                .map(|p| p.join("Windows Defender/MpCmdRun.exe")),
        )
        .find(|p| p.is_file())
}

fn scan_defender(path: &Path) -> Result<(), String> {
    let exe = defender().ok_or("无法找到 Microsoft Defender，资源未获批准")?;
    let mut child = Command::new(exe)
        .args(["-Scan", "-ScanType", "3", "-File"])
        .arg(path)
        .arg("-DisableRemediation")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x08000000)
        .spawn()
        .map_err(|e| format!("Defender 无法运行：{e}"))?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return if status.success() {
                Ok(())
            } else {
                Err("Defender 检查失败或发现风险，资源已拦截".into())
            };
        }
        if start.elapsed() >= Duration::from_secs(180) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Defender 检查超时，资源未获批准".into());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn free_bytes(root: &Path) -> Option<u64> {
    let mut free = 0u64;
    unsafe {
        GetDiskFreeSpaceExW(
            &HSTRING::from(root.as_os_str()),
            Some(&mut free),
            None,
            None,
        )
        .ok()?;
    }
    Some(free)
}

fn used_bytes(root: &Path, depth: usize) -> Result<u64, String> {
    if depth > 36 {
        return Err("隔离目录过深".into());
    }
    let mut total = 0u64;
    for e in fs::read_dir(root).map_err(|e| e.to_string())? {
        let e = e.map_err(|e| e.to_string())?;
        let p = e.path();
        let t = fs::symlink_metadata(&p).map_err(|e| e.to_string())?;
        if t.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err("隔离目录含重解析点".into());
        }
        let len = if t.is_dir() {
            used_bytes(&p, depth + 1)?
        } else {
            t.len()
        };
        total = total.checked_add(len).ok_or("空间统计溢出")?;
    }
    Ok(total)
}

// Only directories created by this intake invocation are cleaned.
struct Incoming(PathBuf);
impl Drop for Incoming {
    fn drop(&mut self) {
        if self.0.is_dir() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

pub fn prepare(item: &Item, cfg: &Settings) -> Result<Item, String> {
    prepare_with(item, cfg, scan_defender)
}

fn prepare_with(
    item: &Item,
    cfg: &Settings,
    scan: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<Item, String> {
    let _lock = INTAKE.lock().map_err(|_| "隔离任务已中断")?;
    let plan = Plan::build(item)?;
    let root = ensure_root(cfg)?;
    if let Some(ready) = cached(&plan, item, &root) {
        return Ok(ready);
    }
    let dest = plan.snapshot(item, &root);
    if dest.exists() {
        return Err("旧副本发生变化，请在隔离目录清理该副本后重试".into());
    }
    let bytes = plan.files.iter().map(|f| f.size).sum::<u64>();
    if bytes.saturating_add(used_bytes(&root, 0)?) > MAX_BYTES
        || free_bytes(&root).is_none_or(|n| n < bytes.saturating_add(RESERVE))
    {
        return Err("隔离目录空间不足（总计 4 GiB，上限内保留 1 GiB 系统空闲空间）".into());
    }
    let incoming_path = root.join(format!(
        "incoming-{}-{}",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&incoming_path).map_err(|e| e.to_string())?;
    let incoming = Incoming(incoming_path);
    for entry in &plan.files {
        copy_entry(entry, &incoming.0)?;
    }
    let before = destination_stamps(&plan, &incoming.0)?;
    scan(&incoming.0)?;
    if before != destination_stamps(&plan, &incoming.0)? {
        return Err("扫描期间资源改变".into());
    }
    if before != snapshot_inventory(&incoming.0)? {
        return Err("扫描期间出现额外文件".into());
    }
    let receipt = json!({"version":1,"source":plan.signature(),"files":before});
    fs::write(
        incoming.0.join("receipt.json"),
        serde_json::to_vec(&receipt).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    fs::rename(&incoming.0, &dest).map_err(|e| e.to_string())?;
    Ok(plan.ready(item, &dest))
}

// The first inventory only records existing projects; a subsequent inventory
// automatically imports new subscriptions or modified projects, within the vault quota.
pub fn catalog(items: &mut [Item], cfg: &Settings, active: impl Fn() -> bool) {
    let baseline = if matches!(
        std::env::args().nth(1).as_deref(),
        Some("--ui-isolated-apply" | "--ui-isolated-scene")
    ) {
        cfg.isolation_parent
            .as_ref()
            .map(|p| p.join("baseline-v2.json"))
    } else {
        settings::file("workshop-baseline-v2.json").ok()
    };
    catalog_with(items, cfg, baseline.as_deref(), active, prepare)
}

// Classify the media installed before the upgrade. This is a migration rule,
// not a malware certificate or a content hash.
fn installed_stamp(item: &Item) -> Option<String> {
    fn collect(
        dir: &Path,
        base: &Path,
        out: &mut Vec<(PathBuf, u64, u64, u64, u32)>,
        depth: u32,
    ) -> Option<()> {
        if depth > 32 || out.len() > MAX_FILES {
            return None;
        }
        for entry in fs::read_dir(dir).ok()? {
            let p = entry.ok()?.path();
            let m = fs::symlink_metadata(&p).ok()?;
            let rel = p.strip_prefix(base).ok()?.to_path_buf();
            out.push((
                rel,
                m.len(),
                m.creation_time(),
                m.last_write_time(),
                m.file_attributes(),
            ));
            if m.is_dir() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0 {
                collect(&p, base, out, depth + 1)?;
            }
        }
        Some(())
    }
    let dir = item.project.parent()?;
    let mut files = Vec::new();
    collect(dir, dir, &mut files, 0)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hash = DefaultHasher::new();
    files.hash(&mut hash);
    workshop_manifest(dir).hash(&mut hash);
    if let Some(source) = &item.source {
        let external = match source {
            MediaSource::Video(p) | MediaSource::Photo(p) => p.parent(),
            MediaSource::Scene { dir, .. } | MediaSource::Web { dir, .. } => Some(dir.as_path()),
        };
        if let Some(external) = external.filter(|p| *p != dir && !p.starts_with(dir)) {
            let mut deps = Vec::new();
            collect(external, external, &mut deps, 0)?;
            deps.sort_by(|a, b| a.0.cmp(&b.0));
            deps.hash(&mut hash);
            workshop_manifest(external).hash(&mut hash);
        }
    }
    Some(format!("{:016x}", hash.finish()))
}

fn workshop_manifest(dir: &Path) -> Option<String> {
    let item = dir.ancestors().find(|p| {
        p.parent()
            .and_then(Path::file_name)
            .is_some_and(|n| n == "431960")
    })?;
    let id = item.file_name()?.to_str()?;
    if !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let acf = item
        .parent()?
        .parent()?
        .parent()?
        .join("appworkshop_431960.acf");
    if fs::metadata(&acf).ok()?.len() > 8 * 1024 * 1024 {
        return None;
    }
    let text = fs::read_to_string(acf).ok()?;
    let mut section = false;
    let mut depth = 0i32;
    let mut current = "";
    for line in text.lines().map(str::trim) {
        if !section {
            if line == "\"WorkshopItemsInstalled\"" {
                section = true;
            }
            continue;
        }
        if line == "{" {
            depth += 1;
            continue;
        }
        if line == "}" {
            depth -= 1;
            if depth <= 0 {
                break;
            }
            if depth == 1 {
                current = "";
            }
            continue;
        }
        let mut fields = line.split('"');
        let Some(key) = fields.nth(1) else { continue };
        if depth == 1 {
            current = key;
        } else if depth == 2 && current == id && key == "manifest" {
            return fields.nth(1).map(str::to_owned);
        }
    }
    None
}

pub fn legacy_current(item: &Item) -> bool {
    item.isolation == Isolation::Unmanaged
        && item
            .legacy_stamp
            .as_ref()
            .is_some_and(|stamp| installed_stamp(item).as_ref() == Some(stamp))
}

fn catalog_with(
    items: &mut [Item],
    cfg: &Settings,
    baseline_path: Option<&Path>,
    active: impl Fn() -> bool,
    import: impl Fn(&Item, &Settings) -> Result<Item, String>,
) {
    if !cfg.workshop_isolation {
        return;
    }
    let fingerprints: BTreeMap<PathBuf, String> = items
        .iter()
        .filter(|i| i.workshop())
        .filter_map(|i| Some((i.project.clone(), installed_stamp(i)?)))
        .collect();
    if !active() {
        return;
    }
    let baseline_guard = BASELINE_INIT.lock().ok();
    let baseline: BTreeMap<PathBuf, String> =
        match baseline_path.filter(|_| baseline_guard.is_some()) {
            Some(path) if path.is_file() => fs::read(path)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default(),
            Some(path) if !fingerprints.is_empty() => {
                if serde_json::to_vec(&fingerprints)
                    .ok()
                    .is_some_and(|b| settings::replace(path, &b).is_ok())
                {
                    fingerprints.clone()
                } else {
                    BTreeMap::new()
                }
            }
            _ => BTreeMap::new(),
        };
    drop(baseline_guard);
    let root = ensure_root(cfg).ok();
    let index_path = root.as_ref().map(|p| p.join("inventory.json"));
    let old: Option<BTreeMap<PathBuf, String>> = index_path
        .as_ref()
        .and_then(|p| fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok());
    let mut next = BTreeMap::new();
    let mut queue = Vec::new();
    for (idx, item) in items.iter_mut().enumerate() {
        if !active() {
            return;
        }
        if !item.workshop() {
            continue;
        }
        if fingerprints
            .get(&item.project)
            .is_some_and(|stamp| baseline.get(&item.project) == Some(stamp))
        {
            item.isolation = Isolation::Unmanaged;
            item.legacy_stamp = fingerprints.get(&item.project).cloned();
            continue;
        }
        if matches!(item.source, Some(MediaSource::Web { .. })) {
            item.isolation = Isolation::Blocked("已阻止工坊网页脚本".into());
            continue;
        }
        match Plan::build(item) {
            Ok(plan) => {
                let mut hasher = DefaultHasher::new();
                plan.signature().to_string().hash(&mut hasher);
                let stamp = format!("{:016x}", hasher.finish());
                item.isolation = Isolation::Pending;
                if let Some(ready) = root.as_ref().and_then(|r| cached(&plan, item, r)) {
                    *item = ready;
                    next.insert(item.project.clone(), stamp);
                } else if old
                    .as_ref()
                    .is_some_and(|m| m.get(&item.project) != Some(&stamp))
                    && cfg.watch
                {
                    queue.push((idx, stamp));
                } else if old.is_none() && cfg.watch {
                    queue.push((idx, stamp));
                } else {
                    next.insert(item.project.clone(), stamp);
                }
            }
            Err(e) => item.isolation = Isolation::Blocked(e),
        }
    }
    // New arrivals copy automatically. Capacity failures remain pending for manual retry.
    for (idx, stamp) in queue {
        if !active() {
            return;
        }
        let item = &mut items[idx];
        if let Ok(verified) = import(item, cfg) {
            *item = verified;
        }
        next.insert(item.project.clone(), stamp);
    }
    if let Some(path) = index_path {
        if let Ok(bytes) = serde_json::to_vec(&next) {
            let _ = settings::replace(&path, &bytes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn temp(label: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "fw-isolate-{label}-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&p).unwrap();
        p
    }
    fn item(base: &Path, name: &str) -> Item {
        let dir = base.join(name);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("project.json"), "{}").unwrap();
        let video = dir.join("wallpaper.mp4");
        fs::write(&video, b"synthetic test media").unwrap();
        Item {
            name: name.into(),
            kind: "视频",
            project: dir.join("project.json"),
            source: Some(MediaSource::Video(video.clone())),
            video: Some(video),
            image: None,
            local_item: false,
            workshop_item: true,
            legacy_stamp: None,
            isolation: Isolation::Pending,
        }
    }
    #[test]
    fn copy_only_after_scan_and_reject_executable() {
        let base = temp("safety");
        let cfg = Settings {
            isolation_parent: Some(base.join("vault-parent")),
            ..Default::default()
        };
        let item = item(&base, "project");
        let original = item.video.clone().unwrap();
        assert!(prepare_with(&item, &cfg, |_| Err("mock detection".into())).is_err());
        let root = ensure_root(&cfg).unwrap();
        assert!(fs::read_dir(&root).unwrap().all(|p| !p
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("item-")));
        fs::write(item.project.parent().unwrap().join("payload.exe"), b"test").unwrap();
        assert!(prepare_with(&item, &cfg, |_| panic!("must not scan executable project")).is_err());
        fs::remove_file(item.project.parent().unwrap().join("payload.exe")).unwrap();
        let ready = prepare_with(&item, &cfg, |p| {
            assert!(p.join("media/wallpaper.mp4").is_file());
            Ok(())
        })
        .unwrap();
        verify(&ready, &cfg).unwrap();
        assert_eq!(ready.isolation, Isolation::Verified);
        let copy = ready.video.unwrap();
        assert_ne!(original, copy);
        assert_eq!(fs::read(&copy).unwrap(), fs::read(&original).unwrap());
        assert!(prepare_with(&item, &cfg, |_| panic!("checked cached copy")).is_ok());
        fs::write(&copy, b"changed and longer").unwrap();
        let mut changed = item.clone();
        changed.source = Some(MediaSource::Video(copy.clone()));
        changed.isolation = Isolation::Verified;
        assert!(verify(&changed, &cfg).is_err());
        assert!(prepare_with(&item, &cfg, |_| panic!(
            "changed cached copy must be blocked"
        ))
        .is_err());
        assert_eq!(fs::read(original).unwrap(), b"synthetic test media");
        assert!(!safe_relative(Path::new("..\\outside")));
        assert!(!safe_relative(Path::new("CON.txt")));
        assert!(!safe_relative(Path::new("a:stream")));
        fs::remove_dir_all(&base).unwrap();
    }
    #[test]
    fn automatically_imports_new_and_updated_projects() {
        let base = temp("catalog");
        let cfg = Settings {
            isolation_parent: Some(base.join("vault-parent")),
            ..Default::default()
        };
        let a = item(&base, "old");
        let b = item(&base, "new");
        let fake = |i: &Item, c: &Settings| prepare_with(i, c, |_| Ok(()));
        let mut first = [a.clone()];
        let baseline = base.join("baseline.json");
        catalog_with(
            &mut first,
            &cfg,
            Some(&baseline),
            || true,
            |_, _| panic!("old library must not be bulk copied"),
        );
        assert_eq!(first[0].isolation, Isolation::Unmanaged);
        assert!(legacy_current(&first[0]));
        let mut next = [a.clone(), b.clone()];
        catalog_with(&mut next, &cfg, Some(&baseline), || true, fake);
        assert_eq!(next[0].isolation, Isolation::Unmanaged);
        assert_eq!(next[1].isolation, Isolation::Verified);
        fs::write(a.video.as_ref().unwrap(), b"old item has now been updated").unwrap();
        assert!(!legacy_current(&first[0]));
        let mut after = [a, b];
        catalog_with(&mut after, &cfg, Some(&baseline), || true, fake);
        assert!(after.iter().all(|i| i.isolation == Isolation::Verified));
        fs::remove_dir_all(&base).unwrap();
    }
    #[test]
    fn preserves_existing_web_and_manual_imports() {
        let base = temp("legacy-web");
        let cfg = Settings {
            isolation_parent: Some(base.join("vault-parent")),
            ..Default::default()
        };
        let web = |name| {
            let mut entry = item(&base, name);
            let dir = entry.project.parent().unwrap().to_path_buf();
            fs::write(dir.join("index.html"), "<script>void 0</script>").unwrap();
            entry.source = Some(MediaSource::Web {
                dir,
                html_file: "index.html".into(),
            });
            entry
        };
        let old = web("old-web");
        let new = web("new-web");
        let mut manual = item(&base, "manual");
        manual.workshop_item = false;
        manual.local_item = true;
        manual.isolation = Isolation::Unmanaged;
        let baseline = base.join("baseline.json");
        let mut first = [old.clone(), manual.clone()];
        catalog_with(
            &mut first,
            &cfg,
            Some(&baseline),
            || true,
            |_, _| panic!("existing media"),
        );
        assert!(legacy_current(&first[0]));
        let mut next = [old, new, manual];
        catalog_with(
            &mut next,
            &cfg,
            Some(&baseline),
            || true,
            |_, _| panic!("must not execute web"),
        );
        assert_eq!(next[0].isolation, Isolation::Unmanaged);
        assert!(matches!(next[1].isolation, Isolation::Blocked(_)));
        assert_eq!(next[2].isolation, Isolation::Unmanaged);
        fs::remove_dir_all(&base).unwrap();
    }
    #[test]
    #[ignore = "requires a local Steam library, Defender, and interactive media session"]
    fn defender_and_isolated_playback() {
        use crate::{library, player::Player};
        use windows::Win32::{
            Graphics::GdiPlus::{GdiplusShutdown, GdiplusStartup, GdiplusStartupInput},
            System::Com::*,
        };
        let base = std::env::var_os("FEATHERWALL_ISOLATION_TEST_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| temp("defender"));
        fs::create_dir_all(&base).unwrap();
        let cfg = Settings {
            isolation_parent: Some(base.clone()),
            ..Default::default()
        };
        let (items, shared) = library::scan();
        let selected = items
            .iter()
            .filter(|i| matches!(i.source, Some(MediaSource::Video(_))))
            .filter(|i| Plan::build(i).is_ok())
            .min_by_key(|i| {
                i.video
                    .as_ref()
                    .and_then(|p| fs::metadata(p).ok())
                    .map(|m| m.len())
                    .unwrap_or(u64::MAX)
            })
            .expect("local native video available");
        let ready = prepare(selected, &cfg).expect("Defender verified native video");
        assert_eq!(ready.isolation, Isolation::Verified);
        assert_ne!(selected.video, ready.video);
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let mut token = 0;
            assert_eq!(
                GdiplusStartup(
                    &mut token,
                    &GdiplusStartupInput {
                        GdiplusVersion: 1,
                        ..Default::default()
                    },
                    std::ptr::null_mut()
                )
                .0,
                0
            );
            let mut p = Player::open(ready.source.unwrap(), shared.clone(), true, &cfg)
                .expect("open isolated video");
            for _ in 0..90 {
                let _ = p.step_render();
                if p.frames() >= 3 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(35));
            }
            assert!(p.frames() >= 3);
            drop(p);
            if let Some(item) = items.iter().find(|i| {
                i.project
                    .parent()
                    .and_then(Path::file_name)
                    .is_some_and(|s| s == "3720384777")
            }) {
                let ready = prepare(item, &cfg).expect("Defender verified target scene");
                let Some(MediaSource::Scene {
                    dir, scene_file, ..
                }) = ready.source
                else {
                    panic!("scene missing")
                };
                let scene = crate::scene::load_scene(&dir, &scene_file, shared, 64, 1024).unwrap();
                assert!(!scene.layers.is_empty());
            }
            GdiplusShutdown(token);
            CoUninitialize();
        }
    }
}
