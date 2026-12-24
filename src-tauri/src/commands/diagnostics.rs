use super::{spawn_blocking_ipc, verify_env_shield_window_app_err};
use crate::state::AppRuntimeState;
use crate::AppError;
use std::path::Path;
use std::sync::Arc;
use tauri::State;

#[tauri::command]
pub fn get_recent_logs(state: State<'_, Arc<AppRuntimeState>>) -> Vec<String> {
    let mut logs = state.log_vault.recent_logs();
    if logs.len() > 80 {
        logs = logs.split_off(logs.len() - 80);
    }
    logs
}

pub async fn export_redacted_diagnostics_cmd(
    state: Arc<AppRuntimeState>,
    net_diag_note: Option<String>,
) -> Result<String, AppError> {
    spawn_blocking_ipc(move || {
        let cfg = state.config.read().unwrap_or_else(|p| p.into_inner()).clone();
        let port = *state.mcp_port.read().unwrap_or_else(|p| p.into_inner());
        let phase = state.tunnel_manager.state().phase_name().to_string();
        let logs = state.log_vault.recent_logs();
        let is_portable = state.paths.as_ref().is_some_and(|p| p.is_portable);
        let in_temp = crate::diagnostics::detect_running_in_temp();
        Ok(crate::diagnostics::build_redacted_diagnostics(
            &phase,
            &format!("{:?}", cfg.tunnel_kind),
            &format!("{:?}", cfg.proxy_mode),
            port,
            is_portable,
            in_temp,
            &logs,
            net_diag_note.as_deref().unwrap_or(""),
        ))
    })
    .await
}

pub async fn get_engine_versions_cmd(
    window: tauri::WebviewWindow,
    state: Arc<AppRuntimeState>,
) -> Result<crate::engines::EngineCenterSnapshot, AppError> {
    verify_env_shield_window_app_err(&window)?;
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let data_dir = state.paths.as_ref().map(|p| p.root.clone());
    let logs_dir = state.paths.as_ref().map(|p| p.logs_dir.clone());
    let is_portable = state.paths.as_ref().is_some_and(|p| p.is_portable);
    Ok(crate::engines::inspect_engine_center(
        exe_dir.as_deref(),
        data_dir.as_deref(),
        logs_dir.as_deref(),
        is_portable,
    )
    .await)
}

pub async fn upgrade_engine_binary_cmd(
    window: tauri::WebviewWindow,
    state: Arc<AppRuntimeState>,
    engine_id: String,
) -> Result<crate::engines::EngineStatusItem, AppError> {
    verify_env_shield_window_app_err(&window)?;
    let proxy_url = {
        let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
        crate::tunnel::net_diag::resolve_proxy_url(&cfg.proxy_mode)
            .or_else(|| crate::tunnel::net_diag::resolve_proxy_url(&crate::config::ProxyMode::System))
    };
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let data_dir = state.paths.as_ref().map(|p| p.root.clone());
    let item = crate::engines::upgrade_engine_binary(
        &engine_id,
        exe_dir.as_deref(),
        data_dir.as_deref(),
        proxy_url.as_deref(),
    )
    .await?;
    state.log_vault.emit_log(
        "INFO",
        "engines",
        &format!(
            "upgraded {} -> {} (sha256_ok={})",
            item.id,
            item.installed_version.as_deref().unwrap_or(&item.pinned_version),
            item.sha256_verified
        ),
    );
    Ok(item)
}

pub fn dismiss_last_crash_cmd(
    window: tauri::WebviewWindow,
    state: State<'_, Arc<AppRuntimeState>>,
) -> Result<bool, AppError> {
    verify_env_shield_window_app_err(&window)?;
    if let Some(ref paths) = state.paths {
        crate::crash_guard::clear_last_crash(&paths.logs_dir)?;
        return Ok(true);
    }
    Ok(false)
}

pub async fn export_diagnostic_bundle_cmd(
    window: tauri::WebviewWindow,
    state: Arc<AppRuntimeState>,
    net_diag_note: Option<String>,
) -> Result<crate::diagnostics::DiagnosticBundleExport, AppError> {
    verify_env_shield_window_app_err(&window)?;
    let data_root = state
        .paths
        .as_ref()
        .map(|p| p.root.clone())
        .ok_or_else(|| AppError::Config("缺少数据目录，无法导出诊断包".into()))?;
    let logs_dir = state.paths.as_ref().map(|p| p.logs_dir.clone());
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let cfg = state.config.read().unwrap_or_else(|p| p.into_inner()).clone();
    let port = *state.mcp_port.read().unwrap_or_else(|p| p.into_inner());
    let phase = state.tunnel_manager.state().phase_name().to_string();
    let logs = state.log_vault.recent_logs();
    let is_portable = state.paths.as_ref().is_some_and(|p| p.is_portable);
    let in_temp = crate::diagnostics::detect_running_in_temp();
    let engine_snap = crate::engines::inspect_engine_center(
        exe_dir.as_deref(),
        Some(data_root.as_path()),
        logs_dir.as_deref(),
        is_portable,
    )
    .await;
    crate::diagnostics::export_sanitized_diagnostic_bundle(
        &data_root,
        &phase,
        &format!("{:?}", cfg.tunnel_kind),
        &format!("{:?}", cfg.proxy_mode),
        port,
        is_portable,
        in_temp,
        &logs,
        net_diag_note.as_deref().unwrap_or(""),
        &engine_snap,
        true,
    )
}
