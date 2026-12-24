use crate::dpi;
use std::{collections::HashSet, sync::OnceLock};
use windows::{
    core::{w, Result, PWSTR},
    Win32::{
        Foundation::*,
        Graphics::{
            Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS},
            Gdi::*,
        },
        System::{
            LibraryLoader::GetModuleHandleW,
            Threading::{
                GetCurrentProcess, GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW,
                SetPriorityClass, BELOW_NORMAL_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS,
                PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
        UI::WindowsAndMessaging::*,
    },
};

#[derive(Clone, Debug)]
pub struct DesktopTarget {
    pub host: HWND,
    pub insert_after: Option<HWND>,
    pub rect_in_host: RECT,
    pub physical_width: i32,
    pub physical_height: i32,
}

#[derive(Default)]
struct LayerSearch {
    def_host: HWND,
    def_view: HWND,
    worker: HWND,
}

unsafe extern "system" fn find_layer_proc(top: HWND, data: LPARAM) -> BOOL {
    let search = &mut *(data.0 as *mut LayerSearch);
    if let Ok(def) = FindWindowExW(top, None, w!("SHELLDLL_DefView"), None) {
        if !def.0.is_null() {
            search.def_host = top;
            search.def_view = def;
            if let Ok(worker) = FindWindowExW(None, top, w!("WorkerW"), None) {
                if !worker.0.is_null() {
                    search.worker = worker;
                }
            }
            return FALSE;
        }
    }
    TRUE
}

fn spawn_workerw(prog: HWND) {
    unsafe {
        let _ = SendMessageTimeoutW(
            prog,
            0x052c,
            WPARAM(0x0d),
            LPARAM(0x01),
            SMTO_NORMAL | SMTO_ABORTIFHUNG,
            1000,
            None,
        );
        let _ = SendMessageTimeoutW(
            prog,
            0x052c,
            WPARAM(0x0d),
            LPARAM(0x00),
            SMTO_NORMAL | SMTO_ABORTIFHUNG,
            1000,
            None,
        );
    }
}

/// Locate the desktop wallpaper host window behind desktop icons across Win10 & Win11 (22H2/23H2/24H2).
pub unsafe fn locate_target(spawn: bool) -> Option<DesktopTarget> {
    let prog = FindWindowW(w!("Progman"), None).ok()?;
    if prog.0.is_null() {
        return None;
    }
    if spawn {
        spawn_workerw(prog);
    }

    let mut search = LayerSearch::default();
    let _ = EnumWindows(
        Some(find_layer_proc),
        LPARAM(&mut search as *mut LayerSearch as isize),
    );

    let (host, insert_after) = if !search.worker.0.is_null() && search.def_host != prog {
        // Classic Win10 / Win11 22H2-23H2 layout:
        // Top-level WorkerW holding SHELLDLL_DefView, followed in Z-order by wallpaper WorkerW.
        (search.worker, Some(HWND_TOP))
    } else if let Ok(def_in_prog) = FindWindowExW(prog, None, w!("SHELLDLL_DefView"), None) {
        // Windows 11 24H2 layout: SHELLDLL_DefView and a child WorkerW live inside Progman.
        if let Ok(child_worker) = FindWindowExW(prog, def_in_prog, w!("WorkerW"), None) {
            if !child_worker.0.is_null() {
                (child_worker, Some(HWND_TOP))
            } else {
                (prog, Some(def_in_prog))
            }
        } else if let Ok(child_worker) = FindWindowExW(prog, None, w!("WorkerW"), None) {
            if !child_worker.0.is_null() {
                (child_worker, Some(HWND_TOP))
            } else {
                (prog, Some(def_in_prog))
            }
        } else {
            (prog, Some(def_in_prog))
        }
    } else if !search.worker.0.is_null() {
        (search.worker, Some(HWND_TOP))
    } else {
        // Retry once with legacy 0x052C wParam=0
        if spawn {
            let _ = SendMessageTimeoutW(
                prog,
                0x052c,
                WPARAM(0),
                LPARAM(0),
                SMTO_NORMAL | SMTO_ABORTIFHUNG,
                1000,
                None,
            );
            let mut retry = LayerSearch::default();
            let _ = EnumWindows(
                Some(find_layer_proc),
                LPARAM(&mut retry as *mut LayerSearch as isize),
            );
            if !retry.worker.0.is_null() {
                (retry.worker, Some(HWND_TOP))
            } else {
                (prog, None)
            }
        } else {
            return None;
        }
    };

    // Use true physical primary monitor size (or full host rect if larger on single screen).
    let (pw, ph) = dpi::primary_size();
    let mut pts = [POINT { x: 0, y: 0 }, POINT { x: pw, y: ph }];
    MapWindowPoints(HWND::default(), host, &mut pts);
    let mut rect_in_host = RECT {
        left: pts[0].x,
        top: pts[0].y,
        right: pts[1].x,
        bottom: pts[1].y,
    };
    if rect_in_host.right <= rect_in_host.left || rect_in_host.bottom <= rect_in_host.top {
        let mut client = RECT::default();
        if GetClientRect(host, &mut client).is_ok() && client.right > 0 && client.bottom > 0 {
            rect_in_host = client;
        } else {
            rect_in_host = RECT {
                left: 0,
                top: 0,
                right: pw,
                bottom: ph,
            };
        }
    }
    let physical_width = (rect_in_host.right - rect_in_host.left).max(1);
    let physical_height = (rect_in_host.bottom - rect_in_host.top).max(1);

    Some(DesktopTarget {
        host,
        insert_after,
        rect_in_host,
        physical_width,
        physical_height,
    })
}

static SURFACE_CLASS: OnceLock<bool> = OnceLock::new();

unsafe extern "system" fn surface_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe fn ensure_surface_class() -> Result<()> {
    if SURFACE_CLASS.get().is_some() {
        return Ok(());
    }
    let inst = HINSTANCE(GetModuleHandleW(None)?.0);
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW | CS_OWNDC,
        lpfnWndProc: Some(surface_proc),
        hInstance: inst,
        hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
        lpszClassName: w!("FeatherWall.Surface"),
        ..Default::default()
    };
    let atom = RegisterClassW(&wc);
    if atom == 0 {
        let err = windows::core::Error::from_win32();
        // ERROR_CLASS_ALREADY_EXISTS = 1410
        if err.code().0 as u32 != 0x80070582 {
            return Err(err);
        }
    }
    let _ = SURFACE_CLASS.set(true);
    Ok(())
}

pub struct Surface {
    pub hwnd: HWND,
    pub host: Option<HWND>,
    pub width: i32,
    pub height: i32,
    pub test: bool,
}

impl Surface {
    pub unsafe fn create(test: bool, test_w: i32, test_h: i32) -> Result<Self> {
        ensure_surface_class()?;
        let inst = HINSTANCE(GetModuleHandleW(None)?.0);
        if test {
            let w = test_w.max(64);
            let h = test_h.max(64);
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("FeatherWall.Surface"),
                w!("FeatherWall.TestSurface"),
                WS_POPUP | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                0,
                0,
                w,
                h,
                None,
                None,
                inst,
                None,
            )?;
            Ok(Self {
                hwnd,
                host: None,
                width: w,
                height: h,
                test: true,
            })
        } else {
            let target = locate_target(true).ok_or(E_FAIL)?;
            let r = target.rect_in_host;
            let w = target.physical_width;
            let h = target.physical_height;
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("FeatherWall.Surface"),
                w!("FeatherWall.Wallpaper"),
                WS_CHILD | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                r.left,
                r.top,
                w,
                h,
                target.host,
                None,
                inst,
                None,
            )?;
            let _ = SetParent(hwnd, target.host);
            let after = target.insert_after.unwrap_or(HWND_TOP);
            let _ = SetWindowPos(
                hwnd,
                after,
                r.left,
                r.top,
                w,
                h,
                SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
            Ok(Self {
                hwnd,
                host: Some(target.host),
                width: w,
                height: h,
                test: false,
            })
        }
    }

    pub unsafe fn show(&self) {
        if !self.test {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOP,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = UpdateWindow(self.hwnd);
        }
    }

    pub unsafe fn valid(&self) -> bool {
        IsWindow(self.hwnd).as_bool()
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            let host = self.host;
            if IsWindow(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                let _ = DestroyWindow(self.hwnd);
            }
            if !self.test {
                refresh_desktop(host);
            }
        }
    }
}

pub unsafe fn refresh_desktop(host: Option<HWND>) {
    if let Some(h) = host {
        if IsWindow(h).as_bool() {
            let _ = RedrawWindow(
                h,
                None,
                None,
                RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW,
            );
        }
    }
    if let Ok(prog) = FindWindowW(w!("Progman"), None) {
        if !prog.0.is_null() {
            let _ = RedrawWindow(
                prog,
                None,
                None,
                RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW,
            );
        }
    }
}

unsafe fn process_exe_name(pid: u32) -> Option<String> {
    let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
    let mut buf = [0u16; 512];
    let mut len = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_FORMAT(0), PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
    let _ = CloseHandle(h);
    if !ok || len == 0 {
        return None;
    }
    let full = String::from_utf16_lossy(&buf[..len as usize]);
    full.rsplit(['\\', '/']).next().map(|s| s.to_ascii_lowercase())
}

pub unsafe fn set_low_priority(low: bool) {
    let cls = if low {
        BELOW_NORMAL_PRIORITY_CLASS
    } else {
        NORMAL_PRIORITY_CLASS
    };
    let _ = SetPriorityClass(GetCurrentProcess(), cls);
}

#[derive(Default)]
struct ConflictProbe {
    self_pid: u32,
    checked_pids: HashSet<u32>,
    found_engine: bool,
    other_layer_owner: Option<String>,
}

unsafe extern "system" fn conflict_child_proc(hwnd: HWND, data: LPARAM) -> BOOL {
    let probe = &mut *(data.0 as *mut ConflictProbe);
    if !IsWindowVisible(hwnd).as_bool() {
        return TRUE;
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == 0 || pid == probe.self_pid || !probe.checked_pids.insert(pid) {
        return TRUE;
    }
    let mut r = RECT::default();
    if GetWindowRect(hwnd, &mut r).is_ok() && (r.right - r.left) >= 300 && (r.bottom - r.top) >= 200 {
        if let Some(name) = process_exe_name(pid) {
            if name != "explorer.exe" {
                if name == "wallpaper64.exe" || name == "wallpaper32.exe" {
                    probe.found_engine = true;
                }
                if probe.other_layer_owner.is_none() {
                    probe.other_layer_owner = Some(name);
                }
            }
        }
    }
    TRUE
}

unsafe extern "system" fn conflict_top_proc(hwnd: HWND, data: LPARAM) -> BOOL {
    let probe = &mut *(data.0 as *mut ConflictProbe);
    let mut cls = [0u16; 64];
    let n = GetClassNameW(hwnd, &mut cls) as usize;
    let cname = String::from_utf16_lossy(&cls[..n]);
    if cname == "WorkerW" || cname == "Progman" {
        let _ = EnumChildWindows(hwnd, Some(conflict_child_proc), data);
        return TRUE;
    }
    // Only inspect visible or Wallpaper Engine helper windows with unique PIDs (avoids hundreds of OpenProcess calls!)
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid != 0 && pid != probe.self_pid && probe.checked_pids.insert(pid) {
        if let Some(name) = process_exe_name(pid) {
            if name == "wallpaper64.exe" || name == "wallpaper32.exe" {
                probe.found_engine = true;
            }
        }
    }
    TRUE
}

/// Read-only check for another wallpaper renderer (e.g. Wallpaper Engine) occupying the desktop layer.
/// Never terminates processes or modifies external services/configs.
pub unsafe fn detect_conflict() -> Option<String> {
    let mut probe = ConflictProbe {
        self_pid: GetCurrentProcessId(),
        ..Default::default()
    };
    let _ = EnumWindows(
        Some(conflict_top_proc),
        LPARAM(&mut probe as *mut ConflictProbe as isize),
    );
    if probe.found_engine {
        Some("检测到原版 Wallpaper Engine 正在运行，可能遮挡桌面或叠加声音，请先在托盘退出原版".into())
    } else if let Some(owner) = probe.other_layer_owner {
        Some(format!("检测到 {owner} 正在占用桌面壁纸层，可能遮挡显示"))
    } else {
        None
    }
}

struct OcclusionProbe {
    target_work: RECT,
    target_full: RECT,
    covered: bool,
}

fn rect_covers(win: RECT, area: RECT, tol: i32) -> bool {
    (area.right > area.left && area.bottom > area.top)
        && win.left <= area.left + tol
        && win.top <= area.top + tol
        && win.right >= area.right - tol
        && win.bottom >= area.bottom - tol
}

unsafe fn visible_window_bounds(hwnd: HWND) -> Option<RECT> {
    let mut r = RECT::default();
    if DwmGetWindowAttribute(
        hwnd,
        DWMWA_EXTENDED_FRAME_BOUNDS,
        (&mut r as *mut RECT).cast(),
        std::mem::size_of::<RECT>() as u32,
    )
    .is_ok()
        && r.right > r.left
        && r.bottom > r.top
    {
        return Some(r);
    }
    GetWindowRect(hwnd, &mut r).ok()?;
    Some(r)
}

unsafe extern "system" fn occlusion_enum_proc(hwnd: HWND, data: LPARAM) -> BOOL {
    let probe = &mut *(data.0 as *mut OcclusionProbe);
    if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
        return TRUE;
    }
    let ex = WINDOW_EX_STYLE(GetWindowLongW(hwnd, GWL_EXSTYLE) as u32);
    if ex.contains(WS_EX_TOOLWINDOW)
        || ex.contains(WS_EX_NOACTIVATE)
        || (ex.contains(WS_EX_LAYERED) && ex.contains(WS_EX_TRANSPARENT))
    {
        return TRUE;
    }
    // Skip fully transparent / translucent overlay windows that don't actually block the desktop.
    if ex.contains(WS_EX_LAYERED) {
        let mut alpha = 255u8;
        let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
        if GetLayeredWindowAttributes(hwnd, None, Some(&mut alpha), Some(&mut flags)).is_ok()
            && flags.contains(LWA_ALPHA)
            && alpha < 230
        {
            return TRUE;
        }
    }
    let mut cloaked: u32 = 0;
    if DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        (&mut cloaked as *mut u32).cast(),
        std::mem::size_of::<u32>() as u32,
    )
    .is_ok()
        && cloaked != 0
    {
        return TRUE;
    }
    let mut class = [0u16; 64];
    let len = GetClassNameW(hwnd, &mut class) as usize;
    let cname = String::from_utf16_lossy(&class[..len]);
    // EnumWindows walks top-to-bottom in Z-order. In Win+D ("Show Desktop") mode, Windows raises
    // the desktop WorkerW/Progman hosting SHELLDLL_DefView above normal app windows without
    // minimizing them — anything below it in Z-order is behind the desktop and cannot occlude it.
    if (cname == "WorkerW" || cname == "Progman")
        && FindWindowExW(hwnd, None, w!("SHELLDLL_DefView"), None).is_ok()
    {
        return FALSE;
    }
    if matches!(
        cname.as_str(),
        "WorkerW"
            | "Progman"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "NotifyIconOverflowWindow"
            | "Windows.UI.Core.CoreWindow"
            | "EdgeUiInputTopWndClass"
            | "Shell_InputSwitchTopLevelWindow"
            | "Xaml_WindowedPopupClass"
            | "FeatherWall.Surface"
    ) {
        return TRUE;
    }

    let Some(r) = visible_window_bounds(hwnd) else {
        return TRUE;
    };
    let tol = if IsZoomed(hwnd).as_bool() { 10 } else { 4 };
    if rect_covers(r, probe.target_work, tol) || rect_covers(r, probe.target_full, tol) {
        probe.covered = true;
        return FALSE;
    }
    TRUE
}

/// Accurate desktop occlusion detection across all visible non-minimized top-level windows
/// on the primary desktop monitor — catches both foreground fullscreen/maximized windows AND
/// maximized windows sitting behind a focused smaller window, while ignoring cloaked UWP/shell windows.
pub unsafe fn covered() -> bool {
    let primary = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !GetMonitorInfoW(primary, &mut info).as_bool() {
        return false;
    }
    let mut probe = OcclusionProbe {
        target_work: info.rcWork,
        target_full: info.rcMonitor,
        covered: false,
    };
    let _ = EnumWindows(
        Some(occlusion_enum_proc),
        LPARAM(&mut probe as *mut OcclusionProbe as isize),
    );
    probe.covered
}

#[test]
fn occlusion_rect_coverage_logic() {
    let work = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1040,
    };
    // Maximized window with slight DWM frame inset/outset covers work area.
    assert!(rect_covers(
        RECT {
            left: -7,
            top: 0,
            right: 1927,
            bottom: 1047,
        },
        work,
        10
    ));
    // Small focused window does not cover desktop.
    assert!(!rect_covers(
        RECT {
            left: 300,
            top: 200,
            right: 1100,
            bottom: 700,
        },
        work,
        4
    ));
    // Window on secondary monitor (x >= 1920) does not cover primary desktop.
    assert!(!rect_covers(
        RECT {
            left: 1920,
            top: 0,
            right: 3840,
            bottom: 1040,
        },
        work,
        10
    ));
}
