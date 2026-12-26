//! Event-driven retained UI. DWM samples finite animation curves, never the HWND message timer.
use crate::icons::{Icon, PathCmd, Prim};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Instant,
};
use windows::{
    core::{w, Interface, Result},
    Foundation::Numerics::Matrix3x2,
    Win32::{
        Foundation::*,
        Graphics::{
            Direct2D::{Common::*, *},
            Direct3D::*,
            Direct3D11::*,
            DirectComposition::*,
            DirectWrite::*,
            Dxgi::{Common::*, IDXGIDevice},
        },
    },
};

#[derive(Clone, Debug)]
pub struct Image {
    pub w: u32,
    pub h: u32,
    pub bytes: Arc<Vec<u8>>,
}
impl Image {
    pub fn new(w: u32, h: u32, bytes: Vec<u8>) -> Option<Self> {
        (w > 0 && h > 0 && w <= 8192 && h <= 8192 && bytes.len() == w as usize * h as usize * 4)
            .then(|| Self {
                w,
                h,
                bytes: Arc::new(bytes),
            })
    }
    fn id(&self) -> usize {
        Arc::as_ptr(&self.bytes) as usize
    }
}
impl PartialEq for Image {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.bytes, &other.bytes)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct R(pub f32, pub f32, pub f32, pub f32);
impl R {
    pub fn inset(self, k: f32) -> R {
        R(self.0 + k, self.1 + k, self.2 - 2. * k, self.3 - 2. * k)
    }
    fn d(self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.0,
            top: self.1,
            right: self.0 + self.2,
            bottom: self.1 + self.3,
        }
    }
}
#[derive(PartialEq)]
enum Op {
    Box(R, f32, u32, f32),
    Text(R, String, u32, i32, u8),
    Icon(R, Icon, u32, i32),
    Image(R, Image, f32, bool),
}
#[derive(Clone, Copy, PartialEq)]
pub enum Entry {
    None,
    Up,
    Side,
    Dock,
    Fade,
    Zoom(R),
    Page(f32),
    Switch,
    Pop,
}
pub struct Layer {
    pub key: u32,
    pub parent: Option<u32>,
    pub bounds: R,
    pub scale: f32,
    pub opacity: f32,
    pub entry: Entry,
    ops: Vec<Op>,
    pub bounce: f32,
    pub clip: Option<R>,
}
impl Layer {
    fn image_id(&self) -> Option<usize> {
        self.ops.iter().find_map(|op| {
            if let Op::Image(_, img, _, _) = op {
                Some(img.id())
            } else {
                None
            }
        })
    }
    pub fn new(key: u32, bounds: R) -> Self {
        Self {
            key,
            parent: None,
            bounds,
            scale: 1.,
            opacity: 1.,
            entry: Entry::None,
            ops: vec![],
            bounce: 0.,
            clip: None,
        }
    }
    pub fn fill(&mut self, r: R, rad: f32, c: u32) {
        self.ops.push(Op::Box(r, rad, c, 0.))
    }
    pub fn line(&mut self, r: R, rad: f32, c: u32, size: f32) {
        self.ops.push(Op::Box(r, rad, c, size))
    }
    pub fn text(&mut self, r: R, t: impl Into<String>, c: u32, size: i32, style: u8) {
        self.ops.push(Op::Text(r, t.into(), c, size, style))
    }
    pub fn icon(&mut self, r: R, icon: Icon, c: u32, size: i32) {
        self.ops.push(Op::Icon(r, icon, c, size))
    }
    pub fn image(&mut self, r: R, i: &Image, rad: f32, contain: bool) {
        self.ops.push(Op::Image(r, i.clone(), rad, contain))
    }
    pub fn shadow(&mut self, r: R, rad: f32, depth: u8) {
        for i in (1..=6).rev() {
            let k = i as f32;
            let mut a = r.inset(-k);
            a.1 += k * 0.7;
            self.fill(a, rad + k, ((depth as u32 * (8 - i) / 6) << 24) | 0x020617);
        }
    }
}
fn color(v: u32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((v >> 16) & 255) as f32 / 255.,
        g: ((v >> 8) & 255) as f32 / 255.,
        b: (v & 255) as f32 / 255.,
        a: (v >> 24) as f32 / 255.,
    }
}
fn transform(s: f32, x: f32, y: f32) -> Matrix3x2 {
    Matrix3x2 {
        M11: s,
        M12: 0.,
        M21: 0.,
        M22: s,
        M31: x,
        M32: y,
    }
}

struct Resources {
    d2d: ID2D1Factory,
    stroke_round: ID2D1StrokeStyle,
    dw: IDWriteFactory,
    formats: HashMap<(i32, u8), IDWriteTextFormat>,
    images: HashMap<usize, (Image, ID2D1Bitmap, u64)>,
    frame: u64,
}
impl Resources {
    unsafe fn format(&mut self, size: i32, style: u8) -> Result<&IDWriteTextFormat> {
        if let std::collections::hash_map::Entry::Vacant(e) = self.formats.entry((size, style)) {
            let f = self.dw.CreateTextFormat(
                w!("Microsoft YaHei UI"),
                None,
                if style & 1 != 0 {
                    DWRITE_FONT_WEIGHT_SEMI_BOLD
                } else {
                    DWRITE_FONT_WEIGHT_NORMAL
                },
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size as f32,
                w!("zh-CN"),
            )?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            if style & 2 != 0 {
                f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            }
            let sign = self.dw.CreateEllipsisTrimmingSign(&f)?;
            f.SetTrimming(
                &DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    ..Default::default()
                },
                &sign,
            )?;
            e.insert(f);
        }
        Ok(&self.formats[&(size, style)])
    }
    unsafe fn draw_icon(
        &self,
        dc: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        r: R,
        icon: Icon,
        size: i32,
    ) -> Result<()> {
        if r.2 <= 0. || r.3 <= 0. {
            return Ok(());
        }
        let draw_size = (size.max(8) as f32).min((r.2.min(r.3) - 2.).max(1.));
        let k = draw_size / 24.;
        let sw = (1.45 * 24. / draw_size).clamp(1.65, 2.35);
        let cx = r.0 + r.2 * 0.5;
        let cy = r.1 + r.3 * 0.5;
        let local = transform(k, cx - 12. * k, cy - 12. * k);
        let mut prev = Matrix3x2::default();
        dc.GetTransform(&mut prev);
        let combined = Matrix3x2 {
            M11: local.M11 * prev.M11 + local.M12 * prev.M21,
            M12: local.M11 * prev.M12 + local.M12 * prev.M22,
            M21: local.M21 * prev.M11 + local.M22 * prev.M21,
            M22: local.M21 * prev.M12 + local.M22 * prev.M22,
            M31: local.M31 * prev.M11 + local.M32 * prev.M21 + prev.M31,
            M32: local.M31 * prev.M12 + local.M32 * prev.M22 + prev.M32,
        };
        dc.SetTransform(&combined);
        let result: Result<()> = (|| {
            for &prim in icon.primitives() {
                match prim {
                    Prim::Line(x0, y0, x1, y1) => dc.DrawLine(
                        D2D_POINT_2F { x: x0, y: y0 },
                        D2D_POINT_2F { x: x1, y: y1 },
                        brush,
                        sw,
                        &self.stroke_round,
                    ),
                    Prim::Rect {
                        x,
                        y,
                        w,
                        h,
                        r,
                        fill,
                    } => {
                        let rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: x,
                                top: y,
                                right: x + w,
                                bottom: y + h,
                            },
                            radiusX: r,
                            radiusY: r,
                        };
                        if fill {
                            dc.FillRoundedRectangle(&rr, brush);
                        } else {
                            dc.DrawRoundedRectangle(&rr, brush, sw, &self.stroke_round);
                        }
                    }
                    Prim::Circle { cx, cy, r, fill } => {
                        let e = D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: cx, y: cy },
                            radiusX: r,
                            radiusY: r,
                        };
                        if fill {
                            dc.FillEllipse(&e, brush);
                        } else {
                            dc.DrawEllipse(&e, brush, sw, &self.stroke_round);
                        }
                    }
                    Prim::Poly { pts, closed, fill } => {
                        if let Some(&(sx, sy)) = pts.first() {
                            let geom = self.d2d.CreatePathGeometry()?;
                            let sink = geom.Open()?;
                            let begin = if fill {
                                D2D1_FIGURE_BEGIN_FILLED
                            } else {
                                D2D1_FIGURE_BEGIN_HOLLOW
                            };
                            sink.BeginFigure(D2D_POINT_2F { x: sx, y: sy }, begin);
                            let rest: Vec<D2D_POINT_2F> =
                                pts[1..].iter().map(|&(x, y)| D2D_POINT_2F { x, y }).collect();
                            if !rest.is_empty() {
                                sink.AddLines(&rest);
                            }
                            sink.EndFigure(if closed {
                                D2D1_FIGURE_END_CLOSED
                            } else {
                                D2D1_FIGURE_END_OPEN
                            });
                            sink.Close()?;
                            if fill {
                                dc.FillGeometry(&geom, brush, None);
                            } else {
                                dc.DrawGeometry(&geom, brush, sw, &self.stroke_round);
                            }
                        }
                    }
                    Prim::Path { cmds, fill } => {
                        let geom = self.d2d.CreatePathGeometry()?;
                        let sink = geom.Open()?;
                        let begin = if fill {
                            D2D1_FIGURE_BEGIN_FILLED
                        } else {
                            D2D1_FIGURE_BEGIN_HOLLOW
                        };
                        let mut open = false;
                        for &cmd in cmds {
                            match cmd {
                                PathCmd::Move(x, y) => {
                                    if open {
                                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                                    }
                                    sink.BeginFigure(D2D_POINT_2F { x, y }, begin);
                                    open = true;
                                }
                                PathCmd::Line(x, y) if open => {
                                    sink.AddLine(D2D_POINT_2F { x, y });
                                }
                                PathCmd::Quad(cx, cy, x, y) if open => {
                                    sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                                        point1: D2D_POINT_2F { x: cx, y: cy },
                                        point2: D2D_POINT_2F { x, y },
                                    });
                                }
                                PathCmd::Cubic(c1x, c1y, c2x, c2y, x, y) if open => {
                                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                                        point1: D2D_POINT_2F { x: c1x, y: c1y },
                                        point2: D2D_POINT_2F { x: c2x, y: c2y },
                                        point3: D2D_POINT_2F { x, y },
                                    });
                                }
                                PathCmd::Close if open => {
                                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                                    open = false;
                                }
                                _ => {}
                            }
                        }
                        if open {
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);
                        }
                        sink.Close()?;
                        if fill {
                            dc.FillGeometry(&geom, brush, None);
                        } else {
                            dc.DrawGeometry(&geom, brush, sw, &self.stroke_round);
                        }
                    }
                }
            }
            Ok(())
        })();
        dc.SetTransform(&prev);
        result
    }
    unsafe fn image(&mut self, dc: &ID2D1RenderTarget, i: &Image) -> Result<ID2D1Bitmap> {
        if let Some((_, b, last)) = self.images.get_mut(&i.id()) {
            *last = self.frame;
            return Ok(b.clone());
        }
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: 96.,
            dpiY: 96.,
        };
        let b = dc.CreateBitmap(
            D2D_SIZE_U {
                width: i.w,
                height: i.h,
            },
            Some(i.bytes.as_ptr().cast()),
            i.w * 4,
            &props,
        )?;
        if self.images.len() >= 32 {
            if let Some(&id) = self.images.iter().min_by_key(|e| e.1 .2).map(|e| e.0) {
                self.images.remove(&id);
            }
        }
        self.images
            .insert(i.id(), (i.clone(), b.clone(), self.frame));
        Ok(b)
    }
    unsafe fn draw(&mut self, dc: &ID2D1RenderTarget, commands: &[Op]) -> Result<()> {
        dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        let brush = dc.CreateSolidColorBrush(&color(0xffffffff), None)?;
        for op in commands {
            match op {
                Op::Box(r, rad, c, weight) => {
                    if r.2 <= 0. || r.3 <= 0. {
                        continue;
                    }
                    let shape = D2D1_ROUNDED_RECT {
                        rect: r.d(),
                        radiusX: *rad,
                        radiusY: *rad,
                    };
                    brush.SetColor(&color(*c));
                    if *weight == 0. {
                        dc.FillRoundedRectangle(&shape, &brush)
                    } else {
                        dc.DrawRoundedRectangle(&shape, &brush, *weight, None)
                    }
                }
                Op::Text(r, string, c, size, style) => {
                    if r.2 <= 0. || string.is_empty() {
                        continue;
                    }
                    brush.SetColor(&color(*c));
                    let fmt = self.format(*size, *style)?;
                    dc.DrawText(
                        &string.encode_utf16().collect::<Vec<_>>(),
                        fmt,
                        &r.d(),
                        &brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                Op::Icon(r, icon, c, size) => {
                    brush.SetColor(&color(*c));
                    self.draw_icon(dc, &brush, *r, *icon, *size)?;
                }
                Op::Image(r, i, rad, fit) => {
                    if r.2 <= 0. || r.3 <= 0. {
                        continue;
                    }
                    let b = self.image(dc, i)?;
                    let (sx, sy) = (r.2 / i.w as f32, r.3 / i.h as f32);
                    let z = if *fit { sx.min(sy) } else { sx.max(sy) };
                    let (dw, dh) = (i.w as f32 * z, i.h as f32 * z);
                    let m = Matrix3x2 {
                        M11: z,
                        M22: z,
                        M31: r.0 + (r.2 - dw) / 2.,
                        M32: r.1 + (r.3 - dh) / 2.,
                        ..Default::default()
                    };
                    let texture = dc.CreateBitmapBrush(
                        &b,
                        None,
                        Some(&D2D1_BRUSH_PROPERTIES {
                            opacity: 1.,
                            transform: m,
                        }),
                    )?;
                    let dest = if *fit { R(m.M31, m.M32, dw, dh) } else { *r };
                    dc.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: dest.d(),
                            radiusX: *rad,
                            radiusY: *rad,
                        },
                        &texture,
                    );
                }
            }
        }
        Ok(())
    }
}

// A pair of cubic Hermite segments, sampled analytically on interruption and
// submitted to the compositor only on input. Units are seconds and physical px.
#[derive(Copy, Clone)]
struct Curve {
    from: f32,
    to: f32,
    v: f32,
    at: Instant,
    d: f32,
    over: f32,
}
impl Curve {
    fn flat(x: f32, at: Instant) -> Self {
        Self {
            from: x,
            to: x,
            v: 0.,
            at,
            d: 0.,
            over: 0.,
        }
    }
    fn parts(&self) -> [(f32, f32, [f32; 4]); 2] {
        let split = self.d * 0.68;
        let mid = self.to + (self.to - self.from) * self.over;
        let segment = |a: f32, b: f32, v: f32, t: f32| {
            [
                a,
                v,
                (3. * (b - a) - 2. * v * t) / (t * t),
                (2. * (a - b) + v * t) / (t * t * t),
            ]
        };
        [
            (0., split, segment(self.from, mid, self.v, split)),
            (split, self.d, segment(mid, self.to, 0., self.d - split)),
        ]
    }
    fn sample(&self, now: Instant) -> (f32, f32) {
        let t = now.saturating_duration_since(self.at).as_secs_f32();
        if t >= self.d {
            return (self.to, 0.);
        }
        let parts = self.parts();
        let (start, _, [a, b, c, d]) = parts[usize::from(t >= parts[0].1)];
        let s = t - start;
        (a + s * (b + s * (c + s * d)), b + s * (2. * c + 3. * s * d))
    }
    unsafe fn retarget(
        &mut self,
        device: &IDCompositionDesktopDevice,
        to: f32,
        now: Instant,
        d: f32,
        over: f32,
    ) -> Result<IDCompositionAnimation> {
        let (from, v) = self.sample(now);
        let max = (to - from).abs() * 4. / d;
        *self = Self {
            from,
            to,
            v: v.clamp(-max, max),
            at: now,
            d,
            over,
        };
        let a = device.CreateAnimation()?;
        for (t, _, [c, v, q, k]) in self.parts() {
            a.AddCubic(t as f64, c, v, q, k)?;
        }
        a.End(d as f64, to)?;
        Ok(a)
    }
}
struct Node {
    visual: IDCompositionVisual2,
    scale: IDCompositionScaleTransform,
    alpha: IDCompositionEffectGroup,
    surface: IDCompositionSurface,
    dims: (u32, u32),
    layer: Layer,
    tracks: [Curve; 5],
    exiting: bool,
}
fn pose(b: R, z: f32, dpi: f32, opacity: f32) -> [f32; 5] {
    [b.0 * dpi, b.1 * dpi, z, z, opacity]
}
fn enter(l: &Layer, s: f32) -> [f32; 5] {
    let mut p = pose(l.bounds, l.scale, s, l.opacity);
    match l.entry {
        Entry::Up => {
            p[1] += 18. * s;
            p[4] = 0.;
        }
        Entry::Side => {
            p[0] += (l.bounds.2 + 24.) * s;
            p[2] = 0.94;
            p[3] = 0.94;
            p[4] = 0.;
        }
        Entry::Dock => {
            p[1] += 30. * s;
            p[4] = 0.;
        }
        Entry::Page(x) => {
            p[0] += 32. * s * x;
            p[4] = 0.;
        }
        Entry::Fade => p[4] = 0.,
        Entry::Zoom(r) => {
            p[0] = (r.0 + (r.2 - l.bounds.2) / 2.) * s;
            p[1] = (r.1 + (r.3 - l.bounds.3) / 2.) * s;
            p[2] = (r.2 / l.bounds.2).max(0.01);
            p[3] = (r.3 / l.bounds.3).max(0.01);
            p[4] = 0.35;
        }
        Entry::Pop => {
            p[2] = 1.28;
            p[3] = 1.28;
        }
        _ => (),
    }
    p
}
impl Node {
    unsafe fn apply(
        &mut self,
        dev: &IDCompositionDesktopDevice,
        goal: [f32; 5],
        now: Instant,
        motion: bool,
        force: bool,
    ) -> Result<()> {
        for (i, &v) in goal.iter().enumerate() {
            let c = &mut self.tracks[i];
            let delta = (v - c.to).abs() > 0.001;
            if !force && !delta && (motion || c.d == 0.) {
                continue;
            }
            if delta && motion {
                let duration = match self.layer.entry {
                    _ if i == 4 && self.layer.key == 202 => 0.22,
                    Entry::Zoom(_) => 0.365,
                    Entry::Side => 0.34,
                    Entry::Switch => 0.24,
                    Entry::Fade => 0.22,
                    Entry::Dock => 0.28,
                    _ if v < 1. && i == 2 => 0.105,
                    _ => 0.235,
                };
                let over = if i == 4 {
                    -0.08
                } else if matches!(self.layer.entry, Entry::Switch | Entry::Pop) {
                    0.09
                } else {
                    0.035
                };
                let a = c.retarget(dev, v, now, duration, over)?;
                match i {
                    0 => self.visual.SetOffsetX(&a)?,
                    1 => self.visual.SetOffsetY(&a)?,
                    2 => self.scale.SetScaleX(&a)?,
                    3 => self.scale.SetScaleY(&a)?,
                    _ => self.alpha.SetOpacity(&a)?,
                }
            } else {
                *c = Curve::flat(v, now);
                match i {
                    0 => self.visual.SetOffsetX2(v)?,
                    1 => self.visual.SetOffsetY2(v)?,
                    2 => self.scale.SetScaleX2(v)?,
                    3 => self.scale.SetScaleY2(v)?,
                    _ => self.alpha.SetOpacity2(v)?,
                }
            }
        }
        Ok(())
    }
}

pub struct Gpu {
    _target: IDCompositionTarget,
    root: IDCompositionVisual2,
    device: IDCompositionDesktopDevice,
    resources: Resources,
    nodes: HashMap<u32, Node>,
    order: Vec<u32>,
    dpi: f32,
    pub hardware: bool,
    pub draws: usize,
}
impl Gpu {
    pub unsafe fn new(hwnd: HWND, dpi: u32) -> Result<Self> {
        let mut d = None;
        let mut hardware = true;
        for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
            let hr = D3D11CreateDevice(
                None,
                driver,
                None,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d),
                None,
                None,
            );
            if hr.is_ok() {
                break;
            }
            hardware = false;
        }
        let dx: IDXGIDevice = d.ok_or(E_FAIL)?.cast()?;
        let d2 = D2D1CreateDevice(&dx, None)?;
        let d2d: ID2D1Factory = d2.GetFactory()?;
        let stroke_round = d2d.CreateStrokeStyle(
            &D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 2.,
                ..Default::default()
            },
            None,
        )?;
        let dev: IDCompositionDesktopDevice = DCompositionCreateDevice2(&d2)?;
        let target = dev.CreateTargetForHwnd(hwnd, false)?;
        let root = dev.CreateVisual()?;
        target.SetRoot(&root)?;
        Ok(Self {
            _target: target,
            root,
            device: dev,
            nodes: HashMap::new(),
            order: vec![],
            dpi: dpi as f32 / 96.,
            hardware,
            draws: 0,
            resources: Resources {
                d2d,
                stroke_round,
                dw: DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?,
                formats: HashMap::new(),
                images: HashMap::new(),
                frame: 0,
            },
        })
    }
    pub unsafe fn wait(&self) -> Result<()> {
        self.device.WaitForCommitCompletion()
    }
    // Device-pixel difference between the rendered pose and the target layout.
    pub fn offset_from_goal(&self, key: u32, now: Instant) -> i32 {
        let Some(n) = self.nodes.get(&key) else {
            return 0;
        };
        let y = n.tracks[1];
        (y.sample(now).0 - y.to).round() as i32
    }
    pub unsafe fn present(
        &mut self,
        layers: Vec<Layer>,
        motion: bool,
        resizing: bool,
    ) -> Result<()> {
        let s = self.dpi;
        let dev = &self.device;
        let now = Instant::now();
        self.resources.frame += 1;
        self.draws = 0;
        let mut order = vec![];
        let mut reparent = false;
        let mut keep = HashSet::new();
        for l in layers {
            let k = l.key;
            if l.bounds.2 <= 0. || l.bounds.3 <= 0. {
                continue;
            }
            if !keep.insert(k) {
                return Err(E_INVALIDARG.into());
            }
            order.push(k);
            let dims = (
                (l.bounds.2 * s).ceil() as u32,
                (l.bounds.3 * s).ceil() as u32,
            );
            let make_surface = || {
                dev.CreateSurface(
                    dims.0,
                    dims.1,
                    DXGI_FORMAT_B8G8R8A8_UNORM,
                    DXGI_ALPHA_MODE_PREMULTIPLIED,
                )
            };
            let is_new = !self.nodes.contains_key(&k);
            let returning = !is_new && !self.order.contains(&k);
            let mut goal = pose(l.bounds, l.scale, s, l.opacity);
            let origin = enter(&l, s);
            if is_new {
                let visual = dev.CreateVisual()?;
                let scale = dev.CreateScaleTransform()?;
                let alpha = dev.CreateEffectGroup()?;
                visual.SetTransform(&scale)?;
                visual.SetEffect(&alpha)?;
                let surface = make_surface()?;
                visual.SetContent(&surface)?;
                self.nodes.insert(
                    k,
                    Node {
                        visual,
                        scale,
                        alpha,
                        surface,
                        dims,
                        layer: Layer::new(k, R::default()),
                        tracks: origin.map(|v| Curve::flat(v, now)),
                        exiting: false,
                    },
                );
            }
            let n = self.nodes.get_mut(&k).unwrap();
            reparent |= n.layer.parent != l.parent;
            if returning {
                n.tracks = origin.map(|v| Curve::flat(v, now));
            }
            let resized = dims != n.dims;
            if resized {
                n.surface = make_surface()?;
                n.visual.SetContent(&n.surface)?;
                n.dims = dims;
            }
            if is_new || resized {
                n.scale.SetCenterX2(dims.0 as f32 * 0.5)?;
                n.scale.SetCenterY2(dims.1 as f32 * 0.5)?;
            }
            if is_new || resized || n.layer.ops != l.ops {
                self.draws += 1;
                let mut offset = POINT::default();
                let dc: ID2D1DeviceContext = n.surface.BeginDraw(None, &mut offset)?;
                dc.SetDpi(96., 96.);
                dc.SetTransform(&transform(s, offset.x as f32, offset.y as f32));
                dc.Clear(Some(&color(0)));
                let result = self.resources.draw(&dc, &l.ops);
                n.surface.EndDraw()?;
                result?;
            }
            if let Some(clip) = l.clip {
                let R(x, y, w, h) = clip;
                n.visual.SetClip2(&R(x * s, y * s, w * s, h * s).d())?;
            }
            let animate = motion && !resizing;
            if animate
                && !returning
                && !is_new
                && k == 202
                && l.image_id().is_some()
                && l.image_id() != n.layer.image_id()
            {
                n.tracks[4] = Curve::flat(0., now);
            }
            if animate && !returning && !is_new && (100..112).contains(&k) {
                if matches!(l.entry, Entry::Page(_)) {
                    n.tracks[0] = Curve::flat(origin[0], now);
                    n.tracks[4] = Curve::flat(0., now);
                } else if l.image_id().is_some() && l.image_id() != n.layer.image_id() {
                    n.tracks[4] = Curve::flat(0.04, now);
                }
            }
            if resized && animate && !is_new && !returning && (100..112).contains(&k) {
                for (j, prev, new) in [
                    (0, n.layer.bounds.2, l.bounds.2),
                    (1, n.layer.bounds.3, l.bounds.3),
                ] {
                    let pos = n.tracks[j].sample(now).0;
                    n.tracks[j] = Curve::flat(pos + (prev - new) * s * 0.5, now);
                    n.tracks[2 + j] = Curve::flat(prev / new, now);
                }
            }
            if animate && l.bounce != 0. {
                if l.entry == Entry::Pop {
                    n.tracks[2] = Curve::flat(l.bounce, now);
                    n.tracks[3] = n.tracks[2];
                } else {
                    n.tracks[1] = Curve::flat(goal[1] + l.bounce * s, now);
                }
            }
            if !resizing && l.entry == Entry::Switch && n.layer.bounds.0 != l.bounds.0 && !is_new {
                n.tracks[2] = Curve::flat(1.14, now);
                goal[2] = 1.;
            }
            n.exiting = false;
            n.layer = l;
            n.apply(dev, goal, now, animate, is_new || resized || returning)?;
        }
        for k in self.order.iter().copied() {
            if keep.contains(&k) {
                continue;
            }
            let Some(n) = self.nodes.get_mut(&k) else {
                continue;
            };
            if motion
                && !resizing
                && matches!(n.layer.entry, Entry::Dock | Entry::Side | Entry::Zoom(_))
            {
                if !n.exiting {
                    let mut exit = enter(&n.layer, s);
                    exit[4] = 0.;
                    n.apply(dev, exit, now, true, false)?;
                    n.exiting = true;
                }
                if now.saturating_duration_since(n.tracks[4].at).as_secs_f32() < 0.42 {
                    keep.insert(k);
                    order.push(k);
                }
            }
        }
        if reparent || order != self.order {
            self.root.RemoveAllVisuals()?;
            // Detach the previous subtree before reusing a cached parent.
            let parents: HashSet<_> = self.nodes.values().filter_map(|n| n.layer.parent).collect();
            for p in parents {
                self.nodes
                    .get(&p)
                    .ok_or(E_INVALIDARG)?
                    .visual
                    .RemoveAllVisuals()?;
            }
            // A null reference with insertAbove=true inserts at the bottom.
            // Display lists are authored from the backdrop up.
            for k in &order {
                let child = &self.nodes[k];
                let parent = match child.layer.parent {
                    Some(p) if keep.contains(&p) => &self.nodes[&p].visual,
                    Some(_) => return Err(E_INVALIDARG.into()),
                    None => &self.root,
                };
                parent.AddVisual(&child.visual, false, None)?;
            }
            self.order = order;
        }
        // Reuse fixed slots across settings/library switches. Never park
        // variable directory rows or the enlarged preview, or retain old sizes.
        self.nodes
            .retain(|k, _| keep.contains(k) || (!resizing && *k < 600));
        dev.Commit()
    }
}

#[test]
fn interruption_is_continuous() {
    let t = Instant::now();
    let c = Curve {
        from: 0.,
        to: 100.,
        v: 0.,
        at: t,
        d: 0.28,
        over: 0.06,
    };
    assert!(c.sample(t + std::time::Duration::from_millis(190)).0 > 100.);
    let (x, v) = c.sample(t + std::time::Duration::from_millis(105));
    let turn = Curve {
        from: x,
        to: 0.,
        v,
        at: t,
        d: 0.24,
        over: 0.04,
    };
    assert_eq!(turn.sample(t), (x, v));
    assert_eq!(
        turn.sample(t + std::time::Duration::from_millis(500)),
        (0., 0.)
    );
}
#[test]
#[ignore = "requires a desktop compositor"]
fn native_surface() {
    use windows::Win32::{System::Com::*, UI::WindowsAndMessaging::*};
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
        let window = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            w!("STATIC"),
            None,
            WS_POPUP,
            20,
            20,
            400,
            300,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let mut gpu = Gpu::new(window, 120).expect("DComp setup");
        let img = Image::new(8, 8, vec![255; 8 * 8 * 4]).unwrap();
        for x in [1., 60., 24.] {
            let mut item = Layer::new(4, R(x, 20., 120., 90.));
            item.fill(R(0., 0., 120., 90.), 12., 0xff394ff0);
            item.icon(R(6., 4., 26., 26.), Icon::Layers, 0xffffffff, 18);
            item.text(R(0., 0., 120., 30.), "轻幕", 0xffffffff, 14, 3);
            item.image(R(12., 36., 96., 40.), &img, 8., false);
            gpu.present(vec![item], true, false)
                .expect("composite surface");
            gpu.wait().unwrap();
            assert_eq!(gpu.draws, usize::from(x == 1.));
        }
        println!("native surface hardware={}", gpu.hardware);
        drop(gpu);
        DestroyWindow(window).unwrap();
        CoUninitialize();
    }
}
