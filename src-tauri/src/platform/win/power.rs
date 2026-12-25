use crate::AppError;
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use windows::core::w;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{
    SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW,
    TranslateMessage, MSG, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, WINDOW_EX_STYLE,
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_POWERBROADCAST, WNDCLASSW, WS_OVERLAPPED,
};

static POWER_RESUME_CALLBACKS: OnceLock<Mutex<Vec<Arc<dyn Fn() + Send + Sync>>>> = OnceLock::new();
static DISPLAY_CHANGE_CALLBACKS: OnceLock<Mutex<Vec<Arc<dyn Fn() + Send + Sync>>>> =
    OnceLock::new();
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

pub fn register_display_change(on_display: Arc<dyn Fn() + Send + Sync>) -> Result<(), AppError> {
    ensure_power_watcher_started()?;
    let mut guard = display_callbacks_registry()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    guard.push(on_display);
    Ok(())
}

pub(super) fn register_power_resume_impl(
    on_resume: Arc<dyn Fn() + Send + Sync>,
) -> Result<(), AppError> {
    ensure_power_watcher_started()?;
    let mut guard = callbacks_registry()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    guard.push(on_resume);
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
                let guard = callbacks_registry()
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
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
