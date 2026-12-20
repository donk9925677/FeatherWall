#![windows_subsystem = "windows"]

mod appcontainer;
mod budget;
mod d3d_scene;
mod desktop;
mod dpi;
mod gpu;
mod graph;
mod icons;
mod import;
mod library;
mod picture;
mod pkg;
mod player;
mod sandbox;
mod sandbox_media;
mod scene;
mod settings;
mod tex;
mod theme;
mod ui;
mod video;
mod web;

use windows::{
    core::{w, HSTRING},
    Win32::{
        Graphics::GdiPlus::{GdiplusShutdown, GdiplusStartup, GdiplusStartupInput},
        System::Com::*,
        UI::WindowsAndMessaging::*,
    },
};

fn main() {
    let arg = std::env::args().nth(1);
    if arg.as_deref() == Some("--isolated-media-worker") {
        std::process::exit(appcontainer::worker_main());
    }
    if arg.as_deref() == Some("--probe-sandbox-security") {
        std::process::exit(appcontainer::security_probe());
    }
    if arg.as_deref() == Some("--probe-sandbox-media") {
        std::process::exit(sandbox_media::media_probe());
    }
    let test = arg.as_deref().filter(|s| {
        matches!(
            *s,
            "--probe-idle" | "--probe-video" | "--probe-scene" | "--probe-web" | "--probe-sleep"
        )
    });
    unsafe {
        // Must be called before creating any windows or querying screen metrics.
        dpi::enable();

        if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
            std::process::exit(2)
        }
        let mut token = 0;
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            ..Default::default()
        };
        if GdiplusStartup(&mut token, &input, std::ptr::null_mut()).0 != 0 {
            std::process::exit(3)
        }
        let result = ui::run(test);
        GdiplusShutdown(token);
        CoUninitialize();
        match result {
            Ok(code) => std::process::exit(code),
            Err(e) => {
                if test.is_none() {
                    MessageBoxW(
                        None,
                        &HSTRING::from(format!("启动失败\n{e}")),
                        w!("轻幕"),
                        MB_ICONERROR,
                    );
                }
                std::process::exit(4)
            }
        }
    }
}
