#[cfg(feature = "private-ext")]
use crate::config::TunnelKind;
use crate::log_vault::LogVault;
use crate::mcp::tools::BallProgressPayload;
use crate::state::AppRuntimeState;
use crate::tunnel::TunnelState;
use tauri::{AppHandle, Emitter};

pub const EVENT_BALL_STATE: &str = "ball://state";
pub const EVENT_ACTIVITY: &str = "activity://event";
pub const EVENT_APPROVAL_REQUEST: &str = "approval://request";
pub const EVENT_TUNNEL_STATE: &str = "tunnel://state";
pub const EVENT_TOKEN_STATS: &str = "token://stats";
pub const EVENT_BALL_PROGRESS: &str = "ball://progress";
pub const EVENT_BALL_DROP_HOVER: &str = "ball://drop-hover";
pub const EVENT_BALL_CUSTOM_SKIN: &str = "ball://custom-skin";
pub const EVENT_BALL_DRAG_ENDED: &str = "ball://drag-ended";
pub const EVENT_BALL_VISIBILITY: &str = "ball://visibility";
pub const EVENT_TASK_COMPLETED: &str = "watchdog://task-completed";
pub const EVENT_BALL_PASSTHROUGH: &str = "ball://passthrough";
pub const EVENT_BALL_LIVE_PULSE: &str = "ball://live-pulse";
pub const EVENT_BALL_PREFS_UPDATED: &str = "ball://prefs-updated";
pub const EVENT_BALL_MENU_OPEN: &str = "ball-menu://open";
pub const EVENT_WORKSPACE_CHANGED: &str = "workspace://changed";
pub const EVENT_MONITOR_UPDATED: &str = "lingoball://monitor-updated";
pub const EVENT_APPEARANCE_UPDATED: &str = "lingoball://appearance-updated";
pub const EVENT_DASHBOARD_TAB: &str = "lingoball://dashboard-tab";
pub const EVENT_OPEN_SETTINGS: &str = "lingoball://open-settings";
pub const EVENT_BRIDGE_FINGERPRINT_UPDATED: &str = "bridge://fingerprint-updated";
pub const EVENT_MCP_UNAUTHORIZED: &str = "mcp://unauthorized";
pub const EVENT_MCP_CONNECTED: &str = "mcp://client-connected";
pub const EVENT_REMOTE_CONFIG_UPDATED: &str = "lingoball://remote-config-updated";

pub(crate) fn sync_keep_awake(state: &AppRuntimeState) {
    let keep_pref = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .keep_awake_on_tunnel;
    let phase = state.tunnel_manager.state().phase_name();
    let tunnel_active = !matches!(phase, "Off" | "Error");
    let ws_id = state.active_workspace_id();
    let jobs_active = state.jobs.active_job_count(&ws_id) > 0;
    crate::platform::set_keep_awake(keep_pref && (tunnel_active || jobs_active));
}

// Keep the log edge-triggered, but still publish every latency update to the UI.
fn online_log_transition(last: &mut Option<String>, state: &TunnelState) -> bool {
    match state {
        TunnelState::Online { public_url, .. } if last.as_ref() == Some(public_url) => false,
        TunnelState::Online { public_url, .. } => {
            *last = Some(public_url.clone());
            true
        }
        _ => {
            *last = None;
            false
        }
    }
}

#[test]
fn online_log_follows_route_and_recovery_not_latency() {
    let mut last = None;
    let online = |url: &str, latency_ms| TunnelState::Online {
        public_url: url.to_owned(),
        latency_ms,
    };
    assert!(online_log_transition(&mut last, &online("a", 23)));
    assert!(!online_log_transition(&mut last, &online("a", 800)));
    assert!(online_log_transition(&mut last, &online("b", 800)));
    assert!(!online_log_transition(&mut last, &TunnelState::Starting));
    assert!(online_log_transition(&mut last, &online("b", 100)));
    assert!(!online_log_transition(&mut last, &TunnelState::Off));
    assert!(online_log_transition(&mut last, &online("b", 100)));
}

pub(crate) fn emit_tunnel_lifecycle(app: &AppHandle, state: &AppRuntimeState, ts: &TunnelState) {
    state.auth.set_allowed_tunnel_host(ts.public_url());
    state.pinky_proxy.set_allowed_tunnel_host(ts.public_url());
    #[cfg(feature = "private-ext")]
    {
        let cf_only = ts.public_url().is_some_and(|u| {
            let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
            u.contains("trycloudflare.com")
                || (cfg.tunnel_kind == TunnelKind::Cloudflare && !cfg.cf_named_tunnel)
        });
        state.webquota_remote.set_cloudflare_only(cf_only);
    }
    let log_online = {
        let mut last = state.last_logged_online.lock().unwrap_or_else(|p| p.into_inner());
        online_log_transition(&mut last, ts)
    };
    match ts {
        TunnelState::Online { latency_ms, .. } if log_online => {
            state.log_vault.emit_log(
                "INFO",
                "tunnel",
                &format!("Tunnel Online ({}ms)", latency_ms),
            );
        }
        TunnelState::DegradedReconnecting { attempt, reason } => {
            state.log_vault.emit_log(
                "WARN",
                "tunnel",
                &LogVault::redact(&format!("Tunnel Reconnecting #{}: {}", attempt, reason)),
            );
        }
        TunnelState::Error {
            message,
            suggestion,
        } => {
            state.log_vault.emit_log(
                "ERROR",
                "tunnel",
                &LogVault::redact(&format!("Tunnel Error: {} | {}", message, suggestion)),
            );
        }
        _ => {}
    }
    let _ = app.emit(EVENT_TUNNEL_STATE, ts.clone());
    emit_ball_state(app, state, "");
    sync_keep_awake(state);
    if let Some(tray) = app.tray_by_id("main-tray") {
        let tip = match ts {
            TunnelState::Online { latency_ms, .. } => {
                format!("智枢 试验版 · LingoHub — 已连接（{}ms）", latency_ms)
            }
            TunnelState::Starting | TunnelState::Probing { .. } => {
                "智枢 试验版 · LingoHub — 连接中...".to_string()
            }
            TunnelState::DegradedReconnecting { attempt, .. } => {
                format!("智枢 试验版 · LingoHub — 断线重连中（第{}次）", attempt)
            }
            TunnelState::Error { .. } => "智枢 试验版 · LingoHub — 连接线路异常".to_string(),
            TunnelState::Off => "智枢 试验版 · LingoHub — 未连接".to_string(),
        };
        let _ = tray.set_tooltip(Some(&tip));
    }
}

pub(crate) fn emit_ball_state(app: &AppHandle, state: &AppRuntimeState, label: &str) {
    let payload = state.ball_payload(label.to_string());
    let _ = app.emit(EVENT_BALL_STATE, payload);
}

#[inline(never)]
pub(crate) fn emit_ball_progress_owned(app: &AppHandle, label: String, kind: &'static str, ttl_ms: u64) {
    let _ = app.emit(
        EVENT_BALL_PROGRESS,
        BallProgressPayload {
            label,
            kind: kind.to_string(),
            ttl_ms,
        },
    );
}

#[inline(never)]
pub(crate) fn emit_ball_done(app: &AppHandle, label: &str, ttl_ms: u64) {
    emit_ball_progress_owned(app, label.to_string(), "done", ttl_ms);
}

#[inline(never)]
pub(crate) fn emit_ball_warn(app: &AppHandle, label: &str, ttl_ms: u64) {
    emit_ball_progress_owned(app, label.to_string(), "warn", ttl_ms);
}

#[inline(never)]
pub(crate) fn check_cloud_allowed_or_warn(app: &AppHandle, state: &AppRuntimeState) -> bool {
    if let Err(err) = state.ensure_cloud_connection_allowed() {
        state
            .log_vault
            .emit_log("WARN", "remote_config", &err.to_string());
        emit_ball_warn(app, "版本过旧，请先下载新版", 4000);
        return false;
    }
    true
}

pub(crate) fn monitor_snapshot_fingerprint(snap: &crate::monitor::MonitorSnapshot) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let today_tok = snap.periods.get("today").map(|p| p.total_tokens).unwrap_or(0);
    let all_tok = snap.periods.get("all").map(|p| p.total_tokens).unwrap_or(0);
    let all_cost_bits = snap
        .periods
        .get("all")
        .map(|p| p.cost_usd.to_bits())
        .unwrap_or(0);
    today_tok.hash(&mut h);
    all_tok.hash(&mut h);
    all_cost_bits.hash(&mut h);
    snap.loading.hash(&mut h);
    snap.tokscale_available.hash(&mut h);
    (snap.last_scan_ms > 0).hash(&mut h);
    snap.kpis.lingoball_calls.hash(&mut h);
    snap.kpis.lingoball_saved_tokens.hash(&mut h);
    (snap.currency as u8).hash(&mut h);
    snap.last_error.hash(&mut h);
    snap.local_runtimes.len().hash(&mut h);
    for rt in &snap.local_runtimes {
        rt.id.hash(&mut h);
        rt.running.hash(&mut h);
        rt.loaded_models.len().hash(&mut h);
    }
    snap.limits.len().hash(&mut h);
    for lim in &snap.limits {
        lim.id.hash(&mut h);
        lim.status.hash(&mut h);
        lim.windows.len().hash(&mut h);
        lim.unavailable_reason.hash(&mut h);
        lim.error_message.hash(&mut h);
        lim.billing_mode.hash(&mut h);
        lim.native_balance.map(f64::to_bits).hash(&mut h);
        lim.native_currency.hash(&mut h);
        for w in &lim.windows {
            w.remaining_percent.to_bits().hash(&mut h);
            w.balance_text.hash(&mut h);
        }
    }
    snap.daily_spend.date.hash(&mut h);
    snap.daily_spend.actual_cny.to_bits().hash(&mut h);
    snap.daily_spend.actual_usd.to_bits().hash(&mut h);
    snap.daily_spend.estimated_cny.to_bits().hash(&mut h);
    snap.daily_spend.estimated_usd.to_bits().hash(&mut h);
    snap.daily_spend.has_data.hash(&mut h);
    snap.daily_spend.payg_channels_count.hash(&mut h);
    h.finish()
}
