use super::{is_stopped, sleep_or_stop, wait_for_stop};
use crate::events::EVENT_BALL_PASSTHROUGH;
use crate::state::AppRuntimeState;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{watch, Notify};

pub(super) enum SmartAvoidPhase {
    Disabled(Duration),
    Active(Duration),
}

const HOT_ZONE_PX: i32 = 180;
const CADENCE_DISABLED_MS: u64 = 1200;
const CADENCE_HOT_MS: u64 = 75;
const CADENCE_WARM_MS: u64 = 550;
const CADENCE_IDLE_MS: u64 = 900;
const IDLE_TICKS_THRESHOLD: u32 = 4;

#[derive(Default)]
struct SmartAvoidTracker {
    drag_started_outside: bool,
    auto_avoid_on: bool,
    dodged_from: Option<(i32, i32)>,
    tick_count: u32,
    last_cursor: Option<(i32, i32)>,
    cursor_idle_ticks: u32,
    last_cursor_dist_px: Option<i32>,
}

/// Pure cadence selector for smart-avoid:
/// - Disabled: 1200ms (< 1 wakeup/sec).
/// - Active & hot (cursor within 180px of ball, click-through active, or outside drag active): 75ms.
/// - Active & warm (cursor far away, recently moved): 550ms (~1.8 wakeups/sec).
/// - Active & idle (cursor stationary & far from ball): 900ms (~1.1 wakeups/sec, < 2/sec target).
pub(crate) fn compute_smart_avoid_cadence(
    avoid_enabled: bool,
    ball_enabled: bool,
    auto_avoid_on: bool,
    drag_started_outside: bool,
    cursor_dist_px: Option<i32>,
    cursor_idle_ticks: u32,
) -> (bool, Duration) {
    if !avoid_enabled || !ball_enabled {
        return (false, Duration::from_millis(CADENCE_DISABLED_MS));
    }
    let in_hot_zone = cursor_dist_px.is_some_and(|d| d <= HOT_ZONE_PX);
    if auto_avoid_on || drag_started_outside || in_hot_zone {
        return (true, Duration::from_millis(CADENCE_HOT_MS));
    }
    if cursor_idle_ticks >= IDLE_TICKS_THRESHOLD {
        return (true, Duration::from_millis(CADENCE_IDLE_MS));
    }
    (true, Duration::from_millis(CADENCE_WARM_MS))
}

/// Spawns the event-driven + low-wakeup smart-avoid loop (caption-button dodge + Alt/outside-drag click-through).
/// On Windows, foreground changes and top-level window moves (`EVENT_OBJECT_LOCATIONCHANGE`)
/// wake caption-button dodge immediately while idle desktop wakeups stay < 2/sec.
pub(super) fn spawn(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    stop_rx: watch::Receiver<bool>,
) {
    tauri::async_runtime::spawn(async move {
        let tracker = Arc::new(Mutex::new(SmartAvoidTracker::default()));
        let st_done = Arc::clone(&state);
        let st_prep = Arc::clone(&state);
        let app_prep = app.clone();
        let tracker_prep = Arc::clone(&tracker);

        #[cfg(windows)]
        let (event_notify, mut _win_watcher) = {
            let notify = Arc::new(Notify::new());
            match crate::platform::win::WinEventWatcher::start_smart_avoid_watcher(
                Arc::clone(&notify),
                Duration::from_millis(200),
            ) {
                Ok(watcher) => (Some(notify), Some(watcher)),
                Err(_) => (None, None),
            }
        };

        #[cfg(not(windows))]
        let event_notify: Option<Arc<Notify>> = None;

        run_smart_avoid_event_loop(
            stop_rx,
            event_notify,
            move || st_done.windows.is_shutdown_done(),
            move || {
                let (avoid_enabled, ball_enabled) = {
                    let cfg = st_prep.config.read().unwrap_or_else(|p| p.into_inner());
                    (cfg.stealth.smart_avoid, cfg.show_ball)
                };
                let mut tr = tracker_prep.lock().unwrap_or_else(|p| p.into_inner());
                if !avoid_enabled || !ball_enabled {
                    if tr.auto_avoid_on {
                        if let Some(ball) = app_prep.get_webview_window("ball") {
                            crate::platform::set_window_click_through(&ball, false);
                        }
                        let _ = app_prep.emit(EVENT_BALL_PASSTHROUGH, false);
                        tr.auto_avoid_on = false;
                    }
                    tr.drag_started_outside = false;
                    tr.dodged_from = None;
                    tr.cursor_idle_ticks = 0;
                    tr.last_cursor_dist_px = None;
                    return SmartAvoidPhase::Disabled(Duration::from_millis(CADENCE_DISABLED_MS));
                }
                let (_, wait) = compute_smart_avoid_cadence(
                    avoid_enabled,
                    ball_enabled,
                    tr.auto_avoid_on,
                    tr.drag_started_outside,
                    tr.last_cursor_dist_px,
                    tr.cursor_idle_ticks,
                );
                SmartAvoidPhase::Active(wait)
            },
            move |wait, woken_by_event| {
                let mut tr = tracker.lock().unwrap_or_else(|p| p.into_inner());
                tr.tick_count = tr.tick_count.wrapping_add(1);
                let cur = crate::platform::cursor_pos();
                if cur.is_some() && cur == tr.last_cursor {
                    tr.cursor_idle_ticks = tr.cursor_idle_ticks.saturating_add(1);
                } else {
                    tr.last_cursor = cur;
                    tr.cursor_idle_ticks = 0;
                }
                if let Some(ball) = app.get_webview_window("ball") {
                    #[cfg(windows)]
                    {
                        tr.last_cursor_dist_px =
                            crate::platform::win::ball_cursor_distance_px(&ball);
                    }
                    #[cfg(not(windows))]
                    {
                        tr.last_cursor_dist_px = None;
                    }
                    let want = crate::platform::should_auto_avoid_ball(
                        &ball,
                        &mut tr.drag_started_outside,
                    );
                    if want != tr.auto_avoid_on {
                        crate::platform::set_window_click_through(&ball, want);
                        let _ = app.emit(EVENT_BALL_PASSTHROUGH, want);
                        tr.auto_avoid_on = want;
                        tr.cursor_idle_ticks = 0;
                    }
                    if woken_by_event || wait.as_millis() >= 200 || tr.tick_count % 4 == 0 {
                        crate::platform::auto_dodge_caption_buttons(&ball, &mut tr.dodged_from);
                    }
                } else {
                    tr.last_cursor_dist_px = None;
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

#[cfg(test)]
pub(super) async fn run_smart_avoid_loop<IsDone, PrepareFn, ExecuteFn>(
    stop_rx: watch::Receiver<bool>,
    is_shutdown_done: IsDone,
    prepare: PrepareFn,
    mut execute_active: ExecuteFn,
) where
    IsDone: Fn() -> bool,
    PrepareFn: FnMut() -> SmartAvoidPhase,
    ExecuteFn: FnMut(Duration),
{
    run_smart_avoid_event_loop(
        stop_rx,
        None,
        is_shutdown_done,
        prepare,
        move |wait, _woken_by_event| execute_active(wait),
    )
    .await;
}

pub(super) async fn run_smart_avoid_event_loop<IsDone, PrepareFn, ExecuteFn>(
    mut stop_rx: watch::Receiver<bool>,
    event_notify: Option<Arc<Notify>>,
    is_shutdown_done: IsDone,
    mut prepare: PrepareFn,
    mut execute_active: ExecuteFn,
) where
    IsDone: Fn() -> bool,
    PrepareFn: FnMut() -> SmartAvoidPhase,
    ExecuteFn: FnMut(Duration, bool),
{
    loop {
        if is_stopped(&stop_rx) || is_shutdown_done() {
            break;
        }
        match prepare() {
            SmartAvoidPhase::Disabled(wait) => {
                if sleep_or_stop(wait, &mut stop_rx).await {
                    break;
                }
            }
            SmartAvoidPhase::Active(wait) => {
                let (stopped, woken_by_event) = match event_notify {
                    Some(ref notify) => {
                        tokio::select! {
                            biased;
                            _ = wait_for_stop(&mut stop_rx) => (true, false),
                            _ = notify.notified() => (is_stopped(&stop_rx), true),
                            _ = tokio::time::sleep(wait) => (is_stopped(&stop_rx), false),
                        }
                    }
                    None => (sleep_or_stop(wait, &mut stop_rx).await, false),
                };
                if stopped || is_shutdown_done() {
                    break;
                }
                execute_active(wait, woken_by_event);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    #[test]
    fn smart_avoid_cadence_keeps_idle_under_two_wakeups_per_sec_and_boosts_in_hot_zone() {
        // Disabled -> >= 1000ms (< 1/s)
        let (active, wait) = compute_smart_avoid_cadence(false, true, false, false, Some(10), 0);
        assert!(!active);
        assert!(wait >= Duration::from_millis(1000));

        // Idle far from ball -> >= 500ms (< 2/s)
        let (active_idle, wait_idle) =
            compute_smart_avoid_cadence(true, true, false, false, Some(600), 10);
        assert!(active_idle);
        assert!(
            wait_idle >= Duration::from_millis(500),
            "idle cadence must stay < 2 wakeups/sec, got {:?}",
            wait_idle
        );

        // Moving far from ball -> >= 500ms (< 2/s)
        let (_, wait_warm) = compute_smart_avoid_cadence(true, true, false, false, Some(400), 0);
        assert!(wait_warm >= Duration::from_millis(500));

        // Approaching hot zone (<= 180px) -> snappy <= 100ms
        let (_, wait_hot) = compute_smart_avoid_cadence(true, true, false, false, Some(80), 20);
        assert!(wait_hot <= Duration::from_millis(100));

        // Active click-through or outside drag -> snappy <= 100ms regardless of distance
        let (_, wait_avoid) = compute_smart_avoid_cadence(true, true, true, false, Some(500), 20);
        assert!(wait_avoid <= Duration::from_millis(100));
        let (_, wait_drag) = compute_smart_avoid_cadence(true, true, false, true, Some(500), 20);
        assert!(wait_drag <= Duration::from_millis(100));
    }

    #[tokio::test]
    async fn smart_avoid_event_loop_wakes_on_location_change_and_exits_under_one_second() {
        let (stop_tx, stop_rx) = watch::channel(false);
        let notify = Arc::new(Notify::new());
        let event_wakes = Arc::new(AtomicUsize::new(0));
        let event_wakes_c = Arc::clone(&event_wakes);

        let handle = tokio::spawn({
            let n = Arc::clone(&notify);
            async move {
                run_smart_avoid_event_loop(
                    stop_rx,
                    Some(n),
                    || false,
                    || SmartAvoidPhase::Active(Duration::from_secs(60)),
                    move |_wait, woken_by_event| {
                        if woken_by_event {
                            event_wakes_c.fetch_add(1, Ordering::SeqCst);
                        }
                    },
                )
                .await;
            }
        });

        tokio::time::sleep(Duration::from_millis(15)).await;
        notify.notify_one();
        tokio::time::sleep(Duration::from_millis(25)).await;
        assert_eq!(event_wakes.load(Ordering::SeqCst), 1);

        let started = Instant::now();
        let _ = stop_tx.send(true);
        tokio::time::timeout(Duration::from_secs(1), handle)
            .await
            .expect("smart_avoid event loop did not exit within 1s")
            .expect("smart_avoid event loop panicked");
        assert!(started.elapsed() < Duration::from_secs(1));
    }
}
