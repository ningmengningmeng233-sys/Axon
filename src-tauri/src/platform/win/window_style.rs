use super::sysinfo::windows_build_number;
use crate::AppError;
use std::ffi::c_void;
use std::mem::size_of;
#[cfg(not(debug_assertions))]
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Settings3;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2_19, ICoreWebView2_3, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
};
use webview2_com::TrySuspendCompletedHandler;
use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HINSTANCE, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmEnableBlurBehindWindow, DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMSBT_MAINWINDOW, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW, DWMWCP_ROUND, DWM_BB_ENABLE,
    DWM_BLURBEHIND, DWM_SYSTEMBACKDROP_TYPE, DWM_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, SetProcessWorkingSetSize, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SET_QUOTA,
};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, GetWindowLongPtrW, IsWindowVisible, LoadImageW, SendMessageW,
    SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow, GWL_EXSTYLE,
    HWND_BOTTOM, HWND_NOTOPMOST, HWND_TOPMOST, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_DEFAULTCOLOR,
    LR_SHARED, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WM_SETICON,
    WS_EX_NOACTIVATE, WS_EX_TRANSPARENT,
};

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
/// NOTE (PITFALLS #1): Never invoke this on `ball` or `edge-dock` widgets.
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
        let (r, g, b): (u32, u32, u32) = if dark {
            (22, 24, 30)
        } else {
            (242, 244, 248)
        };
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

pub(super) fn set_capture_stealth_impl(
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

pub(super) fn set_no_activate_impl(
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

pub(super) fn apply_window_vibrancy_impl(window: &tauri::WebviewWindow) -> Result<(), AppError> {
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
