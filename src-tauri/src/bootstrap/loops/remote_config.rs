use super::{is_stopped, sleep_or_stop, wait_for_stop};
use crate::events::EVENT_REMOTE_CONFIG_UPDATED;
use crate::state::AppRuntimeState;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use tokio::sync::watch;

/// Spawns the background remote config fetch loop (1.5s startup delay, then every 24h).
pub(super) fn spawn(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    stop_rx: watch::Receiver<bool>,
) {
    tauri::async_runtime::spawn(async move {
        let st_done = Arc::clone(&state);
        run_remote_config_loop(
            Duration::from_millis(1500),
            crate::remote_config::REMOTE_CONFIG_REFRESH_INTERVAL,
            stop_rx,
            move || st_done.windows.is_shutdown_done(),
            move || {
                let st_rc = Arc::clone(&state);
                let app_rc = app.clone();
                async move {
                    let mode = st_rc
                        .config
                        .read()
                        .unwrap_or_else(|p| p.into_inner())
                        .proxy_mode
                        .clone();
                    let updated = st_rc
                        .remote_config
                        .refresh(&mode, Some(&st_rc.log_vault))
                        .await;
                    if updated {
                        let snap = st_rc.remote_config.snapshot();
                        let _ = app_rc.emit(EVENT_REMOTE_CONFIG_UPDATED, &snap);
                    }
                }
            },
        )
        .await;
    });
}

pub(super) async fn run_remote_config_loop<IsDone, FetchFn, FetchFut>(
    startup_delay: Duration,
    refresh_interval: Duration,
    mut stop_rx: watch::Receiver<bool>,
    is_shutdown_done: IsDone,
    mut on_tick: FetchFn,
) where
    IsDone: Fn() -> bool,
    FetchFn: FnMut() -> FetchFut,
    FetchFut: Future<Output = ()>,
{
    if sleep_or_stop(startup_delay, &mut stop_rx).await {
        return;
    }
    loop {
        if is_stopped(&stop_rx) || is_shutdown_done() {
            break;
        }
        tokio::select! {
            biased;
            _ = wait_for_stop(&mut stop_rx) => return,
            _ = on_tick() => {}
        }
        let mut waited = Duration::ZERO;
        while waited < refresh_interval {
            if is_stopped(&stop_rx) || is_shutdown_done() {
                return;
            }
            let remaining = refresh_interval.saturating_sub(waited);
            let step = remaining.min(Duration::from_secs(30));
            if sleep_or_stop(step, &mut stop_rx).await {
                return;
            }
            waited += step;
        }
    }
}
