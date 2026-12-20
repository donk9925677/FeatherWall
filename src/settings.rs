use serde_json::{json, Value};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use windows::{core::HSTRING, Win32::Storage::FileSystem::*};

const SCHEMA_VERSION: u64 = 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FitMode {
    Cover = 0,   // 铺满裁切（无黑边，推荐）
    Contain = 1, // 完整适应（保留原比例）
    Stretch = 2, // 拉伸填满
}

impl FitMode {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Contain,
            2 => Self::Stretch,
            _ => Self::Cover,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Cover => "铺满",
            Self::Contain => "适应",
            Self::Stretch => "拉伸",
        }
    }
    pub fn full_label(self) -> &'static str {
        match self {
            Self::Cover => "铺满裁切",
            Self::Contain => "完整适应",
            Self::Stretch => "拉伸填满",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutMode {
    Workbench = 0, // 方案 A：Win11 Fluent × Linear 三栏工作台
    Gallery = 1,   // 方案 B：Mac 极简沉浸画廊 + 悬浮抽屉
}

impl LayoutMode {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Gallery,
            _ => Self::Workbench,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub sources: Vec<PathBuf>,
    pub pictures: bool,
    pub videos: bool,
    pub watch: bool,
    pub covered: bool,
    pub workshop_isolation: bool,
    pub isolation_parent: Option<PathBuf>,
    pub muted: bool,
    pub volume: u8,
    pub compact: bool,
    pub close_to_tray: bool,
    pub sleep: bool,
    // 0.4.0+ aesthetic & performance preferences
    pub theme: u8,        // 0=午夜石墨, 1=云瓷白, 2=暖纸白, 3=深海蓝
    pub accent: u8,       // 0=冰川蓝, 1=星辰紫, 2=翡翠绿, 3=暖阳琥珀, 4=绯红玫瑰
    pub fit_mode: u8,     // 0=Cover, 1=Contain, 2=Stretch
    pub fps_cap: u8,      // 15, 24, 30, 60
    pub corner_style: u8, // 0=大圆角(12px), 1=轻圆角(8px), 2=利落直角(2px)
    pub grid_dense: bool, // false=舒展, true=紧凑
    pub low_priority: bool,
    pub scene_effects: bool, // true=启用场景特效, false=静谧原画
    // 0.5.0 dual big-tech layout preference
    pub layout_mode: u8,      // 0=方案 A 工作台模式, 1=方案 B 极简画廊模式
    pub gallery_drawer: bool, // 方案 B 右侧悬浮详情抽屉开关
    // 0.6.0 Apple-grade fluid motion preference
    pub smooth_motion: bool, // true=启用弹簧物理流畅动效, false=极速无动效
    pub follow_motion: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            sources: vec![],
            pictures: true,
            videos: true,
            watch: true,
            covered: true,
            workshop_isolation: true,
            isolation_parent: None,
            muted: false,
            volume: 35,
            compact: true,
            close_to_tray: false,
            sleep: true,
            theme: 0,
            accent: 0,
            fit_mode: 0,
            fps_cap: 30,
            corner_style: 0,
            grid_dense: false,
            low_priority: true,
            scene_effects: true,
            layout_mode: 1,
            gallery_drawer: false,
            smooth_motion: true,
            follow_motion: false,
        }
    }
}

pub fn file(name: &str) -> io::Result<PathBuf> {
    let root = std::env::var_os("LOCALAPPDATA").ok_or(io::ErrorKind::NotFound)?;
    Ok(Path::new(&root).join("FeatherWall").join(name))
}

pub fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    fs::create_dir_all(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&tmp, bytes)?;
    unsafe {
        MoveFileExW(
            &HSTRING::from(tmp.as_os_str()),
            &HSTRING::from(path.as_os_str()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
        .map_err(io::Error::other)
    }
}

impl Settings {
    pub fn load() -> Self {
        file("settings.json")
            .and_then(fs::read)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .map(Self::parse)
            .unwrap_or_default()
    }

    fn parse(v: Value) -> Self {
        let mut s = Self::default();
        macro_rules! flag {($($field:ident),*)=>{$(if let Some(b)=v[stringify!($field)].as_bool(){s.$field=b;})*}}
        flag!(
            pictures,
            videos,
            watch,
            covered,
            muted,
            compact,
            close_to_tray,
            sleep,
            grid_dense,
            low_priority,
            scene_effects,
            gallery_drawer,
            smooth_motion,
            follow_motion,
            workshop_isolation
        );
        s.isolation_parent =
            serde_json::from_value::<Option<PathBuf>>(v["isolation_parent"].clone())
                .ok()
                .flatten()
                .filter(|p| p.is_absolute());
        s.volume = v["volume"].as_u64().unwrap_or(s.volume as u64).min(100) as u8;
        s.theme = v["theme"].as_u64().unwrap_or(s.theme as u64).min(3) as u8;
        s.accent = v["accent"].as_u64().unwrap_or(s.accent as u64).min(4) as u8;
        s.fit_mode = v["fit_mode"].as_u64().unwrap_or(s.fit_mode as u64).min(2) as u8;
        let fps = v["fps_cap"].as_u64().unwrap_or(s.fps_cap as u64) as u8;
        s.fps_cap = match fps {
            15 | 24 | 30 | 60 => fps,
            _ => 30,
        };
        s.corner_style = v["corner_style"]
            .as_u64()
            .unwrap_or(s.corner_style as u64)
            .min(2) as u8;
        s.layout_mode = v["layout_mode"]
            .as_u64()
            .unwrap_or(s.layout_mode as u64)
            .min(1) as u8;
        s.sources = serde_json::from_value::<Vec<PathBuf>>(v["sources"].clone())
            .unwrap_or_default()
            .into_iter()
            .filter(|p| p.is_absolute())
            .collect();
        s
    }

    fn json(&self) -> Value {
        json!({
            "schema": SCHEMA_VERSION,
            "sources": self.sources,
            "pictures": self.pictures,
            "videos": self.videos,
            "watch": self.watch,
            "covered": self.covered,
            "workshop_isolation": self.workshop_isolation,
            "isolation_parent": self.isolation_parent,
            "muted": self.muted,
            "volume": self.volume,
            "compact": self.compact,
            "close_to_tray": self.close_to_tray,
            "sleep": self.sleep,
            "theme": self.theme,
            "accent": self.accent,
            "fit_mode": self.fit_mode,
            "fps_cap": self.fps_cap,
            "corner_style": self.corner_style,
            "grid_dense": self.grid_dense,
            "low_priority": self.low_priority,
            "scene_effects": self.scene_effects,
            "layout_mode": self.layout_mode,
            "gallery_drawer": self.gallery_drawer,
            "smooth_motion": self.smooth_motion,
            "follow_motion": self.follow_motion
        })
    }

    pub fn save(&self) -> io::Result<()> {
        replace(
            &file("settings.json")?,
            &serde_json::to_vec_pretty(&self.json())?,
        )
    }

    pub fn level(&self) -> u8 {
        if self.muted {
            0
        } else {
            self.volume
        }
    }

    pub fn fit(&self) -> FitMode {
        FitMode::from_u8(self.fit_mode)
    }

    pub fn layout_mode(&self) -> LayoutMode {
        LayoutMode::from_u8(self.layout_mode)
    }
}

#[test]
fn settings_roundtrip() {
    let s = Settings {
        muted: true,
        volume: 80,
        theme: 2,
        accent: 3,
        fit_mode: 1,
        fps_cap: 24,
        corner_style: 1,
        grid_dense: true,
        low_priority: false,
        layout_mode: 1,
        gallery_drawer: true,
        smooth_motion: false,
        sources: vec![std::env::temp_dir()],
        ..Default::default()
    };
    assert_eq!(s, Settings::parse(s.json()));
    assert_eq!(s.level(), 0);
    assert_eq!(s.layout_mode(), LayoutMode::Gallery);
    assert_eq!(
        Settings::parse(json!({"volume":900,"fps_cap":999,"layout_mode":9})).fps_cap,
        30
    );
    assert_eq!(Settings::parse(json!({"layout_mode":9})).layout_mode, 1);
    assert_eq!(Settings::parse(Value::Null), Settings::default());
    let migrated = Settings::parse(json!({"schema": 6, "guard": true}));
    assert!(migrated.workshop_isolation);
    assert!(migrated.json().get("guard").is_none());
    let file = std::env::temp_dir().join(format!("settings-fw-{}.json", std::process::id()));
    replace(&file, b"{}").unwrap();
    replace(&file, &serde_json::to_vec(&s.json()).unwrap()).unwrap();
    assert_eq!(
        Settings::parse(serde_json::from_slice(&fs::read(&file).unwrap()).unwrap()),
        s
    );
    fs::remove_file(file).unwrap();
}
