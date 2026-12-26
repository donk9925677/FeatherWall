//! Resolution-independent Direct2D vector icons and native 32-bit brand HICONs.
//! Zero dependency on Segoe Fluent Icons / Segoe MDL2 Assets or any system icon font.
use windows::Win32::{
    Graphics::Gdi::{
        CreateBitmap, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    },
    UI::WindowsAndMessaging::{
        CreateIconIndirect, DestroyIcon, GetSystemMetrics, HICON, ICONINFO, SM_CXICON, SM_CXSMICON,
        SM_CYICON, SM_CYSMICON,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    GridAll,
    Heart,
    HeartFilled,
    Video,
    Scene,
    Web,
    Photo,
    Folder,
    Import,
    Settings,
    Search,
    Refresh,
    Play,
    Pause,
    Stop,
    Volume,
    VolumeMute,
    Expand,
    Back,
    Close,
    PanelRight,
    Plus,
    Trash,
    Tray,
    ChevronLeft,
    ChevronRight,
    Gauge,
    Monitor,
    Sparkles,
    Shield,
    Layers,
}

#[derive(Clone, Copy, Debug)]
pub enum PathCmd {
    Move(f32, f32),
    Line(f32, f32),
    Quad(f32, f32, f32, f32),
    Cubic(f32, f32, f32, f32, f32, f32),
    Close,
}

#[derive(Clone, Copy, Debug)]
pub enum Prim {
    Line(f32, f32, f32, f32),
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        fill: bool,
    },
    Circle {
        cx: f32,
        cy: f32,
        r: f32,
        fill: bool,
    },
    Poly {
        pts: &'static [(f32, f32)],
        closed: bool,
        fill: bool,
    },
    Path {
        cmds: &'static [PathCmd],
        fill: bool,
    },
}

const HEART_PATH: &[PathCmd] = &[
    PathCmd::Move(12.0, 20.0),
    PathCmd::Cubic(4.4, 14.9, 3.0, 10.6, 5.2, 6.9),
    PathCmd::Cubic(6.9, 4.1, 10.6, 4.4, 12.0, 7.6),
    PathCmd::Cubic(13.4, 4.4, 17.1, 4.1, 18.8, 6.9),
    PathCmd::Cubic(21.0, 10.6, 19.6, 14.9, 12.0, 20.0),
    PathCmd::Close,
];

const FOLDER_PATH: &[PathCmd] = &[
    PathCmd::Move(3.0, 7.2),
    PathCmd::Quad(3.0, 5.2, 5.0, 5.2),
    PathCmd::Line(9.2, 5.2),
    PathCmd::Line(11.3, 7.6),
    PathCmd::Line(19.0, 7.6),
    PathCmd::Quad(21.0, 7.6, 21.0, 9.6),
    PathCmd::Line(21.0, 16.8),
    PathCmd::Quad(21.0, 18.8, 19.0, 18.8),
    PathCmd::Line(5.0, 18.8),
    PathCmd::Quad(3.0, 18.8, 3.0, 16.8),
    PathCmd::Close,
];

const IMPORT_DOC_PATH: &[PathCmd] = &[
    PathCmd::Move(6.5, 3.4),
    PathCmd::Line(13.6, 3.4),
    PathCmd::Line(18.6, 8.4),
    PathCmd::Line(18.6, 18.6),
    PathCmd::Quad(18.6, 20.6, 16.6, 20.6),
    PathCmd::Line(6.5, 20.6),
    PathCmd::Quad(4.5, 20.6, 4.5, 18.6),
    PathCmd::Line(4.5, 5.4),
    PathCmd::Quad(4.5, 3.4, 6.5, 3.4),
    PathCmd::Close,
];

const GEAR_PTS: &[(f32, f32)] = &[
    (18.28, 9.96),
    (21.06, 10.40),
    (21.06, 13.60),
    (18.28, 14.04),
    (16.90, 16.42),
    (17.91, 19.05),
    (15.15, 20.65),
    (13.37, 18.46),
    (10.63, 18.46),
    (8.85, 20.65),
    (6.09, 19.05),
    (7.10, 16.42),
    (5.72, 14.04),
    (2.94, 13.60),
    (2.94, 10.40),
    (5.72, 9.96),
    (7.10, 7.58),
    (6.09, 4.95),
    (8.85, 3.35),
    (10.63, 5.54),
    (13.37, 5.54),
    (15.15, 3.35),
    (17.91, 4.95),
    (16.90, 7.58),
];

const WEB_MERIDIAN_PATH: &[PathCmd] = &[
    PathCmd::Move(12.0, 3.2),
    PathCmd::Cubic(7.0, 7.0, 7.0, 17.0, 12.0, 20.8),
    PathCmd::Move(12.0, 3.2),
    PathCmd::Cubic(17.0, 7.0, 17.0, 17.0, 12.0, 20.8),
];

const REFRESH_ARC_PATH: &[PathCmd] = &[
    PathCmd::Move(19.0, 12.0),
    PathCmd::Cubic(19.0, 15.87, 15.87, 19.0, 12.0, 19.0),
    PathCmd::Cubic(8.13, 19.0, 5.0, 15.87, 5.0, 12.0),
    PathCmd::Cubic(5.0, 8.13, 8.13, 5.0, 12.0, 5.0),
    PathCmd::Cubic(13.86, 5.0, 15.64, 5.74, 16.95, 7.05),
];

const VOLUME_WAVE_INNER: &[PathCmd] = &[
    PathCmd::Move(14.5, 9.0),
    PathCmd::Quad(16.9, 12.0, 14.5, 15.0),
];

const VOLUME_WAVE_OUTER: &[PathCmd] = &[
    PathCmd::Move(16.9, 6.6),
    PathCmd::Quad(20.8, 12.0, 16.9, 17.4),
];

const TRAY_BASE_PATH: &[PathCmd] = &[
    PathCmd::Move(4.0, 14.2),
    PathCmd::Line(4.0, 17.8),
    PathCmd::Quad(4.0, 19.6, 5.8, 19.6),
    PathCmd::Line(18.2, 19.6),
    PathCmd::Quad(20.0, 19.6, 20.0, 17.8),
    PathCmd::Line(20.0, 14.2),
];

const GAUGE_ARC_PATH: &[PathCmd] = &[
    PathCmd::Move(5.07, 18.0),
    PathCmd::Cubic(4.37, 16.79, 4.0, 15.40, 4.0, 14.0),
    PathCmd::Cubic(4.0, 9.58, 7.58, 6.0, 12.0, 6.0),
    PathCmd::Cubic(16.42, 6.0, 20.0, 9.58, 20.0, 14.0),
    PathCmd::Cubic(20.0, 15.40, 19.63, 16.79, 18.93, 18.0),
];

const SPARKLE_MAIN_PATH: &[PathCmd] = &[
    PathCmd::Move(10.8, 4.0),
    PathCmd::Quad(10.8, 12.2, 18.8, 12.2),
    PathCmd::Quad(10.8, 12.2, 10.8, 20.4),
    PathCmd::Quad(10.8, 12.2, 2.8, 12.2),
    PathCmd::Quad(10.8, 12.2, 10.8, 4.0),
    PathCmd::Close,
];

const SPARKLE_SMALL_PATH: &[PathCmd] = &[
    PathCmd::Move(18.0, 3.6),
    PathCmd::Quad(18.0, 6.2, 20.6, 6.2),
    PathCmd::Quad(18.0, 6.2, 18.0, 8.8),
    PathCmd::Quad(18.0, 6.2, 15.4, 6.2),
    PathCmd::Quad(18.0, 6.2, 18.0, 3.6),
    PathCmd::Close,
];

const SHIELD_PATH: &[PathCmd] = &[
    PathCmd::Move(12.0, 3.2),
    PathCmd::Line(19.4, 6.0),
    PathCmd::Line(19.4, 11.4),
    PathCmd::Cubic(19.4, 16.1, 16.2, 19.2, 12.0, 20.9),
    PathCmd::Cubic(7.8, 19.2, 4.6, 16.1, 4.6, 11.4),
    PathCmd::Line(4.6, 6.0),
    PathCmd::Close,
];

impl Icon {
    #[cfg(test)]
    pub const ALL: [Icon; 31] = [
        Icon::GridAll,
        Icon::Heart,
        Icon::HeartFilled,
        Icon::Video,
        Icon::Scene,
        Icon::Web,
        Icon::Photo,
        Icon::Folder,
        Icon::Import,
        Icon::Settings,
        Icon::Search,
        Icon::Refresh,
        Icon::Play,
        Icon::Pause,
        Icon::Stop,
        Icon::Volume,
        Icon::VolumeMute,
        Icon::Expand,
        Icon::Back,
        Icon::Close,
        Icon::PanelRight,
        Icon::Plus,
        Icon::Trash,
        Icon::Tray,
        Icon::ChevronLeft,
        Icon::ChevronRight,
        Icon::Gauge,
        Icon::Monitor,
        Icon::Sparkles,
        Icon::Shield,
        Icon::Layers,
    ];

    /// Pure vector primitives authored on a 24x24 optical viewBox.
    pub fn primitives(self) -> &'static [Prim] {
        use Icon::*;
        match self {
            GridAll => &[
                Prim::Rect { x: 3.5, y: 3.5, w: 7.0, h: 7.0, r: 1.7, fill: false },
                Prim::Rect { x: 13.5, y: 3.5, w: 7.0, h: 7.0, r: 1.7, fill: false },
                Prim::Rect { x: 3.5, y: 13.5, w: 7.0, h: 7.0, r: 1.7, fill: false },
                Prim::Rect { x: 13.5, y: 13.5, w: 7.0, h: 7.0, r: 1.7, fill: false },
            ],
            Heart => &[Prim::Path { cmds: HEART_PATH, fill: false }],
            HeartFilled => &[Prim::Path { cmds: HEART_PATH, fill: true }],
            Video => &[
                Prim::Rect { x: 2.6, y: 6.2, w: 13.0, h: 11.6, r: 2.2, fill: false },
                Prim::Poly {
                    pts: &[(15.6, 10.0), (21.2, 7.2), (21.2, 16.8), (15.6, 14.0)],
                    closed: true,
                    fill: false,
                },
            ],
            Scene => &[
                Prim::Poly {
                    pts: &[
                        (12.0, 2.9),
                        (19.9, 7.4),
                        (19.9, 16.6),
                        (12.0, 21.1),
                        (4.1, 16.6),
                        (4.1, 7.4),
                    ],
                    closed: true,
                    fill: false,
                },
                Prim::Line(4.1, 7.4, 12.0, 12.0),
                Prim::Line(19.9, 7.4, 12.0, 12.0),
                Prim::Line(12.0, 12.0, 12.0, 21.1),
            ],
            Web => &[
                Prim::Circle { cx: 12.0, cy: 12.0, r: 8.8, fill: false },
                Prim::Line(3.2, 12.0, 20.8, 12.0),
                Prim::Path { cmds: WEB_MERIDIAN_PATH, fill: false },
            ],
            Photo => &[
                Prim::Rect { x: 3.0, y: 4.5, w: 18.0, h: 15.0, r: 2.3, fill: false },
                Prim::Circle { cx: 8.4, cy: 9.4, r: 1.5, fill: true },
                Prim::Poly {
                    pts: &[(4.2, 18.0), (9.2, 13.2), (12.0, 15.8), (16.0, 11.4), (20.2, 16.8)],
                    closed: false,
                    fill: false,
                },
            ],
            Folder => &[Prim::Path { cmds: FOLDER_PATH, fill: false }],
            Import => &[
                Prim::Path { cmds: IMPORT_DOC_PATH, fill: false },
                Prim::Poly {
                    pts: &[(13.4, 3.6), (13.4, 8.6), (18.4, 8.6)],
                    closed: false,
                    fill: false,
                },
                Prim::Line(11.5, 11.4, 11.5, 17.4),
                Prim::Line(8.5, 14.4, 14.5, 14.4),
            ],
            Settings => &[
                Prim::Poly { pts: GEAR_PTS, closed: true, fill: false },
                Prim::Circle { cx: 12.0, cy: 12.0, r: 3.1, fill: false },
            ],
            Search => &[
                Prim::Circle { cx: 10.6, cy: 10.6, r: 6.2, fill: false },
                Prim::Line(15.2, 15.2, 20.0, 20.0),
            ],
            Refresh => &[
                Prim::Path { cmds: REFRESH_ARC_PATH, fill: false },
                Prim::Poly {
                    pts: &[(16.95, 3.25), (16.95, 7.05), (13.15, 7.05)],
                    closed: false,
                    fill: false,
                },
            ],
            Play => &[Prim::Poly {
                pts: &[(7.2, 4.8), (19.0, 12.0), (7.2, 19.2)],
                closed: true,
                fill: true,
            }],
            Pause => &[
                Prim::Rect { x: 6.2, y: 5.0, w: 3.8, h: 14.0, r: 1.4, fill: true },
                Prim::Rect { x: 14.0, y: 5.0, w: 3.8, h: 14.0, r: 1.4, fill: true },
            ],
            Stop => &[Prim::Rect { x: 5.8, y: 5.8, w: 12.4, h: 12.4, r: 2.4, fill: true }],
            Volume => &[
                Prim::Poly {
                    pts: &[
                        (3.6, 9.4),
                        (7.6, 9.4),
                        (12.0, 5.6),
                        (12.0, 18.4),
                        (7.6, 14.6),
                        (3.6, 14.6),
                    ],
                    closed: true,
                    fill: false,
                },
                Prim::Path { cmds: VOLUME_WAVE_INNER, fill: false },
                Prim::Path { cmds: VOLUME_WAVE_OUTER, fill: false },
            ],
            VolumeMute => &[
                Prim::Poly {
                    pts: &[
                        (3.2, 9.4),
                        (7.2, 9.4),
                        (11.6, 5.6),
                        (11.6, 18.4),
                        (7.2, 14.6),
                        (3.2, 14.6),
                    ],
                    closed: true,
                    fill: false,
                },
                Prim::Line(15.2, 9.3, 20.6, 14.7),
                Prim::Line(20.6, 9.3, 15.2, 14.7),
            ],
            Expand => &[
                Prim::Poly {
                    pts: &[(14.2, 4.2), (19.8, 4.2), (19.8, 9.8)],
                    closed: false,
                    fill: false,
                },
                Prim::Line(19.6, 4.4, 13.8, 10.2),
                Prim::Poly {
                    pts: &[(9.8, 19.8), (4.2, 19.8), (4.2, 14.2)],
                    closed: false,
                    fill: false,
                },
                Prim::Line(4.4, 19.6, 10.2, 13.8),
            ],
            Back => &[
                Prim::Line(19.4, 12.0, 5.0, 12.0),
                Prim::Poly {
                    pts: &[(11.2, 5.8), (5.0, 12.0), (11.2, 18.2)],
                    closed: false,
                    fill: false,
                },
            ],
            Close => &[
                Prim::Line(6.2, 6.2, 17.8, 17.8),
                Prim::Line(17.8, 6.2, 6.2, 17.8),
            ],
            PanelRight => &[
                Prim::Rect { x: 3.2, y: 4.5, w: 17.6, h: 15.0, r: 2.3, fill: false },
                Prim::Line(14.5, 4.6, 14.5, 19.4),
            ],
            Plus => &[
                Prim::Line(12.0, 5.0, 12.0, 19.0),
                Prim::Line(5.0, 12.0, 19.0, 12.0),
            ],
            Trash => &[
                Prim::Line(4.5, 6.8, 19.5, 6.8),
                Prim::Poly {
                    pts: &[(9.0, 6.8), (9.0, 4.4), (15.0, 4.4), (15.0, 6.8)],
                    closed: false,
                    fill: false,
                },
                Prim::Poly {
                    pts: &[
                        (6.2, 6.8),
                        (7.1, 18.8),
                        (8.4, 20.0),
                        (15.6, 20.0),
                        (16.9, 18.8),
                        (17.8, 6.8),
                    ],
                    closed: false,
                    fill: false,
                },
                Prim::Line(10.2, 10.6, 10.4, 16.4),
                Prim::Line(13.8, 10.6, 13.6, 16.4),
            ],
            Tray => &[
                Prim::Line(12.0, 4.4, 12.0, 14.8),
                Prim::Poly {
                    pts: &[(7.8, 10.8), (12.0, 15.0), (16.2, 10.8)],
                    closed: false,
                    fill: false,
                },
                Prim::Path { cmds: TRAY_BASE_PATH, fill: false },
            ],
            ChevronLeft => &[Prim::Poly {
                pts: &[(14.8, 5.6), (8.4, 12.0), (14.8, 18.4)],
                closed: false,
                fill: false,
            }],
            ChevronRight => &[Prim::Poly {
                pts: &[(9.2, 5.6), (15.6, 12.0), (9.2, 18.4)],
                closed: false,
                fill: false,
            }],
            Gauge => &[
                Prim::Path { cmds: GAUGE_ARC_PATH, fill: false },
                Prim::Line(12.0, 14.2, 16.2, 9.8),
                Prim::Circle { cx: 12.0, cy: 14.2, r: 1.5, fill: true },
            ],
            Monitor => &[
                Prim::Rect { x: 3.0, y: 4.5, w: 18.0, h: 12.0, r: 2.0, fill: false },
                Prim::Line(12.0, 16.5, 12.0, 19.6),
                Prim::Line(8.0, 19.6, 16.0, 19.6),
            ],
            Sparkles => &[
                Prim::Path { cmds: SPARKLE_MAIN_PATH, fill: false },
                Prim::Path { cmds: SPARKLE_SMALL_PATH, fill: true },
            ],
            Shield => &[
                Prim::Path { cmds: SHIELD_PATH, fill: false },
                Prim::Poly {
                    pts: &[(8.9, 11.9), (11.2, 14.2), (15.4, 9.5)],
                    closed: false,
                    fill: false,
                },
            ],
            Layers => &[
                Prim::Poly {
                    pts: &[(12.0, 3.8), (20.2, 8.2), (12.0, 12.6), (3.8, 8.2)],
                    closed: true,
                    fill: false,
                },
                Prim::Poly {
                    pts: &[(3.8, 12.2), (12.0, 16.6), (20.2, 12.2)],
                    closed: false,
                    fill: false,
                },
                Prim::Poly {
                    pts: &[(3.8, 16.2), (12.0, 20.6), (20.2, 16.2)],
                    closed: false,
                    fill: false,
                },
            ],
        }
    }
}

/// Signed distance to a rounded box centered at (cx, cy) with half-size (hw, hh) and radius r.
fn sd_rounded_box(x: f32, y: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = (x - cx).abs() - hw + r;
    let qy = (y - cy).abs() - hh + r;
    let out_x = qx.max(0.0);
    let out_y = qy.max(0.0);
    (out_x * out_x + out_y * out_y).sqrt() + qx.max(qy).min(0.0) - r
}

/// Signed distance to a diamond (L1 rhombus) centered at (cx, cy) with half-axes (rx, ry).
fn sd_diamond(x: f32, y: f32, cx: f32, cy: f32, rx: f32, ry: f32) -> f32 {
    let dx = (x - cx).abs() / rx;
    let dy = (y - cy).abs() / ry;
    (dx + dy - 1.0) * rx.min(ry) * 0.7071
}

/// Rasterize FeatherWall's layered-diamond brand icon as straight BGRA (size x size, 4x4 SSAA).
pub fn render_app_icon_bgra(size: u32) -> Vec<u8> {
    let s = size.max(1);
    let sf = s as f32;
    let mut out = vec![0u8; (s as usize) * (s as usize) * 4];
    const SUB: usize = 4;
    let inv_sub = 1.0 / SUB as f32;
    let inv_samples = 1.0 / (SUB * SUB) as f32;
    let aa = (1.1 / sf).max(0.008);

    let cov = |d: f32| (0.5 - d / aa).clamp(0.0, 1.0);
    let blend = |dst: [f32; 4], rgb: [f32; 3], a: f32| -> [f32; 4] {
        let out_a = a + dst[3] * (1.0 - a);
        if out_a <= 1e-6 {
            return [0.0; 4];
        }
        [
            (rgb[0] * a + dst[0] * dst[3] * (1.0 - a)) / out_a,
            (rgb[1] * a + dst[1] * dst[3] * (1.0 - a)) / out_a,
            (rgb[2] * a + dst[2] * dst[3] * (1.0 - a)) / out_a,
            out_a,
        ]
    };

    for py in 0..s {
        for px in 0..s {
            let mut acc = [0.0f32; 4];
            for sy in 0..SUB {
                for sx in 0..SUB {
                    let u = (px as f32 + (sx as f32 + 0.5) * inv_sub) / sf;
                    let v = (py as f32 + (sy as f32 + 0.5) * inv_sub) / sf;

                    // Outer rounded squircle badge
                    let badge_d = sd_rounded_box(u, v, 0.5, 0.5, 0.45, 0.45, 0.21);
                    let badge_a = cov(badge_d);
                    if badge_a <= 0.0 {
                        continue;
                    }

                    // Smooth diagonal gradient (#2563EB -> #4F46E5) with subtle top glow
                    let t = (0.55 * u + 0.75 * v - 0.15).clamp(0.0, 1.0);
                    let glow = (1.0 - ((u - 0.32).powi(2) + (v - 0.18).powi(2)).sqrt() * 1.4)
                        .clamp(0.0, 1.0)
                        * 0.14;
                    let br = (37.0 + (79.0 - 37.0) * t) / 255.0 + glow * 0.45;
                    let bg = (99.0 + (70.0 - 99.0) * t) / 255.0 + glow * 0.65;
                    let bb = (235.0 + (229.0 - 235.0) * t) / 255.0 + glow * 0.90;
                    let mut c = [br.clamp(0.0, 1.0), bg.clamp(0.0, 1.0), bb.clamp(0.0, 1.0), badge_a];

                    // Subtle rim highlight inside top edge of badge
                    let rim = cov((badge_d + 0.025).abs() - 0.012) * (1.0 - v).clamp(0.0, 1.0) * 0.22;
                    if rim > 0.0 {
                        c = blend(c, [0.85, 0.93, 1.0], rim * badge_a);
                    }

                    // Three layered isometric diamonds (matching Icon::Layers brand mark)
                    let d_bot = sd_diamond(u, v, 0.5, 0.64, 0.31, 0.165);
                    let a_bot = cov(d_bot) * badge_a * 0.50;
                    if a_bot > 0.0 {
                        c = blend(c, [1.0, 1.0, 1.0], a_bot);
                    }

                    let d_mid = sd_diamond(u, v, 0.5, 0.51, 0.31, 0.165);
                    let a_mid = cov(d_mid) * badge_a * 0.74;
                    if a_mid > 0.0 {
                        c = blend(c, [1.0, 1.0, 1.0], a_mid);
                    }

                    let d_top = sd_diamond(u, v, 0.5, 0.38, 0.31, 0.165);
                    let a_top = cov(d_top) * badge_a;
                    if a_top > 0.0 {
                        c = blend(c, [1.0, 1.0, 1.0], a_top);
                    }

                    // Accumulate premultiplied for correct supersample averaging
                    acc[0] += c[0] * c[3];
                    acc[1] += c[1] * c[3];
                    acc[2] += c[2] * c[3];
                    acc[3] += c[3];
                }
            }
            let a = acc[3] * inv_samples;
            let idx = ((py * s + px) * 4) as usize;
            if a > 1e-6 {
                let inv_a = 1.0 / acc[3];
                out[idx] = (acc[2] * inv_a * 255.0).round().clamp(0.0, 255.0) as u8;
                out[idx + 1] = (acc[1] * inv_a * 255.0).round().clamp(0.0, 255.0) as u8;
                out[idx + 2] = (acc[0] * inv_a * 255.0).round().clamp(0.0, 255.0) as u8;
                out[idx + 3] = (a * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// Build a WORD-aligned 1bpp AND mask for Win32 `CreateBitmap` (bit 1 = transparent, 0 = opaque).
pub fn mask_bits_from_bgra(bgra: &[u8], size: u32) -> Vec<u8> {
    let s = size as usize;
    let row_bytes = s.div_ceil(16) * 2;
    let mut mask = vec![0xffu8; row_bytes * s];
    for y in 0..s {
        for x in 0..s {
            let alpha = bgra[(y * s + x) * 4 + 3];
            if alpha > 0 {
                mask[y * row_bytes + x / 8] &= !(0x80u8 >> (x & 7));
            }
        }
    }
    mask
}

unsafe fn create_hicon(size: i32) -> Option<HICON> {
    let s = size.clamp(16, 256) as u32;
    let bgra = render_app_icon_bgra(s);
    let mask = mask_bits_from_bgra(&bgra, s);

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: s as i32,
            biHeight: -(s as i32), // top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let dc = CreateCompatibleDC(None);
    if dc.is_invalid() {
        return None;
    }
    let mut bits = std::ptr::null_mut();
    let hbm_color = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok();
    let _ = DeleteDC(dc);
    let hbm_color = hbm_color?;
    if bits.is_null() {
        let _ = DeleteObject(hbm_color);
        return None;
    }
    std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits.cast::<u8>(), bgra.len());

    let hbm_mask = CreateBitmap(s as i32, s as i32, 1, 1, Some(mask.as_ptr().cast()));
    if hbm_mask.0.is_null() {
        let _ = DeleteObject(hbm_color);
        return None;
    }

    let info = ICONINFO {
        fIcon: true.into(),
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: hbm_mask,
        hbmColor: hbm_color,
    };
    let hicon = CreateIconIndirect(&info).ok();
    let _ = DeleteObject(hbm_mask);
    let _ = DeleteObject(hbm_color);
    hicon.filter(|h| !h.0.is_null())
}

/// Owned pair of big (titlebar/Alt+Tab/taskbar) and small (caption/tray) HICON handles.
pub struct AppIcons {
    pub big: HICON,
    pub small: HICON,
}

impl AppIcons {
    pub unsafe fn create() -> Option<Self> {
        let big_px = GetSystemMetrics(SM_CXICON).max(GetSystemMetrics(SM_CYICON)).max(32);
        let small_px = GetSystemMetrics(SM_CXSMICON)
            .max(GetSystemMetrics(SM_CYSMICON))
            .max(16);
        let big = create_hicon(big_px)?;
        let Some(small) = create_hicon(small_px) else {
            let _ = DestroyIcon(big);
            return None;
        };
        Some(Self { big, small })
    }
}

impl Drop for AppIcons {
    fn drop(&mut self) {
        unsafe {
            if !self.big.0.is_null() {
                let _ = DestroyIcon(self.big);
            }
            if !self.small.0.is_null() {
                let _ = DestroyIcon(self.small);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_pt(icon: Icon, x: f32, y: f32) {
        assert!(
            x.is_finite() && y.is_finite() && (0.0..=24.0).contains(&x) && (0.0..=24.0).contains(&y),
            "{icon:?}: point ({x}, {y}) outside 24x24 viewBox"
        );
    }

    fn dist_seg(px: f32, py: f32, x0: f32, y0: f32, x1: f32, y1: f32) -> f32 {
        let dx = x1 - x0;
        let dy = y1 - y0;
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 1e-6 {
            (((px - x0) * dx + (py - y0) * dy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let cx = x0 + dx * t;
        let cy = y0 + dy * t;
        ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
    }

    /// Minimal software coverage check for unit tests (proves every icon renders visible centered ink).
    fn raster_ink_bounds(icon: Icon) -> (usize, f32, f32, f32, f32) {
        let mut count = 0usize;
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (24.0f32, 24.0f32, 0.0f32, 0.0f32);
        let mut segs: Vec<(f32, f32, f32, f32)> = Vec::new();
        let mut circles: Vec<(f32, f32, f32, bool)> = Vec::new();
        let mut rects: Vec<(f32, f32, f32, f32, bool)> = Vec::new();

        for &prim in icon.primitives() {
            match prim {
                Prim::Line(x0, y0, x1, y1) => segs.push((x0, y0, x1, y1)),
                Prim::Rect { x, y, w, h, fill, .. } => {
                    if fill {
                        rects.push((x, y, w, h, true));
                    } else {
                        segs.extend([
                            (x, y, x + w, y),
                            (x + w, y, x + w, y + h),
                            (x + w, y + h, x, y + h),
                            (x, y + h, x, y),
                        ]);
                    }
                }
                Prim::Circle { cx, cy, r, fill } => circles.push((cx, cy, r, fill)),
                Prim::Poly { pts, closed, .. } => {
                    for w in pts.windows(2) {
                        segs.push((w[0].0, w[0].1, w[1].0, w[1].1));
                    }
                    if closed && pts.len() >= 2 {
                        let a = pts[pts.len() - 1];
                        let b = pts[0];
                        segs.push((a.0, a.1, b.0, b.1));
                    }
                }
                Prim::Path { cmds, .. } => {
                    let (mut cur, mut start) = ((0.0, 0.0), (0.0, 0.0));
                    for &cmd in cmds {
                        match cmd {
                            PathCmd::Move(x, y) => {
                                cur = (x, y);
                                start = cur;
                            }
                            PathCmd::Line(x, y) => {
                                segs.push((cur.0, cur.1, x, y));
                                cur = (x, y);
                            }
                            PathCmd::Quad(cx, cy, x, y) => {
                                let p0 = cur;
                                for i in 1..=8 {
                                    let t = i as f32 / 8.0;
                                    let mt = 1.0 - t;
                                    let nx = mt * mt * p0.0 + 2.0 * mt * t * cx + t * t * x;
                                    let ny = mt * mt * p0.1 + 2.0 * mt * t * cy + t * t * y;
                                    segs.push((cur.0, cur.1, nx, ny));
                                    cur = (nx, ny);
                                }
                            }
                            PathCmd::Cubic(c1x, c1y, c2x, c2y, x, y) => {
                                let p0 = cur;
                                for i in 1..=10 {
                                    let t = i as f32 / 10.0;
                                    let mt = 1.0 - t;
                                    let nx = mt * mt * mt * p0.0
                                        + 3.0 * mt * mt * t * c1x
                                        + 3.0 * mt * t * t * c2x
                                        + t * t * t * x;
                                    let ny = mt * mt * mt * p0.1
                                        + 3.0 * mt * mt * t * c1y
                                        + 3.0 * mt * t * t * c2y
                                        + t * t * t * y;
                                    segs.push((cur.0, cur.1, nx, ny));
                                    cur = (nx, ny);
                                }
                            }
                            PathCmd::Close => {
                                segs.push((cur.0, cur.1, start.0, start.1));
                                cur = start;
                            }
                        }
                    }
                }
            }
        }

        for py in 0..24 {
            for px in 0..24 {
                let x = px as f32 + 0.5;
                let y = py as f32 + 0.5;
                let hit = segs.iter().any(|&(x0, y0, x1, y1)| dist_seg(x, y, x0, y0, x1, y1) <= 1.0)
                    || circles.iter().any(|&(cx, cy, r, fill)| {
                        let d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
                        if fill { d <= r } else { (d - r).abs() <= 1.0 }
                    })
                    || rects.iter().any(|&(rx, ry, rw, rh, _)| {
                        x >= rx && x <= rx + rw && y >= ry && y <= ry + rh
                    });
                if hit {
                    count += 1;
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                }
            }
        }
        (count, min_x, min_y, max_x, max_y)
    }

    #[test]
    fn all_icons_have_valid_bounded_primitives() {
        assert_eq!(Icon::ALL.len(), 31);
        for (i, &a) in Icon::ALL.iter().enumerate() {
            for &b in &Icon::ALL[i + 1..] {
                assert_ne!(a, b, "duplicate icon in Icon::ALL");
            }
            let prims = a.primitives();
            assert!(!prims.is_empty(), "{a:?} has no primitives");
            for &prim in prims {
                match prim {
                    Prim::Line(x0, y0, x1, y1) => {
                        check_pt(a, x0, y0);
                        check_pt(a, x1, y1);
                        assert!((x1 - x0).hypot(y1 - y0) > 0.5, "{a:?}: degenerate line");
                    }
                    Prim::Rect { x, y, w, h, r, .. } => {
                        assert!(w > 0.0 && h > 0.0 && r >= 0.0, "{a:?}: invalid rect");
                        check_pt(a, x, y);
                        check_pt(a, x + w, y + h);
                    }
                    Prim::Circle { cx, cy, r, .. } => {
                        assert!(r > 0.0, "{a:?}: invalid circle radius");
                        check_pt(a, cx - r, cy - r);
                        check_pt(a, cx + r, cy + r);
                    }
                    Prim::Poly { pts, closed, fill } => {
                        assert!(
                            pts.len() >= if closed || fill { 3 } else { 2 },
                            "{a:?}: too few poly points"
                        );
                        for &(x, y) in pts {
                            check_pt(a, x, y);
                        }
                    }
                    Prim::Path { cmds, fill } => {
                        assert!(matches!(cmds.first(), Some(PathCmd::Move(_, _))), "{a:?}: path must start with Move");
                        assert!(cmds.len() >= if fill { 3 } else { 2 }, "{a:?}: path too short");
                        for &cmd in cmds {
                            match cmd {
                                PathCmd::Move(x, y) | PathCmd::Line(x, y) => check_pt(a, x, y),
                                PathCmd::Quad(cx, cy, x, y) => {
                                    check_pt(a, cx, cy);
                                    check_pt(a, x, y);
                                }
                                PathCmd::Cubic(c1x, c1y, c2x, c2y, x, y) => {
                                    check_pt(a, c1x, c1y);
                                    check_pt(a, c2x, c2y);
                                    check_pt(a, x, y);
                                }
                                PathCmd::Close => {}
                            }
                        }
                    }
                }
            }
            let (ink, min_x, min_y, max_x, max_y) = raster_ink_bounds(a);
            assert!(ink >= 15, "{a:?}: too few rasterized ink pixels ({ink})");
            let cx = (min_x + max_x) * 0.5;
            let cy = (min_y + max_y) * 0.5;
            assert!(
                (cx - 12.0).abs() <= 3.5 && (cy - 12.0).abs() <= 3.5,
                "{a:?}: optically off-center ({cx:.1}, {cy:.1})"
            );
        }
    }

    #[test]
    fn app_icon_has_visible_alpha_and_transparent_corners() {
        for size in [16u32, 24, 32, 48, 64] {
            let bgra = render_app_icon_bgra(size);
            assert_eq!(bgra.len(), (size as usize) * (size as usize) * 4);
            let opaque_count = bgra.chunks_exact(4).filter(|p| p[3] >= 200).count();
            assert!(
                opaque_count > (size as usize * size as usize) / 2,
                "size={size}: too few opaque pixels ({opaque_count})"
            );
            // Rounded outer corner must be transparent
            assert_eq!(bgra[3], 0, "size={size}: top-left corner should be transparent");
            // Center of top diamond should be bright crisp white
            let c = ((size / 2) * size + (size / 2)) as usize * 4;
            assert!(
                bgra[c] >= 230 && bgra[c + 1] >= 230 && bgra[c + 2] >= 230 && bgra[c + 3] == 255,
                "size={size}: center pixel should be bright opaque white, got {:?}",
                &bgra[c..c + 4]
            );
            let mask = mask_bits_from_bgra(&bgra, size);
            let row_bytes = (size as usize).div_ceil(16) * 2;
            assert_eq!(mask.len(), row_bytes * size as usize);
            // Corner bit = 1 (transparent), center bit = 0 (opaque)
            assert_ne!(mask[0] & 0x80, 0, "size={size}: mask corner must be transparent");
            let mid_y = (size / 2) as usize;
            let mid_x = (size / 2) as usize;
            assert_eq!(
                mask[mid_y * row_bytes + mid_x / 8] & (0x80 >> (mid_x & 7)),
                0,
                "size={size}: mask center must be opaque"
            );
        }
    }

    #[test]
    fn native_hicon_creation_succeeds() {
        use windows::Win32::Graphics::Gdi::{GetObjectW, BITMAP};
        use windows::Win32::UI::WindowsAndMessaging::GetIconInfo;
        unsafe {
            let icons = AppIcons::create().expect("AppIcons::create failed");
            for hicon in [icons.big, icons.small] {
                assert!(!hicon.0.is_null());
                let mut info = ICONINFO::default();
                GetIconInfo(hicon, &mut info).expect("GetIconInfo failed");
                assert!(info.fIcon.as_bool());
                let mut color_bm = BITMAP::default();
                let mut mask_bm = BITMAP::default();
                let cb = GetObjectW(
                    info.hbmColor,
                    std::mem::size_of::<BITMAP>() as i32,
                    Some((&mut color_bm as *mut BITMAP).cast()),
                );
                let mb = GetObjectW(
                    info.hbmMask,
                    std::mem::size_of::<BITMAP>() as i32,
                    Some((&mut mask_bm as *mut BITMAP).cast()),
                );
                let _ = DeleteObject(info.hbmColor);
                let _ = DeleteObject(info.hbmMask);
                assert!(cb > 0 && mb > 0);
                assert_eq!(color_bm.bmBitsPixel, 32);
                assert_eq!(mask_bm.bmBitsPixel, 1);
                assert!(color_bm.bmWidth >= 16 && color_bm.bmHeight >= 16);
                assert_eq!(color_bm.bmWidth, mask_bm.bmWidth);
                assert_eq!(color_bm.bmHeight, mask_bm.bmHeight);
            }
        }
    }
}
