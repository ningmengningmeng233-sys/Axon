use crate::approval_flow::{approval_payload_from_request, focus_or_open_approval};
use crate::events::{
    emit_ball_done, emit_ball_progress_owned, emit_ball_state, emit_ball_warn, EVENT_ACTIVITY,
    EVENT_APPROVAL_REQUEST, EVENT_BALL_LIVE_PULSE, EVENT_BALL_PROGRESS,
    EVENT_BRIDGE_FINGERPRINT_UPDATED, EVENT_MCP_CONNECTED, EVENT_MCP_UNAUTHORIZED,
    EVENT_MONITOR_UPDATED, EVENT_TASK_COMPLETED, EVENT_TOKEN_STATS,
};
use crate::state::AppRuntimeState;
use crate::windows::show_or_create_window_bg;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::watch;

pub(super) fn wire_runtime_sinks(
    handle: &AppHandle,
    state: &Arc<AppRuntimeState>,
    stop_rx: &watch::Receiver<bool>,
) {
    wire_unauthorized_alert(handle, state);
    wire_token_stats(handle, state);
    wire_activity_and_watchdog(handle, state, stop_rx);
    wire_bridge_and_connection_sinks(handle, state);
    wire_approval_sinks(handle, state);
    register_power_resume_hook(handle, state, stop_rx);
}

fn wire_unauthorized_alert(handle: &AppHandle, state: &Arc<AppRuntimeState>) {
    let app_401 = handle.clone();
    let last_401_ms = Arc::new(AtomicU64::new(0));
    state.auth.set_unauthorized_callback(Some(Arc::new(move |_path| {
        let now = crate::monitor::limits::now_unix_ms();
        let prev = last_401_ms.load(Ordering::Relaxed);
        if now.saturating_sub(prev) >= 15_000
            && last_401_ms
                .compare_exchange(prev, now, Ordering::SeqCst, Ordering::Relaxed)
                .is_ok()
        {
            let _ = app_401.emit(EVENT_MCP_UNAUTHORIZED, ());
            emit_ball_warn(&app_401, "连接密码已更新 · 点我复制新地址", 5200);
        }
    })));
}

fn wire_token_stats(handle: &AppHandle, state: &Arc<AppRuntimeState>) {
    let app_tok = handle.clone();
    let st_tok = Arc::clone(state);
    state.token_stats.set_update_callback(Arc::new(move |mut snap| {
        let mcp_rate = snap.rate_tok_per_min.round().max(0.0) as u64;
        let wq_rate = st_tok.ext.webquota_live_rate_tok_per_min();
        let wd_rate = st_tok.task_watchdog.live_rate_tok_per_min();
        snap.rate_tok_per_min = mcp_rate.saturating_add(wq_rate).max(wd_rate) as f64;
        let _ = app_tok.emit(EVENT_TOKEN_STATS, snap);
    }));
    Arc::clone(&state.token_stats).spawn_flush_loop();
}

fn wire_activity_and_watchdog(
    handle: &AppHandle,
    state: &Arc<AppRuntimeState>,
    stop_rx: &watch::Receiver<bool>,
) {
    let app_act = handle.clone();
    let st_act = Arc::clone(state);
    state.mcp_service.set_activity_sink(Arc::new(move |ev| {
        let _ = app_act.emit(EVENT_ACTIVITY, ev.clone());
        let ws_id = st_act.active_workspace_id();
        st_act
            .task_watchdog
            .record_mcp_activity(st_act.jobs.active_job_count(&ws_id), &ev.tool);
    }));

    let app_wq_pulse = handle.clone();
    let st_wq_pulse = Arc::clone(state);
    state
        .ext
        .set_webquota_live_pulse_callback(Arc::new(move |delta_tokens, wq_rate| {
            let combined = st_wq_pulse
                .token_stats
                .live_rate_tok_per_min()
                .saturating_add(wq_rate)
                .max(st_wq_pulse.task_watchdog.live_rate_tok_per_min());
            let _ = app_wq_pulse.emit(
                EVENT_BALL_LIVE_PULSE,
                crate::monitor::task_watchdog::LiveTrafficPulse {
                    tool_id: "webquota".to_string(),
                    delta_tokens,
                    est_rate_tok_per_min: combined,
                },
            );
        }));

    let app_wd = handle.clone();
    let app_pulse = handle.clone();
    let st_pulse = Arc::clone(state);
    let stop_pulse = stop_rx.clone();
    let last_fast_refresh_ms = Arc::new(AtomicU64::new(0));
    state.task_watchdog.start(
        move |ev| {
            let _ = app_wd.emit(EVENT_TASK_COMPLETED, ev.clone());
            emit_ball_progress_owned(&app_wd, ev.summary.clone(), "done", 4200);
        },
        move |mut pulse| {
            pulse.est_rate_tok_per_min = pulse
                .est_rate_tok_per_min
                .max(st_pulse.combined_live_rate_tok_per_min());
            let _ = app_pulse.emit(EVENT_BALL_LIVE_PULSE, pulse);
            if *stop_pulse.borrow() {
                return;
            }
            let ui_visible = ["main", "dashboard"].iter().any(|lbl| {
                app_pulse
                    .get_webview_window(lbl)
                    .and_then(|w| w.is_visible().ok())
                    .unwrap_or(false)
            });
            if !ui_visible {
                return;
            }
            let now_ms = crate::monitor::limits::now_unix_ms();
            let prev = last_fast_refresh_ms.load(Ordering::Relaxed);
            if now_ms.saturating_sub(prev) >= 12_000
                && last_fast_refresh_ms
                    .compare_exchange(prev, now_ms, Ordering::SeqCst, Ordering::Relaxed)
                    .is_ok()
            {
                let app_r = app_pulse.clone();
                let st_r = Arc::clone(&st_pulse);
                tauri::async_runtime::spawn(async move {
                    let cfg = st_r
                        .config
                        .read()
                        .unwrap_or_else(|p| p.into_inner())
                        .clone();
                    let lb_stats = st_r.token_stats.snapshot();
                    let snap = st_r.monitor.refresh_usage(false, &cfg, &lb_stats).await;
                    let _ = app_r.emit(EVENT_MONITOR_UPDATED, &snap);
                });
            }
        },
    );

    let app_prog = handle.clone();
    state.mcp_service.set_progress_sink(Arc::new(move |payload| {
        // Only surface important notifications (approval / warn) on the floating capsule;
        // routine read/write/done activity stays quiet on the orb ring and logs in the panel.
        if matches!(payload.kind.as_str(), "approval" | "warn") {
            let _ = app_prog.emit(EVENT_BALL_PROGRESS, payload.clone());
        }
    }));
}

fn wire_bridge_and_connection_sinks(handle: &AppHandle, state: &Arc<AppRuntimeState>) {
    let app_fp = handle.clone();
    state.mcp_service.set_bridge_fp_sink(Arc::new(move || {
        let _ = app_fp.emit(EVENT_BRIDGE_FINGERPRINT_UPDATED, ());
    }));

    let app_conn = handle.clone();
    let st_conn = Arc::clone(state);
    state
        .mcp_service
        .set_mcp_connected_sink(Arc::new(move |ws_id, folder_name, tool_name| {
            let ev = st_conn.record_legal_mcp_connection(ws_id, folder_name, tool_name);
            let _ = app_conn.emit(EVENT_MCP_CONNECTED, &ev);
            if ev.first_time {
                emit_ball_done(&app_conn, "云电脑已经连上了", 4200);
            }
        }));
}

fn wire_approval_sinks(handle: &AppHandle, state: &Arc<AppRuntimeState>) {
    let app_ap = handle.clone();
    let st_ap = Arc::clone(state);
    state.mcp_service.set_approval_sink(Arc::new(move |req| {
        let is_head = st_ap
            .approval_gate
            .next_pending_request()
            .map(|r| r.id == req.id)
            .unwrap_or(true);
        let payload = approval_payload_from_request(req);
        if is_head {
            let _ = app_ap.emit(EVENT_APPROVAL_REQUEST, payload.clone());
        }
        emit_ball_state(&app_ap, &st_ap, "待审批");
        // Queue arrivals must not refocus the current dialog or disrupt editing.
        if !is_head {
            return;
        }
        let st_ready = Arc::clone(&st_ap);
        show_or_create_window_bg(
            app_ap.clone(),
            "approve",
            false,
            Some(Box::new(move |app_ready| {
                let app_delayed = app_ready.clone();
                let st_delayed = Arc::clone(&st_ready);
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    if let Some(head) = st_delayed.approval_gate.next_pending_request() {
                        let _ = app_delayed.emit(
                            EVENT_APPROVAL_REQUEST,
                            approval_payload_from_request(&head),
                        );
                    }
                });
            })),
        );
    }));

    let app_rem = handle.clone();
    let st_rem = Arc::clone(state);
    state.approval_gate.set_reminder_sink(Arc::new(move |_req| {
        emit_ball_progress_owned(
            &app_rem,
            "审批已等待超 10 分钟，请点开确认".to_string(),
            "approval",
            0,
        );
        focus_or_open_approval(&app_rem, &st_rem);
        crate::platform::send_system_notification(
            "智枢有操作等你确认",
            "已等待超过 10 分钟，请点开桌面确认窗决定是否放行。",
        );
    }));

    let app_settled = handle.clone();
    let st_settled = Arc::clone(state);
    state
        .mcp_service
        .set_approval_settled_sink(Arc::new(move |_dec| {
            if let Some(next_req) = st_settled.approval_gate.next_pending_request() {
                let _ = app_settled.emit(
                    EVENT_APPROVAL_REQUEST,
                    approval_payload_from_request(&next_req),
                );
            } else if let Some(win) = app_settled.get_webview_window("approve") {
                let _ = win.destroy();
            }
            emit_ball_state(&app_settled, &st_settled, "");
        }));
}

fn register_power_resume_hook(
    handle: &AppHandle,
    state: &Arc<AppRuntimeState>,
    stop_rx: &watch::Receiver<bool>,
) {
    let st_pow = Arc::clone(state);
    let app_pow = handle.clone();
    let stop_pow = stop_rx.clone();
    let _ = state.driver.register_power_resume(Arc::new(move || {
        if *stop_pow.borrow() {
            return;
        }
        let st_clone = Arc::clone(&st_pow);
        let app_clone = app_pow.clone();
        tauri::async_runtime::spawn(async move {
            st_clone.tunnel_manager.trigger_power_resume_check().await;
            let cfg_snap = st_clone
                .config
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            let lb_stats = st_clone.token_stats.snapshot();
            let snap = st_clone
                .monitor
                .refresh_usage(false, &cfg_snap, &lb_stats)
                .await;
            let _ = app_clone.emit(EVENT_MONITOR_UPDATED, &snap);
        });
    }));
}
