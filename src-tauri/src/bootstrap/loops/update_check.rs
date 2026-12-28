use super::{is_stopped, sleep_or_stop, wait_for_stop};
use crate::config::model::UpdatePolicy;
use crate::events::EVENT_UPDATE_STATUS;
use crate::state::AppRuntimeState;
use crate::updater::UpdateStateKind;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use tokio::sync::watch;

pub const UPDATE_CHECK_STARTUP_DELAY: Duration = Duration::from_secs(25);
pub const UPDATE_CHECK_INTERVAL: Duration = Duration::from_secs(6 * 3600);

/// 后台周期静默检查更新（启动 25s 后首检，之后每 6 小时检查一次）。
/// 严守 `update_policy != Off` 且停机信号下 `< 1s` 立即退出。
pub(super) fn spawn(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    stop_rx: watch::Receiver<bool>,
) {
    tauri::async_runtime::spawn(async move {
        let st_done = Arc::clone(&state);
        run_update_check_loop(
            UPDATE_CHECK_STARTUP_DELAY,
            UPDATE_CHECK_INTERVAL,
            stop_rx,
            move || st_done.windows.is_shutdown_done(),
            move || {
                let st_u = Arc::clone(&state);
                let app_u = app.clone();
                async move {
                    let (proxy_mode, policy) = {
                        let cfg = st_u.config.read().unwrap_or_else(|p| p.into_inner());
                        (cfg.proxy_mode.clone(), cfg.update_policy)
                    };
                    if policy == UpdatePolicy::Off {
                        return;
                    }
                    let app_emit = app_u.clone();
                    if let Ok(status) = st_u
                        .updater
                        .check_for_update(false, &proxy_mode, Some(&st_u.log_vault), move |st| {
                            let _ = app_emit.emit(EVENT_UPDATE_STATUS, st);
                        })
                        .await
                    {
                        if status.state == UpdateStateKind::Available {
                            if let Some(ref latest) = status.latest_version {
                                let ts = st_u.tunnel_manager.state();
                                super::super::menu::refresh_tray_update_hint(
                                    &app_u,
                                    &ts,
                                    Some(latest.as_str()),
                                );
                            }
                        }
                    }
                }
            },
        )
        .await;
    });
}

pub(super) async fn run_update_check_loop<IsDone, CheckFn, CheckFut>(
    startup_delay: Duration,
    check_interval: Duration,
    mut stop_rx: watch::Receiver<bool>,
    is_shutdown_done: IsDone,
    mut on_tick: CheckFn,
) where
    IsDone: Fn() -> bool,
    CheckFn: FnMut() -> CheckFut,
    CheckFut: Future<Output = ()>,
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
        while waited < check_interval {
            if is_stopped(&stop_rx) || is_shutdown_done() {
                return;
            }
            let remaining = check_interval.saturating_sub(waited);
            let step = remaining.min(Duration::from_secs(30));
            if sleep_or_stop(step, &mut stop_rx).await {
                return;
            }
            waited += step;
        }
    }
}
