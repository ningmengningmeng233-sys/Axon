use super::sleep_or_stop;
use crate::state::AppRuntimeState;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tokio::sync::watch;

/// Spawns the 2s fullscreen auto-hide polling loop for floating ball & edge dock.
pub(super) fn spawn(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    stop_rx: watch::Receiver<bool>,
) {
    tauri::async_runtime::spawn(async move {
        let mut hidden_for_fs = false;
        let st_done = Arc::clone(&state);
        run_fullscreen_loop(
            Duration::from_secs(2),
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

pub(super) async fn run_fullscreen_loop<IsDone, TickFn>(
    interval: Duration,
    mut stop_rx: watch::Receiver<bool>,
    is_shutdown_done: IsDone,
    mut on_tick: TickFn,
) where
    IsDone: Fn() -> bool,
    TickFn: FnMut(),
{
    loop {
        if sleep_or_stop(interval, &mut stop_rx).await || is_shutdown_done() {
            break;
        }
        on_tick();
    }
}
