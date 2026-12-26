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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DesktopLayerHandles {
    progman: isize,
    def_host: isize,
    top_worker: isize,
    def_in_progman: isize,
    child_worker_after_def: isize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HostPlacement {
    /// Dedicated WorkerW wallpaper layer (icons live in a separate sibling/top-level layer above it).
    DedicatedWorker(isize),
    /// Parent directly into Progman strictly behind SHELLDLL_DefView.
    ProgmanBehindDefView { progman: isize, def_view: isize },
    /// Fallback into Progman at bottom of its child Z-order.
    ProgmanBottom(isize),
}

fn select_dedicated_worker(h: DesktopLayerHandles) -> Option<HostPlacement> {
    if h.top_worker != 0 && h.def_host != h.progman {
        // Classic Win10 / Win11 22H2-23H2 layout:
        // Top-level WorkerW holding SHELLDLL_DefView, followed in Z-order by wallpaper WorkerW.
        return Some(HostPlacement::DedicatedWorker(h.top_worker));
    }
    if h.def_in_progman != 0 && h.child_worker_after_def != 0 {
        // Windows 11 24H2 layout: SHELLDLL_DefView and a child WorkerW strictly below it live inside Progman.
        return Some(HostPlacement::DedicatedWorker(h.child_worker_after_def));
    }
    None
}

fn select_fallback_host(h: DesktopLayerHandles, allow_progman_bottom: bool) -> Option<HostPlacement> {
    if let Some(dedicated) = select_dedicated_worker(h) {
        return Some(dedicated);
    }
    if h.def_in_progman != 0 {
        // Never select a child WorkerW above SHELLDLL_DefView; insert directly into Progman below icons.
        return Some(HostPlacement::ProgmanBehindDefView {
            progman: h.progman,
            def_view: h.def_in_progman,
        });
    }
    if h.top_worker != 0 {
        return Some(HostPlacement::DedicatedWorker(h.top_worker));
    }
    if allow_progman_bottom && h.progman != 0 {
        return Some(HostPlacement::ProgmanBottom(h.progman));
    }
    None
}

unsafe fn probe_desktop_layers(prog: HWND) -> DesktopLayerHandles {
    let mut search = LayerSearch::default();
    let _ = EnumWindows(
        Some(find_layer_proc),
        LPARAM(&mut search as *mut LayerSearch as isize),
    );
    let def_in_prog = FindWindowExW(prog, None, w!("SHELLDLL_DefView"), None)
        .ok()
        .filter(|h| !h.0.is_null())
        .unwrap_or_default();
    let child_worker_after_def = if !def_in_prog.0.is_null() {
        FindWindowExW(prog, def_in_prog, w!("WorkerW"), None)
            .ok()
            .filter(|h| !h.0.is_null())
            .unwrap_or_default()
    } else {
        HWND::default()
    };
    DesktopLayerHandles {
        progman: prog.0 as isize,
        def_host: search.def_host.0 as isize,
        top_worker: search.worker.0 as isize,
        def_in_progman: def_in_prog.0 as isize,
        child_worker_after_def: child_worker_after_def.0 as isize,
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

    let mut layers = probe_desktop_layers(prog);
    let placement = if let Some(p) = select_dedicated_worker(layers) {
        p
    } else if spawn {
        // Retry once with legacy 0x052C wParam=0 before falling back to Progman directly.
        let _ = SendMessageTimeoutW(
            prog,
            0x052c,
            WPARAM(0),
            LPARAM(0),
            SMTO_NORMAL | SMTO_ABORTIFHUNG,
            1000,
            None,
        );
        layers = probe_desktop_layers(prog);
        select_fallback_host(layers, true)?
    } else {
        select_fallback_host(layers, false)?
    };

    let (host, insert_after) = match placement {
        HostPlacement::DedicatedWorker(w) => (HWND(w as _), Some(HWND_TOP)),
        HostPlacement::ProgmanBehindDefView { progman, def_view } => {
            (HWND(progman as _), Some(HWND(def_view as _)))
        }
        HostPlacement::ProgmanBottom(progman) => (HWND(progman as _), Some(HWND_BOTTOM)),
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
    pub insert_after: Option<HWND>,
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
                insert_after: None,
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
            let after = target.insert_after.unwrap_or(HWND_BOTTOM);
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
                insert_after: target.insert_after,
                width: w,
                height: h,
                test: false,
            })
        }
    }

    pub unsafe fn show(&self) {
        if !self.test {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            // Preserve the Z-order placement below SHELLDLL_DefView when hosted directly in Progman.
            let after = match self.insert_after {
                Some(h) if h == HWND_TOP || h == HWND_BOTTOM || IsWindow(h).as_bool() => h,
                _ => HWND_BOTTOM,
            };
            let _ = SetWindowPos(
                self.hwnd,
                after,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RectPx {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl RectPx {
    fn from_rect(r: RECT) -> Self {
        Self {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        }
    }

    fn is_non_empty(self) -> bool {
        self.right > self.left && self.bottom > self.top
    }

    fn covers(self, target: Self, tolerance: i32) -> bool {
        self.is_non_empty()
            && target.is_non_empty()
            && self.left <= target.left + tolerance
            && self.top <= target.top + tolerance
            && self.right >= target.right - tolerance
            && self.bottom >= target.bottom - tolerance
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LayeredOpacity {
    /// Window does not have WS_EX_LAYERED.
    NotLayered,
    /// WS_EX_LAYERED using SetLayeredWindowAttributes.
    Attributes {
        alpha: u8,
        has_alpha: bool,
        has_colorkey: bool,
    },
    /// WS_EX_LAYERED using UpdateLayeredWindow (per-pixel alpha) or uninitialized.
    PerPixelOrUnknown,
}

#[derive(Clone, Copy, Debug)]
struct WindowSample<'a> {
    class_name: &'a str,
    pid: u32,
    visible: bool,
    iconic: bool,
    zoomed: bool,
    cloaked: bool,
    is_child: bool,
    is_tool_window: bool,
    is_no_activate: bool,
    is_transparent: bool,
    is_desktop_host: bool,
    empty_region: bool,
    layered: LayeredOpacity,
    bounds: RectPx,
}

const ZOOMED_COVER_TOLERANCE_PX: i32 = 8;
const UNZOOMED_COVER_TOLERANCE_PX: i32 = 4;
const OPAQUE_ALPHA_THRESHOLD: u8 = 250;

fn is_ignored_window_class(class_name: &str) -> bool {
    class_name.starts_with("FeatherWall.")
        || matches!(
            class_name,
            "WorkerW"
                | "Progman"
                | "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "NotifyIconOverflowWindow"
                | "TopLevelWindowForOverflowXamlIsland"
                | "DV2ControlHost"
                | "Windows.UI.Core.CoreWindow"
                | "Shell_LightDismissOverlay"
                | "Shell_InputSwitchTopLevelWindow"
                | "ForegroundStaging"
                | "MultitaskingViewFrame"
                | "ImmersiveLauncher"
                | "EdgeUiInputWndClass"
                | "EdgeUiInputTopWndClass"
                | "DummyDWMListenerWindow"
                | "XamlExplorerHostIslandWindow"
                | "#32768"
                | "#32769"
                | "tooltips_class32"
        )
}

fn is_opaque_layered(layered: LayeredOpacity) -> bool {
    match layered {
        LayeredOpacity::NotLayered => true,
        LayeredOpacity::Attributes {
            alpha,
            has_alpha,
            has_colorkey,
        } => !has_colorkey && has_alpha && alpha >= OPAQUE_ALPHA_THRESHOLD,
        LayeredOpacity::PerPixelOrUnknown => false,
    }
}

fn window_occludes_target(w: &WindowSample<'_>, target_work: RectPx, self_pid: u32) -> bool {
    if !w.visible
        || w.iconic
        || w.cloaked
        || w.is_child
        || w.is_tool_window
        || w.is_no_activate
        || w.is_transparent
        || w.is_desktop_host
        || w.empty_region
        || (self_pid != 0 && w.pid == self_pid)
        || is_ignored_window_class(w.class_name)
        || !is_opaque_layered(w.layered)
    {
        return false;
    }
    let tol = if w.zoomed {
        ZOOMED_COVER_TOLERANCE_PX
    } else {
        UNZOOMED_COVER_TOLERANCE_PX
    };
    w.bounds.covers(target_work, tol)
}

#[cfg(test)]
fn z_order_occludes_target(
    windows_top_to_bottom: &[WindowSample<'_>],
    target_work: RectPx,
    self_pid: u32,
) -> bool {
    for w in windows_top_to_bottom {
        if w.visible && w.is_desktop_host {
            // Reached the desktop icons layer in Z-order (e.g. raised by Win+D Show Desktop).
            break;
        }
        if window_occludes_target(w, target_work, self_pid) {
            return true;
        }
    }
    false
}

fn ascii_class_buf<'a>(wide: &[u16], out: &'a mut [u8; 96]) -> &'a str {
    let len = wide.len().min(out.len());
    for (dst, &ch) in out[..len].iter_mut().zip(&wide[..len]) {
        *dst = if ch < 0x80 { ch as u8 } else { b'?' };
    }
    std::str::from_utf8(&out[..len]).unwrap_or("")
}

unsafe fn window_bounds(hwnd: HWND) -> Option<RectPx> {
    let mut dwm_rect = RECT::default();
    if DwmGetWindowAttribute(
        hwnd,
        DWMWA_EXTENDED_FRAME_BOUNDS,
        (&mut dwm_rect as *mut RECT).cast(),
        std::mem::size_of::<RECT>() as u32,
    )
    .is_ok()
    {
        let px = RectPx::from_rect(dwm_rect);
        if px.is_non_empty() {
            return Some(px);
        }
    }
    let mut wr = RECT::default();
    if GetWindowRect(hwnd, &mut wr).is_ok() {
        let px = RectPx::from_rect(wr);
        if px.is_non_empty() {
            return Some(px);
        }
    }
    None
}

unsafe fn is_dwm_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        (&mut cloaked as *mut u32).cast(),
        std::mem::size_of::<u32>() as u32,
    )
    .is_ok()
        && cloaked != 0
}

unsafe fn query_layered_opacity(hwnd: HWND, ex: WINDOW_EX_STYLE) -> LayeredOpacity {
    if !ex.contains(WS_EX_LAYERED) {
        return LayeredOpacity::NotLayered;
    }
    let mut color_key = COLORREF(0);
    let mut alpha: u8 = 0;
    let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
    if GetLayeredWindowAttributes(
        hwnd,
        Some(&mut color_key),
        Some(&mut alpha),
        Some(&mut flags),
    )
    .is_ok()
    {
        LayeredOpacity::Attributes {
            alpha,
            has_alpha: flags.contains(LWA_ALPHA),
            has_colorkey: flags.contains(LWA_COLORKEY),
        }
    } else {
        LayeredOpacity::PerPixelOrUnknown
    }
}

struct OcclusionScan {
    self_pid: u32,
    target_work: RectPx,
    covered: bool,
}

unsafe extern "system" fn occlusion_enum_proc(hwnd: HWND, data: LPARAM) -> BOOL {
    let scan = &mut *(data.0 as *mut OcclusionScan);
    if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
        return TRUE;
    }

    let mut cls_w = [0u16; 96];
    let cls_len = GetClassNameW(hwnd, &mut cls_w) as usize;
    let mut cls_b = [0u8; 96];
    let class_name = ascii_class_buf(&cls_w[..cls_len.min(cls_w.len())], &mut cls_b);

    // Stop scanning once we reach the visible desktop icons host in Z-order (handles Win+D cleanly).
    if matches!(class_name, "WorkerW" | "Progman")
        && FindWindowExW(hwnd, None, w!("SHELLDLL_DefView"), None)
            .is_ok_and(|def| !def.0.is_null())
    {
        return FALSE;
    }
    if is_ignored_window_class(class_name) {
        return TRUE;
    }

    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid != 0 && pid == scan.self_pid {
        return TRUE;
    }

    let style = WINDOW_STYLE(GetWindowLongW(hwnd, GWL_STYLE) as u32);
    let ex = WINDOW_EX_STYLE(GetWindowLongW(hwnd, GWL_EXSTYLE) as u32);
    if style.contains(WS_CHILD)
        || ex.contains(WS_EX_TOOLWINDOW)
        || ex.contains(WS_EX_NOACTIVATE)
        || ex.contains(WS_EX_TRANSPARENT)
    {
        return TRUE;
    }

    let Some(bounds) = window_bounds(hwnd) else {
        return TRUE;
    };
    let zoomed = IsZoomed(hwnd).as_bool();
    let tol = if zoomed {
        ZOOMED_COVER_TOLERANCE_PX
    } else {
        UNZOOMED_COVER_TOLERANCE_PX
    };
    if !bounds.covers(scan.target_work, tol) {
        return TRUE;
    }

    // Only invoke DWM cloaked, layered-attribute, and region checks on covering candidates.
    let cloaked = is_dwm_cloaked(hwnd);
    let layered = query_layered_opacity(hwnd, ex);
    let mut rgn_rect = RECT::default();
    let empty_region = GetWindowRgnBox(hwnd, &mut rgn_rect) == NULLREGION;

    let sample = WindowSample {
        class_name,
        pid,
        visible: true,
        iconic: false,
        zoomed,
        cloaked,
        is_child: false,
        is_tool_window: false,
        is_no_activate: false,
        is_transparent: false,
        is_desktop_host: false,
        empty_region,
        layered,
        bounds,
    };
    if window_occludes_target(&sample, scan.target_work, scan.self_pid) {
        scan.covered = true;
        return FALSE;
    }
    TRUE
}

unsafe fn monitor_work_rect(monitor: HMONITOR) -> Option<RectPx> {
    if monitor.0.is_null() {
        return None;
    }
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !GetMonitorInfoW(monitor, &mut info).as_bool() {
        return None;
    }
    let work = RectPx::from_rect(info.rcWork);
    if work.is_non_empty() {
        Some(work)
    } else {
        let mon = RectPx::from_rect(info.rcMonitor);
        mon.is_non_empty().then_some(mon)
    }
}

unsafe fn primary_monitor_work_rect() -> Option<RectPx> {
    let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
    monitor_work_rect(mon).or_else(|| {
        let (pw, ph) = dpi::primary_size();
        let r = RectPx {
            left: 0,
            top: 0,
            right: pw,
            bottom: ph,
        };
        r.is_non_empty().then_some(r)
    })
}

unsafe fn covered_for_rect(target_work: RectPx) -> bool {
    let mut scan = OcclusionScan {
        self_pid: GetCurrentProcessId(),
        target_work,
        covered: false,
    };
    let _ = EnumWindows(
        Some(occlusion_enum_proc),
        LPARAM(&mut scan as *mut OcclusionScan as isize),
    );
    scan.covered
}

/// Z-order occlusion detection for the monitor hosting `surface_hwnd` (falling back to primary monitor).
/// Detects any visible, uncloaked, opaque maximized or fullscreen/work-area-covering window above the desktop,
/// even when a smaller dialog/chat/tool window is focused in front of it.
pub unsafe fn covered_for_window(surface_hwnd: HWND) -> bool {
    let target = if !surface_hwnd.0.is_null() && IsWindow(surface_hwnd).as_bool() {
        monitor_work_rect(MonitorFromWindow(surface_hwnd, MONITOR_DEFAULTTOPRIMARY))
            .or_else(|| primary_monitor_work_rect())
    } else {
        primary_monitor_work_rect()
    };
    let Some(target_work) = target else {
        return false;
    };
    covered_for_rect(target_work)
}

/// Z-order full-screen / maximized occlusion detection for the primary wallpaper monitor.
pub unsafe fn covered() -> bool {
    let Some(target_work) = primary_monitor_work_rect() else {
        return false;
    };
    covered_for_rect(target_work)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SELF_PID: u32 = 4242;
    const PRIMARY_WORK: RectPx = RectPx {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1032,
    };
    const PRIMARY_FULL: RectPx = RectPx {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };

    fn base_window<'a>(class_name: &'a str, pid: u32, bounds: RectPx) -> WindowSample<'a> {
        WindowSample {
            class_name,
            pid,
            visible: true,
            iconic: false,
            zoomed: false,
            cloaked: false,
            is_child: false,
            is_tool_window: false,
            is_no_activate: false,
            is_transparent: false,
            is_desktop_host: false,
            empty_region: false,
            layered: LayeredOpacity::NotLayered,
            bounds,
        }
    }

    #[test]
    fn small_focused_window_over_maximized_background_is_occluded() {
        let small_focused = base_window(
            "TXGuiFoundation",
            1001,
            RectPx {
                left: 600,
                top: 240,
                right: 1200,
                bottom: 720,
            },
        );
        let mut maximized_bg = base_window("Chrome_WidgetWin_1", 2002, PRIMARY_WORK);
        maximized_bg.zoomed = true;
        let mut desktop = base_window("WorkerW", 300, PRIMARY_FULL);
        desktop.is_desktop_host = true;

        assert!(z_order_occludes_target(
            &[small_focused, maximized_bg, desktop],
            PRIMARY_WORK,
            SELF_PID
        ));
    }

    #[test]
    fn small_focused_window_over_non_maximized_background_is_not_occluded() {
        let small_focused = base_window(
            "Notepad",
            1001,
            RectPx {
                left: 600,
                top: 240,
                right: 1200,
                bottom: 720,
            },
        );
        let partial_bg = base_window(
            "Chrome_WidgetWin_1",
            2002,
            RectPx {
                left: 80,
                top: 40,
                right: 1840,
                bottom: 980,
            },
        );
        let mut desktop = base_window("WorkerW", 300, PRIMARY_FULL);
        desktop.is_desktop_host = true;

        assert!(!z_order_occludes_target(
            &[small_focused, partial_bg, desktop],
            PRIMARY_WORK,
            SELF_PID
        ));
    }

    #[test]
    fn small_focused_window_over_borderless_fullscreen_is_occluded() {
        let small_focused = base_window(
            "#32770",
            1001,
            RectPx {
                left: 700,
                top: 350,
                right: 1100,
                bottom: 580,
            },
        );
        let fullscreen_game = base_window("UnrealWindow", 2003, PRIMARY_FULL);

        assert!(z_order_occludes_target(
            &[small_focused, fullscreen_game],
            PRIMARY_WORK,
            SELF_PID
        ));
    }

    #[test]
    fn cloaked_and_minimized_maximized_windows_are_not_occluded() {
        let mut cloaked_uwp = base_window("ApplicationFrameWindow", 2004, PRIMARY_WORK);
        cloaked_uwp.zoomed = true;
        cloaked_uwp.cloaked = true;

        let mut minimized_app = base_window("Chrome_WidgetWin_1", 2005, PRIMARY_WORK);
        minimized_app.zoomed = true;
        minimized_app.iconic = true;

        let mut invisible_app = base_window("CabinetWClass", 2006, PRIMARY_WORK);
        invisible_app.zoomed = true;
        invisible_app.visible = false;

        assert!(!z_order_occludes_target(
            &[cloaked_uwp, minimized_app, invisible_app],
            PRIMARY_WORK,
            SELF_PID
        ));
    }

    #[test]
    fn featherwall_and_shell_windows_are_ignored() {
        let mut fw_main = base_window("FeatherWall.Engine.081", SELF_PID, PRIMARY_WORK);
        fw_main.zoomed = true;

        // AppContainer sandbox worker runs under a different PID, matched by FeatherWall.* class prefix.
        let mut fw_sandbox = base_window("FeatherWall.Surface", 9999, PRIMARY_FULL);
        fw_sandbox.zoomed = true;

        let progman = base_window("Progman", 300, PRIMARY_FULL);
        let workerw = base_window("WorkerW", 300, PRIMARY_FULL);
        let tray = base_window("Shell_TrayWnd", 300, PRIMARY_FULL);
        let sec_tray = base_window("Shell_SecondaryTrayWnd", 300, PRIMARY_FULL);
        let start_host = base_window("DV2ControlHost", 300, PRIMARY_FULL);
        let core_wnd = base_window("Windows.UI.Core.CoreWindow", 301, PRIMARY_FULL);
        let light_dismiss = base_window("Shell_LightDismissOverlay", 300, PRIMARY_FULL);

        assert!(!z_order_occludes_target(
            &[
                fw_main,
                fw_sandbox,
                progman,
                workerw,
                tray,
                sec_tray,
                start_host,
                core_wnd,
                light_dismiss
            ],
            PRIMARY_WORK,
            SELF_PID
        ));
    }

    #[test]
    fn tool_transparent_and_non_opaque_layered_windows_are_ignored() {
        let mut tool = base_window("HudClass", 5001, PRIMARY_FULL);
        tool.is_tool_window = true;

        let mut no_act = base_window("OsdClass", 5002, PRIMARY_FULL);
        no_act.is_no_activate = true;

        let mut click_through = base_window("DimmerOverlay", 5003, PRIMARY_FULL);
        click_through.is_transparent = true;

        let mut semi_layered = base_window("OverlayApp", 5004, PRIMARY_FULL);
        semi_layered.layered = LayeredOpacity::Attributes {
            alpha: 180,
            has_alpha: true,
            has_colorkey: false,
        };

        let mut colorkey_layered = base_window("ChromaOverlay", 5005, PRIMARY_FULL);
        colorkey_layered.layered = LayeredOpacity::Attributes {
            alpha: 255,
            has_alpha: true,
            has_colorkey: true,
        };

        let mut per_pixel_layered = base_window("DeskPetOverlay", 5006, PRIMARY_FULL);
        per_pixel_layered.layered = LayeredOpacity::PerPixelOrUnknown;

        let mut empty_rgn = base_window("ClippedWindow", 5007, PRIMARY_FULL);
        empty_rgn.empty_region = true;

        assert!(!z_order_occludes_target(
            &[
                tool,
                no_act,
                click_through,
                semi_layered,
                colorkey_layered,
                per_pixel_layered,
                empty_rgn
            ],
            PRIMARY_WORK,
            SELF_PID
        ));

        let mut opaque_layered = base_window("OpaqueLayeredApp", 5008, PRIMARY_WORK);
        opaque_layered.zoomed = true;
        opaque_layered.layered = LayeredOpacity::Attributes {
            alpha: 255,
            has_alpha: true,
            has_colorkey: false,
        };
        assert!(z_order_occludes_target(
            &[opaque_layered],
            PRIMARY_WORK,
            SELF_PID
        ));
    }

    #[test]
    fn multi_monitor_and_dwm_bounds_tolerance() {
        let mut max_on_secondary = base_window(
            "Chrome_WidgetWin_1",
            6001,
            RectPx {
                left: 1920,
                top: 0,
                right: 3840,
                bottom: 1032,
            },
        );
        max_on_secondary.zoomed = true;
        assert!(!z_order_occludes_target(
            &[max_on_secondary],
            PRIMARY_WORK,
            SELF_PID
        ));

        // Focused small window on secondary monitor + maximized window on primary monitor -> occluded.
        let small_on_secondary = base_window(
            "Notepad",
            6002,
            RectPx {
                left: 2100,
                top: 200,
                right: 2600,
                bottom: 650,
            },
        );
        let mut max_on_primary_dpi_rounded = base_window(
            "ApplicationFrameWindow",
            6003,
            RectPx {
                left: 2,
                top: 1,
                right: 1918,
                bottom: 1030,
            },
        );
        max_on_primary_dpi_rounded.zoomed = true;
        assert!(z_order_occludes_target(
            &[small_on_secondary, max_on_primary_dpi_rounded],
            PRIMARY_WORK,
            SELF_PID
        ));

        // Non-maximized window inset by 7px visible margin (outside unzoomed 4px tolerance) -> not occluded.
        let slightly_inset = base_window(
            "Chrome_WidgetWin_1",
            6004,
            RectPx {
                left: 7,
                top: 0,
                right: 1913,
                bottom: 1025,
            },
        );
        assert!(!z_order_occludes_target(
            &[slightly_inset],
            PRIMARY_WORK,
            SELF_PID
        ));

        // Clamped tiny zoomed window (ptMaxSize smaller than monitor) -> not occluded.
        let mut tiny_zoomed = base_window(
            "ConsoleWindowClass",
            6005,
            RectPx {
                left: 0,
                top: 0,
                right: 1000,
                bottom: 700,
            },
        );
        tiny_zoomed.zoomed = true;
        assert!(!z_order_occludes_target(
            &[tiny_zoomed],
            PRIMARY_WORK,
            SELF_PID
        ));

        // Top-docked taskbar work area.
        let top_taskbar_work = RectPx {
            left: 0,
            top: 48,
            right: 1920,
            bottom: 1080,
        };
        let mut max_top_tb = base_window("CabinetWClass", 6006, top_taskbar_work);
        max_top_tb.zoomed = true;
        assert!(z_order_occludes_target(
            &[max_top_tb],
            top_taskbar_work,
            SELF_PID
        ));
    }

    #[test]
    fn show_desktop_stops_z_order_scan_at_desktop_host() {
        let mut desktop_raised = base_window("WorkerW", 300, PRIMARY_FULL);
        desktop_raised.is_desktop_host = true;

        let mut maximized_behind_desktop = base_window("Chrome_WidgetWin_1", 7001, PRIMARY_WORK);
        maximized_behind_desktop.zoomed = true;

        assert!(!z_order_occludes_target(
            &[desktop_raised, maximized_behind_desktop],
            PRIMARY_WORK,
            SELF_PID
        ));
    }

    #[test]
    fn desktop_host_placement_keeps_icons_above_wallpaper() {
        // Classic Win10 / Win11 23H2: SHELLDLL_DefView inside top-level WorkerW, wallpaper WorkerW behind it.
        let win10 = DesktopLayerHandles {
            progman: 10,
            def_host: 20,
            top_worker: 30,
            def_in_progman: 0,
            child_worker_after_def: 0,
        };
        assert_eq!(
            select_fallback_host(win10, true),
            Some(HostPlacement::DedicatedWorker(30))
        );

        // Win11 24H2: SHELLDLL_DefView + child WorkerW below it inside Progman.
        let win11_24h2 = DesktopLayerHandles {
            progman: 10,
            def_host: 10,
            top_worker: 0,
            def_in_progman: 40,
            child_worker_after_def: 50,
        };
        assert_eq!(
            select_fallback_host(win11_24h2, true),
            Some(HostPlacement::DedicatedWorker(50))
        );

        // Progman has SHELLDLL_DefView but NO child WorkerW below it: must insert strictly behind def_view.
        let progman_only = DesktopLayerHandles {
            progman: 10,
            def_host: 10,
            top_worker: 0,
            def_in_progman: 40,
            child_worker_after_def: 0,
        };
        assert_eq!(
            select_fallback_host(progman_only, true),
            Some(HostPlacement::ProgmanBehindDefView {
                progman: 10,
                def_view: 40
            })
        );

        // Last-resort Progman fallback never puts wallpaper at HWND_TOP over unknown children.
        let bare_progman = DesktopLayerHandles {
            progman: 10,
            def_host: 0,
            top_worker: 0,
            def_in_progman: 0,
            child_worker_after_def: 0,
        };
        assert_eq!(
            select_fallback_host(bare_progman, true),
            Some(HostPlacement::ProgmanBottom(10))
        );
        assert_eq!(select_fallback_host(bare_progman, false), None);
    }
}
