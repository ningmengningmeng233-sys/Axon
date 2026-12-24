use super::{spawn_blocking_ipc, CmdStateExt};
use crate::events::EVENT_BRIDGE_FINGERPRINT_UPDATED;
use crate::mcp::bridge_fingerprint::{BridgePeerProfile, BridgeQuizReport};
use crate::state::AppRuntimeState;
use crate::AppError;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};

pub async fn discover_fingerprint_endpoints(
) -> Result<Vec<crate::fingerprint::DiscoveredEndpoint>, String> {
    tokio::task::spawn_blocking(crate::fingerprint::discover_local_endpoints)
        .await
        .map_err(|e| format!("端点扫描任务异常: {}", e))
}

fn inject_saved_relay_if_needed(
    state: &AppRuntimeState,
    endpoint_id: &Option<String>,
    protocol: &mut String,
    base_url: &mut String,
    api_key: &mut Option<String>,
) {
    let Some(saved_id) = endpoint_id.as_deref().and_then(|s| s.strip_prefix("saved:")) else {
        return;
    };
    let Some(store) = state.secrets_store.as_ref() else {
        return;
    };
    if let Ok(relays) = store.load_saved_relays() {
        if let Some(found) = relays.into_iter().find(|r| r.id == saved_id) {
            if base_url.trim().is_empty() {
                *base_url = found.base_url.clone();
            }
            if protocol.trim().is_empty() || protocol.eq_ignore_ascii_case("auto") {
                *protocol = found.protocol;
            }
            if api_key.as_deref().map(str::trim).unwrap_or("").is_empty()
                && !found.api_key.is_empty()
                && crate::fingerprint::should_inject_saved_relay_key(base_url, &found.base_url)
            {
                *api_key = Some(found.api_key);
            }
        }
    }
}

pub async fn list_fingerprint_models(
    state: Arc<AppRuntimeState>,
    mut request: crate::fingerprint::EndpointModelsRequest,
) -> Result<crate::fingerprint::EndpointModelsResponse, AppError> {
    inject_saved_relay_if_needed(
        state.inner(),
        &request.endpoint_id,
        &mut request.protocol,
        &mut request.base_url,
        &mut request.api_key,
    );
    let proxy_mode = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .proxy_mode
        .clone();
    crate::fingerprint::list_endpoint_models_with_proxy(request, &proxy_mode).await
}

pub async fn list_fingerprint_baselines(
    state: Arc<AppRuntimeState>,
) -> Result<Vec<crate::fingerprint::FingerprintBaseline>, AppError> {
    spawn_blocking_ipc(move || {
        Ok(match state.paths.as_ref() {
            Some(paths) => crate::fingerprint::load_baselines(&paths.root),
            None => Vec::new(),
        })
    })
    .await
}

pub async fn run_model_fingerprint(
    state: Arc<AppRuntimeState>,
    mut request: crate::fingerprint::FingerprintProbeRequest,
) -> Result<crate::fingerprint::FingerprintReport, AppError> {
    inject_saved_relay_if_needed(
        state.inner(),
        &request.endpoint_id,
        &mut request.protocol,
        &mut request.base_url,
        &mut request.api_key,
    );
    if request.proxy_mode.is_none() {
        request.proxy_mode = Some(
            state
                .config
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .proxy_mode
                .clone(),
        );
    }
    let data_dir = state
        .paths
        .as_ref()
        .map(|p| p.root.clone())
        .unwrap_or_else(std::env::temp_dir);
    crate::fingerprint::run_fingerprint_probe(&data_dir, request).await
}

pub async fn run_model_speed_test(
    state: Arc<AppRuntimeState>,
    mut req: crate::fingerprint::SpeedTestRequest,
) -> Result<crate::fingerprint::SpeedTestReport, String> {
    inject_saved_relay_if_needed(
        state.inner(),
        &req.endpoint_id,
        &mut req.protocol,
        &mut req.base_url,
        &mut req.api_key,
    );
    if req.proxy_mode.is_none() {
        req.proxy_mode = Some(
            state
                .config
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .proxy_mode
                .clone(),
        );
    }
    crate::fingerprint::run_speed_test(req)
        .await
        .map_err(|e| e.to_string())
}

pub async fn save_fingerprint_baseline(
    state: Arc<AppRuntimeState>,
    name: String,
    report: crate::fingerprint::FingerprintReport,
) -> Result<crate::fingerprint::FingerprintBaseline, AppError> {
    spawn_blocking_ipc(move || {
        let data_dir = state
            .paths
            .as_ref()
            .map(|p| p.root.clone())
            .ok_or_else(|| AppError::Config("便携数据目录未就绪".into()))?;
        crate::fingerprint::save_baseline(&data_dir, name, &report)
    })
    .await
}

pub async fn delete_fingerprint_baseline(
    state: Arc<AppRuntimeState>,
    baseline_id: String,
) -> Result<Vec<crate::fingerprint::FingerprintBaseline>, AppError> {
    spawn_blocking_ipc(move || {
        let data_dir = state
            .paths
            .as_ref()
            .map(|p| p.root.clone())
            .ok_or_else(|| AppError::Config("便携数据目录未就绪".into()))?;
        crate::fingerprint::delete_baseline(&data_dir, &baseline_id)
    })
    .await
}

pub async fn check_fingerprint_endpoints_health(
    state: Arc<AppRuntimeState>,
    force: Option<bool>,
) -> Result<Vec<crate::fingerprint::EndpointHealthResult>, String> {
    let data_dir = state.paths.as_ref().map(|p| p.root.clone());
    let proxy_mode = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .proxy_mode
        .clone();
    Ok(
        crate::fingerprint::check_endpoints_health_with_proxy(
            data_dir.as_deref(),
            force.unwrap_or(false),
            &proxy_mode,
        )
        .await,
    )
}

pub async fn get_bridge_peers(
    state: Arc<AppRuntimeState>,
) -> Result<Vec<BridgePeerProfile>, String> {
    Ok(state.bridge_fp.list_peers())
}

#[tauri::command]
pub fn get_bridge_quiz_prompt(
    state: State<'_, Arc<AppRuntimeState>>,
    target_name: Option<String>,
) -> String {
    let name = target_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("远端云电脑 AI");
    state.bridge_fp.generate_quiz_prompt(name)
}

pub async fn evaluate_bridge_quiz(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    peer_name: String,
    raw_answer: String,
) -> Result<BridgeQuizReport, String> {
    let engine = Arc::clone(&state.bridge_fp);
    let name = peer_name.trim().to_string();
    let report = tokio::task::spawn_blocking(move || {
        engine.evaluate_quiz(&name, &raw_answer, "manual_paste")
    })
    .await
    .map_err(|e| format!("盲测研判任务异常: {}", e))??;
    let _ = app.emit(EVENT_BRIDGE_FINGERPRINT_UPDATED, ());
    Ok(report)
}

pub async fn list_bridge_quiz_reports(
    state: Arc<AppRuntimeState>,
) -> Result<Vec<BridgeQuizReport>, String> {
    Ok(state.bridge_fp.list_reports())
}
