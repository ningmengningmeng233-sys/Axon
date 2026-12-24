use super::{spawn_blocking_ipc, CmdStateExt};
use crate::config::{MonitorConfigPatch, StoredLimitCredential, UsagePeriodKey};
use crate::dto::{AppStateSnapshot, ExportUsageReportResult};
use crate::events::EVENT_MONITOR_UPDATED;
use crate::monitor::{LimitProviderStatus, MonitorSnapshot};
use crate::state::AppRuntimeState;
use crate::token_stats::TokenStatsSnapshot;
use crate::AppError;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};

#[tauri::command]
pub fn get_token_stats(state: State<'_, Arc<AppRuntimeState>>) -> TokenStatsSnapshot {
    state.token_stats.snapshot()
}

#[tauri::command]
pub fn get_monitor_snapshot(state: State<'_, Arc<AppRuntimeState>>) -> MonitorSnapshot {
    state.monitor.get_snapshot()
}

pub async fn refresh_monitor_usage(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    force: Option<bool>,
) -> Result<MonitorSnapshot, AppError> {
    let cfg = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    let lb_stats = state.token_stats.snapshot();
    let snap = state
        .monitor
        .refresh_usage(force.unwrap_or(false), &cfg, &lb_stats)
        .await;
    let _ = app.emit(EVENT_MONITOR_UPDATED, &snap);
    Ok(snap)
}

pub async fn clear_tokscale_cache(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
) -> Result<MonitorSnapshot, AppError> {
    let _ = tokio::task::spawn_blocking(crate::monitor::tokscale::clear_tokscale_cache_dirs)
        .await;
    state.monitor.reset_scan_cache_state();
    let cfg = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    let lb_stats = state.token_stats.snapshot();
    let snap = state.monitor.refresh_usage(true, &cfg, &lb_stats).await;
    let _ = app.emit(EVENT_MONITOR_UPDATED, &snap);
    Ok(snap)
}

pub async fn set_monitor_fast_scan_mode(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    enabled: bool,
) -> Result<MonitorSnapshot, AppError> {
    let st_persist = Arc::clone(state.inner());
    let cfg = spawn_blocking_ipc(move || {
        st_persist.update_config(|g| {
            g.monitor.fast_scan_recent_only = enabled;
            g.clone()
        })
    })
    .await?;
    state.monitor.reset_scan_cache_state();
    let lb_stats = state.token_stats.snapshot();
    let snap = state.monitor.refresh_usage(true, &cfg, &lb_stats).await;
    let _ = app.emit(EVENT_MONITOR_UPDATED, &snap);
    Ok(snap)
}

pub async fn mute_limit_provider(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    provider_id: String,
    muted: bool,
) -> Result<MonitorSnapshot, AppError> {
    let pid = provider_id.trim().to_ascii_lowercase();
    if pid.is_empty() {
        return Err(AppError::Config("providerId 不能为空".into()));
    }
    let st_persist = Arc::clone(state.inner());
    let cfg = spawn_blocking_ipc(move || {
        st_persist.update_config(|g| {
            if muted {
                if !g.monitor.muted_limit_providers.contains(&pid) {
                    g.monitor.muted_limit_providers.push(pid);
                }
            } else {
                g.monitor.muted_limit_providers.retain(|p| p != &pid);
            }
            g.clone()
        })
    })
    .await?;
    let lb_stats = state.token_stats.snapshot();
    let snap = state
        .monitor
        .rebuild_from_cached_sources(&cfg, &lb_stats);
    let _ = app.emit(EVENT_MONITOR_UPDATED, &snap);
    Ok(snap)
}

pub async fn refresh_limits(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    provider_id: Option<String>,
) -> Result<Vec<LimitProviderStatus>, AppError> {
    let stored = state
        .limit_credentials
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    let (enabled_providers, proxy_mode, allow_cred_scan) = {
        let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
        (
            cfg.monitor.enabled_limit_providers.clone(),
            cfg.proxy_mode.clone(),
            cfg.monitor.allow_third_party_cred_scan,
        )
    };
    let prev = state.monitor.get_snapshot().limits;
    let updated = crate::monitor::limits::refresh_all_limits_with_options(
        &stored,
        &prev,
        provider_id.as_deref(),
        &enabled_providers,
        &proxy_mode,
        allow_cred_scan,
    )
    .await;
    state
        .monitor
        .sync_lingoball_today_tokens(state.token_stats.snapshot().today.total_tokens);
    let snap = state.monitor.update_limits(updated.clone());
    let _ = app.emit(EVENT_MONITOR_UPDATED, &snap);
    Ok(updated)
}

pub async fn set_limit_credential(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    provider_id: String,
    secret: String,
    base_url: Option<String>,
) -> Result<Vec<LimitProviderStatus>, AppError> {
    let pid = provider_id.trim().to_ascii_lowercase();
    if pid.is_empty() {
        return Err(AppError::Config("providerId 不能为空".into()));
    }
    let cleaned_secret = secret.trim().to_string();
    let cleaned_url = base_url
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty());

    let stored_snapshot = {
        let mut creds = state
            .limit_credentials
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if cleaned_secret.is_empty() {
            creds.remove(&pid);
        } else {
            creds.insert(
                pid.clone(),
                StoredLimitCredential {
                    secret: cleaned_secret,
                    base_url: cleaned_url,
                    source: "manual".to_string(),
                },
            );
        }
        creds.clone()
    };
    state.persist_limit_credentials()?;

    let (proxy_mode, allow_cred_scan) = {
        let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
        (cfg.proxy_mode.clone(), cfg.monitor.allow_third_party_cred_scan)
    };
    let prev = state.monitor.get_snapshot().limits;
    let updated = crate::monitor::limits::refresh_all_limits_with_options(
        &stored_snapshot,
        &prev,
        Some(pid.as_str()),
        &[],
        &proxy_mode,
        allow_cred_scan,
    )
    .await;
    state
        .monitor
        .sync_lingoball_today_tokens(state.token_stats.snapshot().today.total_tokens);
    let snap = state.monitor.update_limits(updated.clone());
    let _ = app.emit(EVENT_MONITOR_UPDATED, &snap);
    Ok(updated)
}

#[tauri::command]
pub fn update_monitor_config(
    app: AppHandle,
    state: State<'_, Arc<AppRuntimeState>>,
    patch: MonitorConfigPatch,
) -> Result<AppStateSnapshot, AppError> {
    let cfg_snapshot = state.update_config(|cfg| {
        cfg.monitor.apply_patch(patch);
        cfg.clone()
    })?;
    let app_snap = state.snapshot();
    let st = Arc::clone(state.inner());
    let lb_stats = state.token_stats.snapshot();
    let app_bg = app.clone();
    let _ = tauri::async_runtime::spawn_blocking(move || {
        let snap = st
            .monitor
            .rebuild_from_cached_sources(&cfg_snapshot, &lb_stats);
        let _ = app_bg.emit(EVENT_MONITOR_UPDATED, &snap);
    });
    Ok(app_snap)
}

pub async fn export_usage_report(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    format: String,
    period: UsagePeriodKey,
) -> Result<ExportUsageReportResult, AppError> {
    use tauri_plugin_dialog::DialogExt;

    let fmt = format.trim().to_ascii_lowercase();
    let snap = state.monitor.get_snapshot();
    let (ext, filter_name, content) = match fmt.as_str() {
        "csv" => (
            "csv",
            "CSV 表格",
            crate::monitor::export::format_usage_csv(&snap, period),
        ),
        "json" => (
            "json",
            "JSON 数据",
            crate::monitor::export::format_usage_json(&snap, period),
        ),
        "html" => (
            "html",
            "HTML 账单报告",
            crate::monitor::export::format_usage_html(&snap, period),
        ),
        other => {
            return Err(AppError::Config(format!(
                "不支持的导出格式「{}」，仅支持 csv / json / html",
                other
            )))
        }
    };

    let stamp = crate::token_stats::current_local_stamp();
    let default_name = format!("lingohub-usage-{}-{}.{}", period.as_str(), stamp.date, ext);
    let app_for_dialog = app.clone();
    let ext_owned = ext.to_string();
    let filter_owned = filter_name.to_string();

    let picked = tokio::task::spawn_blocking(move || {
        app_for_dialog
            .dialog()
            .file()
            .set_title("导出智枢 AI 用量账单")
            .set_file_name(&default_name)
            .add_filter(&filter_owned, &[ext_owned.as_str()])
            .blocking_save_file()
    })
    .await
    .map_err(|e| AppError::Platform(e.to_string()))?;

    let Some(file_path) = picked else {
        return Ok(ExportUsageReportResult {
            saved_path: None,
            bytes: 0,
        });
    };
    let path_buf = file_path
        .into_path()
        .map_err(|e| AppError::Platform(e.to_string()))?;
    let bytes = content.as_bytes();
    crate::config::atomic_write_bytes(&path_buf, bytes)?;
    Ok(ExportUsageReportResult {
        saved_path: Some(path_buf.display().to_string()),
        bytes: bytes.len(),
    })
}

#[cfg(all(windows, feature = "fusion-p1"))]
#[tauri::command]
pub fn cage_candidate(
    window: tauri::WebviewWindow,
) -> Result<bool, lingo_core::ipc_error::FusionError> {
    crate::monitor::cage::verify_cage_command_window(&window)?;
    Ok(crate::monitor::cage::has_cage_candidate())
}

#[cfg(all(windows, feature = "fusion-p1"))]
pub async fn cage_status_once(
    window: tauri::WebviewWindow,
    state: Arc<AppRuntimeState>,
) -> Result<crate::monitor::cage::CageView, lingo_core::ipc_error::FusionError> {
    crate::monitor::cage::verify_cage_command_window(&window)?;
    let st = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        crate::monitor::cage::query_cage_status_once(&st.cage_coordinator)
    })
    .await
    .map_err(|_| {
        lingo_core::ipc_error::FusionError::new(
            lingo_core::ipc_error::FusionErrorCode::Unavailable,
            "读取本机状态任务异常终止",
            true,
            "retry_later",
        )
    })?
}
