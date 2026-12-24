//! Wallpaper Engine dynamic text layers (clock/date/weekday/static labels)
//! rasterized cleanly via DirectWrite + Direct2D/WIC with in-memory PKG `.ttf`/`.otf` font loading.
//! Using DirectWrite `IDWriteFactory5::CreateInMemoryFontFileLoader` completely eliminates GDI+
//! PrivateFontCollection glyph-cache corruption and cross-thread font failures.
use crate::{
    pkg::AssetSource,
    scene::{Mat2D, val_bool, val_f32},
    tex::DecodedTex,
};
use serde_json::Value;
use std::sync::Mutex;
use windows::{
    core::{w, Interface, HSTRING, PCWSTR},
    Win32::{
        Graphics::{
            Direct2D::{
                Common::{
                    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_POINT_2F,
                },
                D2D1CreateFactory, ID2D1Factory, D2D1_DRAW_TEXT_OPTIONS_NONE,
                D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
                D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
            },
            DirectWrite::{
                DWriteCreateFactory, IDWriteFactory, IDWriteFactory5, IDWriteFontCollection,
                IDWriteFontFileLoader, DWRITE_FACTORY_TYPE_ISOLATED, DWRITE_FONT_STRETCH_NORMAL,
                DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_TEXT_METRICS, DWRITE_WORD_WRAPPING_NO_WRAP,
            },
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Imaging::{
                CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
                WICBitmapCacheOnDemand, WICRect,
            },
        },
        System::{
            Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED},
            SystemInformation::GetLocalTime,
        },
    },
};

#[derive(Clone, Debug)]
pub enum DynamicTextKind {
    Static(String),
    Clock {
        use_24h: bool,
        show_seconds: bool,
        delimiter: String,
    },
    Date {
        numeric_month: bool,
        short_month: bool,
        show_weekday: bool,
        show_year: bool,
        delimiter: String,
    },
    Weekday {
        spaced: bool,
        uppercase: bool,
    },
}

#[derive(Clone, Debug)]
pub struct SceneText {
    pub draw_order: usize,
    pub kind: DynamicTextKind,
    pub font_bytes: Option<Vec<u8>>,
    pub font_fallback: String,
    pub point_size: f32,
    pub world: Mat2D,
    pub corners_world: Option<[[f32; 2]; 4]>,
    pub h_align: i32, // -1 left, 0 center, 1 right
    pub v_align: i32, // -1 top, 0 center, 1 bottom
    pub color: [f32; 3],
    pub alpha: f32,
}

impl SceneText {
    pub fn evaluate_string(&self) -> String {
        let st = unsafe { GetLocalTime() };
        match &self.kind {
            DynamicTextKind::Static(s) => s.clone(),
            DynamicTextKind::Clock {
                use_24h,
                show_seconds,
                delimiter,
            } => {
                let mut h = st.wHour;
                let suffix = if *use_24h {
                    ""
                } else {
                    let pm = h >= 12;
                    h %= 12;
                    if h == 0 {
                        h = 12;
                    }
                    if pm { " PM" } else { " AM" }
                };
                if *show_seconds {
                    format!(
                        "{:02}{d}{:02}{d}{:02}{suffix}",
                        h,
                        st.wMinute,
                        st.wSecond,
                        d = delimiter
                    )
                } else {
                    format!("{:02}{d}{:02}{suffix}", h, st.wMinute, d = delimiter)
                }
            }
            DynamicTextKind::Date {
                numeric_month,
                short_month,
                show_weekday,
                show_year,
                delimiter,
            } => {
                const DAYS: [&str; 7] = [
                    "Sunday",
                    "Monday",
                    "Tuesday",
                    "Wednesday",
                    "Thursday",
                    "Friday",
                    "Saturday",
                ];
                const MONTHS_FULL: [&str; 12] = [
                    "January",
                    "February",
                    "March",
                    "April",
                    "May",
                    "June",
                    "July",
                    "August",
                    "September",
                    "October",
                    "November",
                    "December",
                ];
                const MONTHS_SHORT: [&str; 12] = [
                    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov",
                    "Dec",
                ];
                let dow = DAYS[(st.wDayOfWeek as usize).min(6)];
                let mi = (st.wMonth.saturating_sub(1) as usize).min(11);
                if *numeric_month {
                    if *show_year {
                        format!(
                            "{:02}{d}{:02}{d}{:04}",
                            st.wMonth,
                            st.wDay,
                            st.wYear,
                            d = delimiter
                        )
                    } else {
                        format!("{:02}{d}{:02}", st.wMonth, st.wDay, d = delimiter)
                    }
                } else {
                    let mname = if *short_month {
                        MONTHS_SHORT[mi]
                    } else {
                        MONTHS_FULL[mi]
                    };
                    if *show_weekday {
                        format!("{dow}, {mname} {}", st.wDay)
                    } else if *show_year {
                        format!("{mname} {}, {}", st.wDay, st.wYear)
                    } else {
                        format!("{mname} {}", st.wDay)
                    }
                }
            }
            DynamicTextKind::Weekday { spaced, uppercase } => {
                const DAYS: [&str; 7] = [
                    "Sunday",
                    "Monday",
                    "Tuesday",
                    "Wednesday",
                    "Thursday",
                    "Friday",
                    "Saturday",
                ];
                let mut s = DAYS[(st.wDayOfWeek as usize).min(6)].to_string();
                if *uppercase {
                    s = s.to_ascii_uppercase();
                }
                if *spaced {
                    s = s
                        .chars()
                        .map(|c| c.to_string())
                        .collect::<Vec<_>>()
                        .join(" ");
                }
                s
            }
        }
    }

    pub fn is_dynamic(&self) -> bool {
        !matches!(self.kind, DynamicTextKind::Static(_))
    }
}

/// Detect clock / date / weekday semantics from a WE text object's script, name, and default value.
pub fn parse_text_object(
    src: &AssetSource,
    obj: &Value,
    world: Mat2D,
    draw_order: usize,
) -> Option<SceneText> {
    let text_val = obj.get("text")?;
    if text_val.is_null() {
        return None;
    }
    let name_low = obj["name"].as_str().unwrap_or("").to_ascii_lowercase();
    let script = text_val
        .as_object()
        .and_then(|o| o.get("script"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let script_low = script.to_ascii_lowercase();
    let raw_val = if let Some(o) = text_val.as_object() {
        o.get("value").and_then(|v| v.as_str()).unwrap_or("")
    } else {
        text_val.as_str().unwrap_or("")
    };
    let sp = text_val
        .as_object()
        .and_then(|o| o.get("scriptproperties"))
        .and_then(|v| v.as_object());
    let sp_bool = |key: &str, default: bool| -> bool {
        sp.and_then(|m| m.get(key))
            .map(|v| val_bool(v, default))
            .unwrap_or(default)
    };
    let sp_str = |key: &str| -> Option<&str> {
        sp.and_then(|m| m.get(key)).and_then(|v| {
            if let Some(o) = v.as_object() {
                o.get("value").and_then(|x| x.as_str())
            } else {
                v.as_str()
            }
        })
    };

    // Skip empty dynamic media song-title / artist placeholders when no media is playing.
    if script_low.contains("mediapropertieschanged")
        || script_low.contains("mediaplaybackchanged")
        || name_low.contains("song")
        || name_low.contains("artist")
        || name_low.contains("media title")
    {
        return None;
    }

    let kind = if script_low.contains("gethours")
        || raw_val.eq_ignore_ascii_case("<clock>")
        || name_low.contains("clock")
    {
        let use_24h = if sp.is_some() {
            sp_bool("use24hFormat", true)
        } else {
            !script_low.contains("use24hformat = false")
        };
        let show_seconds = if sp.is_some() {
            sp_bool("showSeconds", false)
        } else {
            script_low.contains("showseconds = true")
        };
        let delimiter = if let Some(d) = sp_str("delimiter").filter(|s| !s.is_empty()) {
            d.to_string()
        } else if let Some(i) = script.find("delimiter") {
            let tail = &script[i..script.len().min(i + 48)];
            if tail.contains("'.'") || tail.contains("\".\"") {
                ".".to_string()
            } else {
                ":".to_string()
            }
        } else {
            ":".to_string()
        };
        DynamicTextKind::Clock {
            use_24h,
            show_seconds,
            delimiter,
        }
    } else if name_low == "d a y"
        || name_low == "day"
        || (script_low.contains("getday()") && !script_low.contains("getdate()"))
    {
        let spaced = raw_val.contains(' ');
        let uppercase = raw_val.chars().any(|c| c.is_ascii_uppercase())
            && !raw_val.chars().any(|c| c.is_ascii_lowercase());
        DynamicTextKind::Weekday { spaced, uppercase }
    } else if script_low.contains("getdate()")
        || script_low.contains("getmonth()")
        || raw_val.eq_ignore_ascii_case("<date>")
        || name_low.contains("date")
    {
        let mf = sp_str("monthFormat");
        let numeric_month = sp_bool("numericMonth", false) || mf == Some("1");
        let short_month = sp_bool("monthFormat", false) || mf == Some("2");
        let show_weekday = sp_bool("showDay", false);
        let show_year = script_low.contains("getfullyear()");
        let delim = sp_str("addDelimiter")
            .filter(|s| !s.is_empty())
            .unwrap_or("/")
            .to_string();
        DynamicTextKind::Date {
            numeric_month,
            short_month,
            show_weekday,
            show_year,
            delimiter: delim,
        }
    } else if !raw_val.trim().is_empty() && raw_val != "Text Layer" {
        DynamicTextKind::Static(raw_val.to_string())
    } else {
        return None;
    };

    let font_ref = obj["font"].as_str().unwrap_or("");
    let font_bytes = if !font_ref.is_empty() {
        src.read_bytes(font_ref)
    } else {
        None
    };
    let point_size = val_f32(&obj["pointsize"], 16.0).clamp(4.0, 200.0);
    let alpha = val_f32(&obj["alpha"], 1.0).clamp(0.0, 1.0);
    if alpha <= 0.005 {
        return None;
    }
    let color = crate::scene::parse_vec3(&obj["color"], [1.0, 1.0, 1.0]);
    let h_align = match obj["horizontalalign"]
        .as_str()
        .unwrap_or("center")
        .to_ascii_lowercase()
        .as_str()
    {
        "left" => -1,
        "right" => 1,
        _ => 0,
    };
    let v_align = match obj["verticalalign"]
        .as_str()
        .unwrap_or("center")
        .to_ascii_lowercase()
        .as_str()
    {
        "top" => -1,
        "bottom" => 1,
        _ => 0,
    };
    let _visible = val_bool(&obj["visible"], true);

    Some(SceneText {
        draw_order,
        kind,
        font_bytes,
        font_fallback: "Segoe UI".to_string(),
        point_size,
        world,
        corners_world: None,
        h_align,
        v_align,
        color,
        alpha,
    })
}

static RASTER_LOCK: Mutex<()> = Mutex::new(());

/// Load an in-memory TTF/OTF font into an isolated `IDWriteFontCollection` via `IDWriteFactory5`,
/// returning `(collection, family_name_utf16, loader_to_unregister)`.
unsafe fn load_memory_font_collection(
    dw: &IDWriteFactory,
    bytes: &[u8],
) -> Option<(IDWriteFontCollection, HSTRING, IDWriteFontFileLoader)> {
    let dw5: IDWriteFactory5 = dw.cast().ok()?;
    let loader = dw5.CreateInMemoryFontFileLoader().ok()?;
    let base_loader: IDWriteFontFileLoader = loader.cast().ok()?;
    dw.RegisterFontFileLoader(&base_loader).ok()?;

    let file = match loader.CreateInMemoryFontFileReference(
        dw,
        bytes.as_ptr().cast(),
        bytes.len() as u32,
        None,
    ) {
        Ok(f) => f,
        Err(_) => {
            let _ = dw.UnregisterFontFileLoader(&base_loader);
            return None;
        }
    };

    let build = (|| -> windows::core::Result<(IDWriteFontCollection, HSTRING)> {
        let builder = dw5.CreateFontSetBuilder()?;
        builder.AddFontFile(&file)?;
        let font_set = builder.CreateFontSet()?;
        let col1 = dw5.CreateFontCollectionFromFontSet(&font_set)?;
        if col1.GetFontFamilyCount() == 0 {
            return Err(windows::Win32::Foundation::E_FAIL.into());
        }
        let fam = col1.GetFontFamily(0)?;
        let names = fam.GetFamilyNames()?;
        let len = names.GetStringLength(0)? as usize;
        let mut buf = vec![0u16; len + 1];
        names.GetString(0, &mut buf)?;
        let family_name = HSTRING::from_wide(&buf[..len])?;
        let col: IDWriteFontCollection = col1.cast()?;
        Ok((col, family_name))
    })();

    match build {
        Ok((col, name)) => Some((col, name, base_loader)),
        Err(_) => {
            let _ = dw.UnregisterFontFileLoader(&base_loader);
            None
        }
    }
}

/// Rasterize a UTF-8 string into an RGBA8 `DecodedTex` using DirectWrite + Direct2D/WIC.
/// Thread-safe, immune to GDI+ PrivateFontCollection glyph-cache corruption, and supports
/// embedded `.ttf`/`.otf` fonts directly from memory.
pub unsafe fn rasterize_text(
    text: &str,
    font_bytes: Option<&[u8]>,
    fallback_family: &str,
    point_size: f32,
) -> Option<(DecodedTex, f32, f32)> {
    if text.trim().is_empty() {
        return None;
    }
    let _guard = RASTER_LOCK.lock().ok()?;
    let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

    let px_size = (point_size * 3.2).clamp(12.0, 220.0);
    let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_ISOLATED).ok()?;
    let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
    let wic: IWICImagingFactory =
        CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;

    let mem_font = font_bytes
        .filter(|b| !b.is_empty())
        .and_then(|b| load_memory_font_collection(&dw, b));

    let res = (|| -> Option<(DecodedTex, f32, f32)> {
        let (col_ref, fam_hstr): (Option<&IDWriteFontCollection>, HSTRING) =
            if let Some((col, name, _)) = &mem_font {
                (Some(col), name.clone())
            } else {
                (None, HSTRING::from(fallback_family))
            };

        let fmt = dw
            .CreateTextFormat(
                PCWSTR(fam_hstr.as_ptr()),
                col_ref,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                px_size,
                w!("en-US"),
            )
            .or_else(|_| {
                dw.CreateTextFormat(
                    w!("Segoe UI"),
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    px_size,
                    w!("en-US"),
                )
            })
            .ok()?;
        let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

        let wide: Vec<u16> = text.encode_utf16().collect();
        let measure_layout = dw.CreateTextLayout(&wide, &fmt, 4096.0, 1024.0).ok()?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        measure_layout.GetMetrics(&mut metrics).ok()?;
        let bw = (metrics.widthIncludingTrailingWhitespace.ceil() as u32 + 24).clamp(16, 2048);
        let bh = (metrics.height.ceil() as u32 + 16).clamp(16, 512);

        let draw_layout = dw
            .CreateTextLayout(&wide, &fmt, bw as f32, bh as f32)
            .ok()?;

        let wic_bmp = wic
            .CreateBitmap(bw, bh, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnDemand)
            .ok()?;
        let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        let rt = d2d.CreateWicBitmapRenderTarget(&wic_bmp, &rt_props).ok()?;
        rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        let brush = rt
            .CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 1.0,
                },
                None,
            )
            .ok()?;

        rt.BeginDraw();
        rt.Clear(Some(&D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        }));
        rt.DrawTextLayout(
            D2D_POINT_2F { x: 0.0, y: 0.0 },
            &draw_layout,
            &brush,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
        );
        rt.EndDraw(None, None).ok()?;
        drop(brush);
        drop(rt);

        let stride = bw * 4;
        let mut pbgra = vec![0u8; (stride * bh) as usize];
        let rc = WICRect {
            X: 0,
            Y: 0,
            Width: bw as i32,
            Height: bh as i32,
        };
        wic_bmp.CopyPixels(&rc, stride, &mut pbgra).ok()?;

        // Convert PBGRA alpha mask to crisp straight-alpha white RGBA (tinted by layer color in shader).
        let mut rgba = vec![0u8; pbgra.len()];
        for (src_px, dst_px) in pbgra.chunks_exact(4).zip(rgba.chunks_exact_mut(4)) {
            let a = src_px[3];
            dst_px[0] = 255;
            dst_px[1] = 255;
            dst_px[2] = 255;
            dst_px[3] = a;
        }

        Some((
            DecodedTex {
                width: bw,
                height: bh,
                rgba,
                gif_width: 0,
                gif_height: 0,
                frames: Vec::new(),
            },
            bw as f32,
            bh as f32,
        ))
    })();

    if let Some((col, _, loader)) = mem_font {
        drop(col);
        let _ = dw.UnregisterFontFileLoader(&loader);
    }

    res
}

#[test]
fn directwrite_rasterizes_clean_alpha_consistently() {
    unsafe {
        let (t1, w1, h1) = rasterize_text("20:45:10", None, "Segoe UI", 16.0).unwrap();
        let (t2, w2, h2) = rasterize_text("20:45:10", None, "Segoe UI", 16.0).unwrap();
        assert_eq!((w1, h1), (w2, h2));
        assert_eq!(t1.rgba, t2.rgba);
        let lit = t1.rgba.chunks_exact(4).filter(|p| p[3] > 32).count();
        assert!(lit > 40, "expected rasterized text pixels, got {lit}");
    }
}
