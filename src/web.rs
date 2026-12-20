use std::{
    ffi::c_void,
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    ptr,
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};
use windows::{
    core::{s, HSTRING, HRESULT, PCWSTR},
    Win32::{
        Foundation::{BOOL, E_FAIL, HWND, RECT, S_OK},
        System::LibraryLoader::{GetProcAddress, LoadLibraryW},
    },
};

type CreateWebViewEnvFn = unsafe extern "system" fn(
    check_running_instance: BOOL,
    runtime_type: i32,
    user_data_folder: PCWSTR,
    environment_options: *mut c_void,
    completed_handler: *mut c_void,
) -> HRESULT;

fn find_embedded_webview_dll() -> Option<PathBuf> {
    let base = PathBuf::from(r"C:\Program Files (x86)\Microsoft\EdgeWebView\Application");
    if base.is_dir() {
        let mut versions: Vec<PathBuf> = fs::read_dir(&base)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        versions.sort();
        for dir in versions.into_iter().rev() {
            let dll = dir.join("EBWebView").join("x64").join("EmbeddedBrowserWebView.dll");
            if dll.is_file() {
                return Some(dll);
            }
        }
    }
    None
}

// Minimal COM vtable helpers for WebView2 1.0 frozen ABI
#[repr(C)]
struct IUnknownVtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const windows::core::GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

unsafe fn com_release(obj: *mut c_void) {
    if !obj.is_null() {
        let vtbl = *(obj as *const *const IUnknownVtbl);
        ((*vtbl).release)(obj);
    }
}

unsafe fn com_add_ref(obj: *mut c_void) {
    if !obj.is_null() {
        let vtbl = *(obj as *const *const IUnknownVtbl);
        ((*vtbl).add_ref)(obj);
    }
}

#[repr(C)]
struct HandlerVtbl {
    base: IUnknownVtbl,
    invoke: unsafe extern "system" fn(*mut c_void, HRESULT, *mut c_void) -> HRESULT,
}

#[repr(C)]
struct ComCallback {
    vtbl: *const HandlerVtbl,
    refs: AtomicU32,
    on_done: Option<Box<dyn FnOnce(HRESULT, *mut c_void)>>,
}

unsafe extern "system" fn cb_qi(
    this: *mut c_void,
    _iid: *const windows::core::GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_FAIL;
    }
    *out = this;
    cb_add_ref(this);
    S_OK
}

unsafe extern "system" fn cb_add_ref(this: *mut c_void) -> u32 {
    let me = &*(this as *const ComCallback);
    me.refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn cb_release(this: *mut c_void) -> u32 {
    let me = &*(this as *const ComCallback);
    let prev = me.refs.fetch_sub(1, Ordering::AcqRel);
    if prev == 1 {
        drop(Box::from_raw(this as *mut ComCallback));
        0
    } else {
        prev - 1
    }
}

unsafe extern "system" fn cb_invoke(this: *mut c_void, hr: HRESULT, iface: *mut c_void) -> HRESULT {
    let me = &mut *(this as *mut ComCallback);
    if let Some(f) = me.on_done.take() {
        f(hr, iface);
    }
    S_OK
}

static HANDLER_VTBL: HandlerVtbl = HandlerVtbl {
    base: IUnknownVtbl {
        query_interface: cb_qi,
        add_ref: cb_add_ref,
        release: cb_release,
    },
    invoke: cb_invoke,
};

fn make_handler<F: FnOnce(HRESULT, *mut c_void) + 'static>(f: F) -> *mut c_void {
    let b = Box::new(ComCallback {
        vtbl: &HANDLER_VTBL,
        refs: AtomicU32::new(1),
        on_done: Some(Box::new(f)),
    });
    Box::into_raw(b) as *mut c_void
}

// ICoreWebView2Environment slot 3: CreateCoreWebView2Controller(HWND, handler)
unsafe fn env_create_controller(env: *mut c_void, hwnd: HWND, handler: *mut c_void) -> HRESULT {
    let vtbl = *(env as *const *const *const c_void);
    let func: unsafe extern "system" fn(*mut c_void, HWND, *mut c_void) -> HRESULT =
        std::mem::transmute(*vtbl.add(3));
    func(env, hwnd, handler)
}

// ICoreWebView2Controller slots: 4=put_IsVisible, 6=put_Bounds, 24=Close, 25=get_CoreWebView2
unsafe fn ctrl_put_visible(ctrl: *mut c_void, visible: bool) -> HRESULT {
    let vtbl = *(ctrl as *const *const *const c_void);
    let func: unsafe extern "system" fn(*mut c_void, BOOL) -> HRESULT =
        std::mem::transmute(*vtbl.add(4));
    func(ctrl, visible.into())
}

unsafe fn ctrl_put_bounds(ctrl: *mut c_void, bounds: RECT) -> HRESULT {
    let vtbl = *(ctrl as *const *const *const c_void);
    let func: unsafe extern "system" fn(*mut c_void, RECT) -> HRESULT =
        std::mem::transmute(*vtbl.add(6));
    func(ctrl, bounds)
}

unsafe fn ctrl_close(ctrl: *mut c_void) -> HRESULT {
    let vtbl = *(ctrl as *const *const *const c_void);
    let func: unsafe extern "system" fn(*mut c_void) -> HRESULT =
        std::mem::transmute(*vtbl.add(24));
    func(ctrl)
}

unsafe fn ctrl_get_webview(ctrl: *mut c_void) -> Option<*mut c_void> {
    let vtbl = *(ctrl as *const *const *const c_void);
    let func: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT =
        std::mem::transmute(*vtbl.add(25));
    let mut wv = ptr::null_mut();
    if func(ctrl, &mut wv).is_ok() && !wv.is_null() {
        Some(wv)
    } else {
        None
    }
}

// ICoreWebView2 slots: 5=Navigate(PCWSTR), 29=ExecuteScript(PCWSTR, handler)
unsafe fn wv_navigate(wv: *mut c_void, url: &str) -> HRESULT {
    let vtbl = *(wv as *const *const *const c_void);
    let func: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT =
        std::mem::transmute(*vtbl.add(5));
    let h = HSTRING::from(url);
    func(wv, PCWSTR(h.as_ptr()))
}

unsafe fn wv_exec_script(wv: *mut c_void, js: &str) -> HRESULT {
    let vtbl = *(wv as *const *const *const c_void);
    let func: unsafe extern "system" fn(*mut c_void, PCWSTR, *mut c_void) -> HRESULT =
        std::mem::transmute(*vtbl.add(29));
    let h = HSTRING::from(js);
    func(wv, PCWSTR(h.as_ptr()), ptr::null_mut())
}

// Local loopback read-only static HTTP server scoped strictly to the web wallpaper directory.
struct LocalStaticServer {
    port: u16,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl LocalStaticServer {
    fn start(root: PathBuf) -> Result<Self, String> {
        let canon_root = root.canonicalize().map_err(|e| format!("无法访问网页目录: {e}"))?;
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| format!("无法启动本地网页服务: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("获取本地端口失败: {e}"))?
            .port();
        let _ = listener.set_nonblocking(true);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);

        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let r = canon_root.clone();
                        thread::spawn(move || serve_connection(stream, &r));
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(12));
                    }
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            port,
            stop,
            handle: Some(handle),
        })
    }
}

impl Drop for LocalStaticServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn mime_for(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "wasm" => "application/wasm",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "txt" | "atlas" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn serve_connection(mut stream: TcpStream, root: &Path) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut req = [0u8; 4096];
    let Ok(n) = stream.read(&mut req) else { return };
    if n == 0 {
        return;
    }
    let head = String::from_utf8_lossy(&req[..n]);
    let Some(first_line) = head.lines().next() else {
        return;
    };
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_target = parts.next().unwrap_or("/");
    if method != "GET" && method != "HEAD" {
        let _ = stream.write_all(b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\n\r\n");
        return;
    }
    let raw_path = raw_target.split('?').next().unwrap_or("/");
    let decoded = percent_decode(raw_path);
    let rel = decoded.trim_start_matches('/');
    let rel = if rel.is_empty() { "index.html" } else { rel };
    if rel.contains("..") || rel.contains(':') || rel.contains('\0') {
        let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n");
        return;
    }
    let candidate = root.join(rel);
    let Ok(canon) = candidate.canonicalize() else {
        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
        return;
    };
    if !canon.starts_with(root) || !canon.is_file() {
        let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n");
        return;
    }
    let Ok(body) = fs::read(&canon) else {
        let _ = stream.write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\n\r\n");
        return;
    };
    let mime = mime_for(&canon);
    let total = body.len();

    // Parse optional HTTP Range header so HTML5 <audio>/<video> streaming works seamlessly
    let range_hdr = head.lines().find_map(|l| {
        let lower = l.to_ascii_lowercase();
        lower
            .strip_prefix("range:")
            .map(|_| l[6..].trim().to_string())
    });
    if let Some(rng) = range_hdr.and_then(|r| r.strip_prefix("bytes=").map(str::to_string)) {
        if let Some((start_s, end_s)) = rng.split_once('-') {
            if let Ok(start) = start_s.trim().parse::<usize>() {
                if start < total {
                    let end = end_s
                        .trim()
                        .parse::<usize>()
                        .unwrap_or(total - 1)
                        .min(total - 1);
                    if end >= start {
                        let slice = &body[start..=end];
                        let hdr = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Type: {mime}\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n",
                            slice.len()
                        );
                        let _ = stream.write_all(hdr.as_bytes());
                        if method == "GET" {
                            let _ = stream.write_all(slice);
                        }
                        return;
                    }
                }
            }
        }
    }

    let hdr = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nAccept-Ranges: bytes\r\nContent-Length: {total}\r\nAccess-Control-Allow-Origin: *\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n"
    );
    let _ = stream.write_all(hdr.as_bytes());
    if method == "GET" {
        let _ = stream.write_all(&body);
    }
}

struct SharedWebState {
    env: usize,
    controller: usize,
    webview: usize,
    ready: bool,
    failed: Option<String>,
    pending_volume: u8,
    pending_muted: bool,
    pending_paused: bool,
}

#[allow(dead_code)]
pub struct WebWallpaper {
    _server: LocalStaticServer,
    state: Arc<Mutex<SharedWebState>>,
    pub width: u32,
    pub height: u32,
    pub url: String,
}

impl WebWallpaper {
    pub unsafe fn open(
        project_dir: &Path,
        html_file: &str,
        hwnd: HWND,
        width: u32,
        height: u32,
        level: u8,
        force_mute: bool,
    ) -> Result<Self, String> {
        let dll_path = find_embedded_webview_dll()
            .ok_or_else(|| "未检测到系统 Edge WebView2 运行时，无法独立渲染网页壁纸".to_string())?;
        let module = LoadLibraryW(&HSTRING::from(dll_path.as_os_str()))
            .map_err(|e| format!("无法加载 Edge WebView2 运行时: {e}"))?;
        let proc = GetProcAddress(module, s!("CreateWebViewEnvironmentWithOptionsInternal"))
            .ok_or_else(|| "Edge WebView2 入口不可用".to_string())?;
        let create_env: CreateWebViewEnvFn = std::mem::transmute(proc);

        let server = LocalStaticServer::start(project_dir.to_path_buf())?;
        let clean_html = html_file.trim_start_matches(['/', '\\']).replace('\\', "/");
        let url = format!("http://127.0.0.1:{}/{}", server.port, clean_html);

        let user_data = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("FeatherWall")
            .join("webview2-data");
        let _ = fs::create_dir_all(&user_data);

        let state = Arc::new(Mutex::new(SharedWebState {
            env: 0,
            controller: 0,
            webview: 0,
            ready: false,
            failed: None,
            pending_volume: level,
            pending_muted: force_mute || level == 0,
            pending_paused: false,
        }));

        let state_env = Arc::clone(&state);
        let url_clone = url.clone();
        let hwnd_raw = hwnd.0 as usize;
        let bounds = RECT {
            left: 0,
            top: 0,
            right: width as i32,
            bottom: height as i32,
        };

        let env_handler = make_handler(move |hr, env_ptr| {
            if hr.is_err() || env_ptr.is_null() {
                if let Ok(mut s) = state_env.lock() {
                    s.failed = Some(format!("WebView2 环境初始化失败 (0x{:08X})", hr.0 as u32));
                }
                return;
            }
            com_add_ref(env_ptr);
            if let Ok(mut s) = state_env.lock() {
                s.env = env_ptr as usize;
            }
            let state_ctrl = Arc::clone(&state_env);
            let url_nav = url_clone;
            let ctrl_handler = make_handler(move |hr2, ctrl_ptr| {
                if hr2.is_err() || ctrl_ptr.is_null() {
                    if let Ok(mut s) = state_ctrl.lock() {
                        s.failed = Some(format!("WebView2 控制器创建失败 (0x{:08X})", hr2.0 as u32));
                    }
                    return;
                }
                com_add_ref(ctrl_ptr);
                let _ = ctrl_put_bounds(ctrl_ptr, bounds);
                let _ = ctrl_put_visible(ctrl_ptr, true);
                if let Some(wv_ptr) = ctrl_get_webview(ctrl_ptr) {
                    let _ = wv_navigate(wv_ptr, &url_nav);
                    if let Ok(mut s) = state_ctrl.lock() {
                        s.controller = ctrl_ptr as usize;
                        s.webview = wv_ptr as usize;
                        s.ready = true;
                        apply_audio_js(wv_ptr, s.pending_volume, s.pending_muted);
                    }
                } else if let Ok(mut s) = state_ctrl.lock() {
                    s.controller = ctrl_ptr as usize;
                    s.failed = Some("获取 CoreWebView2 实例失败".into());
                }
            });
            let _ = env_create_controller(env_ptr, HWND(hwnd_raw as *mut c_void), ctrl_handler);
            com_release(ctrl_handler);
        });

        let udf = HSTRING::from(user_data.as_os_str());
        let hr = create_env(true.into(), 0, PCWSTR(udf.as_ptr()), ptr::null_mut(), env_handler);
        com_release(env_handler);
        if hr.is_err() {
            return Err(format!("启动 Edge WebView2 失败 (0x{:08X})", hr.0 as u32));
        }

        Ok(Self {
            _server: server,
            state,
            width,
            height,
            url,
        })
    }

    pub unsafe fn tick(&mut self, paused: bool) -> Result<bool, String> {
        let mut s = self.state.lock().map_err(|_| "WebView 状态锁异常".to_string())?;
        if let Some(err) = &s.failed {
            return Err(err.clone());
        }
        if !s.ready {
            return Ok(false);
        }
        if s.pending_paused != paused {
            s.pending_paused = paused;
            if s.controller != 0 {
                let _ = ctrl_put_visible(s.controller as *mut c_void, !paused);
            }
            if s.webview != 0 {
                apply_audio_js(
                    s.webview as *mut c_void,
                    s.pending_volume,
                    s.pending_muted || paused,
                );
            }
        }
        Ok(!paused)
    }

    pub unsafe fn set_volume(&mut self, level: u8, force_mute: bool) {
        if let Ok(mut s) = self.state.lock() {
            s.pending_volume = level;
            s.pending_muted = force_mute || level == 0;
            if s.ready && s.webview != 0 {
                apply_audio_js(
                    s.webview as *mut c_void,
                    s.pending_volume,
                    s.pending_muted || s.pending_paused,
                );
            }
        }
    }

    pub fn is_ready(&self) -> bool {
        self.state.lock().map(|s| s.ready).unwrap_or(false)
    }
}

unsafe fn apply_audio_js(wv: *mut c_void, level: u8, muted: bool) {
    let vol = (level as f32 / 100.0).clamp(0.0, 1.0);
    let m = if muted { "true" } else { "false" };
    let js = format!(
        "try{{document.querySelectorAll('audio,video').forEach(e=>{{e.muted={m};e.volume={vol:.3};}});}}catch(_){{}}"
    );
    let _ = wv_exec_script(wv, &js);
}

impl Drop for WebWallpaper {
    fn drop(&mut self) {
        unsafe {
            if let Ok(mut s) = self.state.lock() {
                if s.controller != 0 {
                    let _ = ctrl_close(s.controller as *mut c_void);
                    com_release(s.controller as *mut c_void);
                    s.controller = 0;
                }
                if s.webview != 0 {
                    com_release(s.webview as *mut c_void);
                    s.webview = 0;
                }
                if s.env != 0 {
                    com_release(s.env as *mut c_void);
                    s.env = 0;
                }
            }
        }
    }
}
