use windows::Win32::{
    Foundation::{HWND, RECT},
    UI::{
        HiDpi::{
            GetDpiForSystem, GetDpiForWindow, SetProcessDpiAwarenessContext,
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        },
        WindowsAndMessaging::{
            GetSystemMetrics, SetProcessDPIAware, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN,
            SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
        },
    },
};

/// Enable Per-Monitor V2 DPI awareness so desktop rendering and UI run at true physical pixels.
pub unsafe fn enable() {
    if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_err() {
        let _ = SetProcessDPIAware();
    }
}

pub unsafe fn primary_size() -> (i32, i32) {
    let w = GetSystemMetrics(SM_CXSCREEN).max(1);
    let h = GetSystemMetrics(SM_CYSCREEN).max(1);
    (w, h)
}

#[allow(dead_code)]
pub unsafe fn virtual_rect() -> RECT {
    let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
    let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
    let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
    let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
    if w > 0 && h > 0 {
        RECT {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        }
    } else {
        let (pw, ph) = primary_size();
        RECT {
            left: 0,
            top: 0,
            right: pw,
            bottom: ph,
        }
    }
}

pub unsafe fn system_dpi() -> u32 {
    let dpi = GetDpiForSystem();
    if dpi >= 96 {
        dpi
    } else {
        96
    }
}

pub unsafe fn window_dpi(hwnd: HWND) -> u32 {
    if !hwnd.0.is_null() {
        let dpi = GetDpiForWindow(hwnd);
        if dpi >= 96 {
            return dpi;
        }
    }
    system_dpi()
}

pub fn scale(px: i32, dpi: u32) -> i32 {
    ((px as f64 * dpi as f64) / 96.0).round() as i32
}

#[test]
fn scale_math() {
    assert_eq!(scale(100, 96), 100);
    assert_eq!(scale(100, 120), 125);
    assert_eq!(scale(100, 144), 150);
    assert_eq!(scale(100, 192), 200);
}
