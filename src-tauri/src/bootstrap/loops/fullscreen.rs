use super::{is_stopped, sleep_or_stop, wait_for_stop};
use crate::state::AppRuntimeState;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tokio::sync::{watch, Notify};

#[cfg(windows)]
const FULLSCREEN_EVENT_FALLBACK_SECS: u64 = 10;
const FULLSCREEN_POLL_FALLBACK_SECS: u64 = 2;

/// Spawns the fullscreen auto-hide loop for floating ball & edge dock.
/// On Windows, foreground switches wake immediately via `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)`
/// with a 10s safety-net fallback (0.1 wakeups/sec idle) instead of a fixed 2s polling timer.
pub(super) fn spawn(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    stop_rx: watch::Receiver<bool>,
) {
    tauri::async_runtime::spawn(async move {
        let mut hidden_for_fs = false;
        let st_done = Arc::clone(&state);

        #[cfg(windows)]
        let (event_notify, fallback_interval, mut _win_watcher) = {
            let notify = Arc::new(Notify::new());
            match crate::platform::win::WinEventWatcher::start_foreground_watcher(Arc::clone(
                &notify,
            )) {
                Ok(watcher) => (
                    Some(notify),
                    Duration::from_secs(FULLSCREEN_EVENT_FALLBACK_SECS),
                    Some(watcher),
                ),
                Err(_) => (
                    None,
                    Duration::from_secs(FULLSCREEN_POLL_FALLBACK_SECS),
                    None,
                ),
            }
        };

        #[cfg(not(windows))]
        let (event_notify, fallback_interval): (Option<Arc<Notify>>, Duration) =
            (None, Duration::from_secs(FULLSCREEN_POLL_FALLBACK_SECS));

        run_fullscreen_event_loop(
            fallback_interval,
            event_notify,
            stop_rx,
            move || st_done.windows.is_shutdown_done(),
            move || {
                let (hide_fs, ball_enabled) = {
                    let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
                    (cfg.stealth.hide_fullscreen, cfg.show_ball)
                };
                if !ball_enabled {
                    return;
                }
                if !hide_fs {
                    if hidden_for_fs {
                        show_floating_widgets(&app);
                        hidden_for_fs = false;
                    }
                    return;
                }
                #[cfg(windows)]
                let ball_hwnd = app
                    .get_webview_window("ball")
                    .and_then(|w| w.hwnd().ok())
                    .map(|h| h.0 as isize);
                #[cfg(not(windows))]
                let ball_hwnd: Option<isize> = None;

                let fs_active = state.driver.is_fullscreen_active(ball_hwnd);
                if fs_active && !hidden_for_fs {
                    hide_floating_widgets(&app);
                    hidden_for_fs = true;
                } else if !fs_active && hidden_for_fs {
                    show_floating_widgets(&app);
                    hidden_for_fs = false;
                }
            },
        )
        .await;

        #[cfg(windows)]
        if let Some(mut watcher) = _win_watcher.take() {
            watcher.stop();
        }
    });
}

fn show_floating_widgets(app: &AppHandle) {
    if let Some(ball) = app.get_webview_window("ball") {
        let _ = ball.show();
    }
    if let Some(edge) = app.get_webview_window("edge-dock") {
        let _ = edge.show();
    }
}

fn hide_floating_widgets(app: &AppHandle) {
    if let Some(ball) = app.get_webview_window("ball") {
        let _ = ball.hide();
    }
    if let Some(edge) = app.get_webview_window("edge-dock") {
        let _ = edge.hide();
    }
}

#[cfg(test)]
pub(super) async fn run_fullscreen_loop<IsDone, TickFn>(
    interval: Duration,
    stop_rx: watch::Receiver<bool>,
    is_shutdown_done: IsDone,
    on_tick: TickFn,
) where
    IsDone: Fn() -> bool,
    TickFn: FnMut(),
{
    run_fullscreen_event_loop(interval, None, stop_rx, is_shutdown_done, on_tick).await;
}

pub(super) async fn run_fullscreen_event_loop<IsDone, TickFn>(
    fallback_interval: Duration,
    event_notify: Option<Arc<Notify>>,
    mut stop_rx: watch::Receiver<bool>,
    is_shutdown_done: IsDone,
    mut on_tick: TickFn,
) where
    IsDone: Fn() -> bool,
    TickFn: FnMut(),
{
    loop {
        if is_stopped(&stop_rx) || is_shutdown_done() {
            break;
        }
        let stopped = match event_notify {
            Some(ref notify) => {
                tokio::select! {
                    biased;
                    _ = wait_for_stop(&mut stop_rx) => true,
                    _ = notify.notified() => is_stopped(&stop_rx),
                    _ = tokio::time::sleep(fallback_interval) => is_stopped(&stop_rx),
                }
            }
            None => sleep_or_stop(fallback_interval, &mut stop_rx).await,
        };
        if stopped || is_shutdown_done() {
            break;
        }
        on_tick();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    #[tokio::test]
    async fn fullscreen_event_loop_wakes_immediately_on_notify_and_stops_cleanly() {
        let (stop_tx, stop_rx) = watch::channel(false);
        let notify = Arc::new(Notify::new());
        let ticks = Arc::new(AtomicUsize::new(0));
        let ticks_c = Arc::clone(&ticks);

        let handle = tokio::spawn({
            let n = Arc::clone(&notify);
            async move {
                run_fullscreen_event_loop(
                    Duration::from_secs(60),
                    Some(n),
                    stop_rx,
                    || false,
                    move || {
                        ticks_c.fetch_add(1, Ordering::SeqCst);
                    },
                )
                .await;
            }
        });

        tokio::time::sleep(Duration::from_millis(15)).await;
        assert_eq!(ticks.load(Ordering::SeqCst), 0);

        // Foreground WinEvent triggers an immediate tick well before the 60s fallback
        let wake_start = Instant::now();
        notify.notify_one();
        tokio::time::sleep(Duration::from_millis(25)).await;
        assert_eq!(ticks.load(Ordering::SeqCst), 1);
        assert!(wake_start.elapsed() < Duration::from_millis(200));

        // Shutdown exits under 1s
        let stop_start = Instant::now();
        let _ = stop_tx.send(true);
        tokio::time::timeout(Duration::from_secs(1), handle)
            .await
            .expect("fullscreen event loop did not exit within 1s")
            .expect("fullscreen event loop panicked");
        assert!(stop_start.elapsed() < Duration::from_secs(1));
    }
}
