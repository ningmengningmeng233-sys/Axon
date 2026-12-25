use crate::commands::{spawn_blocking_ipc, verify_env_shield_window_app_err};
use crate::state::AppRuntimeState;
use crate::AppError;
use std::path::Path;
use std::sync::Arc;
use tauri::State;

pub async fn env_shield_snapshot(
    window: tauri::WebviewWindow,
    state: Arc<AppRuntimeState>,
) -> Result<crate::env_shield::EnvShieldSnapshotDto, crate::webquota::client_tx::FusionError>
{
    crate::env_shield::verify_env_shield_command_window(&window)?;
    spawn_blocking_ipc(move || {
        let preferred_iface = state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .env_shield
            .preferred_physical_iface
            .clone();
        let mut snap = state.env_shield.snapshot(preferred_iface.as_deref());
        let cached_rq = state.webquota.real_quota_governor().cached_snapshot();
        if !cached_rq.is_empty() {
            snap.real_quotas = Some(cached_rq);
        }
        Ok(snap)
    })
    .await
}

pub async fn env_shield_save_node_or_chain(
    window: tauri::WebviewWindow,
    state: Arc<AppRuntimeState>,
    req: crate::env_shield::SaveNodeChainReq,
) -> Result<crate::env_shield::EnvShieldSnapshotDto, AppError> {
    verify_env_shield_window_app_err(&window)?;
    let (preferred_iface, enable_tun, download_proxy_url) = {
        let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
        let px = crate::tunnel::net_diag::resolve_proxy_url(&cfg.proxy_mode)
            .or_else(|| crate::tunnel::net_diag::resolve_proxy_url(&crate::config::ProxyMode::System));
        (
            cfg.env_shield.preferred_physical_iface.clone(),
            cfg.env_shield.mode == crate::config::EnvProxyMode::EnhancedTun,
            px,
        )
    };
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let data_dir = state.paths.as_ref().map(|p| p.root.clone());
    let mut snap = state
        .env_shield
        .apply_action(
            req,
            preferred_iface.as_deref(),
            enable_tun,
            exe_dir.as_deref(),
            data_dir.as_deref(),
            download_proxy_url.as_deref(),
        )
        .await?;
    let cached_rq = state.webquota.real_quota_governor().cached_snapshot();
    if !cached_rq.is_empty() {
        snap.real_quotas = Some(cached_rq);
    }
    Ok(snap)
}

pub fn env_shield_open_slot_capsule(
    window: tauri::WebviewWindow,
    state: State<'_, Arc<AppRuntimeState>>,
    slot_id_camel: Option<String>,
    slot_id_snake: Option<String>,
    kind: String,
) -> Result<crate::env_shield::CapsuleLaunchResultDto, AppError> {
    verify_env_shield_window_app_err(&window)?;
    let slot_id = slot_id_camel
        .or(slot_id_snake)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::Config("请选择要打开的账号沙盒槽位".into()))?;
    state.env_shield.open_slot_capsule(&slot_id, &kind)
}

pub async fn env_shield_run_check(
    window: tauri::WebviewWindow,
    state: Arc<AppRuntimeState>,
    target: String,
    target_country_camel: Option<String>,
    target_country_snake: Option<String>,
) -> Result<Vec<crate::env_shield::diagnostic::EnvCheckItem>, AppError> {
    verify_env_shield_window_app_err(&window)?;
    let target_country = target_country_camel
        .or(target_country_snake)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "US".to_string());
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let data_dir = state.paths.as_ref().map(|p| p.root.clone());
    state
        .env_shield
        .run_diagnostic_check(
            &target,
            &target_country,
            exe_dir.as_deref(),
            data_dir.as_deref(),
        )
        .await
}
