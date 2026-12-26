//! Cross-process graceful exit handshake via Windows Named Kernel Event
//! (`Local\AxonGracefulExit`), eliminating abrupt `taskkill /F` / `Stop-Process -Force`
//! during portable hot-swaps, upgrades, and uninstalls.

pub const GRACEFUL_EXIT_EVENT_NAME: &str = "Local\\AxonGracefulExit";
pub const LEGACY_GRACEFUL_EXIT_EVENT_NAME: &str = "Local\\LingoHubGracefulExit";

#[cfg(windows)]
fn to_wide_null(s: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Signals an already-running instance listening on `event_name` to flush state and exit cleanly.
/// Returns `true` if the named event existed and was signaled.
pub fn signal_named_exit_event(event_name: &str) -> bool {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::{OpenEventW, SetEvent, EVENT_MODIFY_STATE};

        let wide = to_wide_null(event_name);
        let Ok(handle) = (unsafe { OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(wide.as_ptr())) })
        else {
            return false;
        };
        let ok = unsafe { SetEvent(handle).is_ok() };
        unsafe {
            let _ = CloseHandle(handle);
        }
        ok
    }

    #[cfg(not(windows))]
    {
        let _ = event_name;
        false
    }
}

/// Signals both `Local\AxonGracefulExit` and legacy `Local\LingoHubGracefulExit` so hot-swaps
/// across versions terminate running instances cleanly.
pub fn signal_default_exit_events() -> bool {
    let a = signal_named_exit_event(GRACEFUL_EXIT_EVENT_NAME);
    let b = signal_named_exit_event(LEGACY_GRACEFUL_EXIT_EVENT_NAME);
    a || b
}

/// Spawns a background listener thread waiting on `Local\AxonGracefulExit`.
/// When signaled by an installer or hot-swap script, flushes config and triggers
/// Axon's standard `request_graceful_exit` teardown path.
pub fn spawn_graceful_exit_listener(app: tauri::AppHandle) {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
        use windows::Win32::System::Threading::{
            CreateEventW, ResetEvent, WaitForSingleObject, INFINITE,
        };

        std::thread::Builder::new()
            .name("axon-graceful-exit".into())
            .spawn(move || {
                let wide = to_wide_null(GRACEFUL_EXIT_EVENT_NAME);
                let Ok(handle) =
                    (unsafe { CreateEventW(None, true, false, PCWSTR(wide.as_ptr())) })
                else {
                    return;
                };
                // Clear any stale signal left over before this process started.
                let _ = unsafe { ResetEvent(handle) };
                let wait_rc = unsafe { WaitForSingleObject(handle, INFINITE) };
                unsafe {
                    let _ = CloseHandle(handle);
                }
                if wait_rc == WAIT_OBJECT_0 {
                    crate::request_graceful_exit(&app);
                }
            })
            .ok();
    }

    #[cfg(not(windows))]
    {
        let _ = app;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn named_graceful_exit_event_signals_and_wakes_waiter_cleanly() {
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        };
        use std::time::Duration;
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
        use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

        let event_name = format!(
            "Local\\AxonGracefulExitTest_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        );
        let wide = to_wide_null(&event_name);
        let handle =
            unsafe { CreateEventW(None, true, false, PCWSTR(wide.as_ptr())) }.expect("create event");
        let raw_h = handle.0 as usize;

        let woken = Arc::new(AtomicBool::new(false));
        let woken_bg = Arc::clone(&woken);
        let t = std::thread::spawn(move || {
            let h = windows::Win32::Foundation::HANDLE(raw_h as *mut core::ffi::c_void);
            let rc = unsafe { WaitForSingleObject(h, 3000) };
            if rc == WAIT_OBJECT_0 {
                woken_bg.store(true, Ordering::SeqCst);
            }
        });

        std::thread::sleep(Duration::from_millis(30));
        assert!(signal_named_exit_event(&event_name));
        t.join().expect("waiter join");
        unsafe {
            let _ = CloseHandle(handle);
        }
        assert!(woken.load(Ordering::SeqCst));
    }
}
