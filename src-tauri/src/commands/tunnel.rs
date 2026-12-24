use super::CmdStateExt;
use crate::config::TunnelKind;
use crate::dto::AppStateSnapshot;
use crate::events::emit_tunnel_lifecycle;
use crate::state::AppRuntimeState;
use crate::tunnel::{net_diag::{run_net_diag as exec_net_diag, NetDiagReport}, TunnelState};
use crate::AppError;
use std::sync::Arc;
use tauri::{AppHandle, State};

pub async fn start_tunnel(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    kind: Option<TunnelKind>,
) -> Result<TunnelState, AppError> {
    state.ensure_cloud_connection_allowed()?;
    let chosen = state.update_config(|cfg| {
        let k = kind.unwrap_or(cfg.tunnel_kind);
        cfg.tunnel_kind = k;
        cfg.last_active_tunnel_kind = if k == TunnelKind::None { None } else { Some(k) };
        k
    })?;

    let port = *state.mcp_port.read().unwrap_or_else(|p| p.into_inner());
    let proxy_mode = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .proxy_mode
        .clone();
    let provider = state.build_tunnel_provider(chosen);
    let app_cb = app.clone();
    let state_cb = Arc::clone(state.inner());
    let cb = Arc::new(move |ts: &TunnelState| {
        emit_tunnel_lifecycle(&app_cb, &state_cb, ts);
    });
    let final_state = state
        .tunnel_manager
        .start_with_provider(chosen, port, proxy_mode, provider, Some(cb))
        .await;
    Ok(final_state)
}

pub async fn stop_tunnel(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
) -> Result<TunnelState, AppError> {
    state.update_config(|cfg| {
        cfg.last_active_tunnel_kind = None;
    })?;
    *state
        .last_mcp_connected
        .write()
        .unwrap_or_else(|p| p.into_inner()) = None;
    let app_cb = app.clone();
    let state_cb = Arc::clone(state.inner());
    let cb = Arc::new(move |ts: &TunnelState| {
        emit_tunnel_lifecycle(&app_cb, &state_cb, ts);
    });
    Ok(state.tunnel_manager.stop(Some(cb)).await)
}

pub async fn run_net_diag(
    state: Arc<AppRuntimeState>,
) -> Result<NetDiagReport, AppError> {
    let mode = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .proxy_mode
        .clone();
    Ok(exec_net_diag(&mode).await)
}

#[tauri::command]
pub fn set_auto_reconnect_tunnel(
    state: State<'_, Arc<AppRuntimeState>>,
    enabled: bool,
) -> Result<AppStateSnapshot, AppError> {
    state.update_config(|cfg| {
        cfg.auto_reconnect_tunnel = enabled;
    })?;
    state.tunnel_manager.set_auto_reconnect(enabled);
    Ok(state.snapshot())
}
