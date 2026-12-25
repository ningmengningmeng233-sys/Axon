use super::{is_stopped, sleep_or_stop};
use crate::events::EVENT_BALL_PASSTHROUGH;
use crate::state::AppRuntimeState;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::watch;

pub(super) enum SmartAvoidPhase {
    Disabled(Duration),
    Active(Duration),
}

#[derive(Default)]
struct SmartAvoidTracker {
    drag_started_outside: bool,
    auto_avoid_on: bool,
    dodged_from: Option<(i32, i32)>,
    tick_count: u32,
    last_cursor: Option<(i32, i32)>,
    cursor_idle_ticks: u32,
}

/// Spawns the automatic smart-avoid loop (caption-button dodge + Alt/outside-drag click-through).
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
        run_smart_avoid_loop(
            stop_rx,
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
                    return SmartAvoidPhase::Disabled(Duration::from_millis(800));
                }
                let sleep_ms =
                    if !tr.auto_avoid_on && !tr.drag_started_outside && tr.cursor_idle_ticks >= 12 {
                        220
                    } else {
                        60
                    };
                SmartAvoidPhase::Active(Duration::from_millis(sleep_ms))
            },
            move |wait| {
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
                    if wait.as_millis() >= 200 || tr.tick_count % 4 == 0 {
                        crate::platform::auto_dodge_caption_buttons(&ball, &mut tr.dodged_from);
                    }
                }
            },
        )
        .await;
    });
}

pub(super) async fn run_smart_avoid_loop<IsDone, PrepareFn, ExecuteFn>(
    mut stop_rx: watch::Receiver<bool>,
    is_shutdown_done: IsDone,
    mut prepare: PrepareFn,
    mut execute_active: ExecuteFn,
) where
    IsDone: Fn() -> bool,
    PrepareFn: FnMut() -> SmartAvoidPhase,
    ExecuteFn: FnMut(Duration),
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
                if sleep_or_stop(wait, &mut stop_rx).await {
                    break;
                }
                if is_stopped(&stop_rx) || is_shutdown_done() {
                    break;
                }
                execute_active(wait);
            }
        }
    }
}
