use crate::AppError;
use base64::Engine as _;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const MAX_WINDOW_SCREENSHOT_EDGE: u32 = 1568;
pub const MAX_WINDOW_SCREENSHOT_BYTES: usize = 1024 * 1024;
pub const DEFAULT_WINDOW_CAPTURE_TIMEOUT: Duration = Duration::from_secs(5);

static SCREENSHOT_SEMAPHORE: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
static SCREENSHOT_COND: OnceLock<Arc<(Mutex<()>, Condvar)>> = OnceLock::new();

pub fn screenshot_concurrency_semaphore() -> &'static Arc<tokio::sync::Semaphore> {
    SCREENSHOT_SEMAPHORE.get_or_init(|| Arc::new(tokio::sync::Semaphore::new(1)))
}

fn screenshot_release_cond() -> &'static Arc<(Mutex<()>, Condvar)> {
    SCREENSHOT_COND.get_or_init(|| Arc::new((Mutex::new(()), Condvar::new())))
}

struct ScreenshotPermitGuard(Option<tokio::sync::OwnedSemaphorePermit>);

impl Drop for ScreenshotPermitGuard {
    fn drop(&mut self) {
        let _ = self.0.take();
        let (lock, cvar) = &**screenshot_release_cond();
        let _g = lock.lock().unwrap_or_else(|p| p.into_inner());
        cvar.notify_all();
    }
}

fn acquire_screenshot_permit_blocking(timeout: Duration) -> Result<ScreenshotPermitGuard, AppError> {
    let sem = screenshot_concurrency_semaphore();
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(permit) = Arc::clone(sem).try_acquire_owned() {
            return Ok(ScreenshotPermitGuard(Some(permit)));
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(AppError::Mcp(
                "窗口截屏繁忙或超时（5s）：已有截屏任务正在执行，为避免 GDI/PrintWindow 堆积已放弃等待（未自动还原窗口或抢夺焦点）"
                    .into(),
            ));
        }
        let (lock, cvar) = &**screenshot_release_cond();
        let guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        if let Ok(permit) = Arc::clone(sem).try_acquire_owned() {
            drop(guard);
            return Ok(ScreenshotPermitGuard(Some(permit)));
        }
        let wait_slice = deadline.saturating_duration_since(Instant::now());
        let _ = cvar
            .wait_timeout(guard, wait_slice)
            .unwrap_or_else(|p| p.into_inner());
    }
}

pub fn format_minimized_window_error(actual_title: &str) -> AppError {
    AppError::Mcp(format!(
        "目标窗口「{}」当前处于最小化状态（is_minimized: true），Windows 最小化窗口无可用渲染画面；请先手动展开该窗口后再试（智枢不会自动还原窗口或抢夺焦点）",
        actual_title.trim()
    ))
}

pub async fn run_screenshot_job_bounded<F>(
    timeout: Duration,
    job: F,
) -> Result<CapturedWindowImage, AppError>
where
    F: FnOnce() -> Result<CapturedWindowImage, AppError> + Send + 'static,
{
    let started = Instant::now();
    let sem = Arc::clone(screenshot_concurrency_semaphore());
    let permit = tokio::time::timeout(timeout, sem.acquire_owned())
        .await
        .map_err(|_| {
            AppError::Mcp(
                "窗口截屏繁忙或超时（5s）：已有截屏任务正在执行，为避免 GDI/PrintWindow 堆积已放弃等待（未自动还原窗口或抢夺焦点）"
                    .into(),
            )
        })?
        .map_err(|_| AppError::Mcp("窗口截屏并发限流信号量不可用".into()))?;
    let permit_guard = ScreenshotPermitGuard(Some(permit));
    let remaining = timeout.saturating_sub(started.elapsed());
    if remaining.is_zero() {
        return Err(AppError::Mcp(
            "窗口截屏超时（5s）：等待截屏配额已耗尽，未自动还原窗口或抢夺焦点".into(),
        ));
    }
    let handle = tokio::task::spawn_blocking(move || {
        let _hold = permit_guard;
        job()
    });
    match tokio::time::timeout(remaining, handle).await {
        Ok(Ok(res)) => res,
        Ok(Err(e)) => Err(AppError::Mcp(format!("窗口截屏后台线程异常终止: {}", e))),
        Err(_) => Err(AppError::Mcp(
            "窗口截屏超时（5s）：目标窗口未及时响应 PrintWindow 渲染，已安全放弃等待（未自动还原窗口或抢夺焦点）"
                .into(),
        )),
    }
}

pub async fn capture_window_locked_async(
    identity: LockedWindowIdentity,
    timeout: Duration,
) -> Result<CapturedWindowImage, AppError> {
    run_screenshot_job_bounded(timeout, move || capture_window_locked_raw(&identity)).await
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockedWindowIdentity {
    pub hwnd: isize,
    pub thread_id: u32,
    pub pid: u32,
    pub class_name: String,
    pub actual_title: String,
    pub process_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedWindowImage {
    pub base64_data: String,
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    pub bytes_len: usize,
}

pub fn is_sensitive_window(actual_title: &str, process_name: &str) -> bool {
    let title_low = actual_title.trim().to_ascii_lowercase();
    let proc_base = process_name
        .trim()
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let proc_stem = proc_base.strip_suffix(".exe").unwrap_or(&proc_base);

    const EXACT_SENSITIVE_PROCESSES: &[&str] = &[
        "icbc",
        "ccb",
        "abc",
        "boc",
        "cmb",
        "consent",
        "lockapp",
        "logonui",
        "lsass",
    ];
    const SENSITIVE_PROCESSES: &[&str] = &[
        "1password",
        "keepass",
        "keepassxc",
        "bitwarden",
        "lastpass",
        "dashlane",
        "enpass",
        "roboform",
        "nordpass",
        "protonpass",
        "axon",
        "axon-desktop",
        "lingohub",
        "lingoball",
        "lingoball-v2",
        "credentialuibroker",
        "ukey",
        "usbkey",
        "ebank",
        "alipay",
        "wechatpay",
        "metamask",
        "ledger",
        "trezor",
        "exodus",
    ];
    if !proc_stem.is_empty()
        && (EXACT_SENSITIVE_PROCESSES.iter().any(|p| proc_stem == *p)
            || SENSITIVE_PROCESSES
                .iter()
                .any(|p| proc_stem == *p || proc_stem.contains(p)))
    {
        return true;
    }

    const SENSITIVE_TITLES: &[&str] = &[
        "1password",
        "keepass",
        "bitwarden",
        "lastpass",
        "dashlane",
        "enpass",
        "password manager",
        "密码管理器",
        "密码库",
        ".kdbx",
        ".pfx",
        ".p12",
        "secrets.enc",
        "智枢",
        "axon",
        "lingohub",
        "lingoball",
        "招商银行",
        "工商银行",
        "建设银行",
        "农业银行",
        "中国银行",
        "交通银行",
        "邮储银行",
        "浦发银行",
        "中信银行",
        "兴业银行",
        "民生银行",
        "光大银行",
        "平安银行",
        "网上银行",
        "网银",
        "u盾",
        "u-key",
        "ukey",
        "支付宝",
        "微信支付",
        "银联",
        "收银台",
        "支付密码",
        "银行卡",
        "online banking",
        "internet banking",
        "bank of ",
        "chase.com",
        "citibank",
        "wells fargo",
        "hsbc",
        "paypal",
        "metamask",
        "ledger live",
        "windows 安全中心",
        "windows security",
        "用户账户控制",
    ];
    SENSITIVE_TITLES.iter().any(|kw| title_low.contains(kw))
}

fn validate_title_query(title_query: &str) -> Result<&str, AppError> {
    let trimmed = title_query.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 512 {
        return Err(AppError::Mcp(
            "窗口标题不能为空且长度不能超过 512 个字符".into(),
        ));
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err(AppError::Mcp("窗口标题包含非法控制字符".into()));
    }
    Ok(trimmed)
}

#[cfg(not(windows))]
pub fn find_and_lock_window(title_query: &str) -> Result<LockedWindowIdentity, AppError> {
    let _ = validate_title_query(title_query)?;
    Err(AppError::Mcp(
        "window_screenshot 当前仅支持 Windows 桌面窗口截图（当前平台暂不支持）".into(),
    ))
}

#[cfg(not(windows))]
fn capture_window_locked_raw(
    _identity: &LockedWindowIdentity,
) -> Result<CapturedWindowImage, AppError> {
    Err(AppError::Mcp(
        "window_screenshot 当前仅支持 Windows 桌面窗口截图（当前平台暂不支持）".into(),
    ))
}

#[cfg(not(windows))]
pub fn capture_window_locked(
    identity: &LockedWindowIdentity,
) -> Result<CapturedWindowImage, AppError> {
    let _permit = acquire_screenshot_permit_blocking(DEFAULT_WINDOW_CAPTURE_TIMEOUT)?;
    capture_window_locked_raw(identity)
}

#[cfg(windows)]
mod win_impl {
    use super::*;
    use std::ffi::c_void;
    use std::mem::size_of;
    use windows::core::{BOOL, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC,
        SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HDC,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetDesktopWindow, GetShellWindow, GetWindowRect,
        GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    };

    const PW_RENDERFULLCONTENT: u32 = 2;

    #[link(name = "user32")]
    extern "system" {
        fn PrintWindow(hwnd: HWND, hdc_blt: HDC, n_flags: u32) -> BOOL;
    }

    fn read_window_text(hwnd: HWND) -> String {
        let mut buf = [0u16; 512];
        let len = unsafe { GetWindowTextW(hwnd, &mut buf) };
        if len > 0 {
            String::from_utf16_lossy(&buf[..len as usize])
        } else {
            String::new()
        }
    }

    fn read_class_name(hwnd: HWND) -> String {
        let mut buf = [0u16; 256];
        let len = unsafe { GetClassNameW(hwnd, &mut buf) };
        if len > 0 {
            String::from_utf16_lossy(&buf[..len as usize])
        } else {
            String::new()
        }
    }

    fn read_process_name(pid: u32) -> String {
        if pid == 0 {
            return String::new();
        }
        unsafe {
            let Ok(proc_h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
                return String::new();
            };
            let mut path_buf = [0u16; 512];
            let mut len = path_buf.len() as u32;
            let name = if QueryFullProcessImageNameW(
                proc_h,
                PROCESS_NAME_WIN32,
                PWSTR::from_raw(path_buf.as_mut_ptr()),
                &mut len,
            )
            .is_ok()
            {
                let full = String::from_utf16_lossy(&path_buf[..len as usize]);
                full.rsplit(['\\', '/']).next().unwrap_or("").to_string()
            } else {
                String::new()
            };
            let _ = CloseHandle(proc_h);
            name
        }
    }

    fn is_window_eligible(hwnd: HWND) -> bool {
        unsafe {
            if hwnd.0.is_null() || hwnd == GetDesktopWindow() || hwnd == GetShellWindow() {
                return false;
            }
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return false;
            }
            let mut cloaked: u32 = 0;
            if DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&mut cloaked as *mut u32).cast::<c_void>(),
                size_of::<u32>() as u32,
            )
            .is_ok()
                && cloaked != 0
            {
                return false;
            }
            true
        }
    }

    fn inspect_identity(hwnd: HWND) -> Option<LockedWindowIdentity> {
        if !is_window_eligible(hwnd) {
            return None;
        }
        let actual_title = read_window_text(hwnd);
        if actual_title.trim().is_empty() {
            return None;
        }
        let mut pid: u32 = 0;
        let thread_id = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if thread_id == 0 || pid == 0 {
            return None;
        }
        let class_name = read_class_name(hwnd);
        let process_name = read_process_name(pid);
        Some(LockedWindowIdentity {
            hwnd: hwnd.0 as isize,
            thread_id,
            pid,
            class_name,
            actual_title,
            process_name,
        })
    }

    fn inspect_minimized_window(hwnd: HWND) -> Option<(String, String)> {
        unsafe {
            if hwnd.0.is_null() || hwnd == GetDesktopWindow() || hwnd == GetShellWindow() {
                return None;
            }
            if !IsWindowVisible(hwnd).as_bool() || !IsIconic(hwnd).as_bool() {
                return None;
            }
            let mut cloaked: u32 = 0;
            if DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&mut cloaked as *mut u32).cast::<c_void>(),
                size_of::<u32>() as u32,
            )
            .is_ok()
                && cloaked != 0
            {
                return None;
            }
        }
        let actual_title = read_window_text(hwnd);
        if actual_title.trim().is_empty() {
            return None;
        }
        let mut pid: u32 = 0;
        let thread_id = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if thread_id == 0 || pid == 0 {
            return None;
        }
        let process_name = read_process_name(pid);
        Some((actual_title, process_name))
    }

    struct EnumSearchState<'a> {
        query: &'a str,
        matches: Vec<LockedWindowIdentity>,
        minimized_matches: Vec<(String, String)>,
    }

    unsafe extern "system" fn enum_windows_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let state = &mut *(lparam.0 as *mut EnumSearchState<'_>);
        if let Some(id) = inspect_identity(hwnd) {
            if id.actual_title == state.query || id.actual_title.trim() == state.query {
                state.matches.push(id);
            }
        } else if let Some((min_title, min_proc)) = inspect_minimized_window(hwnd) {
            if min_title == state.query || min_title.trim() == state.query {
                state.minimized_matches.push((min_title, min_proc));
            }
        }
        BOOL(1)
    }

    pub fn find_and_lock_window(title_query: &str) -> Result<LockedWindowIdentity, AppError> {
        let query = validate_title_query(title_query)?;
        let mut state = EnumSearchState {
            query,
            matches: Vec::new(),
            minimized_matches: Vec::new(),
        };
        unsafe {
            let lparam = LPARAM((&mut state as *mut EnumSearchState<'_>) as isize);
            EnumWindows(Some(enum_windows_cb), lparam)
                .map_err(|e| AppError::Mcp(format!("枚举桌面窗口失败: {}", e)))?;
        }
        if state.matches.is_empty() {
            if let Some((min_title, min_proc)) = state.minimized_matches.first() {
                if is_sensitive_window(min_title, min_proc) {
                    return Err(AppError::Security(
                        "目标窗口属于密码管理器、网银支付或智枢受保护隐私窗口，已禁止截屏".into(),
                    ));
                }
                return Err(format_minimized_window_error(min_title));
            }
            return Err(AppError::Mcp(
                "未找到匹配的可见未最小化窗口，请提供完整的窗口标题".into(),
            ));
        }
        if state.matches.len() > 1 {
            return Err(AppError::Mcp(
                "匹配到多个同名可见窗口，请关闭重复窗口或提供更精确的标题".into(),
            ));
        }
        let locked = state.matches.remove(0);
        if is_sensitive_window(&locked.actual_title, &locked.process_name) {
            return Err(AppError::Security(
                "目标窗口属于密码管理器、网银支付或智枢受保护隐私窗口，已禁止截屏".into(),
            ));
        }
        Ok(locked)
    }

    fn verify_locked_identity(expected: &LockedWindowIdentity) -> Result<(), AppError> {
        let hwnd = HWND(expected.hwnd as *mut c_void);
        if unsafe { !hwnd.0.is_null() && IsWindowVisible(hwnd).as_bool() && IsIconic(hwnd).as_bool() }
        {
            return Err(format_minimized_window_error(&expected.actual_title));
        }
        let current = inspect_identity(hwnd).ok_or_else(|| {
            AppError::Security("目标窗口已关闭、最小化或被隐藏，已取消截屏".into())
        })?;
        if is_sensitive_window(&current.actual_title, &current.process_name) {
            return Err(AppError::Security(
                "检测到目标窗口已切换为受保护隐私/敏感窗口，已拦截截屏".into(),
            ));
        }
        if current != *expected {
            return Err(AppError::Security(
                "目标窗口标题或进程在审批与截屏期间发生变化，已作废本次截图".into(),
            ));
        }
        Ok(())
    }

    pub fn capture_window_locked(
        identity: &LockedWindowIdentity,
    ) -> Result<CapturedWindowImage, AppError> {
        verify_locked_identity(identity)?;
        let hwnd = HWND(identity.hwnd as *mut c_void);
        let mut rect = RECT::default();
        unsafe {
            GetWindowRect(hwnd, &mut rect)
                .map_err(|e| AppError::Io(format!("读取窗口尺寸失败: {}", e)))?;
        }
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        if !(width > 0
            && height > 0
            && width <= 8192
            && height <= 8192
            && (width as i64) * (height as i64) <= 36_000_000)
        {
            return Err(AppError::Mcp(format!(
                "窗口尺寸异常 ({}x{})，无法截取",
                width, height
            )));
        }

        let w_u32 = width as u32;
        let h_u32 = height as u32;
        let bgra = unsafe {
            let screen_dc = GetDC(None);
            if screen_dc.is_invalid() {
                return Err(AppError::Io("获取屏幕设备上下文失败".into()));
            }
            let mem_dc = CreateCompatibleDC(Some(screen_dc));
            if mem_dc.is_invalid() {
                let _ = ReleaseDC(None, screen_dc);
                return Err(AppError::Io("创建内存设备上下文失败".into()));
            }

            let mut bmi = BITMAPINFO::default();
            bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = width;
            bmi.bmiHeader.biHeight = -height; // top-down DIB
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB.0;

            let mut bits_ptr: *mut c_void = std::ptr::null_mut();
            let dib_res =
                CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0);
            let Ok(hbitmap) = dib_res else {
                let _ = DeleteDC(mem_dc);
                let _ = ReleaseDC(None, screen_dc);
                return Err(AppError::Io("创建内存位图失败".into()));
            };
            if bits_ptr.is_null() {
                let _ = DeleteObject(hbitmap.into());
                let _ = DeleteDC(mem_dc);
                let _ = ReleaseDC(None, screen_dc);
                return Err(AppError::Io("内存位图缓冲区为空".into()));
            }

            let prev_obj = SelectObject(mem_dc, hbitmap.into());
            let printed = PrintWindow(hwnd, mem_dc, PW_RENDERFULLCONTENT).as_bool();

            // Post-render verification BEFORE extracting pixels
            let post_verify = if printed {
                verify_locked_identity(identity)
            } else {
                Err(AppError::Io("PrintWindow 渲染窗口内容失败".into()))
            };

            let pixel_bytes_len = (w_u32 as usize) * (h_u32 as usize) * 4;
            let pixels = if post_verify.is_ok() {
                std::slice::from_raw_parts(bits_ptr as *const u8, pixel_bytes_len).to_vec()
            } else {
                Vec::new()
            };

            let _ = SelectObject(mem_dc, prev_obj);
            let _ = DeleteObject(hbitmap.into());
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(None, screen_dc);

            post_verify?;
            pixels
        };

        if !bgra
            .chunks_exact(4)
            .any(|px| px[0] != 0 || px[1] != 0 || px[2] != 0)
        {
            return Err(AppError::Mcp(
                "窗口截屏结果为空白纯黑画面（可能受硬件保护限制）".into(),
            ));
        }

        // Convert BGRA -> RGBA
        let mut rgba = Vec::with_capacity(bgra.len());
        for px in bgra.chunks_exact(4) {
            rgba.push(px[2]);
            rgba.push(px[1]);
            rgba.push(px[0]);
            rgba.push(255);
        }

        encode_bounded_screenshot_jpeg_from_rgba(&rgba, w_u32, h_u32)
    }
}

#[cfg(windows)]
pub fn find_and_lock_window(title_query: &str) -> Result<LockedWindowIdentity, AppError> {
    win_impl::find_and_lock_window(title_query)
}

#[cfg(windows)]
fn capture_window_locked_raw(
    identity: &LockedWindowIdentity,
) -> Result<CapturedWindowImage, AppError> {
    win_impl::capture_window_locked(identity)
}

#[cfg(windows)]
pub fn capture_window_locked(
    identity: &LockedWindowIdentity,
) -> Result<CapturedWindowImage, AppError> {
    let started = Instant::now();
    let permit_guard = acquire_screenshot_permit_blocking(DEFAULT_WINDOW_CAPTURE_TIMEOUT)?;
    let remaining = DEFAULT_WINDOW_CAPTURE_TIMEOUT.saturating_sub(started.elapsed());
    if remaining.is_zero() {
        return Err(AppError::Mcp(
            "窗口截屏超时（5s）：等待截屏配额已耗尽，未自动还原窗口或抢夺焦点".into(),
        ));
    }
    let id_cloned = identity.clone();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("axon-win-capture".to_string())
        .spawn(move || {
            let _hold = permit_guard;
            let res = capture_window_locked_raw(&id_cloned);
            let _ = tx.send(res);
        })
        .map_err(|e| AppError::Io(format!("启动窗口截屏工作线程失败: {}", e)))?;

    match rx.recv_timeout(remaining) {
        Ok(res) => res,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Err(AppError::Mcp(
            "窗口截屏超时（5s）：目标窗口未及时响应 PrintWindow 渲染，已安全放弃等待（未自动还原窗口或抢夺焦点）"
                .into(),
        )),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            Err(AppError::Mcp("窗口截屏工作线程异常中断".into()))
        }
    }
}

pub fn compute_scaled_dimensions(src_w: u32, src_h: u32, max_edge: u32) -> (u32, u32) {
    let w = src_w.max(1);
    let h = src_h.max(1);
    let longest = w.max(h);
    if longest <= max_edge {
        return (w, h);
    }
    let scale = max_edge as f64 / longest as f64;
    let dst_w = ((w as f64 * scale).round() as u32).max(1).min(max_edge);
    let dst_h = ((h as f64 * scale).round() as u32).max(1).min(max_edge);
    (dst_w, dst_h)
}

pub fn downscale_rgba_bilinear(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
) -> Vec<u8> {
    if src_w == dst_w && src_h == dst_h {
        return src.to_vec();
    }
    let mut out = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
    let x_ratio = src_w as f32 / dst_w as f32;
    let y_ratio = src_h as f32 / dst_h as f32;

    for dy in 0..dst_h {
        let sy = ((dy as f32 + 0.5) * y_ratio - 0.5).clamp(0.0, (src_h - 1) as f32);
        let y0 = sy.floor() as u32;
        let y1 = (y0 + 1).min(src_h - 1);
        let fy = sy - y0 as f32;
        for dx in 0..dst_w {
            let sx = ((dx as f32 + 0.5) * x_ratio - 0.5).clamp(0.0, (src_w - 1) as f32);
            let x0 = sx.floor() as u32;
            let x1 = (x0 + 1).min(src_w - 1);
            let fx = sx - x0 as f32;

            let i00 = ((y0 * src_w + x0) as usize) * 4;
            let i10 = ((y0 * src_w + x1) as usize) * 4;
            let i01 = ((y1 * src_w + x0) as usize) * 4;
            let i11 = ((y1 * src_w + x1) as usize) * 4;
            let dst_idx = ((dy * dst_w + dx) as usize) * 4;

            for c in 0..3 {
                let p00 = src[i00 + c] as f32;
                let p10 = src[i10 + c] as f32;
                let p01 = src[i01 + c] as f32;
                let p11 = src[i11 + c] as f32;
                let top = p00 + (p10 - p00) * fx;
                let bot = p01 + (p11 - p01) * fx;
                let val = (top + (bot - top) * fy).round().clamp(0.0, 255.0) as u8;
                out[dst_idx + c] = val;
            }
            out[dst_idx + 3] = 255;
        }
    }
    out
}

pub fn encode_bounded_screenshot_jpeg_from_rgba(
    rgba: &[u8],
    src_w: u32,
    src_h: u32,
) -> Result<CapturedWindowImage, AppError> {
    if rgba.len() < (src_w as usize) * (src_h as usize) * 4 {
        return Err(AppError::Mcp("像素缓冲区尺寸不足".into()));
    }
    for edge_cap in [MAX_WINDOW_SCREENSHOT_EDGE, 1280, 960, 720] {
        let (dw, dh) = compute_scaled_dimensions(src_w, src_h, edge_cap);
        let scaled = downscale_rgba_bilinear(rgba, src_w, src_h, dw, dh);
        for quality in [82u8, 68, 52, 38] {
            let jpeg = encode_baseline_jpeg_rgba(&scaled, dw, dh, quality);
            if jpeg.len() <= MAX_WINDOW_SCREENSHOT_BYTES {
                let bytes_len = jpeg.len();
                let base64_data = base64::engine::general_purpose::STANDARD.encode(&jpeg);
                return Ok(CapturedWindowImage {
                    base64_data,
                    mime_type: "image/jpeg".to_string(),
                    width: dw,
                    height: dh,
                    bytes_len,
                });
            }
        }
    }
    Err(AppError::Mcp(
        "窗口截屏编码后仍超过 1 MiB 上限，无法返回".into(),
    ))
}

// Pure-Rust Baseline JPEG encoder (4:4:4 YCbCr, ITU-T.81 standard tables, zero external deps).
fn encode_baseline_jpeg_rgba(rgba: &[u8], width: u32, height: u32, quality: u8) -> Vec<u8> {
    const ZIGZAG: [usize; 64] = [
        0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27,
        20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51,
        58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
    ];
    #[rustfmt::skip]
    const BASE_LUMA_Q: [u32; 64] = [
        16, 11, 10, 16, 24, 40, 51, 61,
        12, 12, 14, 19, 26, 58, 60, 55,
        14, 13, 16, 24, 40, 57, 69, 56,
        14, 17, 22, 29, 51, 87, 80, 62,
        18, 22, 37, 56, 68, 109, 103, 77,
        24, 35, 55, 64, 81, 104, 113, 92,
        49, 64, 78, 87, 103, 121, 120, 101,
        72, 92, 95, 98, 112, 100, 103, 99,
    ];
    #[rustfmt::skip]
    const BASE_CHROMA_Q: [u32; 64] = [
        17, 18, 24, 47, 99, 99, 99, 99,
        18, 21, 26, 66, 99, 99, 99, 99,
        24, 26, 56, 99, 99, 99, 99, 99,
        47, 66, 99, 99, 99, 99, 99, 99,
        99, 99, 99, 99, 99, 99, 99, 99,
        99, 99, 99, 99, 99, 99, 99, 99,
        99, 99, 99, 99, 99, 99, 99, 99,
        99, 99, 99, 99, 99, 99, 99, 99,
    ];

    const STD_DC_LUMA_NRCODES: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
    const STD_DC_LUMA_VALS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
    const STD_DC_CHROMA_NRCODES: [u8; 16] = [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0];
    const STD_DC_CHROMA_VALS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
    const STD_AC_LUMA_NRCODES: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 125];
    const STD_AC_LUMA_VALS: [u8; 162] = [
        0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61,
        0x07, 0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xa1, 0x08, 0x23, 0x42, 0xb1, 0xc1, 0x15, 0x52,
        0xd1, 0xf0, 0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0a, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x25,
        0x26, 0x27, 0x28, 0x29, 0x2a, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45,
        0x46, 0x47, 0x48, 0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64,
        0x65, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x83,
        0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99,
        0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6,
        0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3,
        0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe1, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8,
        0xe9, 0xea, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9, 0xfa,
    ];
    const STD_AC_CHROMA_NRCODES: [u8; 16] = [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 119];
    const STD_AC_CHROMA_VALS: [u8; 162] = [
        0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61,
        0x71, 0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xa1, 0xb1, 0xc1, 0x09, 0x23, 0x33,
        0x52, 0xf0, 0x15, 0x62, 0x72, 0xd1, 0x0a, 0x16, 0x24, 0x34, 0xe1, 0x25, 0xf1, 0x17, 0x18,
        0x19, 0x1a, 0x26, 0x27, 0x28, 0x29, 0x2a, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44,
        0x45, 0x46, 0x47, 0x48, 0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63,
        0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a,
        0x82, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97,
        0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4,
        0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca,
        0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7,
        0xe8, 0xe9, 0xea, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9, 0xfa,
    ];

    fn scale_q_table(base: &[u32; 64], quality: u8) -> [u8; 64] {
        let q = (quality as u32).clamp(1, 100);
        let scale = if q < 50 { 5000 / q } else { 200 - 2 * q };
        let mut out = [1u8; 64];
        for i in 0..64 {
            let v = (base[ZIGZAG[i]] * scale + 50) / 100;
            out[i] = v.clamp(1, 255) as u8;
        }
        out
    }

    fn build_huff_lut(nrcodes: &[u8; 16], values: &[u8]) -> [(u16, u8); 256] {
        let mut lut = [(0u16, 0u8); 256];
        let mut code: u32 = 0;
        let mut k = 0usize;
        for bits in 1..=16u8 {
            let count = nrcodes[(bits - 1) as usize] as usize;
            for _ in 0..count {
                let sym = values[k] as usize;
                lut[sym] = (code as u16, bits);
                code += 1;
                k += 1;
            }
            code <<= 1;
        }
        lut
    }

    fn write_marker(out: &mut Vec<u8>, m: u8) {
        out.push(0xFF);
        out.push(m);
    }

    fn write_dht(out: &mut Vec<u8>, tc_th: u8, nrcodes: &[u8; 16], vals: &[u8]) {
        write_marker(out, 0xC4);
        let len = (2 + 1 + 16 + vals.len()) as u16;
        out.extend_from_slice(&len.to_be_bytes());
        out.push(tc_th);
        out.extend_from_slice(nrcodes);
        out.extend_from_slice(vals);
    }

    struct BitWriter<'a> {
        out: &'a mut Vec<u8>,
        acc: u32,
        bits: u8,
    }

    impl<'a> BitWriter<'a> {
        fn put_bits(&mut self, val: u16, len: u8) {
            if len == 0 {
                return;
            }
            self.acc = (self.acc << len) | (val as u32 & ((1u32 << len) - 1));
            self.bits += len;
            while self.bits >= 8 {
                self.bits -= 8;
                let byte = ((self.acc >> self.bits) & 0xFF) as u8;
                self.out.push(byte);
                if byte == 0xFF {
                    self.out.push(0x00);
                }
            }
        }

        fn flush(&mut self) {
            if self.bits > 0 {
                let pad = 8 - self.bits;
                self.put_bits((1u16 << pad) - 1, pad);
            }
        }
    }

    fn bit_category_and_val(v: i32) -> (u8, u16) {
        if v == 0 {
            return (0, 0);
        }
        let abs_v = v.unsigned_abs();
        let cat = (32 - abs_v.leading_zeros()) as u8;
        let bits = if v > 0 {
            v as u16
        } else {
            ((v - 1) as u16) & ((1u16 << cat) - 1)
        };
        (cat, bits)
    }

    let q_luma = scale_q_table(&BASE_LUMA_Q, quality);
    let q_chroma = scale_q_table(&BASE_CHROMA_Q, quality);

    // Precompute scaled 1D DCT basis: C[u][x] = alpha(u) * cos((2x+1)*u*pi/16)
    let mut dct_basis = [[0.0f32; 8]; 8];
    for u in 0..8 {
        let alpha = if u == 0 {
            0.35355339f32 // 1 / sqrt(8)
        } else {
            0.5f32 // sqrt(2/8)
        };
        for x in 0..8 {
            let angle = ((2 * x + 1) * u) as f32 * std::f32::consts::PI / 16.0;
            dct_basis[u][x] = alpha * angle.cos();
        }
    }

    // Build reciprocal quantization tables in natural 8x8 order
    let mut inv_q_luma = [0.0f32; 64];
    let mut inv_q_chroma = [0.0f32; 64];
    for i in 0..64 {
        inv_q_luma[ZIGZAG[i]] = 1.0 / (q_luma[i] as f32);
        inv_q_chroma[ZIGZAG[i]] = 1.0 / (q_chroma[i] as f32);
    }

    let dc_luma = build_huff_lut(&STD_DC_LUMA_NRCODES, &STD_DC_LUMA_VALS);
    let dc_chroma = build_huff_lut(&STD_DC_CHROMA_NRCODES, &STD_DC_CHROMA_VALS);
    let ac_luma = build_huff_lut(&STD_AC_LUMA_NRCODES, &STD_AC_LUMA_VALS);
    let ac_chroma = build_huff_lut(&STD_AC_CHROMA_NRCODES, &STD_AC_CHROMA_VALS);

    let mut out = Vec::with_capacity(((width as usize) * (height as usize)) / 4 + 1024);

    // SOI
    write_marker(&mut out, 0xD8);
    // APP0 JFIF
    write_marker(&mut out, 0xE0);
    out.extend_from_slice(&16u16.to_be_bytes());
    out.extend_from_slice(b"JFIF\0");
    out.extend_from_slice(&[1, 1, 0, 0, 1, 0, 1, 0, 0]);

    // DQT
    write_marker(&mut out, 0xDB);
    out.extend_from_slice(&67u16.to_be_bytes());
    out.push(0);
    out.extend_from_slice(&q_luma);

    write_marker(&mut out, 0xDB);
    out.extend_from_slice(&67u16.to_be_bytes());
    out.push(1);
    out.extend_from_slice(&q_chroma);

    // SOF0 (Baseline DCT, 3 components 4:4:4)
    write_marker(&mut out, 0xC0);
    out.extend_from_slice(&17u16.to_be_bytes());
    out.push(8);
    out.extend_from_slice(&(height as u16).to_be_bytes());
    out.extend_from_slice(&(width as u16).to_be_bytes());
    out.push(3);
    out.extend_from_slice(&[1, 0x11, 0]);
    out.extend_from_slice(&[2, 0x11, 1]);
    out.extend_from_slice(&[3, 0x11, 1]);

    // DHT
    write_dht(&mut out, 0x00, &STD_DC_LUMA_NRCODES, &STD_DC_LUMA_VALS);
    write_dht(&mut out, 0x10, &STD_AC_LUMA_NRCODES, &STD_AC_LUMA_VALS);
    write_dht(&mut out, 0x01, &STD_DC_CHROMA_NRCODES, &STD_DC_CHROMA_VALS);
    write_dht(&mut out, 0x11, &STD_AC_CHROMA_NRCODES, &STD_AC_CHROMA_VALS);

    // SOS
    write_marker(&mut out, 0xDA);
    out.extend_from_slice(&12u16.to_be_bytes());
    out.push(3);
    out.extend_from_slice(&[1, 0x00, 2, 0x11, 3, 0x11]);
    out.extend_from_slice(&[0, 63, 0]);

    let encode_block = |bw: &mut BitWriter<'_>,
                        block: &[f32; 64],
                        inv_q: &[f32; 64],
                        prev_dc: &mut i32,
                        dc_lut: &[(u16, u8); 256],
                        ac_lut: &[(u16, u8); 256]| {
        let mut tmp = [0.0f32; 64];
        for r in 0..8 {
            let row = r * 8;
            for u in 0..8 {
                let mut sum = 0.0f32;
                for x in 0..8 {
                    sum += block[row + x] * dct_basis[u][x];
                }
                tmp[row + u] = sum;
            }
        }
        let mut quant = [0i32; 64];
        for v in 0..8 {
            for u in 0..8 {
                let mut sum = 0.0f32;
                for y in 0..8 {
                    sum += dct_basis[v][y] * tmp[y * 8 + u];
                }
                let idx = v * 8 + u;
                quant[idx] = (sum * inv_q[idx]).round() as i32;
            }
        }

        let dc = quant[0];
        let diff = dc - *prev_dc;
        *prev_dc = dc;
        let (cat, bits) = bit_category_and_val(diff);
        let (hcode, hlen) = dc_lut[cat as usize];
        bw.put_bits(hcode, hlen);
        if cat > 0 {
            bw.put_bits(bits, cat);
        }

        let mut last_nz = 63usize;
        while last_nz > 0 && quant[ZIGZAG[last_nz]] == 0 {
            last_nz -= 1;
        }
        if last_nz == 0 {
            let (eob_c, eob_l) = ac_lut[0x00];
            bw.put_bits(eob_c, eob_l);
            return;
        }

        let mut zero_run = 0u8;
        for i in 1..=last_nz {
            let coeff = quant[ZIGZAG[i]];
            if coeff == 0 {
                zero_run += 1;
                if zero_run == 16 {
                    let (zrl_c, zrl_l) = ac_lut[0xF0];
                    bw.put_bits(zrl_c, zrl_l);
                    zero_run = 0;
                }
            } else {
                let (c, b) = bit_category_and_val(coeff);
                let sym = ((zero_run << 4) | c) as usize;
                let (hc, hl) = ac_lut[sym];
                bw.put_bits(hc, hl);
                bw.put_bits(b, c);
                zero_run = 0;
            }
        }
        if last_nz < 63 {
            let (eob_c, eob_l) = ac_lut[0x00];
            bw.put_bits(eob_c, eob_l);
        }
    };

    let mut bw = BitWriter {
        out: &mut out,
        acc: 0,
        bits: 0,
    };
    let mut prev_dc_y = 0i32;
    let mut prev_dc_cb = 0i32;
    let mut prev_dc_cr = 0i32;

    let mut y_blk = [0.0f32; 64];
    let mut cb_blk = [0.0f32; 64];
    let mut cr_blk = [0.0f32; 64];

    for by in (0..height).step_by(8) {
        for bx in (0..width).step_by(8) {
            for dy in 0..8 {
                let sy = (by + dy).min(height - 1);
                for dx in 0..8 {
                    let sx = (bx + dx).min(width - 1);
                    let idx = ((sy * width + sx) as usize) * 4;
                    let r = rgba[idx] as f32;
                    let g = rgba[idx + 1] as f32;
                    let b = rgba[idx + 2] as f32;
                    let k = (dy * 8 + dx) as usize;
                    y_blk[k] = 0.299 * r + 0.587 * g + 0.114 * b - 128.0;
                    cb_blk[k] = -0.168736 * r - 0.331264 * g + 0.5 * b;
                    cr_blk[k] = 0.5 * r - 0.418688 * g - 0.081312 * b;
                }
            }
            encode_block(&mut bw, &y_blk, &inv_q_luma, &mut prev_dc_y, &dc_luma, &ac_luma);
            encode_block(&mut bw, &cb_blk, &inv_q_chroma, &mut prev_dc_cb, &dc_chroma, &ac_chroma);
            encode_block(&mut bw, &cr_blk, &inv_q_chroma, &mut prev_dc_cr, &dc_chroma, &ac_chroma);
        }
    }

    bw.flush();
    write_marker(&mut out, 0xD9);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitive_window_blacklist_checks_both_title_and_process_name() {
        assert!(is_sensitive_window("MyDatabase.kdbx", "KeePassXC.exe"));
        assert!(is_sensitive_window("Vault", "1Password.exe"));
        assert!(is_sensitive_window("Vault", "Bitwarden.exe"));
        assert!(is_sensitive_window("招商银行 - Google Chrome", "chrome.exe"));
        assert!(is_sensitive_window("PayPal Checkout - Edge", "msedge.exe"));
        assert!(is_sensitive_window("智枢", "Axon.exe"));
        assert!(is_sensitive_window("Some Title", "Axon.exe"));
        assert!(is_sensitive_window("Some Title", "LingoHub.exe"));
        assert!(!is_sensitive_window("README.md - Visual Studio Code", "Code.exe"));
        assert!(!is_sensitive_window("Terminal - PowerShell", "WindowsTerminal.exe"));
    }

    #[test]
    fn short_bank_abbreviations_require_exact_stem_without_false_positives() {
        assert!(!is_sensitive_window("readme", "abcd.exe"));
        assert!(!is_sensitive_window("helper", "boc_helper.exe"));
        assert!(!is_sensitive_window("build", "ccbuild.exe"));
        assert!(!is_sensitive_window("notes", "cmb_notes.exe"));

        assert!(is_sensitive_window("login", "boc.exe"));
        assert!(is_sensitive_window("login", "icbc"));
        assert!(is_sensitive_window("login", "icbc.exe"));
        assert!(is_sensitive_window("login", "abc.exe"));
        assert!(is_sensitive_window("login", "ccb.exe"));
        assert!(is_sensitive_window("login", "cmb.exe"));
        assert!(is_sensitive_window("Vault", "1password.exe"));
        assert!(is_sensitive_window("支付宝收银台", "chrome.exe"));
        assert!(is_sensitive_window("个人网银登录", "msedge.exe"));
    }

    #[test]
    fn title_validation_rejects_empty_and_control_chars() {
        assert!(find_and_lock_window("").is_err());
        assert!(find_and_lock_window("   ").is_err());
        assert!(find_and_lock_window("bad\ntitle").is_err());
        assert!(find_and_lock_window("bad\x07title").is_err());
    }

    #[test]
    fn encode_bounded_screenshot_respects_1568px_and_1mib_jpeg_bounds() {
        let w = 2400u32;
        let h = 1600u32;
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) as usize) * 4;
                rgba[idx] = ((x * 255) / w) as u8;
                rgba[idx + 1] = ((y * 255) / h) as u8;
                rgba[idx + 2] = ((x ^ y) & 0xFF) as u8;
                rgba[idx + 3] = 255;
            }
        }
        let img = encode_bounded_screenshot_jpeg_from_rgba(&rgba, w, h).unwrap();
        assert_eq!(img.mime_type, "image/jpeg");
        assert!(img.width.max(img.height) <= MAX_WINDOW_SCREENSHOT_EDGE);
        assert_eq!(img.width, 1568);
        assert_eq!(img.height, 1045);
        assert!(img.bytes_len > 0 && img.bytes_len <= MAX_WINDOW_SCREENSHOT_BYTES);
        let raw = base64::engine::general_purpose::STANDARD
            .decode(&img.base64_data)
            .unwrap();
        assert_eq!(raw.len(), img.bytes_len);
        assert_eq!(&raw[0..4], &[0xFF, 0xD8, 0xFF, 0xE0]);
        assert_eq!(&raw[raw.len() - 2..], &[0xFF, 0xD9]);
    }

    #[test]
    fn minimized_window_error_exposes_is_minimized_diagnostic_without_auto_restore() {
        let err = format_minimized_window_error("Visual Studio Code").to_string();
        assert!(err.contains("is_minimized: true"), "err={}", err);
        assert!(err.contains("Visual Studio Code"), "err={}", err);
        assert!(err.contains("不会自动还原窗口或抢夺焦点"), "err={}", err);
    }

    #[tokio::test]
    async fn screenshot_semaphore_and_timeout_prevent_concurrent_gdi_pileup() {
        let gate_entered = Arc::new(std::sync::Barrier::new(2));
        let release_worker = Arc::new(std::sync::Barrier::new(2));

        let g1 = Arc::clone(&gate_entered);
        let r1 = Arc::clone(&release_worker);
        let slow_task = tokio::spawn(async move {
            run_screenshot_job_bounded(Duration::from_millis(80), move || {
                g1.wait();
                r1.wait();
                Err(AppError::Mcp("done".into()))
            })
            .await
        });

        // Wait until first capture job holds the single global Semaphore(1) permit
        tokio::task::spawn_blocking(move || {
            gate_entered.wait();
        })
        .await
        .unwrap();

        // Second concurrent capture MUST fail fast on semaphore timeout without starting a 2nd GDI worker
        let second_started = Arc::new( std::sync::atomic::AtomicBool::new(false));
        let second_flag = Arc::clone(&second_started);
        let second_err = run_screenshot_job_bounded(Duration::from_millis(40), move || {
            second_flag.store(true, std::sync::atomic::Ordering::SeqCst);
            Err(AppError::Mcp("should not run while permit held".into()))
        })
        .await
        .expect_err("concurrent capture must time out waiting on single permit");
        assert!(!second_started.load(std::sync::atomic::Ordering::SeqCst));
        assert!(second_err.to_string().contains("超时"));

        // First slow capture also times out cleanly at 80ms while worker is still blocked
        let first_err = slow_task.await.unwrap().expect_err("slow capture must time out");
        assert!(first_err.to_string().contains("超时"));

        // Release blocked worker so global permit returns cleanly for subsequent captures
        tokio::task::spawn_blocking(move || {
            release_worker.wait();
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;

        let ok_after = run_screenshot_job_bounded(Duration::from_secs(1), || {
            Ok(CapturedWindowImage {
                base64_data: "AA==".into(),
                mime_type: "image/jpeg".into(),
                width: 8,
                height: 8,
                bytes_len: 1,
            })
        })
        .await
        .expect("permit must be reusable once prior worker exits");
        assert_eq!(ok_after.width, 8);
    }
}
