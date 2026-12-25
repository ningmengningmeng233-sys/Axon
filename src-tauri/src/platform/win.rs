use crate::platform::{
    ball_size_dims, ball_size_tier_from_str, compute_ball_expand_geometry_for_tier,
    compute_zoom_adjusted_rect, normalize_bounds_with_zoom_track, set_zoom_track_for,
    zoom_track_for, BallExpandGeometry, ManagedChild, PlatformDriver, ZoomWindowKind,
};
use crate::AppError;
use std::ffi::c_void;
use std::mem::size_of;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::Duration;
#[cfg(not(debug_assertions))]
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Settings3;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2_19, ICoreWebView2_3,
    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
};
use webview2_com::TrySuspendCompletedHandler;
use windows::core::{w, Interface, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DwmEnableBlurBehindWindow, DwmExtendFrameIntoClientArea, DwmFlush, DwmGetWindowAttribute,
    DwmSetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_SYSTEMBACKDROP_TYPE,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMSBT_MAINWINDOW, DWMSBT_NONE,
    DWMSBT_TRANSIENTWINDOW, DWMWCP_ROUND, DWM_BB_ENABLE, DWM_BLURBEHIND, DWM_SYSTEMBACKDROP_TYPE,
    DWM_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, HMONITOR, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::Power::{
    SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW,
    SetProcessWorkingSetSize, CREATE_NO_WINDOW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA,
};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON, VK_MENU, VK_RBUTTON,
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
use windows::Win32::UI::Shell::{
    SHQueryUserNotificationState, ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_INFO,
    NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, QUNS_PRESENTATION_MODE,
    QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClassNameW, GetCursorPos,
    GetForegroundWindow, GetMessageW, GetSystemMetrics, GetWindowLongPtrW, GetWindowRect,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed, LoadImageW,
    MessageBoxW, RegisterClassW, SendMessageW, SetForegroundWindow, SetWindowDisplayAffinity,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, GWL_EXSTYLE, HWND_BOTTOM,
    HWND_NOTOPMOST, HWND_TOPMOST, ICON_BIG, ICON_SMALL, IDYES, IMAGE_ICON, LR_DEFAULTCOLOR,
    LR_SHARED, MB_ICONERROR, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MB_YESNO, MSG,
    PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON,
    SM_SWAPBUTTON, SWP_ASYNCWINDOWPOS, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_RESTORE, SW_SHOW, SW_SHOWNORMAL, SW_SHOWNOACTIVATE,
    WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WINDOW_EX_STYLE, WM_DISPLAYCHANGE, WM_DPICHANGED,
    WM_POWERBROADCAST, WM_SETICON, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TRANSPARENT, WS_OVERLAPPED,
};

pub struct WindowsPlatformDriver;

/// Force-bind the embedded multi-resolution Win32 `.ico` resource (#32512) onto the HWND's
/// `ICON_BIG` and `ICON_SMALL` slots so the Windows 11 taskbar & Alt-Tab always display the
/// current sharp icon instead of falling back to stale `explorer.exe` `iconcache_*.db` entries.
pub fn apply_window_taskbar_icon(window: &tauri::WebviewWindow) {
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    unsafe {
        let Ok(hmod) = GetModuleHandleW(None) else {
            return;
        };
        let hinst = HINSTANCE(hmod.0);
        // tauri-build embeds icons/icon.ico under Win32 RT_GROUP_ICON resource ID 32512.
        let res_id = PCWSTR(32512usize as *const u16);
        let big_w = GetSystemMetrics(SM_CXICON).max(32);
        let big_h = GetSystemMetrics(SM_CYICON).max(32);
        let small_w = GetSystemMetrics(SM_CXSMICON).max(16);
        let small_h = GetSystemMetrics(SM_CYSMICON).max(16);
        if let Ok(h_big) = LoadImageW(
            Some(hinst),
            res_id,
            IMAGE_ICON,
            big_w,
            big_h,
            LR_DEFAULTCOLOR | LR_SHARED,
        ) {
            if !h_big.is_invalid() {
                let _ = SendMessageW(
                    hwnd,
                    WM_SETICON,
                    Some(WPARAM(ICON_BIG as usize)),
                    Some(LPARAM(h_big.0 as isize)),
                );
            }
        }
        if let Ok(h_small) = LoadImageW(
            Some(hinst),
            res_id,
            IMAGE_ICON,
            small_w,
            small_h,
            LR_DEFAULTCOLOR | LR_SHARED,
        ) {
            if !h_small.is_invalid() {
                let _ = SendMessageW(
                    hwnd,
                    WM_SETICON,
                    Some(WPARAM(ICON_SMALL as usize)),
                    Some(LPARAM(h_small.0 as isize)),
                );
            }
        }
    }
}

pub fn trim_working_set() {
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
        if let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            let mut edges: Vec<(u32, u32)> = Vec::new();
            let mut entry = PROCESSENTRY32W {
                dwSize: size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            if Process32FirstW(snap, &mut entry).is_ok() {
                loop {
                    edges.push((entry.th32ProcessID, entry.th32ParentProcessID));
                    if Process32NextW(snap, &mut entry).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);

            let root_pid = std::process::id();
            let mut tree = vec![root_pid];
            let mut idx = 0;
            while idx < tree.len() {
                let parent = tree[idx];
                idx += 1;
                for &(pid, ppid) in &edges {
                    if ppid == parent && !tree.contains(&pid) {
                        tree.push(pid);
                    }
                }
            }
            for pid in tree.into_iter().skip(1) {
                if let Ok(h) = OpenProcess(
                    PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION,
                    false,
                    pid,
                ) {
                    let _ = SetProcessWorkingSetSize(h, usize::MAX, usize::MAX);
                    let _ = CloseHandle(h);
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
struct DragAnchor {
    win_x0: i32,
    win_y0: i32,
    cur_x0: Option<i32>,
    cur_y0: Option<i32>,
    win_w: i32,
    win_h: i32,
}

static DRAG_ANCHOR: OnceLock<Mutex<Option<DragAnchor>>> = OnceLock::new();
static HARDWARE_DRAG_ACTIVE: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Default)]
struct BallExpandState {
    expanded: bool,
    shifted_left_by: i32,
}

static BALL_EXPAND_STATE: OnceLock<Mutex<BallExpandState>> = OnceLock::new();
static BALL_SIZE_TIER: AtomicU8 = AtomicU8::new(1); // 0=sm, 1=md, 2=lg

pub fn cursor_pos() -> Option<(i32, i32)> {
    unsafe {
        let mut pt = POINT::default();
        GetCursorPos(&mut pt).ok().map(|_| (pt.x, pt.y))
    }
}

fn ball_expand_state_slot() -> &'static Mutex<BallExpandState> {
    BALL_EXPAND_STATE.get_or_init(|| Mutex::new(BallExpandState::default()))
}

pub fn compute_ball_expand_geometry(
    cur_rect: (i32, i32, i32, i32),
    work: (i32, i32, i32, i32),
    scale: f64,
    expanded: bool,
    currently_expanded: bool,
    prev_shifted_left: i32,
) -> BallExpandGeometry {
    compute_ball_expand_geometry_for_tier(
        cur_rect,
        work,
        scale,
        expanded,
        currently_expanded,
        prev_shifted_left,
        BALL_SIZE_TIER.load(Ordering::Relaxed),
    )
}

pub fn set_window_click_through(window: &tauri::WebviewWindow, enabled: bool) {
    let Ok(hwnd) = window.hwnd() else { return };
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let next = if enabled {
            ex | WS_EX_TRANSPARENT.0
        } else {
            ex & !WS_EX_TRANSPARENT.0
        };
        if next != ex {
            let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next as isize);
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }
}

/// Zero-effort smart auto-dodge check for the floating orb:
/// - Holding `Alt` near/over the orb -> click-through so you can click buttons underneath.
/// - Dragging mouse from outside the orb across it (selecting text / scrolling) -> click-through.
pub fn should_auto_avoid_ball(ball: &tauri::WebviewWindow, drag_started_outside: &mut bool) -> bool {
    let Ok(hwnd) = ball.hwnd() else { return false };
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            *drag_started_outside = false;
            return false;
        }
        let mut rc = RECT::default();
        let mut pt = POINT::default();
        if GetWindowRect(hwnd, &mut rc).is_err() || GetCursorPos(&mut pt).is_err() {
            return false;
        }
        let inside_ball = pt.x >= rc.left && pt.x <= rc.right && pt.y >= rc.top && pt.y <= rc.bottom;
        let near_ball = |pad: i32| {
            pt.x >= rc.left - pad
                && pt.x <= rc.right + pad
                && pt.y >= rc.top - pad
                && pt.y <= rc.bottom + pad
        };

        let ldown = (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0;
        if ldown {
            if !*drag_started_outside && !inside_ball {
                *drag_started_outside = true;
            }
        } else {
            *drag_started_outside = false;
        }

        let alt_down = (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;
        if alt_down && near_ball(48) {
            return true;
        }
        if *drag_started_outside && ldown && near_ball(24) {
            return true;
        }
        false
    }
}

/// Automatically nudges the floating orb out of the active window's top-right
/// minimize/maximize/close (`- [] X`) caption button area, and gently glides it back
/// once the foreground window moves away or switches.
pub fn auto_dodge_caption_buttons(
    ball: &tauri::WebviewWindow,
    dodged_from: &mut Option<(i32, i32)>,
) {
    let Ok(bhwnd) = ball.hwnd() else { return };
    let scale = ball.scale_factor().unwrap_or(1.0);
    unsafe {
        if !IsWindowVisible(bhwnd).as_bool() {
            return;
        }
        let mut br = RECT::default();
        if GetWindowRect(bhwnd, &mut br).is_err() {
            return;
        }
        let bw = (br.right - br.left).max(1);
        let bh = (br.bottom - br.top).max(1);

        // Never fight the user while they are holding/dragging the orb
        let mut cur = POINT::default();
        let ldown = (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0;
        if ldown
            && GetCursorPos(&mut cur).is_ok()
            && cur.x >= br.left - 12
            && cur.x <= br.right + 12
            && cur.y >= br.top - 12
            && cur.y <= br.bottom + 12
        {
            *dodged_from = None;
            return;
        }

        let fg = GetForegroundWindow();
        let mut fg_danger: Option<(RECT, i32)> = None;
        if !fg.0.is_null() && IsWindowVisible(fg).as_bool() && !IsIconic(fg).as_bool() {
            let mut fg_pid: u32 = 0;
            let _ = GetWindowThreadProcessId(fg, Some(&mut fg_pid));
            if fg_pid != 0 && fg_pid != GetCurrentProcessId() {
                let mut cls = [0u16; 64];
                let clen = GetClassNameW(fg, &mut cls);
                let cname = if clen > 0 {
                    String::from_utf16_lossy(&cls[..clen as usize])
                } else {
                    String::new()
                };
                if !matches!(
                    cname.as_str(),
                    "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
                ) {
                    let mut fr = RECT::default();
                    let ok_dwm = DwmGetWindowAttribute(
                        fg,
                        DWMWA_EXTENDED_FRAME_BOUNDS,
                        (&mut fr as *mut RECT).cast(),
                        size_of::<RECT>() as u32,
                    )
                    .is_ok();
                    if ok_dwm || GetWindowRect(fg, &mut fr).is_ok() {
                        if fr.right - fr.left >= (240.0 * scale) as i32
                            && fr.bottom - fr.top >= (100.0 * scale) as i32
                        {
                            let danger = RECT {
                                left: fr.right - (176.0 * scale).round() as i32,
                                top: fr.top - 4,
                                right: fr.right + 4,
                                bottom: fr.top + (48.0 * scale).round() as i32,
                            };
                            fg_danger = Some((danger, fr.top));
                        }
                    }
                }
            }
        }

        let overlaps = |a: RECT, b: RECT| {
            a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
        };

        if let Some((danger, fg_top)) = fg_danger {
            if overlaps(br, danger) {
                if dodged_from.is_none() {
                    *dodged_from = Some((br.left, br.top));
                }
                let work = monitor_work_area_for_point(POINT {
                    x: (br.left + br.right) / 2,
                    y: (br.top + br.bottom) / 2,
                });
                let min_y = work.top + 4;
                let max_y = (work.bottom - bh - 8).max(min_y);
                let safe_y = (fg_top + (56.0 * scale).round() as i32).clamp(min_y, max_y);
                let _ = SetWindowPos(
                    bhwnd,
                    Some(HWND_TOPMOST),
                    br.left,
                    safe_y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE,
                );
                return;
            }
        }

        if let Some((hx, hy)) = *dodged_from {
            let home_rc = RECT {
                left: hx,
                top: hy,
                right: hx + bw,
                bottom: hy + bh,
            };
            let still_blocked = fg_danger.map(|(d, _)| overlaps(home_rc, d)).unwrap_or(false);
            if !still_blocked {
                *dodged_from = None;
                let _ = SetWindowPos(
                    bhwnd,
                    Some(HWND_TOPMOST),
                    hx,
                    hy,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
    }
}

static POPUP_DISMISS_GEN: AtomicU64 = AtomicU64::new(0);

pub fn hide_popup_window(popup: &tauri::WebviewWindow) {
    POPUP_DISMISS_GEN.fetch_add(1, Ordering::SeqCst);
    if let Ok(hwnd) = popup.hwnd() {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
    let _ = popup.hide();
}

pub fn compute_popup_rect_near_ball(
    ball_rect: Option<RECT>,
    anchor: POINT,
    work: RECT,
    scale: f64,
    width_logical: f64,
    height_logical: f64,
    ball_tier: u8,
) -> (i32, i32, i32, i32) {
    let eff_scale = if scale.is_finite() && scale > 0.1 {
        scale
    } else {
        1.0
    };
    let pw = (width_logical * eff_scale).round() as i32;
    let ph = (height_logical * eff_scale).round() as i32;
    let gap = (8.0 * eff_scale).round() as i32;
    let (base_c, _, _) = ball_size_dims(ball_tier);
    let (has_ball, br) = match ball_rect {
        Some(r) => (true, r),
        None => (false, RECT::default()),
    };
    let ball_right = if has_ball {
        br.left + (base_c * eff_scale).round() as i32
    } else {
        anchor.x
    };
    let mut x = if anchor.x > (work.left + work.right) / 2 {
        (if has_ball { br.left } else { anchor.x }) - pw - gap
    } else {
        ball_right + gap
    };
    let mut y = if has_ball { br.top } else { anchor.y };
    let margin = (8.0 * eff_scale).round() as i32;
    if x + pw > work.right - margin {
        x = work.right - pw - margin;
    }
    if x < work.left + margin {
        x = work.left + margin;
    }
    if y + ph > work.bottom - margin {
        y = work.bottom - ph - margin;
    }
    if y < work.top + margin {
        y = work.top + margin;
    }
    (x, y, pw, ph)
}

pub fn position_popup_near_ball(
    popup: &tauri::WebviewWindow,
    ball: Option<&tauri::WebviewWindow>,
    width_logical: f64,
    height_logical: f64,
) {
    let Ok(phwnd) = popup.hwnd() else { return };
    let scale = ball
        .and_then(|b| {
            b.current_monitor()
                .ok()
                .flatten()
                .map(|m| m.scale_factor())
                .or_else(|| b.scale_factor().ok())
        })
        .unwrap_or_else(|| popup.scale_factor().unwrap_or(1.0));
    let (x, y, pw, ph) = unsafe {
        let mut br = RECT::default();
        let has_ball = ball
            .and_then(|b| b.hwnd().ok())
            .map(|h| GetWindowRect(h, &mut br).is_ok())
            .unwrap_or(false);
        let anchor = if has_ball {
            POINT {
                x: (br.left + br.right) / 2,
                y: (br.top + br.bottom) / 2,
            }
        } else {
            let mut cur = POINT::default();
            let _ = GetCursorPos(&mut cur);
            cur
        };
        let work = monitor_work_area_for_point(anchor);
        compute_popup_rect_near_ball(
            has_ball.then_some(br),
            anchor,
            work,
            scale,
            width_logical,
            height_logical,
            BALL_SIZE_TIER.load(Ordering::Relaxed),
        )
    };
    let _ = popup.show();
    let _ = popup.set_always_on_top(true);
    unsafe {
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            phwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&corner as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
            size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
        let _ = SetWindowPos(
            phwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            pw,
            ph,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        let _ = ShowWindow(phwnd, SW_SHOWNOACTIVATE);
    }

    // Bulletproof click-outside & Esc dismiss watcher (0% idle CPU once hidden)
    let gen = POPUP_DISMISS_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let popup_watch = popup.clone();
    let _ = std::thread::Builder::new()
        .name("lingo-popup-dismiss".to_string())
        .spawn(move || {
            let Ok(phwnd) = popup_watch.hwnd() else { return };
            // Wait for opening right-click release + window visible settlement
            for _ in 0..25 {
                let down = unsafe {
                    (GetAsyncKeyState(VK_RBUTTON.0 as i32) as u16 & 0x8000) != 0
                        || (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0
                };
                let vis = unsafe { IsWindowVisible(phwnd).as_bool() };
                if !down && vis {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            // Brief settle + flush prior async key latches so opening click never self-dismisses
            std::thread::sleep(Duration::from_millis(80));
            unsafe {
                let _ = GetAsyncKeyState(VK_LBUTTON.0 as i32);
                let _ = GetAsyncKeyState(VK_RBUTTON.0 as i32);
                let _ = GetAsyncKeyState(VK_ESCAPE.0 as i32);
            }
            while POPUP_DISMISS_GEN.load(Ordering::SeqCst) == gen {
                std::thread::sleep(Duration::from_millis(15));
                let visible = unsafe { IsWindowVisible(phwnd).as_bool() };
                if !visible {
                    break;
                }
                let esc = unsafe { (GetAsyncKeyState(VK_ESCAPE.0 as i32) as u16 & 0x8001) != 0 };
                if esc {
                    hide_popup_window(&popup_watch);
                    break;
                }
                let btn = unsafe {
                    ((GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8001) != 0)
                        || ((GetAsyncKeyState(VK_RBUTTON.0 as i32) as u16 & 0x8001) != 0)
                };
                if btn {
                    let mut pt = POINT::default();
                    let mut rc = RECT::default();
                    let outside = unsafe {
                        GetCursorPos(&mut pt).is_ok()
                            && GetWindowRect(phwnd, &mut rc).is_ok()
                            && (pt.x < rc.left || pt.x > rc.right || pt.y < rc.top || pt.y > rc.bottom)
                    };
                    if outside {
                        hide_popup_window(&popup_watch);
                        break;
                    }
                }
            }
        });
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

pub fn set_ball_expanded(window: &tauri::WebviewWindow, expanded: bool) {
    if HARDWARE_DRAG_ACTIVE.load(Ordering::SeqCst) {
        return;
    }
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    let scale = window.scale_factor().unwrap_or(1.0);
    unsafe {
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_err() {
            return;
        }
        let work = monitor_work_area_for_point(POINT {
            x: (wr.left + wr.right) / 2,
            y: (wr.top + wr.bottom) / 2,
        });
        let geom = {
            let mut st = ball_expand_state_slot()
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let g = compute_ball_expand_geometry(
                (wr.left, wr.top, wr.right, wr.bottom),
                (work.left, work.top, work.right, work.bottom),
                scale,
                expanded,
                st.expanded,
                st.shifted_left_by,
            );
            st.expanded = g.next_expanded;
            st.shifted_left_by = g.next_shifted_left;
            g
        };
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            geom.x,
            geom.y,
            geom.width,
            geom.height,
            SWP_NOACTIVATE,
        );
    }
}

pub fn set_ball_size_tier(window: &tauri::WebviewWindow, size: &str) {
    let tier = ball_size_tier_from_str(size);
    BALL_SIZE_TIER.store(tier, Ordering::SeqCst);
    if HARDWARE_DRAG_ACTIVE.load(Ordering::SeqCst) {
        return;
    }
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    let scale = window.scale_factor().unwrap_or(1.0);
    let eff_scale = if scale.is_finite() && scale > 0.1 {
        scale
    } else {
        1.0
    };
    let (base_c, base_e, base_h) = ball_size_dims(tier);
    let collapsed_w = (base_c * eff_scale).round() as i32;
    let expanded_w = (base_e * eff_scale).round() as i32;
    let h = (base_h * eff_scale).round() as i32;
    unsafe {
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_err() {
            return;
        }
        let cx = (wr.left + wr.right) / 2;
        let cy = (wr.top + wr.bottom) / 2;
        let work = monitor_work_area_for_point(POINT { x: cx, y: cy });
        let work_cx = (work.left + work.right) / 2;
        let right_docked = cx >= work_cx;
        let (target_x, target_y, target_w) = {
            let mut st = ball_expand_state_slot()
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let tw = if st.expanded { expanded_w } else { collapsed_w };
            let tx = if right_docked {
                (wr.right - tw).clamp(work.left, (work.right - tw).max(work.left))
            } else {
                wr.left.clamp(work.left, (work.right - tw).max(work.left))
            };
            let ty = (cy - h / 2).clamp(work.top, (work.bottom - h).max(work.top));
            if st.expanded {
                st.shifted_left_by = if right_docked {
                    (expanded_w - collapsed_w).max(0)
                } else {
                    0
                };
            }
            (tx, ty, tw)
        };
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            target_x,
            target_y,
            target_w,
            h,
            SWP_NOACTIVATE,
        );
    }
}

pub fn adjust_pos_for_collapsed_save(x: i32) -> i32 {
    let st = ball_expand_state_slot()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if st.expanded {
        x + st.shifted_left_by
    } else {
        x
    }
}

fn drag_anchor_slot() -> &'static Mutex<Option<DragAnchor>> {
    DRAG_ANCHOR.get_or_init(|| Mutex::new(None))
}

fn primary_mouse_button_down() -> bool {
    unsafe {
        let vk = if GetSystemMetrics(SM_SWAPBUTTON) != 0 {
            VK_RBUTTON.0 as i32
        } else {
            VK_LBUTTON.0 as i32
        };
        (GetAsyncKeyState(vk) as u16 & 0x8000) != 0
    }
}

fn monitor_work_area_for_point(pt: POINT) -> RECT {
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

fn dpi_to_scale_factor(dpi: u32, fallback_scale: f64) -> f64 {
    if dpi > 0 {
        (dpi as f64 / 96.0).clamp(0.5, 4.0)
    } else if fallback_scale.is_finite() && fallback_scale > 0.0 {
        fallback_scale
    } else {
        1.0
    }
}

fn min_physical_panel_size(scale: f64) -> (i32, i32) {
    let safe_scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    (
        (240.0 * safe_scale).round() as i32,
        (140.0 * safe_scale).round() as i32,
    )
}

fn monitor_scale_factor_for_point(pt: POINT, fallback_scale: f64) -> f64 {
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

pub fn default_ball_position(window: &tauri::WebviewWindow) -> Option<(i32, i32)> {
    let hwnd = window.hwnd().ok()?;
    unsafe {
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_err() {
            return None;
        }
        let w = (wr.right - wr.left).max(72);
        let h = (wr.bottom - wr.top).max(72);
        let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if hmon.0.is_null() || !GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return None;
        }
        // Offset cleanly from bottom-right corner so v2 never overlaps v1 ball
        let x = (mi.rcWork.right - w - 108).max(mi.rcWork.left + 8);
        let y = (mi.rcWork.bottom - h - 180).max(mi.rcWork.top + 8);
        Some((x, y))
    }
}

pub fn set_window_pos_physical(window: &tauri::WebviewWindow, x: i32, y: i32) {
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    unsafe {
        let mut wr = RECT::default();
        let (w, h) = if GetWindowRect(hwnd, &mut wr).is_ok() {
            ((wr.right - wr.left).max(40), (wr.bottom - wr.top).max(40))
        } else {
            (72, 72)
        };
        let work = monitor_work_area_for_point(POINT { x: x + w / 2, y: y + h / 2 });
        let cx = x.clamp(work.left, (work.right - w).max(work.left));
        let cy = y.clamp(work.top, (work.bottom - h).max(work.top));
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            cx,
            cy,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

fn snap_and_apply_window_rect(hwnd: HWND) -> Option<(i32, i32)> {
    unsafe {
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_err() {
            return None;
        }
        let w = (wr.right - wr.left).max(40);
        let h = (wr.bottom - wr.top).max(40);
        let work = monitor_work_area_for_point(POINT {
            x: wr.left + w / 2,
            y: wr.top + h / 2,
        });
        let snap_margin = 26;
        let rest_pad = 8;
        let mut final_x = wr.left.clamp(work.left, (work.right - w).max(work.left));
        let final_y = wr.top.clamp(work.top, (work.bottom - h).max(work.top));
        if (final_x - work.left) <= snap_margin {
            final_x = work.left + rest_pad;
        } else if (work.right - (final_x + w)) <= snap_margin {
            final_x = (work.right - w - rest_pad).max(work.left);
        }
        if final_x != wr.left || final_y != wr.top {
            // Silky DWM-VSync cubic ease-out magnetic glide (~110ms) instead of abrupt snap jump
            let start_x = wr.left;
            let start_y = wr.top;
            let glide_start = std::time::Instant::now();
            let glide_dur = Duration::from_millis(115);
            loop {
                let elapsed = glide_start.elapsed();
                let t = (elapsed.as_secs_f32() / glide_dur.as_secs_f32()).clamp(0.0, 1.0);
                let ease = 1.0 - (1.0 - t).powi(3);
                let gx = start_x + ((final_x - start_x) as f32 * ease).round() as i32;
                let gy = start_y + ((final_y - start_y) as f32 * ease).round() as i32;
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    gx,
                    gy,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
                );
                if t >= 1.0 {
                    break;
                }
                if DwmFlush().is_err() {
                    std::thread::sleep(Duration::from_millis(8));
                }
            }
        }
        {
            let mut st = ball_expand_state_slot()
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if st.expanded {
                let center_x = final_x + w / 2;
                let work_center_x = (work.left + work.right) / 2;
                let right_docked =
                    center_x >= work_center_x || (work.right - (final_x + w)) <= snap_margin;
                st.shifted_left_by = if right_docked { (w - h).max(0) } else { 0 };
            }
        }
        Some((final_x, final_y))
    }
}

pub fn begin_ball_drag(
    window: &tauri::WebviewWindow,
    on_hardware_finish: Box<dyn FnOnce(bool, Option<(i32, i32)>) + Send>,
) -> Result<bool, AppError> {
    let hwnd = window
        .hwnd()
        .map_err(|e| AppError::Platform(format!("window.hwnd failed: {}", e)))?;

    let (wr, cursor_opt) = unsafe {
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_err() {
            return Err(AppError::Platform("failed to query ball rect".into()));
        }
        let mut pt = POINT::default();
        let cur = if GetCursorPos(&mut pt).is_ok() {
            Some((pt.x, pt.y))
        } else {
            None
        };
        (wr, cur)
    };

    let anchor = DragAnchor {
        win_x0: wr.left,
        win_y0: wr.top,
        cur_x0: cursor_opt.map(|c| c.0),
        cur_y0: cursor_opt.map(|c| c.1),
        win_w: (wr.right - wr.left).max(40),
        win_h: (wr.bottom - wr.top).max(40),
    };
    *drag_anchor_slot().lock().unwrap_or_else(|p| p.into_inner()) = Some(anchor);

    // On a real interactive Windows desktop (cursor readable + physical button held),
    // run a 200Hz OS-level cursor tracker so WS_EX_NOACTIVATE can NEVER drop mouse capture
    // when the cursor moves rapidly outside the 72x72 ball bounds.
    if let (Some((cx0, cy0)), true) = (cursor_opt, primary_mouse_button_down()) {
        if HARDWARE_DRAG_ACTIVE
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            let hwnd_raw = hwnd.0 as isize;
            let spawn_res = std::thread::Builder::new()
                .name("lingoball-hw-drag".to_string())
                .spawn(move || {
                    struct HardwareDragGuard;
                    impl Drop for HardwareDragGuard {
                        fn drop(&mut self) {
                            *drag_anchor_slot().lock().unwrap_or_else(|p| p.into_inner()) = None;
                            HARDWARE_DRAG_ACTIVE.store(false, Ordering::SeqCst);
                        }
                    }
                    let _guard = HardwareDragGuard;

                    let hwnd = HWND(hwnd_raw as *mut c_void);
                    let mut dragged = false;
                    let mut last_x = anchor.win_x0;
                    let mut last_y = anchor.win_y0;
                    let started = std::time::Instant::now();

                    while primary_mouse_button_down() && started.elapsed() < Duration::from_secs(30) {
                        let mut pt = POINT::default();
                        if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                            let dx = pt.x - cx0;
                            let dy = pt.y - cy0;
                            if !dragged && (dx * dx + dy * dy) > 25 {
                                dragged = true;
                            }
                            if dragged {
                                let work = monitor_work_area_for_point(pt);
                                let nx = (anchor.win_x0 + dx)
                                    .clamp(work.left, (work.right - anchor.win_w).max(work.left));
                                let ny = (anchor.win_y0 + dy)
                                    .clamp(work.top, (work.bottom - anchor.win_h).max(work.top));
                                if nx != last_x || ny != last_y {
                                    last_x = nx;
                                    last_y = ny;
                                    unsafe {
                                        let _ = SetWindowPos(
                                            hwnd,
                                            None,
                                            nx,
                                            ny,
                                            0,
                                            0,
                                            SWP_NOSIZE
                                                | SWP_NOACTIVATE
                                                | SWP_NOZORDER
                                                | SWP_ASYNCWINDOWPOS,
                                        );
                                    }
                                }
                            }
                        }
                        // Lockstep with native Windows DWM VSync (60/120/144/240Hz) — eliminates 15.6ms timer jitter!
                        if unsafe { DwmFlush() }.is_err() {
                            std::thread::sleep(Duration::from_millis(4));
                        }
                    }

                    let final_pos = if dragged {
                        snap_and_apply_window_rect(hwnd)
                    } else {
                        None
                    };
                    drop(_guard);
                    on_hardware_finish(dragged, final_pos);
                });
            if spawn_res.is_err() {
                *drag_anchor_slot().lock().unwrap_or_else(|p| p.into_inner()) = None;
                HARDWARE_DRAG_ACTIVE.store(false, Ordering::SeqCst);
                return Ok(false);
            }
            return Ok(true);
        }
    }

    Ok(false)
}

pub fn update_ball_drag(window: &tauri::WebviewWindow, dx: i32, dy: i32) -> Result<(), AppError> {
    if HARDWARE_DRAG_ACTIVE.load(Ordering::SeqCst) {
        return Ok(());
    }
    let anchor = match *drag_anchor_slot().lock().unwrap_or_else(|p| p.into_inner()) {
        Some(a) => a,
        None => {
            let hwnd = window
                .hwnd()
                .map_err(|e| AppError::Platform(format!("window.hwnd failed: {}", e)))?;
            let wr = unsafe {
                let mut r = RECT::default();
                if GetWindowRect(hwnd, &mut r).is_err() {
                    return Ok(());
                }
                r
            };
            let a = DragAnchor {
                win_x0: wr.left,
                win_y0: wr.top,
                cur_x0: None,
                cur_y0: None,
                win_w: (wr.right - wr.left).max(40),
                win_h: (wr.bottom - wr.top).max(40),
            };
            *drag_anchor_slot().lock().unwrap_or_else(|p| p.into_inner()) = Some(a);
            a
        }
    };
    let hwnd = window
        .hwnd()
        .map_err(|e| AppError::Platform(format!("window.hwnd failed: {}", e)))?;
    unsafe {
        let (eff_dx, eff_dy, ref_pt) = if let (Some(cx0), Some(cy0)) = (anchor.cur_x0, anchor.cur_y0)
        {
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt).is_ok() {
                (pt.x - cx0, pt.y - cy0, pt)
            } else {
                (
                    dx,
                    dy,
                    POINT {
                        x: anchor.win_x0 + dx + anchor.win_w / 2,
                        y: anchor.win_y0 + dy + anchor.win_h / 2,
                    },
                )
            }
        } else {
            (
                dx,
                dy,
                POINT {
                    x: anchor.win_x0 + dx + anchor.win_w / 2,
                    y: anchor.win_y0 + dy + anchor.win_h / 2,
                },
            )
        };
        let work = monitor_work_area_for_point(ref_pt);
        let nx = (anchor.win_x0 + eff_dx)
            .clamp(work.left, (work.right - anchor.win_w).max(work.left));
        let ny = (anchor.win_y0 + eff_dy)
            .clamp(work.top, (work.bottom - anchor.win_h).max(work.top));
        let _ = SetWindowPos(
            hwnd,
            None,
            nx,
            ny,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
        );
    }
    Ok(())
}

pub fn end_ball_drag(window: &tauri::WebviewWindow) -> Option<(i32, i32)> {
    if HARDWARE_DRAG_ACTIVE.load(Ordering::SeqCst) {
        return None;
    }
    *drag_anchor_slot().lock().unwrap_or_else(|p| p.into_inner()) = None;
    let hwnd = window.hwnd().ok()?;
    snap_and_apply_window_rect(hwnd)
}

pub fn set_window_dark_mode(window: &tauri::WebviewWindow, dark: bool) {
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    let dark_mode: i32 = if dark { 1 } else { 0 };
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark_mode as *const i32).cast(),
            size_of::<i32>() as u32,
        );
    }
}

#[repr(C)]
struct AccentPolicy {
    accent_state: i32,
    accent_flags: i32,
    gradient_color: u32,
    animation_id: i32,
}

#[repr(C)]
struct WindowCompositionAttribData {
    attrib: u32,
    pv_data: *mut c_void,
    cb_data: usize,
}

type SetWindowCompositionAttributeFn =
    unsafe extern "system" fn(HWND, *const WindowCompositionAttribData) -> i32;

const WCA_ACCENT_POLICY: u32 = 19;
const ACCENT_DISABLED: i32 = 0;
const ACCENT_ENABLE_ACRYLICBLURBEHIND: i32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackdropStrategy {
    DwmSystemBackdrop,
    SwcaAcrylic,
}

pub fn select_backdrop_strategy(build_number: u32) -> BackdropStrategy {
    if build_number >= 22000 {
        BackdropStrategy::DwmSystemBackdrop
    } else {
        BackdropStrategy::SwcaAcrylic
    }
}

pub fn compute_win10_acrylic_alpha(glass_opacity: u8) -> u32 {
    let clamped = glass_opacity.min(100) as u32;
    (0x18 + (clamped * (0x40 - 0x18)) / 100).clamp(0x18, 0x40)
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

fn windows_build_number() -> u32 {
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

fn resolve_set_window_composition_attribute() -> Option<SetWindowCompositionAttributeFn> {
    use windows::core::s;
    unsafe {
        let user32 = GetModuleHandleW(w!("user32.dll")).ok()?;
        let proc = GetProcAddress(user32, s!("SetWindowCompositionAttribute"))?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            SetWindowCompositionAttributeFn,
        >(proc))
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

/// Hints WebView2's Chromium allocator to target low memory usage without disabling V8 JIT.
pub fn set_webview_low_memory(window: &tauri::WebviewWindow, low: bool) {
    let _ = window.with_webview(move |wv| unsafe {
        if let Ok(core) = wv.controller().CoreWebView2() {
            if let Ok(wv19) = core.cast::<ICoreWebView2_19>() {
                let lvl = if low {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
                } else {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
                };
                let _ = wv19.SetMemoryUsageTargetLevel(lvl);
            }
        }
    });
}

/// Synchronously hides a Win32 top-level window before calling Tauri's `hide()` so tao's cached
/// visibility state can never skip `SW_HIDE` and leave a suspended blank frame on screen.
pub fn hide_window_native(window: &tauri::WebviewWindow) {
    if let Ok(hwnd) = window.hwnd() {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
    let _ = window.hide();
}

/// Freezes a hidden WebView2 document via native `TrySuspend` + `LOW` memory target so it consumes
/// 0% CPU and releases idle V8/Skia/GPU caches while keeping instant (<10ms) resume.
pub fn suspend_hidden_webview(window: &tauri::WebviewWindow) {
    if let Ok(hwnd) = window.hwnd() {
        unsafe {
            if IsWindowVisible(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            if IsWindowVisible(hwnd).as_bool() {
                return;
            }
        }
    }
    let _ = window.with_webview(|wv| unsafe {
        let ctrl = wv.controller();
        let _ = ctrl.SetIsVisible(false);
        if let Ok(core) = ctrl.CoreWebView2() {
            if let Ok(wv19) = core.cast::<ICoreWebView2_19>() {
                let _ = wv19.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW);
            }
            if let Ok(wv3) = core.cast::<ICoreWebView2_3>() {
                let handler = TrySuspendCompletedHandler::create(Box::new(|_hr, _ok| Ok(())));
                let _ = wv3.TrySuspend(&handler);
            }
        }
    });
}

/// Instantly resumes a previously suspended WebView2 document (<10ms) before showing its window.
pub fn resume_webview(window: &tauri::WebviewWindow, low_memory: bool) {
    let _ = window.with_webview(move |wv| unsafe {
        let ctrl = wv.controller();
        let _ = ctrl.SetIsVisible(true);
        if let Ok(core) = ctrl.CoreWebView2() {
            if let Ok(wv3) = core.cast::<ICoreWebView2_3>() {
                let _ = wv3.Resume();
            }
            if let Ok(wv19) = core.cast::<ICoreWebView2_19>() {
                let lvl = if low_memory {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
                } else {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
                };
                let _ = wv19.SetMemoryUsageTargetLevel(lvl);
            }
        }
    });
}

/// Disables DevTools, native browser context menus, and browser shortcut keys in Release builds
/// so recipients cannot casually inspect/dump embedded HTML/CSS/JS or rebrand the UI.
pub fn harden_webview_release(window: &tauri::WebviewWindow) {
    #[cfg(not(debug_assertions))]
    {
        let _ = window.with_webview(|wv| unsafe {
            if let Ok(core) = wv.controller().CoreWebView2() {
                if let Ok(settings) = core.Settings() {
                    let _ = settings.SetAreDevToolsEnabled(false);
                    let _ = settings.SetAreDefaultContextMenusEnabled(false);
                    let _ = settings.SetIsBuiltInErrorPageEnabled(false);
                    let _ = settings.SetIsStatusBarEnabled(false);
                    if let Ok(s3) = settings.cast::<ICoreWebView2Settings3>() {
                        let _ = s3.SetAreBrowserAcceleratorKeysEnabled(false);
                    }
                }
            }
        });
    }
    #[cfg(debug_assertions)]
    {
        let _ = window;
    }
}

/// Disables Windows Acrylic / DWM blur behind opaque optical skins so DWM does not waste GPU
/// continuously blurring the desktop behind an opaque obsidian/crystal surface, while keeping
/// rounded corners and alpha-blended WebView2 transparency intact.
pub fn clear_window_backdrop(window: &tauri::WebviewWindow, dark: bool) {
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    set_window_dark_mode(window, dark);

    unsafe {
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&corner as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
            size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );

        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);

        let bb = DWM_BLURBEHIND {
            dwFlags: DWM_BB_ENABLE,
            fEnable: false.into(),
            hRgnBlur: windows::Win32::Graphics::Gdi::HRGN::default(),
            fTransitionOnMaximized: false.into(),
        };
        let _ = DwmEnableBlurBehindWindow(hwnd, &bb);

        if let Some(set_wca) = resolve_set_window_composition_attribute() {
            let mut policy = AccentPolicy {
                accent_state: ACCENT_DISABLED,
                accent_flags: 0,
                gradient_color: 0,
                animation_id: 0,
            };
            let data = WindowCompositionAttribData {
                attrib: WCA_ACCENT_POLICY,
                pv_data: (&mut policy as *mut AccentPolicy).cast(),
                cb_data: size_of::<AccentPolicy>(),
            };
            let _ = set_wca(hwnd, &data);
        }

        let none = DWMSBT_NONE;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&none as *const DWM_SYSTEMBACKDROP_TYPE).cast(),
            size_of::<DWM_SYSTEMBACKDROP_TYPE>() as u32,
        );
    }
}

/// Applies single-path Windows backdrop:
/// - Win11 (`build >= 22000`): uses `DWMWA_SYSTEMBACKDROP_TYPE` (`DWMSBT_*`) only without stacking
///   `DwmEnableBlurBehindWindow` or `WCA_ACCENT_POLICY`.
/// - Win10 (`build < 22000`, or Win11 21H2 lacking `DWMWA_SYSTEMBACKDROP_TYPE`): uses SWCA
///   `ACCENT_ENABLE_ACRYLICBLURBEHIND` only with alpha strictly clamped to `0x18..=0x40`.
pub fn apply_window_backdrop(
    window: &tauri::WebviewWindow,
    backdrop: crate::config::WindowsBackdrop,
    glass_opacity: u8,
    dark: bool,
) {
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    set_window_dark_mode(window, dark);

    unsafe {
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&corner as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
            size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );

        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);

        if select_backdrop_strategy(windows_build_number()) == BackdropStrategy::DwmSystemBackdrop {
            let preferred = match backdrop {
                crate::config::WindowsBackdrop::Acrylic => DWMSBT_TRANSIENTWINDOW,
                crate::config::WindowsBackdrop::Blur => DWMSBT_MAINWINDOW,
            };
            if DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                (&preferred as *const DWM_SYSTEMBACKDROP_TYPE).cast(),
                size_of::<DWM_SYSTEMBACKDROP_TYPE>() as u32,
            )
            .is_ok()
            {
                return;
            }
        }

        let alpha = compute_win10_acrylic_alpha(glass_opacity);
        let (r, g, b): (u32, u32, u32) = if dark { (22, 24, 30) } else { (242, 244, 248) };
        let abgr = (alpha << 24) | (b << 16) | (g << 8) | r;

        if let Some(set_wca) = resolve_set_window_composition_attribute() {
            let mut policy = AccentPolicy {
                accent_state: ACCENT_ENABLE_ACRYLICBLURBEHIND,
                accent_flags: 2,
                gradient_color: abgr,
                animation_id: 0,
            };
            let data = WindowCompositionAttribData {
                attrib: WCA_ACCENT_POLICY,
                pv_data: (&mut policy as *mut AccentPolicy).cast(),
                cb_data: size_of::<AccentPolicy>(),
            };
            let _ = set_wca(hwnd, &data);
        }
    }
}

/// Applies 3-state window behavior (`topmost` / `normal` / `desktop` pinned to bottom Z-order).
pub fn apply_window_behavior(
    window: &tauri::WebviewWindow,
    behavior: crate::config::WindowBehavior,
) -> Result<(), AppError> {
    let hwnd = window
        .hwnd()
        .map_err(|e| AppError::Platform(format!("window.hwnd failed: {}", e)))?;
    match behavior {
        crate::config::WindowBehavior::Topmost => {
            let _ = window.set_always_on_top(true);
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
        crate::config::WindowBehavior::Normal => {
            let _ = window.set_always_on_top(false);
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_NOTOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
        crate::config::WindowBehavior::Desktop => {
            let _ = window.set_always_on_top(false);
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_NOTOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_BOTTOM),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
    }
    Ok(())
}

pub fn compute_edge_dock_xy(work: RECT, w: i32, h: i32, side: &str) -> (i32, i32) {
    let x = if side.eq_ignore_ascii_case("left") {
        work.left
    } else {
        (work.right - w).max(work.left)
    };
    let y = work.top + ((work.bottom - work.top - h).max(0) / 2);
    (x, y)
}

/// Positions the optional Edge Dock window flush against the left or right edge of its
/// current monitor, preserving its current physical size.
pub fn position_edge_dock_window(window: &tauri::WebviewWindow, side: &str) {
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    let scale = window
        .current_monitor()
        .ok()
        .flatten()
        .map(|m| m.scale_factor())
        .unwrap_or_else(|| window.scale_factor().unwrap_or(1.0));
    unsafe {
        let mut wr = RECT::default();
        let (w, h) = if GetWindowRect(hwnd, &mut wr).is_ok() {
            let cur_w = wr.right - wr.left;
            let cur_h = wr.bottom - wr.top;
            if cur_w >= 20 && cur_h >= 80 {
                (cur_w, cur_h)
            } else {
                ((32.0 * scale).round() as i32, (224.0 * scale).round() as i32)
            }
        } else {
            ((32.0 * scale).round() as i32, (224.0 * scale).round() as i32)
        };
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if hmon.0.is_null() || !GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return;
        }
        let (x, y) = compute_edge_dock_xy(mi.rcWork, w, h, side);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            w,
            h,
            SWP_NOACTIVATE,
        );
    }
}

pub fn is_panel_healthy_state(visible: bool, iconic: bool, width: i32, height: i32) -> bool {
    visible && !iconic && width >= 200 && height >= 120
}

/// Captures a window's current physical `[x, y, w, h]` if visible, not minimized, and not maximized.
pub fn capture_window_bounds(window: &tauri::WebviewWindow) -> Option<[i32; 4]> {
    let hwnd = window.hwnd().ok()?;
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool() {
            return None;
        }
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_err() {
            return None;
        }
        let w = wr.right - wr.left;
        let h = wr.bottom - wr.top;
        let scale = window.scale_factor().unwrap_or(1.0);
        let min_w = (240.0 * scale).round() as i32;
        let min_h = (140.0 * scale).round() as i32;
        if w < min_w || h < min_h {
            return None;
        }
        let raw = [wr.left, wr.top, w, h];
        if ZoomWindowKind::from_label(window.label()) == ZoomWindowKind::Main {
            let track = zoom_track_for("main");
            return Some(normalize_bounds_with_zoom_track(raw, scale, track));
        }
        Some(raw)
    }
}

pub fn apply_zoom_window_layout(window: &tauri::WebviewWindow, ui_zoom: u8, force_apply: bool) {
    let kind = ZoomWindowKind::from_label(window.label());
    if kind.base_dims().is_none() {
        return;
    }
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    unsafe {
        if IsIconic(hwnd).as_bool() {
            return;
        }
        let zoomed = IsZoomed(hwnd).as_bool();
        let track = zoom_track_for(window.label());
        if zoomed {
            let mut next = track;
            next.last_ui_zoom = ui_zoom.clamp(75, 150);
            set_zoom_track_for(window.label(), next);
            return;
        }
        let mut rc = RECT::default();
        if GetWindowRect(hwnd, &mut rc).is_err() {
            return;
        }
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if hmon.0.is_null() || !GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return;
        }
        let work = mi.rcWork;
        let scale = window
            .current_monitor()
            .ok()
            .flatten()
            .map(|m| m.scale_factor())
            .unwrap_or_else(|| window.scale_factor().unwrap_or(1.0));
        let cur_rect = (rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top);
        let work_rect = (work.left, work.top, work.right, work.bottom);
        let adj = compute_zoom_adjusted_rect(
            kind,
            cur_rect,
            work_rect,
            scale,
            ui_zoom,
            false,
            force_apply,
            track,
        );
        set_zoom_track_for(window.label(), adj.next_track);
        if adj.changed {
            let _ = SetWindowPos(
                hwnd,
                None,
                adj.rect.0,
                adj.rect.1,
                adj.rect.2,
                adj.rect.3,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

pub fn center_window_inside_work_area(window: &tauri::WebviewWindow) {
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    unsafe {
        if IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool() {
            return;
        }
        let mut rc = RECT::default();
        if GetWindowRect(hwnd, &mut rc).is_err() {
            return;
        }
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if hmon.0.is_null() || !GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return;
        }
        let work = mi.rcWork;
        let work_w = (work.right - work.left).max(1);
        let work_h = (work.bottom - work.top).max(1);
        let cur_w = (rc.right - rc.left).max(1);
        let cur_h = (rc.bottom - rc.top).max(1);
        let w = cur_w.min(work_w);
        let h = cur_h.min(work_h);
        let x = work.left + (work_w - w) / 2;
        let y = work.top + (work_h - h) / 2;
        let mut flags = SWP_NOZORDER | SWP_NOACTIVATE;
        if w == cur_w && h == cur_h {
            flags |= SWP_NOSIZE;
        }
        let _ = SetWindowPos(hwnd, None, x, y, w, h, flags);
    }
}

pub fn is_panel_foreground_and_healthy(panel: &tauri::WebviewWindow) -> bool {
    let Ok(hwnd) = panel.hwnd() else {
        return false;
    };
    unsafe {
        let visible = IsWindowVisible(hwnd).as_bool();
        let iconic = IsIconic(hwnd).as_bool();
        let mut pr = RECT::default();
        if GetWindowRect(hwnd, &mut pr).is_err() {
            return false;
        }
        is_panel_healthy_state(visible, iconic, pr.right - pr.left, pr.bottom - pr.top)
    }
}

pub fn position_panel_near_ball(ball: &tauri::WebviewWindow, panel: &tauri::WebviewWindow) {
    let (Ok(ball_hwnd), Ok(panel_hwnd)) = (ball.hwnd(), panel.hwnd()) else {
        return;
    };
    unsafe {
        let mut br = RECT::default();
        let mut pr = RECT::default();
        if GetWindowRect(ball_hwnd, &mut br).is_err() || GetWindowRect(panel_hwnd, &mut pr).is_err() {
            return;
        }
        let scale = panel.scale_factor().unwrap_or(1.0);
        let min_w = (240.0 * scale).round() as i32;
        let min_h = (140.0 * scale).round() as i32;
        let def_w = (360.0 * scale).round() as i32;
        let def_h = (616.0 * scale).round() as i32;
        let cur_w = pr.right - pr.left;
        let cur_h = pr.bottom - pr.top;
        let needs_heal = cur_w < min_w || cur_h < min_h;
        let raw_pw = if needs_heal { def_w } else { cur_w };
        let raw_ph = if needs_heal { def_h } else { cur_h };
        let center = POINT {
            x: (br.left + br.right) / 2,
            y: (br.top + br.bottom) / 2,
        };
        let work = monitor_work_area_for_point(center);
        let work_w = (work.right - work.left).max(1);
        let work_h = (work.bottom - work.top).max(1);
        let pw = raw_pw.clamp(min_w.min(work_w), work_w);
        let ph = raw_ph.clamp(min_h.min(work_h), work_h);
        let gap = 12;

        // Place panel to the left of the ball if there is room, otherwise to the right
        let x = if br.left - gap - pw >= work.left {
            br.left - gap - pw
        } else if br.right + gap + pw <= work.right {
            br.right + gap
        } else {
            (work.right - pw - 16).max(work.left)
        };
        let margin_y = ((work_h - ph) / 2).clamp(0, 8);
        let y = (br.bottom - ph).clamp(
            work.top + margin_y,
            (work.bottom - ph - margin_y).max(work.top + margin_y),
        );

        let flags = if pw != cur_w || ph != cur_h {
            SWP_NOZORDER
        } else {
            SWP_NOSIZE | SWP_NOZORDER
        };
        let _ = SetWindowPos(panel_hwnd, None, x, y, pw, ph, flags);
    }
}

pub fn present_panel_window(panel: &tauri::WebviewWindow, ball: Option<&tauri::WebviewWindow>) {
    present_panel_window_with_behavior(panel, ball, crate::config::WindowBehavior::Normal, None, 100);
}

pub fn present_panel_window_with_behavior(
    panel: &tauri::WebviewWindow,
    ball: Option<&tauri::WebviewWindow>,
    behavior: crate::config::WindowBehavior,
    saved_bounds: Option<[i32; 4]>,
    ui_zoom: u8,
) {
    let Ok(hwnd) = panel.hwnd() else {
        return;
    };
    let zoom_clamped = ui_zoom.clamp(75, 150);
    let mut restored_saved = false;
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let zoomed = IsZoomed(hwnd).as_bool();
        if zoomed {
            restored_saved = true;
        } else {
            let fallback_scale = panel.scale_factor().unwrap_or(1.0);

            if let Some([sx, sy, sw, sh]) = saved_bounds {
                let target_pt = POINT {
                    x: sx + sw / 2,
                    y: sy + sh / 2,
                };
                let target_scale = monitor_scale_factor_for_point(target_pt, fallback_scale);
                let (min_w, min_h) = min_physical_panel_size(target_scale);
                if sw >= min_w && sh >= min_h {
                    let work = monitor_work_area_for_point(target_pt);
                    let work_w = (work.right - work.left).max(1);
                    let work_h = (work.bottom - work.top).max(1);
                    let track = zoom_track_for("main");
                    let log_w = ((sw as f64) / target_scale).round() as i32;
                    let log_h = ((sh as f64) / target_scale).round() as i32;
                    let matches_pre = (track.pre_zoom_w.is_some() || track.pre_zoom_h.is_some())
                        && track.pre_zoom_w.map(|pw| (log_w - pw).abs() <= 2).unwrap_or(true)
                        && track.pre_zoom_h.map(|ph| (log_h - ph).abs() <= 2).unwrap_or(true);
                    let force_zoom = track.last_ui_zoom != zoom_clamped || matches_pre;

                    let (cx, cy, cw, ch) = if force_zoom {
                        let adj = compute_zoom_adjusted_rect(
                            ZoomWindowKind::Main,
                            (sx, sy, sw, sh),
                            (work.left, work.top, work.right, work.bottom),
                            target_scale,
                            zoom_clamped,
                            false,
                            true,
                            track,
                        );
                        set_zoom_track_for("main", adj.next_track);
                        adj.rect
                    } else {
                        let max_w = work_w.max(min_w.min(work_w));
                        let max_h = work_h.max(min_h.min(work_h));
                        let cw = sw.clamp(min_w.min(work_w), max_w);
                        let ch = sh.clamp(min_h.min(work_h), max_h);
                        let cx = sx.clamp(work.left, (work.right - cw).max(work.left));
                        let cy = sy.clamp(work.top, (work.bottom - ch).max(work.top));
                        (cx, cy, cw, ch)
                    };
                    let _ = SetWindowPos(hwnd, None, cx, cy, cw, ch, SWP_NOZORDER | SWP_NOACTIVATE);
                    restored_saved = true;
                }
            }

            if !restored_saved {
                apply_zoom_window_layout(panel, zoom_clamped, true);
                let mut pr = RECT::default();
                if GetWindowRect(hwnd, &mut pr).is_ok() {
                    let cur_w = pr.right - pr.left;
                    let cur_h = pr.bottom - pr.top;
                    let cur_pt = POINT {
                        x: (pr.left + pr.right) / 2,
                        y: (pr.top + pr.bottom) / 2,
                    };
                    let scale = monitor_scale_factor_for_point(cur_pt, fallback_scale);
                    let (min_w, min_h) = min_physical_panel_size(scale);
                    let work = monitor_work_area_for_point(cur_pt);
                    let work_w = (work.right - work.left).max(1);
                    let work_h = (work.bottom - work.top).max(1);
                    if cur_w < min_w || cur_h < min_h || cur_w > work_w || cur_h > work_h {
                        let (def_w_log, def_h_log) =
                            crate::platform::comfortable_logical_size_for_zoom(360, 616, zoom_clamped);
                        let target_w = ((def_w_log as f64) * scale).round() as i32;
                        let target_h = ((def_h_log as f64) * scale).round() as i32;
                        let cw = target_w.clamp(min_w.min(work_w), work_w);
                        let ch = target_h.clamp(min_h.min(work_h), work_h);
                        let cx = pr.left.clamp(work.left, (work.right - cw).max(work.left));
                        let cy = pr.top.clamp(work.top, (work.bottom - ch).max(work.top));
                        let _ = SetWindowPos(hwnd, None, cx, cy, cw, ch, SWP_NOZORDER | SWP_NOACTIVATE);
                    }
                }
            }
        }
    }
    if !restored_saved {
        if let Some(b) = ball {
            if b.is_visible().unwrap_or(false) {
                position_panel_near_ball(b, panel);
            }
        }
    }
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        match behavior {
            crate::config::WindowBehavior::Topmost => {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
                );
                let _ = SetForegroundWindow(hwnd);
            }
            crate::config::WindowBehavior::Desktop => {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_BOTTOM),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW | SWP_NOACTIVATE,
                );
            }
            crate::config::WindowBehavior::Normal => {
                // Pulse Z-order so a WS_EX_NOACTIVATE floating ball click ALWAYS brings the panel
                // cleanly above Chrome / WeChat / IDEs without leaving it permanently always-on-top.
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
                );
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_NOTOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
                );
                let _ = SetForegroundWindow(hwnd);
            }
        }
    }
}

impl WindowsPlatformDriver {
    pub fn new() -> Self {
        Self
    }
}

impl Default for WindowsPlatformDriver {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) struct KillOnCloseJob(isize);

impl KillOnCloseJob {
    pub(crate) fn create_kill_on_close() -> Result<Self, String> {
        unsafe {
            let h = CreateJobObjectW(None, None).map_err(|e| format!("CreateJobObjectW failed: {}", e))?;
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

static POWER_RESUME_CALLBACKS: OnceLock<Mutex<Vec<Arc<dyn Fn() + Send + Sync>>>> = OnceLock::new();
static DISPLAY_CHANGE_CALLBACKS: OnceLock<Mutex<Vec<Arc<dyn Fn() + Send + Sync>>>> = OnceLock::new();
static POWER_WATCHER_INIT: OnceLock<Result<(), String>> = OnceLock::new();

fn callbacks_registry() -> &'static Mutex<Vec<Arc<dyn Fn() + Send + Sync>>> {
    POWER_RESUME_CALLBACKS.get_or_init(|| Mutex::new(Vec::new()))
}

fn display_callbacks_registry() -> &'static Mutex<Vec<Arc<dyn Fn() + Send + Sync>>> {
    DISPLAY_CHANGE_CALLBACKS.get_or_init(|| Mutex::new(Vec::new()))
}

pub fn set_keep_awake(enabled: bool) {
    unsafe {
        let flags = if enabled {
            ES_CONTINUOUS | ES_SYSTEM_REQUIRED
        } else {
            ES_CONTINUOUS
        };
        let _ = SetThreadExecutionState(flags);
    }
}

pub fn show_fatal_error(title: &str, msg: &str) {
    let title_u16: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let msg_u16: Vec<u16> = msg.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = MessageBoxW(
            None,
            PCWSTR(msg_u16.as_ptr()),
            PCWSTR(title_u16.as_ptr()),
            MB_ICONERROR | MB_OK,
        );
    }
}

fn fill_utf16_buf(dst: &mut [u16], src: &str) {
    dst.fill(0);
    if dst.is_empty() {
        return;
    }
    let max_units = dst.len() - 1;
    for (i, unit) in src.encode_utf16().take(max_units).enumerate() {
        dst[i] = unit;
    }
}

pub fn send_system_notification(title: &str, body: &str) {
    let title = title.to_string();
    let body = body.to_string();
    let _ = std::thread::Builder::new()
        .name("lingo-win-notify".to_string())
        .spawn(move || unsafe {
            let Ok(hmod) = GetModuleHandleW(None) else {
                return;
            };
            let hinst = HINSTANCE(hmod.0);
            let Ok(hwnd) = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("LingoHubNotify"),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinst),
                None,
            ) else {
                return;
            };
            let res_id = PCWSTR(32512usize as *const u16);
            let small_w = GetSystemMetrics(SM_CXSMICON).max(16);
            let small_h = GetSystemMetrics(SM_CYSMICON).max(16);
            let hicon = LoadImageW(
                Some(hinst),
                res_id,
                IMAGE_ICON,
                small_w,
                small_h,
                LR_DEFAULTCOLOR | LR_SHARED,
            )
            .ok()
            .filter(|h| !h.is_invalid())
            .map(|h| windows::Win32::UI::WindowsAndMessaging::HICON(h.0))
            .unwrap_or_default();

            let mut nid = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: 0x4C48_544E,
                uFlags: if hicon.0.is_null() {
                    NIF_INFO
                } else {
                    NIF_INFO | NIF_ICON
                },
                hIcon: hicon,
                dwInfoFlags: NIIF_INFO,
                ..Default::default()
            };
            fill_utf16_buf(&mut nid.szInfoTitle, &title);
            fill_utf16_buf(&mut nid.szInfo, &body);

            if Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
                std::thread::sleep(Duration::from_secs(6));
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            let _ = DestroyWindow(hwnd);
        });
}

pub fn clamp_window_inside_work_area(window: &tauri::WebviewWindow) {
    let Ok(hwnd) = window.hwnd() else { return };
    unsafe {
        if !IsWindowVisible(hwnd).as_bool()
            || IsIconic(hwnd).as_bool()
            || IsZoomed(hwnd).as_bool()
        {
            return;
        }
        let mut rc = RECT::default();
        if GetWindowRect(hwnd, &mut rc).is_err() {
            return;
        }
        let cur_w = (rc.right - rc.left).max(1);
        let cur_h = (rc.bottom - rc.top).max(1);
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if hmon.0.is_null() || !GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return;
        }
        let work = mi.rcWork;
        let work_w = (work.right - work.left).max(1);
        let work_h = (work.bottom - work.top).max(1);
        let nw = cur_w.min(work_w);
        let nh = cur_h.min(work_h);
        let max_x = (work.right - nw).max(work.left);
        let max_y = (work.bottom - nh).max(work.top);
        let nx = rc.left.clamp(work.left, max_x);
        let ny = rc.top.clamp(work.top, max_y);
        if nx != rc.left || ny != rc.top || nw != cur_w || nh != cur_h {
            let mut flags = SWP_NOACTIVATE | SWP_NOZORDER;
            if nw == cur_w && nh == cur_h {
                flags |= SWP_NOSIZE;
            }
            let _ = SetWindowPos(hwnd, None, nx, ny, nw, nh, flags);
        }
    }
}

pub fn register_display_change(on_display: Arc<dyn Fn() + Send + Sync>) -> Result<(), AppError> {
    ensure_power_watcher_started()?;
    let mut guard = display_callbacks_registry()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    guard.push(on_display);
    Ok(())
}

unsafe extern "system" fn power_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_POWERBROADCAST {
        let evt = wparam.0 as u32;
        if evt == PBT_APMRESUMEAUTOMATIC || evt == PBT_APMRESUMESUSPEND {
            let list = {
                let guard = callbacks_registry().lock().unwrap_or_else(|p| p.into_inner());
                guard.clone()
            };
            for cb in list {
                cb();
            }
        }
    } else if msg == WM_DISPLAYCHANGE || msg == WM_DPICHANGED {
        let list = {
            let guard = display_callbacks_registry()
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            guard.clone()
        };
        for cb in list {
            cb();
        }
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn ensure_power_watcher_started() -> Result<(), AppError> {
    let res = POWER_WATCHER_INIT.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<Result<(), String>>(1);
        let spawn_res = std::thread::Builder::new()
            .name("lingoball-power-watcher".to_string())
            .spawn(move || unsafe {
                let class_name = w!("LingoBallPowerWatcherClass");
                let hmod = match GetModuleHandleW(None) {
                    Ok(m) => m,
                    Err(e) => {
                        let _ = tx.send(Err(format!("GetModuleHandleW failed: {}", e)));
                        return;
                    }
                };
                let hinstance = HINSTANCE(hmod.0);
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(power_wnd_proc),
                    hInstance: hinstance,
                    lpszClassName: class_name,
                    ..Default::default()
                };
                let atom = RegisterClassW(&wc);
                if atom == 0 {
                    let _ = tx.send(Err("RegisterClassW failed".into()));
                    return;
                }

                // Hidden top-level WS_OVERLAPPED window (NOT HWND_MESSAGE) so WM_POWERBROADCAST is delivered.
                let hwnd = match CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    class_name,
                    w!("LingoBallPowerWatcher"),
                    WS_OVERLAPPED,
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    Some(hinstance),
                    None,
                ) {
                    Ok(h) => h,
                    Err(e) => {
                        let _ = tx.send(Err(format!("CreateWindowExW failed: {}", e)));
                        return;
                    }
                };
                let _ = hwnd;
                let _ = tx.send(Ok(()));

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            });

        if let Err(e) = spawn_res {
            return Err(format!("spawn power watcher thread failed: {}", e));
        }
        rx.recv()
            .unwrap_or_else(|e| Err(format!("power watcher channel closed: {}", e)))
    });

    res.clone().map_err(AppError::Platform)
}

impl PlatformDriver for WindowsPlatformDriver {
    fn spawn_managed_command(&self, cmd: &mut Command) -> Result<ManagedChild, AppError> {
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

    fn is_fullscreen_active(&self, self_hwnd: Option<isize>) -> bool {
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

    fn set_capture_stealth(
        &self,
        window: &tauri::WebviewWindow,
        enabled: bool,
    ) -> Result<(), AppError> {
        let hwnd = window
            .hwnd()
            .map_err(|e| AppError::Platform(format!("window.hwnd failed: {}", e)))?;
        let affinity = if enabled {
            WDA_EXCLUDEFROMCAPTURE
        } else {
            WDA_NONE
        };
        unsafe { SetWindowDisplayAffinity(hwnd, affinity) }
            .map_err(|e| AppError::Platform(format!("SetWindowDisplayAffinity failed: {}", e)))
    }

    fn set_no_activate(
        &self,
        window: &tauri::WebviewWindow,
        enabled: bool,
    ) -> Result<(), AppError> {
        let hwnd = window
            .hwnd()
            .map_err(|e| AppError::Platform(format!("window.hwnd failed: {}", e)))?;
        unsafe {
            let current = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let flag = WS_EX_NOACTIVATE.0 as isize;
            let next = if enabled {
                current | flag
            } else {
                current & !flag
            };
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
        }
        Ok(())
    }

    fn apply_window_vibrancy(&self, window: &tauri::WebviewWindow) -> Result<(), AppError> {
        let hwnd = window
            .hwnd()
            .map_err(|e| AppError::Platform(format!("window.hwnd failed: {}", e)))?;
        unsafe {
            let corner = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&corner as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
                size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
            );

            let margins = MARGINS {
                cxLeftWidth: -1,
                cxRightWidth: -1,
                cyTopHeight: -1,
                cyBottomHeight: -1,
            };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);

            let dark_mode: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&dark_mode as *const i32).cast(),
                size_of::<i32>() as u32,
            );

            if select_backdrop_strategy(windows_build_number()) == BackdropStrategy::DwmSystemBackdrop {
                let transient = DWMSBT_TRANSIENTWINDOW;
                let res = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_SYSTEMBACKDROP_TYPE,
                    (&transient as *const DWM_SYSTEMBACKDROP_TYPE).cast(),
                    size_of::<DWM_SYSTEMBACKDROP_TYPE>() as u32,
                );
                if res.is_err() {
                    let main = DWMSBT_MAINWINDOW;
                    let _ = DwmSetWindowAttribute(
                        hwnd,
                        DWMWA_SYSTEMBACKDROP_TYPE,
                        (&main as *const DWM_SYSTEMBACKDROP_TYPE).cast(),
                        size_of::<DWM_SYSTEMBACKDROP_TYPE>() as u32,
                    );
                }
            }
        }
        Ok(())
    }

    fn register_power_resume(&self, on_resume: Arc<dyn Fn() + Send + Sync>) -> Result<(), AppError> {
        ensure_power_watcher_started()?;
        let mut guard = callbacks_registry().lock().unwrap_or_else(|p| p.into_inner());
        guard.push(on_resume);
        Ok(())
    }
}

#[cfg(test)]
mod size_tests {
    use super::*;

    #[test]
    fn ball_expand_geometry_scales_cleanly_across_three_size_tiers() {
        let work = (0, 0, 1920, 1040);
        let sm_c = compute_ball_expand_geometry_for_tier((1800, 900, 1850, 950), work, 1.0, false, false, 0, 0);
        let sm_e = compute_ball_expand_geometry_for_tier((1800, 900, 1850, 950), work, 1.0, true, false, 0, 0);
        assert_eq!((sm_c.width, sm_c.height), (50, 50));
        assert_eq!((sm_e.width, sm_e.height), (268, 50));

        let md_c = compute_ball_expand_geometry_for_tier((1800, 900, 1858, 958), work, 1.0, false, false, 0, 1);
        let md_e = compute_ball_expand_geometry_for_tier((1800, 900, 1858, 958), work, 1.0, true, false, 0, 1);
        assert_eq!((md_c.width, md_c.height), (58, 58));
        assert_eq!((md_e.width, md_e.height), (292, 58));

        let lg_c = compute_ball_expand_geometry_for_tier((1800, 900, 1872, 972), work, 1.0, false, false, 0, 2);
        let lg_e = compute_ball_expand_geometry_for_tier((1800, 900, 1872, 972), work, 1.0, true, false, 0, 2);
        assert_eq!((lg_c.width, lg_c.height), (72, 72));
        assert_eq!((lg_e.width, lg_e.height), (320, 72));
    }

    #[test]
    fn webview2_version_parser_handles_valid_empty_and_err() {
        assert_eq!(parse_webview2_major_version("131.0.2903.112"), Some(131));
        assert_eq!(parse_webview2_major_version("  120.0.1.2 "), Some(120));
        assert_eq!(parse_webview2_major_version(""), None);
        assert_eq!(parse_webview2_major_version("0.0.0.0"), None);
        assert_eq!(parse_webview2_major_version("invalid"), None);
        assert_eq!(parse_webview2_major_version("131.invalid"), None);
        assert_eq!(parse_webview2_major_version("131."), None);
        assert_eq!(parse_webview2_major_version("131..0.1"), None);

        assert!(is_webview2_version_usable(Ok("131.0.2903.112".to_string())));
        assert!(!is_webview2_version_usable(Ok(String::new())));
        assert!(!is_webview2_version_usable(Ok("0.0.0.0".to_string())));
        assert!(!is_webview2_version_usable(Ok("131.invalid".to_string())));
        assert!(!is_webview2_version_usable(Err("not found".to_string())));
    }

    #[test]
    fn authenticode_rejects_unsigned_dummy_pe_and_matches_vendor_strictly() {
        assert!(signer_matches_vendor("Cloudflare, Inc.", "Cloudflare"));
        assert!(signer_matches_vendor("Google LLC", "Google"));
        assert!(signer_matches_vendor("Cloudflare", "Cloudflare"));
        assert!(signer_matches_vendor("Google", "Google"));
        assert!(!signer_matches_vendor("NotCloudflareFake", "Cloudflare"));
        assert!(!signer_matches_vendor("evil-cloudflare", "Cloudflare"));
        assert!(!signer_matches_vendor("Fake-Cloudflare LLC", "Cloudflare"));
        assert!(!signer_matches_vendor("Cloudflare Imposter Ltd", "Cloudflare"));
        assert!(!signer_matches_vendor("Google-Evil Tools", "Google"));
        assert!(!signer_matches_vendor("", "Cloudflare"));
        assert!(!signer_matches_vendor("Cloudflare, Inc.", ""));

        let dir = tempfile::tempdir().unwrap();
        let fake_exe = dir.path().join("unsigned_dummy.exe");
        std::fs::write(&fake_exe, b"MZ\x90\x00unsigned_dummy_payload").unwrap();
        let res = verify_pe_authenticode(&fake_exe, "Cloudflare");
        assert!(res.is_err(), "unsigned dummy PE must be rejected: {:?}", res);
    }

    #[test]
    fn single_path_dwm_strategy_and_win10_alpha_clamping() {
        assert_eq!(select_backdrop_strategy(22631), BackdropStrategy::DwmSystemBackdrop);
        assert_eq!(select_backdrop_strategy(22000), BackdropStrategy::DwmSystemBackdrop);
        assert_eq!(select_backdrop_strategy(19045), BackdropStrategy::SwcaAcrylic);

        for op in [0u8, 10, 50, 95, 100, 255] {
            let a = compute_win10_acrylic_alpha(op);
            assert!((0x18..=0x40).contains(&a), "alpha out of 0x18..=0x40 for opacity {}: {:#x}", op, a);
        }
        assert_eq!(compute_win10_acrylic_alpha(0), 0x18);
        assert_eq!(compute_win10_acrylic_alpha(100), 0x40);
    }

    #[test]
    fn panel_health_check_allows_visible_non_iconic_when_tray_stole_focus() {
        assert!(is_panel_healthy_state(true, false, 360, 616));
        assert!(!is_panel_healthy_state(false, false, 360, 616));
        assert!(!is_panel_healthy_state(true, true, 360, 616));
        assert!(!is_panel_healthy_state(true, false, 150, 616));
        assert!(!is_panel_healthy_state(true, false, 360, 100));
    }

    #[test]
    fn edge_dock_follows_current_monitor_work_area_on_secondary_display() {
        // Secondary monitor to the left: [-1920, 0, 0, 1040]
        let secondary = RECT { left: -1920, top: 0, right: 0, bottom: 1040 };
        let (lx, ly) = compute_edge_dock_xy(secondary, 32, 224, "left");
        assert_eq!(lx, -1920);
        assert_eq!(ly, (1040 - 224) / 2);

        let (rx, ry) = compute_edge_dock_xy(secondary, 32, 224, "right");
        assert_eq!(rx, -32);
        assert_eq!(ry, (1040 - 224) / 2);
    }

    #[test]
    fn popup_coords_use_ball_monitor_scale_factor() {
        let work = RECT { left: 1920, top: 0, right: 3840, bottom: 1040 };
        let ball_rect = RECT { left: 3600, top: 200, right: 3687, bottom: 287 }; // 58 * 1.5 = 87
        let (x, y, pw, ph) = compute_popup_rect_near_ball(
            Some(ball_rect),
            POINT { x: 3643, y: 243 },
            work,
            1.5,
            256.0,
            320.0,
            1,
        );
        assert_eq!(pw, 384); // 256 * 1.5
        assert_eq!(ph, 480); // 320 * 1.5
        assert_eq!(x, 3600 - 384 - 12); // gap = 8 * 1.5 = 12
        assert_eq!(y, 200);
    }

    #[test]
    fn target_monitor_dpi_scale_and_physical_min_bounds() {
        assert_eq!(dpi_to_scale_factor(96, 1.0), 1.0);
        assert_eq!(dpi_to_scale_factor(144, 1.0), 1.5);
        assert_eq!(dpi_to_scale_factor(192, 1.0), 2.0);
        assert_eq!(dpi_to_scale_factor(0, 1.25), 1.25);

        let (min_w_150, min_h_150) = min_physical_panel_size(1.5);
        assert_eq!((min_w_150, min_h_150), (360, 210));
        // 300x200 physical px on 150% DPI screen is below 240x140 logical minimum
        assert!(300 < min_w_150 || 200 < min_h_150);

        // Restoring 540x924 physical bounds (360x616 logical) onto a 150% DPI secondary monitor
        // must use target_scale=1.5 rather than primary monitor scale=1.0
        let target_scale = dpi_to_scale_factor(144, 1.0);
        let adj = compute_zoom_adjusted_rect(
            ZoomWindowKind::Main,
            (1920, 40, 540, 924),
            (1920, 0, 3840, 1040),
            target_scale,
            100,
            false,
            true,
            Default::default(),
        );
        assert_eq!(adj.rect, (1920, 40, 540, 924));
        assert_eq!(adj.next_track.last_ui_zoom, 100);
    }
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

pub use crate::platform::signer_matches_vendor;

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
