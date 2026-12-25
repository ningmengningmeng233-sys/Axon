use crate::platform::ManagedChild;
use crate::AppError;
use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::size_of;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{mpsc, Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, HMONITOR, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::Security::Cryptography::{
    CertCloseStore, CertFindCertificateInStore, CertFreeCertificateContext, CertGetNameStringW,
    CryptMsgClose, CryptMsgGetParam, CryptQueryObject, CERT_FIND_SUBJECT_CERT, CERT_INFO,
    CERT_NAME_SIMPLE_DISPLAY_TYPE, CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED,
    CERT_QUERY_FORMAT_FLAG_BINARY, CERT_QUERY_OBJECT_FILE, CMSG_SIGNER_INFO,
    CMSG_SIGNER_INFO_PARAM, HCERTSTORE, PKCS_7_ASN_ENCODING, X509_ASN_ENCODING,
};
use windows::Win32::Security::WinTrust::{
    WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0,
    WINTRUST_FILE_INFO, WTD_CHOICE_FILE, WTD_REVOKE_WHOLECHAIN, WTD_STATEACTION_CLOSE,
    WTD_STATEACTION_VERIFY, WTD_UI_NONE,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW,
    CREATE_NO_WINDOW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{
    SHQueryUserNotificationState, ShellExecuteW, QUNS_PRESENTATION_MODE,
    QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetClassNameW, GetCursorPos, GetForegroundWindow, GetMessageW, GetWindowRect,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, MessageBoxW, PeekMessageW,
    PostThreadMessageW, TranslateMessage, IDYES, MB_ICONWARNING, MB_SETFOREGROUND, MB_YESNO, MSG,
    PM_NOREMOVE, SW_SHOWNORMAL, WM_QUIT,
};

pub use crate::platform::signer_matches_vendor;

// Win32 WinEvent constants (from winuser.h)
pub(crate) const EVENT_SYSTEM_FOREGROUND: u32 = 0x0003;
pub(crate) const EVENT_SYSTEM_CAPTURESTART: u32 = 0x0008;
pub(crate) const EVENT_OBJECT_LOCATIONCHANGE: u32 = 0x800B;
pub(crate) const WINEVENT_OUTOFCONTEXT: u32 = 0x0000;
pub(crate) const WINEVENT_SKIPOWNPROCESS: u32 = 0x0002;
const OBJID_WINDOW: i32 = 0;

type HWinEventHook = isize;
type WinEventProc = unsafe extern "system" fn(
    h_win_event_hook: HWinEventHook,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    id_event_thread: u32,
    dwms_event_time: u32,
);

#[link(name = "user32")]
extern "system" {
    fn SetWinEventHook(
        event_min: u32,
        event_max: u32,
        hmod_win_event_proc: isize,
        pfn_win_event_proc: WinEventProc,
        id_process: u32,
        id_thread: u32,
        dw_flags: u32,
    ) -> HWinEventHook;

    fn UnhookWinEvent(h_win_event_hook: HWinEventHook) -> i32;
}

type ThreadHookCallback = Box<dyn Fn(u32, HWND, i32, i32)>;

thread_local! {
    static WIN_EVENT_CB: RefCell<Option<ThreadHookCallback>> = const { RefCell::new(None) };
}

unsafe extern "system" fn win_event_trampoline(
    _hook: HWinEventHook,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _id_event_thread: u32,
    _dwms_event_time: u32,
) {
    let _ = WIN_EVENT_CB.try_with(|cell| {
        if let Ok(borrow) = cell.try_borrow() {
            if let Some(ref cb) = *borrow {
                cb(event, hwnd, id_object, id_child);
            }
        }
    });
}

/// Dedicated Win32 message-pump thread hosting one or more `SetWinEventHook` subscriptions.
/// Cleanly uninstalls hooks and exits via `PostThreadMessageW(tid, WM_QUIT, 0, 0)` on `stop()` or `Drop`.
pub(crate) struct WinEventWatcher {
    tid: AtomicU32,
    handle: Option<JoinHandle<()>>,
}

impl WinEventWatcher {
    /// Starts a lightweight WinEvent message-pump thread subscribing to `ranges` (each `(min, max)`).
    /// `on_event` is invoked on the watcher thread for matching events; it MUST be non-blocking.
    pub(crate) fn start<F>(
        thread_name: &str,
        ranges: Vec<(u32, u32)>,
        flags: u32,
        on_event: F,
    ) -> Result<Self, String>
    where
        F: Fn(u32, HWND, i32, i32) + Send + 'static,
    {
        if ranges.is_empty() {
            return Err("WinEventWatcher requires at least one event range".into());
        }
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<u32, String>>(1);
        let handle = std::thread::Builder::new()
            .name(thread_name.to_string())
            .spawn(move || unsafe {
                // Force-create the thread message queue BEFORE publishing tid so WM_QUIT can never race.
                let mut init_msg = MSG::default();
                let _ = PeekMessageW(&mut init_msg, None, 0, 0, PM_NOREMOVE);

                WIN_EVENT_CB.with(|cell| {
                    *cell.borrow_mut() = Some(Box::new(on_event));
                });

                let mut hooks: Vec<HWinEventHook> = Vec::with_capacity(ranges.len());
                for (min_ev, max_ev) in ranges {
                    let h = SetWinEventHook(
                        min_ev,
                        max_ev,
                        0,
                        win_event_trampoline,
                        0,
                        0,
                        flags,
                    );
                    if h == 0 {
                        for prev in hooks {
                            let _ = UnhookWinEvent(prev);
                        }
                        WIN_EVENT_CB.with(|cell| {
                            *cell.borrow_mut() = None;
                        });
                        let _ = ready_tx.send(Err("SetWinEventHook returned null".into()));
                        return;
                    }
                    hooks.push(h);
                }

                let tid = GetCurrentThreadId();
                let _ = ready_tx.send(Ok(tid));

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                for h in hooks {
                    let _ = UnhookWinEvent(h);
                }
                WIN_EVENT_CB.with(|cell| {
                    *cell.borrow_mut() = None;
                });
            })
            .map_err(|e| format!("spawn WinEventWatcher failed: {}", e))?;

        match ready_rx.recv_timeout(Duration::from_secs(2)) {
            Ok(Ok(tid)) => Ok(Self {
                tid: AtomicU32::new(tid),
                handle: Some(handle),
            }),
            Ok(Err(e)) => {
                let _ = handle.join();
                Err(e)
            }
            Err(_) => Err("WinEventWatcher startup timed out".into()),
        }
    }

    /// Subscribes to `EVENT_SYSTEM_FOREGROUND` and signals `notify` on foreground window switches.
    pub(crate) fn start_foreground_watcher(
        notify: Arc<tokio::sync::Notify>,
    ) -> Result<Self, String> {
        Self::start(
            "lingo-winevent-fg",
            vec![(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND)],
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            move |_ev, _hwnd, _id_obj, _id_child| {
                notify.notify_one();
            },
        )
    }

    /// Subscribes to `EVENT_SYSTEM_FOREGROUND` (immediate) and `EVENT_OBJECT_LOCATIONCHANGE`
    /// (top-level window moves, throttled by `min_loc_interval`) to wake smart-avoid on demand.
    pub(crate) fn start_smart_avoid_watcher(
        notify: Arc<tokio::sync::Notify>,
        min_loc_interval: Duration,
    ) -> Result<Self, String> {
        let last_loc_emit = RefCell::new(Instant::now() - min_loc_interval);
        Self::start(
            "lingo-winevent-avoid",
            vec![
                (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
                (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE),
            ],
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            move |ev, _hwnd, id_obj, id_child| {
                if ev == EVENT_SYSTEM_FOREGROUND {
                    notify.notify_one();
                    return;
                }
                if ev == EVENT_OBJECT_LOCATIONCHANGE && id_obj == OBJID_WINDOW && id_child == 0 {
                    let now = Instant::now();
                    let mut last = last_loc_emit.borrow_mut();
                    if now.duration_since(*last) >= min_loc_interval {
                        *last = now;
                        notify.notify_one();
                    }
                }
            },
        )
    }

    /// Posts `WM_QUIT` to the watcher thread and joins it cleanly.
    pub(crate) fn stop(&mut self) {
        let tid = self.tid.swap(0, Ordering::SeqCst);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for WinEventWatcher {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn cursor_pos() -> Option<(i32, i32)> {
    unsafe {
        let mut pt = POINT::default();
        GetCursorPos(&mut pt).ok().map(|_| (pt.x, pt.y))
    }
}

pub(super) fn monitor_work_area_for_point(pt: POINT) -> RECT {
    unsafe {
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !hmon.0.is_null() && GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return mi.rcWork;
        }
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        }
    }
}

pub(super) fn dpi_to_scale_factor(dpi: u32, fallback_scale: f64) -> f64 {
    if dpi > 0 {
        (dpi as f64 / 96.0).clamp(0.5, 4.0)
    } else if fallback_scale.is_finite() && fallback_scale > 0.0 {
        fallback_scale
    } else {
        1.0
    }
}

pub(super) fn min_physical_panel_size(scale: f64) -> (i32, i32) {
    let safe_scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    (
        (240.0 * safe_scale).round() as i32,
        (140.0 * safe_scale).round() as i32,
    )
}

pub(super) fn monitor_scale_factor_for_point(pt: POINT, fallback_scale: f64) -> f64 {
    type GetDpiForMonitorFn =
        unsafe extern "system" fn(HMONITOR, i32, *mut u32, *mut u32) -> i32;
    const MDT_EFFECTIVE_DPI: i32 = 0;

    unsafe {
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        if hmon.0.is_null() {
            return dpi_to_scale_factor(0, fallback_scale);
        }
        let shcore = GetModuleHandleW(w!("shcore.dll"))
            .ok()
            .or_else(|| LoadLibraryW(w!("shcore.dll")).ok());
        let Some(hmod) = shcore else {
            return dpi_to_scale_factor(0, fallback_scale);
        };
        let Some(proc) = GetProcAddress(hmod, windows::core::s!("GetDpiForMonitor")) else {
            return dpi_to_scale_factor(0, fallback_scale);
        };
        let get_dpi: GetDpiForMonitorFn = std::mem::transmute(proc);
        let mut dpi_x: u32 = 0;
        let mut dpi_y: u32 = 0;
        let hr = get_dpi(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
        if hr == 0 && dpi_x > 0 {
            dpi_to_scale_factor(dpi_x, fallback_scale)
        } else {
            dpi_to_scale_factor(0, fallback_scale)
        }
    }
}

#[repr(C)]
struct RtlOsVersionInfoW {
    dw_os_version_info_size: u32,
    dw_major_version: u32,
    dw_minor_version: u32,
    dw_build_number: u32,
    dw_platform_id: u32,
    sz_csd_version: [u16; 128],
}

type RtlGetVersionFn = unsafe extern "system" fn(*mut RtlOsVersionInfoW) -> i32;

pub(super) fn windows_build_number() -> u32 {
    use windows::core::s;
    static BUILD: OnceLock<u32> = OnceLock::new();
    *BUILD.get_or_init(|| unsafe {
        let Some(ntdll) = GetModuleHandleW(w!("ntdll.dll")).ok() else {
            return 0;
        };
        let Some(proc) = GetProcAddress(ntdll, s!("RtlGetVersion")) else {
            return 0;
        };
        let rtl_get_version: RtlGetVersionFn =
            std::mem::transmute::<unsafe extern "system" fn() -> isize, RtlGetVersionFn>(proc);
        let mut info = RtlOsVersionInfoW {
            dw_os_version_info_size: size_of::<RtlOsVersionInfoW>() as u32,
            dw_major_version: 0,
            dw_minor_version: 0,
            dw_build_number: 0,
            dw_platform_id: 0,
            sz_csd_version: [0u16; 128],
        };
        if rtl_get_version(&mut info) == 0 {
            info.dw_build_number
        } else {
            0
        }
    })
}

pub fn foreground_window_info() -> Option<(String, String)> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return None;
        }
        let mut pid: u32 = 0;
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let mut title_buf = [0u16; 256];
        let tlen = GetWindowTextW(hwnd, &mut title_buf);
        let title = if tlen > 0 {
            String::from_utf16_lossy(&title_buf[..tlen as usize]).to_ascii_lowercase()
        } else {
            String::new()
        };
        let mut exe = String::new();
        if pid > 0 {
            if let Ok(proc_h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                let mut path_buf = [0u16; 512];
                let mut len = path_buf.len() as u32;
                if QueryFullProcessImageNameW(
                    proc_h,
                    PROCESS_NAME_WIN32,
                    PWSTR::from_raw(path_buf.as_mut_ptr()),
                    &mut len,
                )
                .is_ok()
                {
                    let full = String::from_utf16_lossy(&path_buf[..len as usize]);
                    exe = full
                        .rsplit(['\\', '/'])
                        .next()
                        .unwrap_or("")
                        .to_ascii_lowercase();
                }
                let _ = CloseHandle(proc_h);
            }
        }
        Some((exe, title))
    }
}

/// Returns true when the given window is currently visible, not minimized, and the active foreground window.
pub fn is_window_foreground(window: &tauri::WebviewWindow) -> bool {
    let Ok(hwnd) = window.hwnd() else {
        return false;
    };
    unsafe {
        IsWindowVisible(hwnd).as_bool()
            && !IsIconic(hwnd).as_bool()
            && GetForegroundWindow() == hwnd
    }
}

pub(super) fn is_fullscreen_active_impl(self_hwnd: Option<isize>) -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() || !IsWindowVisible(fg).as_bool() {
            return false;
        }
        if let Some(self_ptr) = self_hwnd {
            if fg.0 as isize == self_ptr {
                return false;
            }
        }
        let mut fg_pid: u32 = 0;
        let _ = GetWindowThreadProcessId(fg, Some(&mut fg_pid));
        if fg_pid == GetCurrentProcessId() {
            return false;
        }

        let hmon_fg = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        if hmon_fg.0.is_null() {
            return false;
        }
        // Only hide target floating orb if the fullscreen window is on the SAME monitor
        if let Some(self_ptr) = self_hwnd {
            let target = HWND(self_ptr as *mut std::ffi::c_void);
            let hmon_target = MonitorFromWindow(target, MONITOR_DEFAULTTONEAREST);
            if !hmon_target.0.is_null() && hmon_target != hmon_fg {
                return false;
            }
        }

        let mut class_buf = [0u16; 128];
        let len = GetClassNameW(fg, &mut class_buf);
        if len > 0 {
            let class_name = String::from_utf16_lossy(&class_buf[..len as usize]);
            if matches!(
                class_name.as_str(),
                "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
            ) {
                return false;
            }
        }

        if let Ok(state) = SHQueryUserNotificationState() {
            if state == QUNS_RUNNING_D3D_FULL_SCREEN || state == QUNS_PRESENTATION_MODE {
                return true;
            }
        }

        let mut win_rect = RECT::default();
        let ok_dwm = DwmGetWindowAttribute(
            fg,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut win_rect as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        )
        .is_ok();
        if !ok_dwm && GetWindowRect(fg, &mut win_rect).is_err() {
            return false;
        }
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(hmon_fg, &mut mi).as_bool() {
            return false;
        }

        win_rect.left <= mi.rcMonitor.left
            && win_rect.top <= mi.rcMonitor.top
            && win_rect.right >= mi.rcMonitor.right
            && win_rect.bottom >= mi.rcMonitor.bottom
    }
}

pub(crate) struct KillOnCloseJob(isize);

impl KillOnCloseJob {
    pub(crate) fn create_kill_on_close() -> Result<Self, String> {
        unsafe {
            let h = CreateJobObjectW(None, None)
                .map_err(|e| format!("CreateJobObjectW failed: {}", e))?;
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if let Err(e) = SetInformationJobObject(
                h,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) {
                let _ = CloseHandle(h);
                return Err(format!("SetInformationJobObject failed: {}", e));
            }
            Ok(Self(h.0 as isize))
        }
    }

    pub(crate) fn assign_process(&self, raw_proc: isize) -> Result<(), String> {
        unsafe {
            AssignProcessToJobObject(
                HANDLE(self.0 as *mut c_void),
                HANDLE(raw_proc as *mut c_void),
            )
            .map_err(|e| format!("AssignProcessToJobObject failed: {}", e))
        }
    }
}

impl Drop for KillOnCloseJob {
    fn drop(&mut self) {
        if self.0 != 0 {
            unsafe {
                let _ = CloseHandle(HANDLE(self.0 as *mut c_void));
            }
        }
    }
}

pub(crate) fn terminate_job(job: &KillOnCloseJob) -> Result<(), AppError> {
    let handle = HANDLE(job.0 as *mut c_void);
    unsafe { TerminateJobObject(handle, 1) }
        .map_err(|e| AppError::Platform(format!("TerminateJobObject failed: {}", e)))
}

pub(super) fn spawn_managed_command_impl(cmd: &mut Command) -> Result<ManagedChild, AppError> {
    let job = KillOnCloseJob::create_kill_on_close().map_err(AppError::Platform)?;

    cmd.creation_flags(CREATE_NO_WINDOW.0);
    let mut child = cmd
        .spawn()
        .map_err(|e| AppError::Platform(format!("spawn failed: {}", e)))?;

    if let Err(err) = job.assign_process(child.as_raw_handle() as isize) {
        let already_exited = matches!(child.try_wait(), Ok(Some(_)));
        if !already_exited {
            let _ = child.kill();
            let _ = child.wait();
            return Err(AppError::Platform(err));
        }
    }

    Ok(ManagedChild {
        child,
        job: Some(job),
        killed: false,
    })
}

pub fn parse_webview2_major_version(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut parts = trimmed.split('.');
    let major_str = parts.next()?;
    if major_str.is_empty() || !major_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let major = major_str.parse::<u32>().ok()?;
    for seg in parts {
        if seg.is_empty() || !seg.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        seg.parse::<u32>().ok()?;
    }
    (major > 0).then_some(major)
}

pub fn is_webview2_version_usable(res: Result<String, String>) -> bool {
    res.ok()
        .and_then(|v| parse_webview2_major_version(&v))
        .is_some()
}

pub fn ensure_webview2_or_prompt() -> bool {
    let ver = tauri::webview_version().map_err(|e| e.to_string());
    if is_webview2_version_usable(ver) {
        return true;
    }
    unsafe {
        let choice = MessageBoxW(
            None,
            w!("您的电脑缺少微软官方的「WebView2 运行组件」，所以智枢界面暂时打不开。\n\n请安装免费的微软官方组件后重新打开智枢：\nhttps://developer.microsoft.com/zh-cn/microsoft-edge/webview2/#download\n\n是否现在用浏览器打开这个官方下载页面？"),
            w!("智枢需要安装微软网页运行组件"),
            MB_YESNO | MB_ICONWARNING | MB_SETFOREGROUND,
        );
        if choice == IDYES {
            let _ = ShellExecuteW(
                None,
                w!("open"),
                w!("https://developer.microsoft.com/zh-cn/microsoft-edge/webview2/#download"),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
        }
    }
    false
}

pub fn verify_pe_authenticode(path: &std::path::Path, expected_vendor: &str) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    if !path.is_file() {
        return Err(format!("file not found: {}", path.display()));
    }
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    wide.push(0);

    unsafe {
        let mut file_info = WINTRUST_FILE_INFO {
            cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
            pcwszFilePath: PCWSTR(wide.as_ptr()),
            hFile: HANDLE::default(),
            pgKnownSubject: std::ptr::null_mut(),
        };
        let mut wt_data = WINTRUST_DATA {
            cbStruct: size_of::<WINTRUST_DATA>() as u32,
            dwUIChoice: WTD_UI_NONE,
            fdwRevocationChecks: WTD_REVOKE_WHOLECHAIN,
            dwUnionChoice: WTD_CHOICE_FILE,
            Anonymous: WINTRUST_DATA_0 {
                pFile: &mut file_info,
            },
            dwStateAction: WTD_STATEACTION_VERIFY,
            ..Default::default()
        };
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        let trust_status = WinVerifyTrust(
            HWND::default(),
            &mut action,
            (&mut wt_data as *mut WINTRUST_DATA).cast(),
        );
        wt_data.dwStateAction = WTD_STATEACTION_CLOSE;
        let _ = WinVerifyTrust(
            HWND::default(),
            &mut action,
            (&mut wt_data as *mut WINTRUST_DATA).cast(),
        );
        if trust_status != 0 {
            return Err(format!(
                "WinVerifyTrust failed with status 0x{:08X}",
                trust_status as u32
            ));
        }

        let mut h_store = HCERTSTORE::default();
        let mut h_msg: *mut c_void = std::ptr::null_mut();
        if let Err(e) = CryptQueryObject(
            CERT_QUERY_OBJECT_FILE,
            wide.as_ptr().cast(),
            CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED,
            CERT_QUERY_FORMAT_FLAG_BINARY,
            0,
            None,
            None,
            None,
            Some(&mut h_store),
            Some(&mut h_msg),
            None,
        ) {
            return Err(format!("CryptQueryObject failed: {}", e));
        }

        struct CryptoCleanup {
            store: HCERTSTORE,
            msg: *mut c_void,
        }
        impl Drop for CryptoCleanup {
            fn drop(&mut self) {
                unsafe {
                    if !self.msg.is_null() {
                        let _ = CryptMsgClose(Some(self.msg));
                    }
                    if !self.store.0.is_null() {
                        let _ = CertCloseStore(Some(self.store), 0);
                    }
                }
            }
        }
        let _cleanup = CryptoCleanup {
            store: h_store,
            msg: h_msg,
        };

        let mut signer_size: u32 = 0;
        CryptMsgGetParam(h_msg, CMSG_SIGNER_INFO_PARAM, 0, None, &mut signer_size)
            .map_err(|e| format!("CryptMsgGetParam(size) failed: {}", e))?;
        if signer_size < size_of::<CMSG_SIGNER_INFO>() as u32 {
            return Err("invalid signer info size".into());
        }
        let mut signer_buf = vec![0u8; signer_size as usize];
        CryptMsgGetParam(
            h_msg,
            CMSG_SIGNER_INFO_PARAM,
            0,
            Some(signer_buf.as_mut_ptr().cast()),
            &mut signer_size,
        )
        .map_err(|e| format!("CryptMsgGetParam(data) failed: {}", e))?;

        let signer_info = std::ptr::read_unaligned(signer_buf.as_ptr() as *const CMSG_SIGNER_INFO);
        let cert_info = CERT_INFO {
            Issuer: signer_info.Issuer,
            SerialNumber: signer_info.SerialNumber,
            ..Default::default()
        };
        let cert_ctx = CertFindCertificateInStore(
            h_store,
            X509_ASN_ENCODING | PKCS_7_ASN_ENCODING,
            0,
            CERT_FIND_SUBJECT_CERT,
            Some((&cert_info as *const CERT_INFO).cast()),
            None,
        );
        if cert_ctx.is_null() {
            return Err("signer certificate not found in embedded store".into());
        }

        let mut name_buf = [0u16; 512];
        let chars_written = CertGetNameStringW(
            cert_ctx,
            CERT_NAME_SIMPLE_DISPLAY_TYPE,
            0,
            None,
            Some(&mut name_buf),
        );
        let _ = CertFreeCertificateContext(Some(cert_ctx));

        if chars_written <= 1 {
            return Err("failed to read signer certificate display name".into());
        }
        let signer_name =
            String::from_utf16_lossy(&name_buf[..(chars_written as usize).saturating_sub(1)]);
        if !signer_matches_vendor(&signer_name, expected_vendor) {
            return Err(format!(
                "Authenticode signer mismatch: got '{}', expected '{}'",
                signer_name, expected_vendor
            ));
        }
    }
    Ok(())
}
