use super::{is_stopped, sleep_or_stop, wait_for_stop};
use crate::events::{monitor_snapshot_fingerprint, EVENT_MONITOR_UPDATED};
use crate::state::AppRuntimeState;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::watch;

pub(super) struct MonitorWaitPlan<D: Copy> {
    pub target_wait: Duration,
    pub last_seen_day: D,
}

/// Spawns the foreground-aware AI usage & limits refresh loop with deduped emits.
pub(super) fn spawn(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    stop_rx: watch::Receiver<bool>,
) {
    tauri::async_runtime::spawn(async move {
        let cycle_state = Arc::new(Mutex::new((0u64, Option::<u64>::None)));
        let st_done = Arc::clone(&state);
        let app_wake = app.clone();
        run_monitor_loop(
            Duration::from_millis(300),
            Duration::from_secs(15),
            stop_rx,
            move || st_done.windows.is_shutdown_done(),
            move || {
                let st_mon = Arc::clone(&state);
                let app_mon = app.clone();
                let cycle_state = Arc::clone(&cycle_state);
                async move {
                    let cfg_snap = st_mon
                        .config
                        .read()
                        .unwrap_or_else(|p| p.into_inner())
                        .clone();
                    let lb_stats = st_mon.token_stats.snapshot();
                    let any_ui_visible =
                        ["ball", "main", "dashboard", "edge-dock"].iter().any(|lbl| {
                            app_mon
                                .get_webview_window(lbl)
                                .and_then(|w| w.is_visible().ok())
                                .unwrap_or(false)
                        });
                    let last_seen_day = crate::token_stats::current_local_stamp().epoch_days;
                    let now_ms = crate::monitor::limits::now_unix_ms();
                    let limits_due = {
                        let mut guard = cycle_state.lock().unwrap_or_else(|p| p.into_inner());
                        let due = guard.0 == 0 || now_ms.saturating_sub(guard.0) >= 300_000;
                        if due {
                            guard.0 = now_ms;
                        }
                        due
                    };

                    // Decouple fast quota/balance probing from cold-start tokscale scanning so
                    // monitor_cache.json & daily_spend.json are persisted within ~1.5-2s of launch.
                    st_mon
                        .monitor
                        .sync_lingoball_today_tokens(lb_stats.today.total_tokens);
                    let (_snap_usage, snap_limits_opt) = tokio::join!(
                        st_mon.monitor.refresh_usage(false, &cfg_snap, &lb_stats),
                        async {
                            if !limits_due {
                                return None;
                            }
                            let stored = st_mon
                                .limit_credentials
                                .lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .clone();
                            let prev = st_mon.monitor.get_snapshot().limits;
                            let pushed_plans = st_mon.monitor.list_pushed_plan_limits();
                            let ticket = st_mon.monitor.begin_limits_refresh(None);
                            let lims = crate::monitor::limits::refresh_all_limits_with_plans(
                                &stored,
                                &prev,
                                None,
                                &cfg_snap.monitor.enabled_limit_providers,
                                &cfg_snap.proxy_mode,
                                cfg_snap.monitor.allow_third_party_cred_scan,
                                &cfg_snap.monitor.custom_api_plans,
                                &pushed_plans,
                            )
                            .await;
                            let latest_custom_plans = st_mon
                                .config
                                .read()
                                .unwrap_or_else(|p| p.into_inner())
                                .monitor
                                .custom_api_plans
                                .clone();
                            let snap2 = st_mon.monitor.commit_limits_refresh(
                                &ticket,
                                lims,
                                &latest_custom_plans,
                            );
                            if any_ui_visible {
                                let _ = app_mon.emit(EVENT_MONITOR_UPDATED, &snap2);
                            }
                            Some(snap2)
                        }
                    );

                    {
                        let mut guard = cycle_state.lock().unwrap_or_else(|p| p.into_inner());
                        if any_ui_visible {
                            if let Some(ref snap_limits) = snap_limits_opt {
                                guard.1 = Some(monitor_snapshot_fingerprint(snap_limits));
                            }
                        }
                        let latest_snap = st_mon.monitor.get_snapshot();
                        let fp = monitor_snapshot_fingerprint(&latest_snap);
                        if any_ui_visible && guard.1 != Some(fp) {
                            guard.1 = Some(fp);
                            let _ = app_mon.emit(EVENT_MONITOR_UPDATED, &latest_snap);
                        }
                    }

                    let ui_foreground = is_main_or_dashboard_foreground(&app_mon);
                    let ui_visible = ["main", "dashboard"].iter().any(|lbl| {
                        app_mon
                            .get_webview_window(lbl)
                            .and_then(|w| w.is_visible().ok())
                            .unwrap_or(false)
                    });
                    let base_interval =
                        cfg_snap.monitor.refresh_interval_sec.clamp(30, 3600) as u64;
                    let target_secs = if ui_foreground {
                        base_interval.max(180)
                    } else if ui_visible {
                        base_interval.max(600)
                    } else {
                        // Hidden / ball-only: stretch background check to 30 min (metadata sentinel skips
                        // tokscale completely when nothing changed; manual Refresh always works instantly).
                        base_interval.max(1800)
                    };

                    MonitorWaitPlan {
                        target_wait: Duration::from_secs(target_secs),
                        last_seen_day,
                    }
                }
            },
            move |waited, last_seen_day| {
                if crate::token_stats::current_local_stamp().epoch_days != last_seen_day {
                    return true;
                }
                // If user focuses main/dashboard after >= 3 min since last scan, wake promptly
                waited >= Duration::from_secs(180) && is_main_or_dashboard_foreground(&app_wake)
            },
        )
        .await;
    });
}

fn is_main_or_dashboard_foreground(app: &AppHandle) -> bool {
    ["main", "dashboard"].iter().any(|lbl| {
        app.get_webview_window(lbl)
            .map(|w| crate::platform::is_window_foreground(&w))
            .unwrap_or(false)
    })
}

pub(super) async fn run_monitor_loop<D, IsDone, TickFn, TickFut, WakeFn>(
    startup_delay: Duration,
    check_step: Duration,
    mut stop_rx: watch::Receiver<bool>,
    is_shutdown_done: IsDone,
    mut run_cycle: TickFn,
    mut should_wake_early: WakeFn,
) where
    D: Copy,
    IsDone: Fn() -> bool,
    TickFn: FnMut() -> TickFut,
    TickFut: Future<Output = MonitorWaitPlan<D>>,
    WakeFn: FnMut(Duration, D) -> bool,
{
    if sleep_or_stop(startup_delay, &mut stop_rx).await {
        return;
    }
    loop {
        if is_stopped(&stop_rx) || is_shutdown_done() {
            break;
        }
        let plan = tokio::select! {
            biased;
            _ = wait_for_stop(&mut stop_rx) => return,
            p = run_cycle() => p,
        };

        let mut waited = Duration::ZERO;
        while waited < plan.target_wait {
            if is_stopped(&stop_rx) || is_shutdown_done() {
                return;
            }
            let remaining = plan.target_wait.saturating_sub(waited);
            let step = remaining.min(check_step);
            if sleep_or_stop(step, &mut stop_rx).await {
                return;
            }
            waited += step;
            if should_wake_early(waited, plan.last_seen_day) {
                break;
            }
        }
    }
}
