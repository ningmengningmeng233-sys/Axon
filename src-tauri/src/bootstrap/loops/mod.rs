mod fullscreen;
mod monitor;
mod remote_config;
mod server_bind;
mod smart_avoid;
mod update_check;

pub(super) use server_bind::ServerBindOptions;

use crate::state::AppRuntimeState;
use std::sync::Arc;
use std::time::Duration;
use tauri::AppHandle;
use tokio::sync::watch;

pub(super) fn spawn_all(
    handle: AppHandle,
    state: Arc<AppRuntimeState>,
    bind_opts: ServerBindOptions,
    stop_rx: watch::Receiver<bool>,
) {
    crate::ext::spawn_private_autostart(Arc::clone(&state), stop_rx.clone());
    server_bind::spawn_native_control_plane(handle.clone(), Arc::clone(&state), stop_rx.clone());
    server_bind::spawn_server_bind(handle.clone(), Arc::clone(&state), bind_opts, stop_rx.clone());
    remote_config::spawn(handle.clone(), Arc::clone(&state), stop_rx.clone());
    update_check::spawn(handle.clone(), Arc::clone(&state), stop_rx.clone());
    monitor::spawn(handle.clone(), Arc::clone(&state), stop_rx.clone());
    fullscreen::spawn(handle.clone(), Arc::clone(&state), stop_rx.clone());
    smart_avoid::spawn(handle, state, stop_rx);
}

#[inline]
pub(super) fn is_stopped(stop_rx: &watch::Receiver<bool>) -> bool {
    *stop_rx.borrow()
}

/// Resolves once `stop_rx` transitions to `true` or the sender is dropped.
pub(super) async fn wait_for_stop(stop_rx: &mut watch::Receiver<bool>) {
    if *stop_rx.borrow_and_update() {
        return;
    }
    while stop_rx.changed().await.is_ok() {
        if *stop_rx.borrow_and_update() {
            return;
        }
    }
}

/// Sleeps for `duration`, returning `true` immediately if `stop_rx` signals shutdown.
pub(super) async fn sleep_or_stop(
    duration: Duration,
    stop_rx: &mut watch::Receiver<bool>,
) -> bool {
    if is_stopped(stop_rx) {
        return true;
    }
    if duration.is_zero() {
        return false;
    }
    tokio::select! {
        biased;
        _ = wait_for_stop(stop_rx) => true,
        _ = tokio::time::sleep(duration) => is_stopped(stop_rx),
    }
}

#[cfg(test)]
mod tests {
    use super::super::shutdown::broadcast_shutdown;
    use super::fullscreen::run_fullscreen_loop;
    use super::monitor::{run_monitor_loop, MonitorWaitPlan};
    use super::remote_config::run_remote_config_loop;
    use super::server_bind::run_bind_with_backoff;
    use super::smart_avoid::{run_smart_avoid_loop, SmartAvoidPhase};
    use super::update_check::run_update_check_loop;
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    #[tokio::test]
    async fn broadcast_shutdown_exits_all_background_loop_drivers_under_one_second() {
        let (stop_tx, stop_rx) = watch::channel(false);

        let bind_attempts = Arc::new(AtomicUsize::new(0));
        let bind_attempts_c = Arc::clone(&bind_attempts);
        let h_bind = tokio::spawn({
            let rx = stop_rx.clone();
            async move {
                run_bind_with_backoff(&[0, 60_000, 60_000], rx, move |_attempt| {
                    let c = Arc::clone(&bind_attempts_c);
                    async move {
                        c.fetch_add(1, Ordering::SeqCst);
                        Err::<(), &str>("busy")
                    }
                })
                .await
            }
        });

        let rc_ticks = Arc::new(AtomicUsize::new(0));
        let rc_ticks_c = Arc::clone(&rc_ticks);
        let h_remote = tokio::spawn({
            let rx = stop_rx.clone();
            async move {
                run_remote_config_loop(
                    Duration::ZERO,
                    Duration::from_secs(86_400),
                    rx,
                    || false,
                    move || {
                        let c = Arc::clone(&rc_ticks_c);
                        async move {
                            c.fetch_add(1, Ordering::SeqCst);
                        }
                    },
                )
                .await;
            }
        });

        let mon_ticks = Arc::new(AtomicUsize::new(0));
        let mon_ticks_c = Arc::clone(&mon_ticks);
        let h_monitor = tokio::spawn({
            let rx = stop_rx.clone();
            async move {
                run_monitor_loop(
                    Duration::ZERO,
                    Duration::from_secs(15),
                    rx,
                    || false,
                    move || {
                        let c = Arc::clone(&mon_ticks_c);
                        async move {
                            c.fetch_add(1, Ordering::SeqCst);
                            MonitorWaitPlan {
                                target_wait: Duration::from_secs(1800),
                                last_seen_day: 1i64,
                            }
                        }
                    },
                    |_waited, _day| false,
                )
                .await;
            }
        });

        let h_fullscreen = tokio::spawn({
            let rx = stop_rx.clone();
            async move {
                run_fullscreen_loop(Duration::from_secs(60), rx, || false, || {}).await;
            }
        });

        let h_smart_avoid = tokio::spawn({
            let rx = stop_rx.clone();
            async move {
                run_smart_avoid_loop(
                    rx,
                    || false,
                    || SmartAvoidPhase::Disabled(Duration::from_secs(60)),
                    |_wait| {},
                )
                .await;
            }
        });

        let upd_ticks = Arc::new(AtomicUsize::new(0));
        let upd_ticks_c = Arc::clone(&upd_ticks);
        let h_update = tokio::spawn({
            let rx = stop_rx.clone();
            async move {
                run_update_check_loop(
                    Duration::ZERO,
                    Duration::from_secs(21_600),
                    rx,
                    || false,
                    move || {
                        let c = Arc::clone(&upd_ticks_c);
                        async move {
                            c.fetch_add(1, Ordering::SeqCst);
                        }
                    },
                )
                .await;
            }
        });

        // Give every loop a brief moment to settle into its long sleep wait.
        tokio::time::sleep(Duration::from_millis(25)).await;
        assert_eq!(bind_attempts.load(Ordering::SeqCst), 1);
        assert_eq!(rc_ticks.load(Ordering::SeqCst), 1);
        assert_eq!(mon_ticks.load(Ordering::SeqCst), 1);
        assert_eq!(upd_ticks.load(Ordering::SeqCst), 1);

        let started = Instant::now();
        broadcast_shutdown(&stop_tx);

        let joined = tokio::time::timeout(Duration::from_secs(1), async {
            let bind_ok = h_bind.await.expect("server_bind task panicked");
            assert!(!bind_ok);
            h_remote.await.expect("remote_config task panicked");
            h_monitor.await.expect("monitor task panicked");
            h_fullscreen.await.expect("fullscreen task panicked");
            h_smart_avoid.await.expect("smart_avoid task panicked");
            h_update.await.expect("update_check task panicked");
        })
        .await;

        assert!(
            joined.is_ok(),
            "background loops failed to exit within 1s after stop_tx.send(true)"
        );
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "shutdown took too long: {:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn stop_signal_aborts_in_flight_async_cycle_and_spurious_false_is_ignored() {
        let (stop_tx, mut stop_rx) = watch::channel(false);

        // Sending `false` must not prematurely wake `sleep_or_stop`.
        let h_sleep = tokio::spawn(async move {
            sleep_or_stop(Duration::from_millis(80), &mut stop_rx).await
        });
        tokio::time::sleep(Duration::from_millis(10)).await;
        let _ = stop_tx.send(false);
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert!(!h_sleep.is_finished(), "false update must not abort sleep");
        assert!(!h_sleep.await.unwrap(), "normal sleep completion returns false");

        // In-flight monitor cycle blocked on a slow probe must cancel immediately on `true`.
        let (stop_tx2, stop_rx2) = watch::channel(false);
        let h_inflight = tokio::spawn(async move {
            run_monitor_loop(
                Duration::ZERO,
                Duration::from_secs(15),
                stop_rx2,
                || false,
                || async {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    MonitorWaitPlan {
                        target_wait: Duration::from_secs(1800),
                        last_seen_day: 0i64,
                    }
                },
                |_waited, _day| false,
            )
            .await;
        });

        tokio::time::sleep(Duration::from_millis(20)).await;
        let started = Instant::now();
        let _ = stop_tx2.send(true);
        tokio::time::timeout(Duration::from_secs(1), h_inflight)
            .await
            .expect("in-flight monitor cycle did not cancel within 1s")
            .expect("monitor task panicked");
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[tokio::test]
    async fn dropping_stop_sender_terminates_active_smart_avoid_loop() {
        let (stop_tx, stop_rx) = watch::channel(false);
        let executed = Arc::new(AtomicUsize::new(0));
        let executed_c = Arc::clone(&executed);
        let handle = tokio::spawn(async move {
            run_smart_avoid_loop(
                stop_rx,
                || false,
                || SmartAvoidPhase::Active(Duration::from_secs(60)),
                move |_wait| {
                    executed_c.fetch_add(1, Ordering::SeqCst);
                },
            )
            .await;
        });

        tokio::time::sleep(Duration::from_millis(20)).await;
        drop(stop_tx);
        tokio::time::timeout(Duration::from_secs(1), handle)
            .await
            .expect("smart_avoid did not exit after sender drop")
            .expect("smart_avoid task panicked");
        assert_eq!(executed.load(Ordering::SeqCst), 0);
    }
}
