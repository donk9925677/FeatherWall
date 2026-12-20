use crate::settings::FitMode;
use std::path::Path;
use windows::{
    core::{Interface, Result, HSTRING},
    Win32::{
        Foundation::*,
        Media::{DirectShow::*, MediaFoundation::CLSID_FilterGraph},
        System::Com::*,
        UI::WindowsAndMessaging::*,
    },
};

pub struct Graph {
    pub control: IMediaControl,
    window: IVideoWindow,
    audio: Option<IBasicAudio>,
    position: IMediaPosition,
    events: IMediaEvent,
}
impl Graph {
    pub unsafe fn open(path: &Path, surface: HWND, level: u8, fit: FitMode) -> Result<Self> {
        let graph: IGraphBuilder =
            CoCreateInstance(&CLSID_FilterGraph, None, CLSCTX_INPROC_SERVER)?;
        graph.RenderFile(&HSTRING::from(path.as_os_str()), None)?;
        let video: IBasicVideo = graph.cast()?;
        let (mut w, mut h) = (0, 0);
        video.GetVideoSize(&mut w, &mut h)?;
        if w <= 0 || h <= 0 {
            return Err(E_FAIL.into());
        }
        let out = Self {
            control: graph.cast()?,
            window: graph.cast()?,
            position: graph.cast()?,
            events: graph.cast()?,
            audio: graph
                .cast::<IBasicAudio>()
                .ok()
                .filter(|a| a.Volume().is_ok()),
        };
        out.window.SetAutoShow(0)?;
        out.window.SetOwner(surface.0 as isize)?;
        out.window
            .SetWindowStyle((WS_CHILD | WS_CLIPSIBLINGS | WS_CLIPCHILDREN).0 as i32)?;
        let mut r = RECT::default();
        GetClientRect(surface, &mut r)?;
        let (dx, dy, dw, dh) = match fit {
            FitMode::Stretch => (0, 0, r.right, r.bottom),
            FitMode::Contain => {
                let scale = (r.right as f64 / w as f64).min(r.bottom as f64 / h as f64);
                let dw = (w as f64 * scale).round() as i32;
                let dh = (h as f64 * scale).round() as i32;
                ((r.right - dw) / 2, (r.bottom - dh) / 2, dw, dh)
            }
            FitMode::Cover => {
                let scale = (r.right as f64 / w as f64).max(r.bottom as f64 / h as f64);
                let dw = (w as f64 * scale).round() as i32;
                let dh = (h as f64 * scale).round() as i32;
                ((r.right - dw) / 2, (r.bottom - dh) / 2, dw, dh)
            }
        };
        out.window.SetWindowPosition(dx, dy, dw, dh)?;
        out.volume(level)?;
        out.window.SetVisible(-1)?;
        out.control.Run()?;
        Ok(out)
    }
    pub unsafe fn volume(&self, level: u8) -> Result<()> {
        if let Some(a) = &self.audio {
            let db = if level == 0 {
                -10000
            } else {
                (2000.0 * (level as f64 / 100.).log10()).round() as i32
            };
            a.SetVolume(db)?;
        }
        Ok(())
    }
    pub fn has_audio(&self) -> bool {
        self.audio.is_some()
    }
    pub unsafe fn finished(&self) -> Result<bool> {
        let (mut code, mut a, mut b) = (0, 0, 0);
        let mut end = false;
        while self.events.GetEvent(&mut code, &mut a, &mut b, 0).is_ok() {
            let _ = self.events.FreeEventParams(code, a, b);
            match code as u32 {
                EC_COMPLETE => end = true,
                EC_ERRORABORT | EC_USERABORT => return Err(E_FAIL.into()),
                _ => (),
            }
        }
        Ok(end)
    }
    pub unsafe fn rewind(&self) -> Result<()> {
        self.position.SetCurrentPosition(0.0)
    }
    pub unsafe fn current_position(&self) -> f64 {
        self.position.CurrentPosition().unwrap_or(0.0)
    }
}
impl Drop for Graph {
    fn drop(&mut self) {
        unsafe {
            let _ = self.control.Stop();
            let _ = self.window.SetVisible(0);
            let _ = self.window.SetOwner(0);
        }
    }
}
