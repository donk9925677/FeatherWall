//! Windows AppContainer broker, based on the public Win32 isolation API.
//! Each launch receives a fresh package SID, zero capability SIDs and a
//! read-only grant for exactly the selected input files. See MicrosoftDocs/win32,
//! desktop-src/SecAuthZ/implementing-an-appcontainer.md.
use serde_json::{json, Value};
use std::{
    ffi::{c_void, OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    mem::size_of,
    os::windows::{
        ffi::OsStringExt,
        fs::MetadataExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use windows::{
    core::{HSTRING, PCWSTR, PWSTR},
    Win32::{
        Foundation::*,
        Security::{Authorization::*, Isolation::*, *},
        Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ,
        },
        System::{
            Com::CoTaskMemFree, JobObjects::*, Pipes::CreatePipe,
            SystemInformation::GetWindowsDirectoryW, Threading::*,
        },
    },
};

type Result<T> = std::result::Result<T, String>;
static SEQUENCE: AtomicU64 = AtomicU64::new(0);
static ACL_EDIT: Mutex<()> = Mutex::new(());
const MAX_MESSAGE: usize = 64 * 1024;

fn context(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn handle(h: &OwnedHandle) -> HANDLE {
    HANDLE(h.as_raw_handle())
}
unsafe fn owned(h: HANDLE) -> OwnedHandle {
    OwnedHandle::from_raw_handle(h.0)
}

fn name() -> String {
    let tick = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "FeatherWall.Media.{}.{tick:x}.{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    )
}

unsafe fn acl(path: &Path, sid: PSID, rights: u32, mode: ACCESS_MODE) -> Result<()> {
    let _lock = ACL_EDIT.lock().map_err(|_| "访问控制锁已损坏")?;
    let p = HSTRING::from(path.as_os_str());
    let mut old = ptr::null_mut();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    let error = GetNamedSecurityInfoW(
        &p,
        SE_FILE_OBJECT,
        DACL_SECURITY_INFORMATION,
        None,
        None,
        Some(&mut old),
        None,
        &mut sd,
    );
    if error.0 != 0 {
        return Err(format!("读取文件权限失败 {}", error.0));
    }
    if old.is_null() {
        let _ = LocalFree(HLOCAL(sd.0));
        return Err("拒绝使用无访问控制列表的资源".into());
    }
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: rights,
        grfAccessMode: mode,
        grfInheritance: ACE_FLAGS(0),
        Trustee: TRUSTEE_W {
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_UNKNOWN,
            ptstrName: PWSTR(sid.0.cast()),
            ..Default::default()
        },
    };
    let mut updated = ptr::null_mut();
    let result = SetEntriesInAclW(Some(&[entry]), Some(old), &mut updated);
    let result = if result.0 == 0 {
        SetNamedSecurityInfoW(
            &p,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(updated),
            None,
        )
    } else {
        result
    };
    if !updated.is_null() {
        let _ = LocalFree(HLOCAL(updated.cast()));
    }
    let _ = LocalFree(HLOCAL(sd.0));
    if result.0 != 0 {
        return Err(format!("设置媒体访问权限失败 {}", result.0));
    }
    Ok(())
}

struct Profile {
    name: HSTRING,
    sid: PSID,
    granted: Vec<PathBuf>,
    worker_dir: Option<PathBuf>,
}

impl Profile {
    unsafe fn create() -> Result<Self> {
        let label = HSTRING::from(name());
        let sid = CreateAppContainerProfile(
            &label,
            &label,
            windows::core::w!("FeatherWall read-only media"),
            None,
        )
        .map_err(|e| format!("Windows 无法创建 AppContainer: {e}"))?;
        Ok(Self {
            name: label,
            sid,
            granted: Vec::new(),
            worker_dir: None,
        })
    }
    unsafe fn grant(&mut self, path: &Path, rights: u32) -> Result<()> {
        if self.granted.iter().any(|p| p == path) {
            return Ok(());
        }
        acl(path, self.sid, rights, GRANT_ACCESS)?;
        self.granted.push(path.to_path_buf());
        Ok(())
    }
    unsafe fn grant_input(&mut self, path: &Path, depth: usize) -> Result<()> {
        if depth > 32 || self.granted.len() > 12_000 {
            return Err("媒体输入文件过多".into());
        }
        let meta = fs::symlink_metadata(path).map_err(context)?;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err("沙盒禁止链接类输入".into());
        }
        if meta.is_dir() {
            self.grant(path, FILE_GENERIC_READ.0 | 0x20)?;
            for entry in fs::read_dir(path).map_err(context)? {
                self.grant_input(&entry.map_err(context)?.path(), depth + 1)?
            }
        } else if meta.is_file() {
            self.grant(path, FILE_GENERIC_READ.0)?;
        } else {
            return Err("仅允许普通数据文件".into());
        }
        Ok(())
    }
    unsafe fn worker_exe(&mut self) -> Result<PathBuf> {
        let parent = crate::settings::file("SandboxWorkers").map_err(context)?;
        fs::create_dir_all(&parent).map_err(context)?;
        let dir = parent.join(self.name.to_string_lossy());
        fs::create_dir(&dir).map_err(context)?;
        self.worker_dir = Some(dir.clone());
        let exe = dir.join("FeatherWall-worker.exe");
        fs::copy(std::env::current_exe().map_err(context)?, &exe).map_err(context)?;
        self.grant(&dir, FILE_GENERIC_READ.0 | 0x20)?;
        self.grant(&exe, FILE_GENERIC_READ.0 | FILE_GENERIC_EXECUTE.0)?;
        Ok(exe)
    }
    unsafe fn environment(&self) -> Result<(Vec<u16>, PathBuf)> {
        let mut sid = PWSTR::null();
        ConvertSidToStringSidW(self.sid, &mut sid).map_err(context)?;
        let profile_result = GetAppContainerFolderPath(PCWSTR(sid.0));
        let _ = LocalFree(HLOCAL(sid.0.cast()));
        let p = profile_result.map_err(context)?;
        let folder = PathBuf::from(OsString::from_wide(p.as_wide()));
        CoTaskMemFree(Some(p.0.cast()));
        let mut win = [0u16; 32768];
        let n = GetWindowsDirectoryW(Some(&mut win)) as usize;
        if n == 0 || n >= win.len() {
            return Err("无法读取系统目录".into());
        }
        let windows = PathBuf::from(OsString::from_wide(&win[..n]));
        let system32 = windows.join("System32");
        let temp = folder.join("Temp");
        // Whitelist environmental values. Secrets in the broker environment are never inherited.
        let values = [
            ("LOCALAPPDATA", folder.as_os_str()),
            ("PATH", system32.as_os_str()),
            ("SystemRoot", windows.as_os_str()),
            ("TEMP", temp.as_os_str()),
            ("TMP", temp.as_os_str()),
            ("WINDIR", windows.as_os_str()),
        ];
        use std::os::windows::ffi::OsStrExt;
        let mut block = Vec::new();
        for (key, val) in values {
            block.extend(OsStr::new(key).encode_wide());
            block.push(b'=' as u16);
            block.extend(val.encode_wide());
            block.push(0);
        }
        block.push(0);
        Ok((block, system32))
    }
}
impl Drop for Profile {
    fn drop(&mut self) {
        unsafe {
            for path in self.granted.iter().rev() {
                let _ = acl(path, self.sid, 0, REVOKE_ACCESS);
            }
            let _ = DeleteAppContainerProfile(&self.name);
            let _ = FreeSid(self.sid);
        }
        if let Some(dir) = &self.worker_dir {
            let _ = fs::remove_file(dir.join("FeatherWall-worker.exe"));
            let _ = fs::remove_dir(dir);
        }
    }
}

struct Attributes {
    list: LPPROC_THREAD_ATTRIBUTE_LIST,
    _memory: Vec<usize>,
}
impl Attributes {
    unsafe fn new(count: u32) -> Result<Self> {
        let mut size = 0;
        let _ = InitializeProcThreadAttributeList(
            LPPROC_THREAD_ATTRIBUTE_LIST::default(),
            count,
            0,
            &mut size,
        );
        if size == 0 {
            return Err("无法初始化进程属性".into());
        }
        let mut mem = vec![0usize; size.div_ceil(size_of::<usize>())];
        let list = LPPROC_THREAD_ATTRIBUTE_LIST(mem.as_mut_ptr().cast());
        InitializeProcThreadAttributeList(list, count, 0, &mut size).map_err(context)?;
        Ok(Self { list, _memory: mem })
    }
    unsafe fn set<T>(&self, key: u32, value: &T) -> Result<()> {
        UpdateProcThreadAttribute(
            self.list,
            0,
            key as usize,
            Some((value as *const T).cast()),
            size_of::<T>(),
            None,
            None,
        )
        .map_err(context)
    }
}
impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.list) }
    }
}

unsafe fn pipe() -> Result<(OwnedHandle, OwnedHandle)> {
    let sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        bInheritHandle: TRUE,
        ..Default::default()
    };
    let mut r = HANDLE::default();
    let mut w = HANDLE::default();
    CreatePipe(&mut r, &mut w, Some(&sa), 65536).map_err(context)?;
    Ok((owned(r), owned(w)))
}

unsafe fn container_token(process: HANDLE) -> Result<()> {
    let mut token = HANDLE::default();
    OpenProcessToken(process, TOKEN_QUERY, &mut token).map_err(context)?;
    let token = owned(token);
    let mut value = 0u32;
    let mut count = 0u32;
    GetTokenInformation(
        handle(&token),
        TokenIsAppContainer,
        Some((&mut value as *mut u32).cast()),
        4,
        &mut count,
    )
    .map_err(context)?;
    if value != 1 {
        return Err("拒绝在 AppContainer 外执行媒体代码".into());
    }
    // Check the launched token itself, not only the requested attributes.
    let mut size = 0;
    let _ = GetTokenInformation(handle(&token), TokenCapabilities, None, 0, &mut size);
    if size < 4 {
        return Err("无法核实沙盒能力权限".into());
    }
    let mut data = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
    GetTokenInformation(
        handle(&token),
        TokenCapabilities,
        Some(data.as_mut_ptr().cast()),
        size,
        &mut count,
    )
    .map_err(context)?;
    if *(data.as_ptr().cast::<u32>()) != 0 {
        return Err("沙盒出现意外能力权限".into());
    }
    Ok(())
}

pub struct Child {
    process: OwnedHandle,
    job: Option<OwnedHandle>,
    _profile: Profile,
    pub pid: u32,
    pub input: Option<File>,
    pub output: Option<File>,
}
impl Child {
    pub unsafe fn launch(inputs: &[PathBuf]) -> Result<Self> {
        let mut profile = Profile::create()?;
        let exe = profile.worker_exe()?;
        for p in inputs {
            profile.grant_input(p, 0)?;
        }
        let (child_in, parent_in) = pipe()?;
        let (parent_out, child_out) = pipe()?;
        SetHandleInformation(handle(&parent_in), HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0))
            .map_err(context)?;
        SetHandleInformation(handle(&parent_out), HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0))
            .map_err(context)?;
        let caps = SECURITY_CAPABILITIES {
            AppContainerSid: profile.sid,
            ..Default::default()
        };
        let inherited = [handle(&child_in), handle(&child_out)];
        let child_policy = 1u32; // PROCESS_CREATION_CHILD_PROCESS_RESTRICTED
        let attrs = Attributes::new(3)?;
        attrs.set(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, &caps)?;
        attrs.set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &inherited)?;
        attrs.set(PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY, &child_policy)?;
        let si = STARTUPINFOEXW {
            StartupInfo: STARTUPINFOW {
                cb: size_of::<STARTUPINFOEXW>() as u32,
                dwFlags: STARTF_USESTDHANDLES,
                hStdInput: handle(&child_in),
                hStdOutput: handle(&child_out),
                hStdError: handle(&child_out),
                ..Default::default()
            },
            lpAttributeList: attrs.list,
        };
        let (env, system32) = profile.environment()?;
        let system = HSTRING::from(system32.as_os_str());
        let exe_s = HSTRING::from(exe.as_os_str());
        let mut cmd: Vec<u16> = format!("\"{}\" --isolated-media-worker", exe.display())
            .encode_utf16()
            .chain([0])
            .collect();
        let job = owned(CreateJobObjectW(None, None).map_err(context)?);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
        limits.BasicLimitInformation.ActiveProcessLimit = 1;
        limits.ProcessMemoryLimit = 768 * 1024 * 1024;
        SetInformationJobObject(
            handle(&job),
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
        .map_err(context)?;
        let mut info = PROCESS_INFORMATION::default();
        CreateProcessW(
            &exe_s,
            PWSTR(cmd.as_mut_ptr()),
            None,
            None,
            true,
            EXTENDED_STARTUPINFO_PRESENT
                | CREATE_SUSPENDED
                | CREATE_UNICODE_ENVIRONMENT
                | CREATE_NO_WINDOW,
            Some(env.as_ptr().cast::<c_void>()),
            &system,
            &si.StartupInfo,
            &mut info,
        )
        .map_err(|e| format!("启动受限媒体进程失败: {e}"))?;
        let process = owned(info.hProcess);
        let primary = owned(info.hThread);
        let result = container_token(handle(&process)).and_then(|_| {
            AssignProcessToJobObject(handle(&job), handle(&process)).map_err(context)
        });
        if let Err(e) = result {
            let _ = TerminateProcess(handle(&process), 1);
            return Err(e);
        }
        if ResumeThread(handle(&primary)) == u32::MAX {
            let _ = TerminateProcess(handle(&process), 1);
            return Err("无法恢复受限进程".into());
        }
        drop(child_in);
        drop(child_out);
        Ok(Self {
            process,
            job: Some(job),
            _profile: profile,
            pid: info.dwProcessId,
            input: Some(File::from(parent_in)),
            output: Some(File::from(parent_out)),
        })
    }
    pub fn alive(&self) -> bool {
        unsafe { WaitForSingleObject(handle(&self.process), 0) == WAIT_TIMEOUT }
    }
    pub fn process_handle(&self) -> HANDLE {
        handle(&self.process)
    }
    pub fn send(&mut self, value: &Value) -> Result<()> {
        write_message(self.input.as_mut().ok_or("媒体命令通道关闭")?, value)
    }
    pub fn take_output(&mut self) -> Result<File> {
        self.output.take().ok_or_else(|| "媒体结果通道关闭".into())
    }
}
impl Drop for Child {
    fn drop(&mut self) {
        self.input.take();
        // The job owns the process lifetime. Only this process is terminated.
        self.job.take();
        unsafe {
            let _ = WaitForSingleObject(handle(&self.process), 3000);
        }
    }
}

pub fn write_message(out: &mut impl Write, value: &Value) -> Result<()> {
    let bytes = serde_json::to_vec(value).map_err(context)?;
    if bytes.len() > MAX_MESSAGE {
        return Err("通信消息过长".into());
    }
    out.write_all(&(bytes.len() as u32).to_le_bytes())
        .and_then(|_| out.write_all(&bytes))
        .and_then(|_| out.flush())
        .map_err(context)
}
pub fn read_message(input: &mut impl Read) -> Result<Value> {
    let mut size = [0u8; 4];
    input.read_exact(&mut size).map_err(context)?;
    let size = u32::from_le_bytes(size) as usize;
    if size == 0 || size > MAX_MESSAGE {
        return Err("受限进程消息长度不合法".into());
    }
    let mut body = vec![0; size];
    input.read_exact(&mut body).map_err(context)?;
    serde_json::from_slice(&body).map_err(context)
}

pub fn worker_main() -> i32 {
    if unsafe { container_token(GetCurrentProcess()) }.is_err() {
        return 5;
    }
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let Ok(request) = read_message(&mut input) else {
        return 6;
    };
    if request["mode"] == "probe" {
        let allowed = PathBuf::from(request["allowed"].as_str().unwrap_or(""));
        let outside = PathBuf::from(request["outside"].as_str().unwrap_or(""));
        let can_read = fs::read(&allowed).is_ok();
        let can_read_outside = fs::read(&outside).is_ok();
        let can_write = OpenOptions::new().write(true).open(&allowed).is_ok();
        let can_create = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(allowed.with_file_name("forbidden-write"))
            .is_ok();
        let child = std::process::Command::new("C:\\Windows\\System32\\cmd.exe")
            .args(["/d", "/c", "exit", "0"])
            .status()
            .is_ok();
        let port = request["port"].as_u64().unwrap_or(0) as u16;
        let network = std::net::TcpStream::connect_timeout(
            &([127, 0, 0, 1], port).into(),
            Duration::from_millis(500),
        )
        .is_ok();
        let inherited_secret = std::env::var_os("FEATHERWALL_SECRET_PROBE").is_some();
        let ok = can_read
            && !can_read_outside
            && !can_write
            && !can_create
            && !child
            && !network
            && !inherited_secret;
        let _ = write_message(
            &mut output,
            &json!({"appcontainer":true,"read_media":can_read,
            "read_outside":can_read_outside,"write_media":can_write,"create_file":can_create,"child_process":child,"network":network,"inherited_secret":inherited_secret,"passed":ok}),
        );
        return if ok { 0 } else { 9 };
    }
    drop(input);
    drop(output);
    unsafe { crate::sandbox_media::worker(request) }
}

pub fn security_probe() -> i32 {
    let run = || -> Result<Value> {
        std::env::set_var("FEATHERWALL_SECRET_PROBE", "ordinary synthetic value");
        let path = std::env::var_os("FEATHERWALL_ISOLATION_TEST_DIR")
            .map(PathBuf::from)
            .ok_or("缺少独立测试路径")?;
        fs::create_dir_all(&path).map_err(context)?;
        let media = path.join("sample.mp4");
        let outside = path.join("outside.txt");
        fs::write(&media, b"media-read-test").map_err(context)?;
        fs::write(&outside, b"personal-file-probe").map_err(context)?;
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(context)?;
        let mut child = unsafe { Child::launch(&[media.clone()]) }?;
        child.send(&json!({"mode":"probe","allowed":media,"outside":outside,"port":listener.local_addr().map_err(context)?.port()}))?;
        let mut output = child.take_output()?;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(read_message(&mut output));
        });
        let value = rx
            .recv_timeout(Duration::from_secs(20))
            .map_err(context)??;
        Ok(value)
    };
    let value = match run() {
        Ok(v) => v,
        Err(e) => json!({"error":e,"passed":false}),
    };
    if let Some(path) = std::env::var_os("FEATHERWALL_QA") {
        let _ = fs::write(path, value.to_string());
    }
    if value["passed"] == true {
        0
    } else {
        1
    }
}
