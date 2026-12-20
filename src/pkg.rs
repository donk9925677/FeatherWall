use std::{
    collections::HashMap,
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
pub struct PkgEntry {
    pub path: String,
    pub offset: u64,
    pub length: u32,
}

#[derive(Clone, Debug)]
pub struct PkgArchive {
    file_path: PathBuf,
    data_start: u64,
    entries: Vec<PkgEntry>,
    index: HashMap<String, usize>,
}

fn read_u32_le<R: Read>(r: &mut R) -> Result<u32, String> {
    let mut buf = [0u8; 4];
    r.read_exact(&mut buf)
        .map_err(|e| format!("PKG 读取失败: {e}"))?;
    Ok(u32::from_le_bytes(buf))
}

fn norm_key(path: &str) -> String {
    path.trim_start_matches(['/', '\\', '.'])
        .replace('\\', "/")
        .to_ascii_lowercase()
}

impl PkgArchive {
    pub fn open(path: &Path) -> Result<Self, String> {
        let meta = fs::metadata(path).map_err(|e| format!("无法打开 PKG: {e}"))?;
        let file_len = meta.len();
        let mut f = File::open(path).map_err(|e| format!("无法读取 PKG: {e}"))?;

        let magic_len = read_u32_le(&mut f)?;
        if !(4..=32).contains(&magic_len) {
            return Err(format!("无效 PKG 魔数长度: {magic_len}"));
        }
        let mut magic = vec![0u8; magic_len as usize];
        f.read_exact(&mut magic)
            .map_err(|e| format!("读取 PKG 魔数失败: {e}"))?;
        if !magic.starts_with(b"PKGV") {
            return Err("不是有效的 Wallpaper Engine PKG 文件".into());
        }

        let count = read_u32_le(&mut f)?;
        if count > 50_000 {
            return Err(format!("PKG 条目数异常: {count}"));
        }
        let mut entries = Vec::with_capacity(count as usize);
        let mut index = HashMap::with_capacity(count as usize);

        for i in 0..count as usize {
            let plen = read_u32_le(&mut f)?;
            if plen == 0 || plen > 4096 {
                return Err(format!("PKG 条目路径长度异常: {plen}"));
            }
            let mut pbuf = vec![0u8; plen as usize];
            f.read_exact(&mut pbuf)
                .map_err(|e| format!("读取 PKG 路径失败: {e}"))?;
            let entry_path = String::from_utf8_lossy(&pbuf).into_owned();
            let offset = read_u32_le(&mut f)? as u64;
            let length = read_u32_le(&mut f)?;
            index.insert(norm_key(&entry_path), i);
            entries.push(PkgEntry {
                path: entry_path,
                offset,
                length,
            });
        }

        let data_start = f
            .stream_position()
            .map_err(|e| format!("获取 PKG 数据偏移失败: {e}"))?;
        for e in &entries {
            let end = data_start
                .checked_add(e.offset)
                .and_then(|v| v.checked_add(e.length as u64))
                .ok_or_else(|| "PKG 偏移溢出".to_string())?;
            if end > file_len {
                return Err(format!("PKG 条目 {} 超出文件范围", e.path));
            }
        }

        Ok(Self {
            file_path: path.to_path_buf(),
            data_start,
            entries,
            index,
        })
    }

    pub fn entries(&self) -> &[PkgEntry] {
        &self.entries
    }

    pub fn read(&self, rel: &str) -> Result<Vec<u8>, String> {
        let key = norm_key(rel);
        let &idx = self
            .index
            .get(&key)
            .ok_or_else(|| format!("PKG 中不存在 {rel}"))?;
        let e = &self.entries[idx];
        if e.length > 256 * 1024 * 1024 {
            return Err(format!("PKG 条目过大: {} ({} bytes)", e.path, e.length));
        }
        let mut f = File::open(&self.file_path).map_err(|err| format!("打开 PKG 失败: {err}"))?;
        f.seek(SeekFrom::Start(self.data_start + e.offset))
            .map_err(|err| format!("定位 PKG 失败: {err}"))?;
        let mut buf = vec![0u8; e.length as usize];
        f.read_exact(&mut buf)
            .map_err(|err| format!("读取 PKG 条目失败: {err}"))?;
        Ok(buf)
    }

    #[allow(dead_code)]
    pub fn contains(&self, rel: &str) -> bool {
        self.index.contains_key(&norm_key(rel))
    }
}

/// Unified read-only asset source supporting packed `scene.pkg`, unpacked scene folders,
/// and optional fallback to shared Wallpaper Engine assets directory.
pub struct AssetSource {
    pub root: PathBuf,
    pub pkg: Option<PkgArchive>,
    pub shared_assets: Option<PathBuf>,
}

impl AssetSource {
    pub fn open(project_dir: &Path, shared_assets: Option<PathBuf>) -> Result<Self, String> {
        let pkg_path = project_dir.join("scene.pkg");
        let pkg = if pkg_path.is_file() {
            Some(PkgArchive::open(&pkg_path)?)
        } else {
            None
        };
        Ok(Self {
            root: project_dir.to_path_buf(),
            pkg,
            shared_assets,
        })
    }

    pub fn read_bytes(&self, rel: &str) -> Option<Vec<u8>> {
        let clean = rel.trim_start_matches(['/', '\\']).replace('\\', "/");
        if !crate::sandbox::safe_relative(Path::new(&clean)) {
            return None;
        }
        if let Some(pkg) = &self.pkg {
            if let Ok(b) = pkg.read(&clean) {
                return Some(b);
            }
        }
        if let Some(local) = contained_file(&self.root, Path::new(&clean)) {
            if let Ok(b) = fs::read(local) {
                return Some(b);
            }
        }
        if let Some(shared) = &self.shared_assets {
            if let Some(p) = contained_file(shared, Path::new(&clean)) {
                if let Ok(b) = fs::read(p) {
                    return Some(b);
                }
            }
        }
        None
    }

    pub fn read_text(&self, rel: &str) -> Option<String> {
        let bytes = self.read_bytes(rel)?;
        let s = String::from_utf8_lossy(&bytes);
        Some(s.trim_start_matches('\u{feff}').to_owned())
    }

    pub fn list_matching(&self, prefix: &str, ext: &str) -> Vec<String> {
        let mut out = Vec::new();
        let pref = prefix.to_ascii_lowercase();
        let ext_l = ext.to_ascii_lowercase();
        if let Some(pkg) = &self.pkg {
            for e in pkg.entries() {
                let k = norm_key(&e.path);
                if k.starts_with(&pref) && k.ends_with(&ext_l) {
                    out.push(e.path.clone());
                }
            }
        }
        let dir = self.root.join(prefix.trim_end_matches('/'));
        if dir.is_dir() {
            collect_dir(&self.root, &dir, &ext_l, &mut out);
        }
        out.sort();
        out.dedup();
        out
    }

    #[allow(dead_code)]
    pub fn has_entry(&self, rel: &str) -> bool {
        let clean = rel.trim_start_matches(['/', '\\']).replace('\\', "/");
        if let Some(pkg) = &self.pkg {
            if pkg.contains(&clean) {
                return true;
            }
        }
        self.root.join(&clean).is_file()
    }
}

fn contained_file(root: &Path, rel: &Path) -> Option<PathBuf> {
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    if !crate::sandbox::safe_relative(rel) {
        return None;
    }
    let mut p = root.to_path_buf();
    for component in rel.components() {
        p.push(component.as_os_str());
        if fs::symlink_metadata(&p).ok()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return None;
        }
    }
    let real = p.canonicalize().ok()?;
    (real.is_file() && real.starts_with(root.canonicalize().ok()?)).then_some(real)
}

fn collect_dir(root: &Path, dir: &Path, ext_l: &str, out: &mut Vec<String>) {
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    if dir
        .strip_prefix(root)
        .ok()
        .is_none_or(|p| p.components().count() > 32)
    {
        return;
    }
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = entry.path();
        if fs::symlink_metadata(&p)
            .ok()
            .is_none_or(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0)
        {
            continue;
        }
        if p.is_dir() {
            collect_dir(root, &p, ext_l, out);
        } else if p.is_file() {
            let s = p.to_string_lossy().to_ascii_lowercase();
            if s.ends_with(ext_l) {
                if let Ok(rel) = p.strip_prefix(root) {
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
        }
    }
}

#[test]
fn roundtrip_pkg() {
    let dir = std::env::temp_dir().join(format!("fw-pkg-test-{}", std::process::id()));
    let _ = fs::create_dir_all(&dir);
    let pkg_path = dir.join("scene.pkg");
    let mut blob = Vec::new();
    let magic = b"PKGV0020";
    blob.extend_from_slice(&(magic.len() as u32).to_le_bytes());
    blob.extend_from_slice(magic);
    blob.extend_from_slice(&1u32.to_le_bytes());
    let name = b"scene.json";
    let payload = br#"{"hello":1}"#;
    blob.extend_from_slice(&(name.len() as u32).to_le_bytes());
    blob.extend_from_slice(name);
    blob.extend_from_slice(&0u32.to_le_bytes());
    blob.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    blob.extend_from_slice(payload);
    fs::write(&pkg_path, &blob).unwrap();

    let arc = PkgArchive::open(&pkg_path).unwrap();
    assert_eq!(arc.entries().len(), 1);
    assert_eq!(arc.read("SCENE.JSON").unwrap(), payload);

    let _ = fs::remove_file(&pkg_path);
    let _ = fs::remove_dir(&dir);
}
