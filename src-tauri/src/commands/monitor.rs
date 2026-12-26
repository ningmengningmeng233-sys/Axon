use super::spawn_blocking_ipc;
use crate::config::{
    sanitize_custom_api_plans, sanitize_custom_plan_id, CustomApiPlanConfig, MonitorConfigPatch,
    StoredLimitCredential, UsagePeriodKey, MAX_CUSTOM_API_PLANS, MAX_CUSTOM_PLAN_EXTRA_HEADERS,
};
use crate::dto::{AppStateSnapshot, ExportUsageReportResult};
use crate::events::EVENT_MONITOR_UPDATED;
use crate::monitor::limits::custom_plans::{
    parse_curl_to_plan_draft, test_custom_api_plan_probe, validate_plan_probe_url,
    CustomPlanTestResult, ParsedCurlDraft,
};
use crate::monitor::{LimitProviderStatus, MonitorSnapshot};
use crate::state::AppRuntimeState;
use crate::token_stats::TokenStatsSnapshot;
use crate::AppError;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};

/// 前端展示用自定义 API Plan 视图（绝不包含明文凭据）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomApiPlanView {
    pub plan: CustomApiPlanConfig,
    pub has_secret: bool,
}

pub fn get_token_stats(state: State<'_, Arc<AppRuntimeState>>) -> TokenStatsSnapshot {
    state.token_stats.snapshot()
}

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
    let st_persist = Arc::clone(&state);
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
    let st_persist = Arc::clone(&state);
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
    let (enabled_providers, proxy_mode, allow_cred_scan, custom_plans) = {
        let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
        (
            cfg.monitor.enabled_limit_providers.clone(),
            cfg.proxy_mode.clone(),
            cfg.monitor.allow_third_party_cred_scan,
            cfg.monitor.custom_api_plans.clone(),
        )
    };
    let prev = state.monitor.get_snapshot().limits;
    let pushed_plans = state.monitor.list_pushed_plan_limits();
    let ticket = state.monitor.begin_limits_refresh(provider_id.as_deref());
    let updated = crate::monitor::limits::refresh_all_limits_with_plans(
        &stored,
        &prev,
        provider_id.as_deref(),
        &enabled_providers,
        &proxy_mode,
        allow_cred_scan,
        &custom_plans,
        &pushed_plans,
    )
    .await;
    let latest_custom_plans = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .monitor
        .custom_api_plans
        .clone();
    state
        .monitor
        .sync_lingoball_today_tokens(state.token_stats.snapshot().today.total_tokens);
    let snap = state
        .monitor
        .commit_limits_refresh(&ticket, updated, &latest_custom_plans);
    let _ = app.emit(EVENT_MONITOR_UPDATED, &snap);
    Ok(snap.limits)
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
    state.monitor.invalidate_provider_generation(&pid);

    let (proxy_mode, allow_cred_scan, custom_plans) = {
        let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
        (
            cfg.proxy_mode.clone(),
            cfg.monitor.allow_third_party_cred_scan,
            cfg.monitor.custom_api_plans.clone(),
        )
    };
    let prev = state.monitor.get_snapshot().limits;
    let pushed_plans = state.monitor.list_pushed_plan_limits();
    let ticket = state.monitor.begin_limits_refresh(Some(pid.as_str()));
    let updated = crate::monitor::limits::refresh_all_limits_with_plans(
        &stored_snapshot,
        &prev,
        Some(pid.as_str()),
        &[],
        &proxy_mode,
        allow_cred_scan,
        &custom_plans,
        &pushed_plans,
    )
    .await;
    let latest_custom_plans = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .monitor
        .custom_api_plans
        .clone();
    state
        .monitor
        .sync_lingoball_today_tokens(state.token_stats.snapshot().today.total_tokens);
    let snap = state
        .monitor
        .commit_limits_refresh(&ticket, updated, &latest_custom_plans);
    let _ = app.emit(EVENT_MONITOR_UPDATED, &snap);
    Ok(snap.limits)
}

pub fn list_custom_api_plans(state: State<'_, Arc<AppRuntimeState>>) -> Vec<CustomApiPlanView> {
    let plans = {
        let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
        cfg.monitor.custom_api_plans.clone()
    };
    let creds = state
        .limit_credentials
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    plans
        .into_iter()
        .map(|plan| {
            let has_secret = creds
                .get(&plan.id)
                .is_some_and(|c| !c.secret.trim().is_empty());
            CustomApiPlanView { plan, has_secret }
        })
        .collect()
}

fn merge_curl_draft_into_plan(
    plan: &mut CustomApiPlanConfig,
    draft: ParsedCurlDraft,
    explicit_secret: Option<String>,
    clear_secret: bool,
) -> Option<String> {
    let url_was_empty = plan.endpoint_url.trim().is_empty();
    if url_was_empty {
        plan.endpoint_url = draft.endpoint_url;
    }
    if plan.label.trim().is_empty() {
        plan.label = draft.suggested_label;
    }
    if url_was_empty || plan.http_method.trim().is_empty() {
        plan.http_method = draft.http_method;
    }
    if url_was_empty
        || plan.auth_kind.trim().is_empty()
        || (plan.auth_kind.eq_ignore_ascii_case("bearer")
            && !draft.auth_kind.eq_ignore_ascii_case("bearer")
            && explicit_secret.is_none())
    {
        plan.auth_kind = draft.auth_kind;
    }
    if plan
        .auth_header
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .is_empty()
        && draft.auth_header.is_some()
    {
        plan.auth_header = draft.auth_header;
    }
    for (k, v) in draft.extra_headers {
        if plan.extra_headers.len() >= MAX_CUSTOM_PLAN_EXTRA_HEADERS {
            break;
        }
        let exists = plan
            .extra_headers
            .keys()
            .any(|existing| existing.eq_ignore_ascii_case(&k));
        if !exists {
            plan.extra_headers.insert(k, v);
        }
    }
    if plan
        .request_body
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .is_empty()
    {
        plan.request_body = draft.request_body;
    }

    if clear_secret {
        None
    } else if explicit_secret.is_some() {
        explicit_secret
    } else {
        draft
            .secret
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }
}

fn prepare_custom_api_plan_for_save(
    mut plan: CustomApiPlanConfig,
    secret: Option<String>,
    clear_secret: bool,
    curl_text: Option<&str>,
) -> Result<(CustomApiPlanConfig, Option<String>), AppError> {
    let explicit_secret = secret
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let effective_secret = if let Some(raw_curl) = curl_text.map(str::trim).filter(|s| !s.is_empty())
    {
        let draft = parse_curl_to_plan_draft(raw_curl).map_err(AppError::Config)?;
        merge_curl_draft_into_plan(&mut plan, draft, explicit_secret, clear_secret)
    } else if clear_secret {
        None
    } else {
        explicit_secret
    };

    let raw_mode = plan.mode.trim().to_ascii_lowercase();
    if raw_mode != "browser_push" {
        let validated_url = validate_plan_probe_url(&plan.endpoint_url).map_err(AppError::Config)?;
        plan.endpoint_url = validated_url;
    }

    let clean_plan = plan.sanitized().ok_or_else(|| {
        AppError::Config(
            "套餐 ID 无效：必须以 plan- 或 webplan- 开头（仅允许小写字母、数字、-、_，最多 48 字符）"
                .into(),
        )
    })?;

    if clean_plan.mode != "browser_push" {
        validate_plan_probe_url(&clean_plan.endpoint_url).map_err(AppError::Config)?;
    }

    Ok((clean_plan, effective_secret))
}

struct SavedPlanTxOutput {
    custom_plans: Vec<CustomApiPlanConfig>,
    proxy_mode: crate::config::ProxyMode,
    allow_cred_scan: bool,
    stored_snapshot: std::collections::HashMap<String, StoredLimitCredential>,
}

trait CustomPlanTxStore {
    fn read_custom_api_plans(&self) -> Vec<CustomApiPlanConfig>;

    fn try_update_config<R>(
        &self,
        mutate: impl FnOnce(&mut crate::config::AppConfig) -> Result<R, AppError>,
    ) -> Result<R, AppError>;

    fn limit_credentials(
        &self,
    ) -> &std::sync::Mutex<std::collections::HashMap<String, StoredLimitCredential>>;

    fn persist_limit_credentials(&self) -> Result<(), AppError>;
}

impl CustomPlanTxStore for AppRuntimeState {
    fn read_custom_api_plans(&self) -> Vec<CustomApiPlanConfig> {
        self.config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .monitor
            .custom_api_plans
            .clone()
    }

    fn try_update_config<R>(
        &self,
        mutate: impl FnOnce(&mut crate::config::AppConfig) -> Result<R, AppError>,
    ) -> Result<R, AppError> {
        AppRuntimeState::try_update_config(self, mutate)
    }

    fn limit_credentials(
        &self,
    ) -> &std::sync::Mutex<std::collections::HashMap<String, StoredLimitCredential>> {
        &self.limit_credentials
    }

    fn persist_limit_credentials(&self) -> Result<(), AppError> {
        AppRuntimeState::persist_limit_credentials(self)
    }
}

fn rollback_plan_entry(
    plans: &mut Vec<CustomApiPlanConfig>,
    plan_id: &str,
    prev_entry: Option<(usize, CustomApiPlanConfig)>,
) {
    match prev_entry {
        Some((idx, old_plan)) => {
            if let Some(existing) = plans.iter_mut().find(|p| p.id == plan_id) {
                *existing = old_plan;
            } else {
                let insert_at = idx.min(plans.len());
                plans.insert(insert_at, old_plan);
            }
        }
        None => {
            plans.retain(|p| p.id != plan_id);
        }
    }
    *plans = sanitize_custom_api_plans(std::mem::take(plans));
}

fn restore_limit_credential(
    creds_lock: &std::sync::Mutex<std::collections::HashMap<String, StoredLimitCredential>>,
    plan_id: &str,
    prev_cred: Option<StoredLimitCredential>,
) {
    let mut creds = creds_lock.lock().unwrap_or_else(|p| p.into_inner());
    match prev_cred {
        Some(old_cred) => {
            creds.insert(plan_id.to_string(), old_cred);
        }
        None => {
            creds.remove(plan_id);
        }
    }
}

fn commit_custom_plan_save_tx<S: CustomPlanTxStore>(
    store: &S,
    clean_plan: CustomApiPlanConfig,
    effective_secret: Option<String>,
    should_clear: bool,
) -> Result<SavedPlanTxOutput, AppError> {
    let plan_id = clean_plan.id.clone();
    let (prev_entry, custom_plans, proxy_mode, allow_cred_scan) = store.try_update_config(|cfg| {
        let prev_entry = cfg
            .monitor
            .custom_api_plans
            .iter()
            .position(|p| p.id == clean_plan.id)
            .map(|idx| (idx, cfg.monitor.custom_api_plans[idx].clone()));
        if let Some((idx, _)) = prev_entry {
            cfg.monitor.custom_api_plans[idx] = clean_plan;
        } else {
            if cfg.monitor.custom_api_plans.len() >= MAX_CUSTOM_API_PLANS {
                return Err(AppError::Config(format!(
                    "自定义套餐数量已达上限（最多 {} 个）",
                    MAX_CUSTOM_API_PLANS
                )));
            }
            cfg.monitor.custom_api_plans.push(clean_plan);
        }
        cfg.monitor.custom_api_plans =
            sanitize_custom_api_plans(std::mem::take(&mut cfg.monitor.custom_api_plans));
        Ok((
            prev_entry,
            cfg.monitor.custom_api_plans.clone(),
            cfg.proxy_mode.clone(),
            cfg.monitor.allow_third_party_cred_scan,
        ))
    })?;

    let (creds_dirty, prev_cred, stored_snapshot) = {
        let mut creds = store
            .limit_credentials()
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let (dirty, prev) = if should_clear {
            let prev = creds.remove(&plan_id);
            (prev.is_some(), prev)
        } else if let Some(sec) = effective_secret {
            let prev = creds.insert(
                plan_id.clone(),
                StoredLimitCredential {
                    secret: sec,
                    base_url: None,
                    source: "custom_plan".to_string(),
                },
            );
            (true, prev)
        } else {
            (false, None)
        };
        (dirty, prev, creds.clone())
    };

    if creds_dirty {
        if let Err(cred_err) = store.persist_limit_credentials() {
            restore_limit_credential(store.limit_credentials(), &plan_id, prev_cred);
            let rb_res = store.try_update_config(|cfg| {
                rollback_plan_entry(&mut cfg.monitor.custom_api_plans, &plan_id, prev_entry);
                Ok(())
            });
            return match rb_res {
                Ok(()) => Err(cred_err),
                Err(rb_err) => Err(AppError::Io(format!(
                    "{}（配置回滚也失败: {}）",
                    cred_err, rb_err
                ))),
            };
        }
    }

    Ok(SavedPlanTxOutput {
        custom_plans,
        proxy_mode,
        allow_cred_scan,
        stored_snapshot,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResolvedPlanDeleteTarget {
    DirectConfig,
    BrowserPush,
}

fn parse_explicit_delete_source(raw: Option<&str>) -> Result<Option<ResolvedPlanDeleteTarget>, AppError> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    match trimmed.to_ascii_lowercase().as_str() {
        "custom_plan" | "direct" | "manual" | "config" => {
            Ok(Some(ResolvedPlanDeleteTarget::DirectConfig))
        }
        "browser_push" | "web" | "pushed" => Ok(Some(ResolvedPlanDeleteTarget::BrowserPush)),
        other => Err(AppError::Config(format!(
            "不支持的套餐删除来源「{}」，仅支持 custom_plan 或 browser_push",
            other
        ))),
    }
}

fn commit_custom_plan_delete_tx<S: CustomPlanTxStore>(
    store: &S,
    norm_id: &str,
) -> Result<Vec<CustomApiPlanConfig>, AppError> {
    let (prev_entry, next_plans) = store.try_update_config(|cfg| {
        let prev_entry = cfg
            .monitor
            .custom_api_plans
            .iter()
            .position(|p| p.id == norm_id && !p.mode.eq_ignore_ascii_case("browser_push"))
            .map(|idx| (idx, cfg.monitor.custom_api_plans[idx].clone()));
        cfg.monitor
            .custom_api_plans
            .retain(|p| !(p.id == norm_id && !p.mode.eq_ignore_ascii_case("browser_push")));
        Ok((prev_entry, cfg.monitor.custom_api_plans.clone()))
    })?;

    let prev_cred = {
        let mut creds = store
            .limit_credentials()
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        creds.remove(norm_id)
    };

    if prev_cred.is_some() {
        if let Err(cred_err) = store.persist_limit_credentials() {
            restore_limit_credential(store.limit_credentials(), norm_id, prev_cred);
            let rb_res = store.try_update_config(|cfg| {
                rollback_plan_entry(&mut cfg.monitor.custom_api_plans, norm_id, prev_entry);
                Ok(())
            });
            return match rb_res {
                Ok(()) => Err(cred_err),
                Err(rb_err) => Err(AppError::Io(format!(
                    "{}（配置回滚也失败: {}）",
                    cred_err, rb_err
                ))),
            };
        }
    }

    Ok(next_plans)
}

pub async fn save_custom_api_plan(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    plan: CustomApiPlanConfig,
    secret: Option<String>,
    clear_secret: Option<bool>,
    curl_text: Option<String>,
) -> Result<Vec<LimitProviderStatus>, AppError> {
    let should_clear = clear_secret.unwrap_or(false);
    let (clean_plan, effective_secret) =
        prepare_custom_api_plan_for_save(plan, secret, should_clear, curl_text.as_deref())?;
    let plan_id = clean_plan.id.clone();

    let st_tx = Arc::clone(&state);
    let tx_out = spawn_blocking_ipc(move || {
        commit_custom_plan_save_tx(st_tx.as_ref(), clean_plan, effective_secret, should_clear)
    })
    .await?;

    state.monitor.invalidate_provider_generation(&plan_id);
    state
        .monitor
        .sync_configured_custom_plans(&tx_out.custom_plans);

    let prev = state.monitor.get_snapshot().limits;
    let pushed_plans = state.monitor.list_pushed_plan_limits();
    let ticket = state.monitor.begin_limits_refresh(Some(plan_id.as_str()));
    let updated = crate::monitor::limits::refresh_all_limits_with_plans(
        &tx_out.stored_snapshot,
        &prev,
        Some(plan_id.as_str()),
        &[],
        &tx_out.proxy_mode,
        tx_out.allow_cred_scan,
        &tx_out.custom_plans,
        &pushed_plans,
    )
    .await;
    let latest_custom_plans = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .monitor
        .custom_api_plans
        .clone();
    state
        .monitor
        .sync_lingoball_today_tokens(state.token_stats.snapshot().today.total_tokens);
    let snap = state
        .monitor
        .commit_limits_refresh(&ticket, updated, &latest_custom_plans);
    let _ = app.emit(EVENT_MONITOR_UPDATED, &snap);
    Ok(snap.limits)
}

fn delete_custom_api_plan_with_source<S: CustomPlanTxStore>(
    store: &S,
    monitor: &crate::monitor::MonitorEngine,
    plan_id: &str,
    source: Option<&str>,
    binding_id: Option<&str>,
) -> Result<MonitorSnapshot, AppError> {
    let norm_id = sanitize_custom_plan_id(plan_id).ok_or_else(|| {
        AppError::Config("仅允许删除 webplan- 或 plan- 前缀的自定义套餐".into())
    })?;
    let clean_binding_id = binding_id.map(str::trim).filter(|s| !s.is_empty());
    let explicit_target = parse_explicit_delete_source(source)?;

    let current_plans = store.read_custom_api_plans();
    let has_direct_config = current_plans
        .iter()
        .any(|p| p.id == norm_id && !p.mode.eq_ignore_ascii_case("browser_push"))
        || store
            .limit_credentials()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains_key(&norm_id);
    let configured_bp_plan = current_plans
        .iter()
        .find(|p| p.id == norm_id && p.mode.eq_ignore_ascii_case("browser_push"))
        .cloned();
    let has_web_pushed = monitor.pushed_store().has_active_provider(&norm_id);
    let has_browser_push = has_web_pushed || configured_bp_plan.is_some();

    let resolved_target = match (explicit_target, clean_binding_id) {
        (Some(t), _) => t,
        (None, Some(_)) => ResolvedPlanDeleteTarget::BrowserPush,
        (None, None) => match (has_direct_config, has_browser_push) {
            (true, true) => {
                return Err(AppError::Config(format!(
                    "套餐 ID「{}」同时存在直连探针配置与网页桥同步记录，请显式指定删除来源（custom_plan 或 browser_push）以避免误删配置或密钥",
                    norm_id
                )));
            }
            (true, false) => ResolvedPlanDeleteTarget::DirectConfig,
            (false, true) => ResolvedPlanDeleteTarget::BrowserPush,
            (false, false) => {
                monitor.invalidate_provider_generation(&norm_id);
                monitor.sync_configured_custom_plans(&current_plans);
                let mut remaining = monitor.get_snapshot().limits;
                remaining.retain(|l| l.id != norm_id);
                return Ok(monitor.update_limits(remaining));
            }
        },
    };

    match resolved_target {
        ResolvedPlanDeleteTarget::DirectConfig => {
            let next_plans = commit_custom_plan_delete_tx(store, &norm_id)?;
            monitor.invalidate_provider_generation(&norm_id);
            monitor.sync_configured_custom_plans(&next_plans);

            let mut remaining = monitor.get_snapshot().limits;
            remaining.retain(|l| !(l.id == norm_id && l.credential_source != "browser_push"));
            Ok(monitor.update_limits(remaining))
        }
        ResolvedPlanDeleteTarget::BrowserPush => {
            let fallback_origin = configured_bp_plan
                .as_ref()
                .map(|p| p.endpoint_url.as_str())
                .filter(|s| !s.trim().is_empty());
            // 先落盘撤销墓碑并移除活动网页绑定（若写盘失败直接返回错误，绝不误改配置或吞错）
            let (_, _snap_after_revoke) = monitor.revoke_pushed_plan_binding(
                &norm_id,
                clean_binding_id,
                fallback_origin,
            )?;

            // 若配置表中存在仅用于 browser_push 的等待占位项，一并清理（绝不触碰同 ID 的直连探针配置与凭据！）
            let next_plans = if configured_bp_plan.is_some() {
                store.try_update_config(|cfg| {
                    cfg.monitor
                        .custom_api_plans
                        .retain(|p| !(p.id == norm_id && p.mode.eq_ignore_ascii_case("browser_push")));
                    Ok(cfg.monitor.custom_api_plans.clone())
                })?
            } else {
                current_plans
            };

            monitor.sync_configured_custom_plans(&next_plans);
            let mut remaining = monitor.get_snapshot().limits;
            remaining.retain(|l| !(l.id == norm_id && l.credential_source == "browser_push"));
            Ok(monitor.update_limits(remaining))
        }
    }
}

#[cfg(test)]
fn delete_custom_api_plan_inner<S: CustomPlanTxStore>(
    store: &S,
    monitor: &crate::monitor::MonitorEngine,
    plan_id: &str,
) -> Result<MonitorSnapshot, AppError> {
    delete_custom_api_plan_with_source(store, monitor, plan_id, None, None)
}

pub async fn delete_custom_api_plan(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    plan_id: String,
    source: Option<String>,
    binding_id: Option<String>,
) -> Result<Vec<LimitProviderStatus>, AppError> {
    let st_tx = Arc::clone(&state);
    let snap = spawn_blocking_ipc(move || {
        delete_custom_api_plan_with_source(
            st_tx.as_ref(),
            st_tx.monitor.as_ref(),
            &plan_id,
            source.as_deref(),
            binding_id.as_deref(),
        )
    })
    .await?;
    let _ = app.emit(EVENT_MONITOR_UPDATED, &snap);
    Ok(snap.limits)
}

pub async fn test_custom_api_plan(
    state: Arc<AppRuntimeState>,
    plan: CustomApiPlanConfig,
    secret: Option<String>,
    curl_text: Option<String>,
) -> Result<CustomPlanTestResult, AppError> {
    let explicit_secret = secret
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let curl_clean = curl_text
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let curl_has_secret = curl_clean
        .and_then(|c| parse_curl_to_plan_draft(c).ok())
        .and_then(|d| d.secret)
        .is_some_and(|s| !s.trim().is_empty());

    let effective_secret = if explicit_secret.is_some() {
        explicit_secret
    } else if curl_has_secret {
        None
    } else {
        sanitize_custom_plan_id(&plan.id).and_then(|norm_id| {
            state
                .limit_credentials
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(&norm_id)
                .map(|c| c.secret.trim().to_string())
                .filter(|s| !s.is_empty())
        })
    };

    let proxy_mode = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .proxy_mode
        .clone();

    let res = test_custom_api_plan_probe(
        &plan,
        effective_secret.as_deref(),
        curl_clean,
        &proxy_mode,
    )
    .await;
    Ok(res)
}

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
    let st = Arc::clone(&state);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepare_custom_api_plan_merges_curl_and_isolates_secret() {
        let base_plan = CustomApiPlanConfig {
            id: "plan-sf-demo".into(),
            ..Default::default()
        };
        let curl = r#"curl 'https://api.siliconflow.cn/v1/user/info' -H 'Authorization: Bearer sk-secret-12345' -H 'Accept: application/json'"#;

        let (clean, sec) =
            prepare_custom_api_plan_for_save(base_plan, None, false, Some(curl)).expect("save ok");
        assert_eq!(clean.id, "plan-sf-demo");
        assert_eq!(clean.endpoint_url, "https://api.siliconflow.cn/v1/user/info");
        assert_eq!(clean.auth_kind, "bearer");
        assert_eq!(sec.as_deref(), Some("sk-secret-12345"));
        assert!(!clean.extra_headers.contains_key("Authorization"));

        // Serialized view must never contain raw secret
        let view = CustomApiPlanView {
            plan: clean,
            has_secret: sec.is_some(),
        };
        let serialized = serde_json::to_string(&view).unwrap();
        assert!(!serialized.contains("sk-secret-12345"));
        assert!(serialized.contains("\"has_secret\":true"));
    }

    #[test]
    fn prepare_custom_api_plan_enforces_id_and_ssrf_guard() {
        // Reject built-in provider ID
        let bad_id = CustomApiPlanConfig {
            id: "claude".into(),
            endpoint_url: "https://api.example.com/quota".into(),
            ..Default::default()
        };
        assert!(prepare_custom_api_plan_for_save(bad_id, None, false, None).is_err());

        // Reject private / metadata SSRF URL for auto/json mode
        for bad_url in [
            "http://169.254.169.254/latest/meta-data",
            "https://192.168.1.1/status",
            "file:///etc/passwd",
        ] {
            let ssrf = CustomApiPlanConfig {
                id: "plan-ssrf".into(),
                mode: "auto".into(),
                endpoint_url: bad_url.into(),
                ..Default::default()
            };
            assert!(
                prepare_custom_api_plan_for_save(ssrf, None, false, None).is_err(),
                "expected SSRF rejection for {}",
                bad_url
            );
        }

        // browser_push mode allows empty or console URL without probe SSRF requirement
        let bp = CustomApiPlanConfig {
            id: "webplan-opendesign".into(),
            label: "OpenDesign Cloud".into(),
            mode: "browser_push".into(),
            endpoint_url: String::new(),
            ..Default::default()
        };
        let (clean, sec) = prepare_custom_api_plan_for_save(bp, None, true, None).expect("bp ok");
        assert_eq!(clean.id, "webplan-opendesign");
        assert_eq!(clean.mode, "browser_push");
        assert!(sec.is_none());
    }

    struct MockTxStore {
        cfg: std::sync::Mutex<crate::config::AppConfig>,
        creds: std::sync::Mutex<std::collections::HashMap<String, StoredLimitCredential>>,
        fail_cfg: std::sync::atomic::AtomicBool,
        fail_cred_persist: std::sync::atomic::AtomicBool,
        cred_persist_calls: std::sync::atomic::AtomicUsize,
    }

    impl MockTxStore {
        fn new() -> Self {
            Self {
                cfg: std::sync::Mutex::new(crate::config::AppConfig::default()),
                creds: std::sync::Mutex::new(std::collections::HashMap::new()),
                fail_cfg: std::sync::atomic::AtomicBool::new(false),
                fail_cred_persist: std::sync::atomic::AtomicBool::new(false),
                cred_persist_calls: std::sync::atomic::AtomicUsize::new(0),
            }
        }
    }

    impl CustomPlanTxStore for MockTxStore {
        fn read_custom_api_plans(&self) -> Vec<CustomApiPlanConfig> {
            self.cfg.lock().unwrap().monitor.custom_api_plans.clone()
        }

        fn try_update_config<R>(
            &self,
            mutate: impl FnOnce(&mut crate::config::AppConfig) -> Result<R, AppError>,
        ) -> Result<R, AppError> {
            if self.fail_cfg.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(AppError::Io("simulated config write failure".into()));
            }
            let mut g = self.cfg.lock().unwrap();
            let mut next = g.clone();
            let out = mutate(&mut next)?;
            *g = next;
            Ok(out)
        }

        fn limit_credentials(
            &self,
        ) -> &std::sync::Mutex<std::collections::HashMap<String, StoredLimitCredential>> {
            &self.creds
        }

        fn persist_limit_credentials(&self) -> Result<(), AppError> {
            self.cred_persist_calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if self
                .fail_cred_persist
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                return Err(AppError::Io("simulated secrets.enc write failure".into()));
            }
            Ok(())
        }
    }

    #[test]
    fn custom_plan_save_and_delete_tx_rolls_back_atomically_on_credential_persist_failure() {
        use std::sync::atomic::Ordering;

        let store = MockTxStore::new();

        // 1. New plan save fails on credential persist -> config & creds both rolled back cleanly
        store.fail_cred_persist.store(true, Ordering::Relaxed);
        let new_plan = CustomApiPlanConfig {
            id: "plan-alpha".into(),
            label: "Alpha".into(),
            endpoint_url: "https://api.example.com/v1/quota".into(),
            ..Default::default()
        };
        let err = commit_custom_plan_save_tx(
            &store,
            new_plan.clone(),
            Some("sk-alpha-1".into()),
            false,
        )
        .err()
        .expect("expected cred persist failure");
        assert!(err.to_string().contains("secrets.enc"));
        assert!(store.cfg.lock().unwrap().monitor.custom_api_plans.is_empty());
        assert!(!store.creds.lock().unwrap().contains_key("plan-alpha"));

        // 2. Successful initial save commits both config and encrypted credential
        store.fail_cred_persist.store(false, Ordering::Relaxed);
        let out = commit_custom_plan_save_tx(&store, new_plan, Some("sk-alpha-1".into()), false)
            .expect("initial save ok");
        assert_eq!(out.custom_plans.len(), 1);
        assert_eq!(out.custom_plans[0].label, "Alpha");
        assert_eq!(
            store.creds.lock().unwrap().get("plan-alpha").map(|c| c.secret.as_str()),
            Some("sk-alpha-1")
        );

        // 3. Updating existing plan fails on credential persist -> old plan & old secret restored
        store.fail_cred_persist.store(true, Ordering::Relaxed);
        let updated_plan = CustomApiPlanConfig {
            id: "plan-alpha".into(),
            label: "Alpha Renamed".into(),
            endpoint_url: "https://api.example.com/v2/quota".into(),
            ..Default::default()
        };
        assert!(commit_custom_plan_save_tx(
            &store,
            updated_plan,
            Some("sk-alpha-2".into()),
            false,
        )
        .is_err());
        {
            let cfg = store.cfg.lock().unwrap();
            assert_eq!(cfg.monitor.custom_api_plans.len(), 1);
            assert_eq!(cfg.monitor.custom_api_plans[0].label, "Alpha");
            assert_eq!(
                cfg.monitor.custom_api_plans[0].endpoint_url,
                "https://api.example.com/v1/quota"
            );
        }
        assert_eq!(
            store.creds.lock().unwrap().get("plan-alpha").map(|c| c.secret.as_str()),
            Some("sk-alpha-1")
        );

        // 4. Delete fails on credential persist -> deleted plan & secret both restored (no orphan)
        assert!(commit_custom_plan_delete_tx(&store, "plan-alpha").is_err());
        assert_eq!(store.cfg.lock().unwrap().monitor.custom_api_plans.len(), 1);
        assert_eq!(
            store.creds.lock().unwrap().get("plan-alpha").map(|c| c.secret.as_str()),
            Some("sk-alpha-1")
        );

        // 5. Config write failure never touches credential persistence
        let calls_before = store.cred_persist_calls.load(Ordering::Relaxed);
        store.fail_cred_persist.store(false, Ordering::Relaxed);
        store.fail_cfg.store(true, Ordering::Relaxed);
        let beta = CustomApiPlanConfig {
            id: "plan-beta".into(),
            label: "Beta".into(),
            endpoint_url: "https://api.example.com/beta".into(),
            ..Default::default()
        };
        assert!(commit_custom_plan_save_tx(&store, beta, Some("sk-beta".into()), false).is_err());
        assert_eq!(store.cred_persist_calls.load(Ordering::Relaxed), calls_before);
        assert!(!store.creds.lock().unwrap().contains_key("plan-beta"));

        // 6. Happy-path delete removes both config and credential cleanly
        store.fail_cfg.store(false, Ordering::Relaxed);
        commit_custom_plan_delete_tx(&store, "plan-alpha").expect("delete ok");
        assert!(store.cfg.lock().unwrap().monitor.custom_api_plans.is_empty());
        assert!(!store.creds.lock().unwrap().contains_key("plan-alpha"));
    }

    #[test]
    fn delete_custom_api_plan_removes_pure_webplan_from_limits_and_persisted_disk() {
        let dir = tempfile::tempdir().expect("tempdir");
        let data_dir = dir.path().to_path_buf();
        let store = MockTxStore::new();
        assert!(store.cfg.lock().unwrap().monitor.custom_api_plans.is_empty());

        let engine = crate::monitor::MonitorEngine::new(
            None,
            Some(data_dir.clone()),
            None,
            crate::config::CurrencyCode::CNY,
        );

        let pushed = LimitProviderStatus {
            id: "webplan-opendesign".into(),
            label: "OpenDesign Cloud".into(),
            status: "ok".into(),
            plan_label: Some("Plus".into()),
            windows: vec![crate::monitor::LimitWindowItem {
                label: "7天窗口".into(),
                used_percent: 35.0,
                remaining_percent: 65.0,
                reset_at_unix: None,
                reset_text: String::new(),
                balance_text: Some("$6.75".into()),
                burn_rate_per_hour: None,
            }],
            error_message: None,
            updated_at_ms: 1_700_000_000_000,
            has_credential: true,
            credential_source: "browser_push".into(),
            unavailable_reason: None,
            billing_mode: "subscription".into(),
            native_balance: Some(6.75),
            native_currency: Some("USD".into()),
            console_url: Some("https://open-design.ai/cloud/dashboard?workspaceId=ws1".into()),
            cred_fingerprint: None,
        };
        engine.upsert_pushed_plan_limit(pushed).expect("upsert");
        assert!(data_dir.join("pushed_plans.json").is_file());
        assert!(engine
            .get_snapshot()
            .limits
            .iter()
            .any(|l| l.id == "webplan-opendesign"));

        // Built-in provider IDs must still be rejected
        assert!(delete_custom_api_plan_inner(&store, &engine, "claude").is_err());

        // Deleting a pure webplan-* card (absent from custom_api_plans) must succeed cleanly
        let snap = delete_custom_api_plan_inner(&store, &engine, "  WEBPLAN-OPENDESIGN  ")
            .expect("delete pure webplan ok");
        assert!(snap.limits.iter().all(|l| l.id != "webplan-opendesign"));
        assert!(engine.list_pushed_plan_limits().is_empty());

        // Persisted pushed_plans.json v2 must have empty active items and record the revocation tombstone
        let disk_raw = std::fs::read_to_string(data_dir.join("pushed_plans.json"))
            .expect("read pushed_plans.json");
        let disk_json: serde_json::Value =
            serde_json::from_str(&disk_raw).expect("valid v2 pushed_plans.json");
        assert_eq!(disk_json["version"], 2);
        assert!(disk_json["items"].as_array().unwrap().is_empty());
        assert_eq!(
            disk_json["revocations"][0]["provider_id"],
            "webplan-opendesign"
        );

        // Restarting MonitorEngine confirms deleted webplan-* does not resurrect
        let reloaded = crate::monitor::MonitorEngine::new(
            None,
            Some(data_dir),
            None,
            crate::config::CurrencyCode::CNY,
        );
        assert!(reloaded.list_pushed_plan_limits().is_empty());
        assert!(reloaded
            .get_snapshot()
            .limits
            .iter()
            .all(|l| l.id != "webplan-opendesign"));
    }

    #[test]
    fn r4_delete_custom_api_plan_isolates_dual_sources_rejects_legacy_ambiguity_and_keeps_secrets() {
        let dir = tempfile::tempdir().expect("tempdir");
        let data_dir = dir.path().to_path_buf();
        let store = MockTxStore::new();
        let engine = crate::monitor::MonitorEngine::new(
            None,
            Some(data_dir),
            None,
            crate::config::CurrencyCode::CNY,
        );

        let dual_direct = CustomApiPlanConfig {
            id: "plan-dual".into(),
            label: "Dual Direct API".into(),
            mode: "auto".into(),
            endpoint_url: "https://api.example.com/v1/quota".into(),
            auth_kind: "bearer".into(),
            enabled: true,
            ..Default::default()
        };
        commit_custom_plan_save_tx(
            &store,
            dual_direct.clone(),
            Some("sk-dual-secret-keep".into()),
            false,
        )
        .expect("save direct plan-dual");
        engine.sync_configured_custom_plans(&store.read_custom_api_plans());

        let mut direct_status = LimitProviderStatus {
            id: "plan-dual".into(),
            label: "Dual Direct API".into(),
            status: "ok".into(),
            plan_label: Some("API".into()),
            windows: vec![crate::monitor::LimitWindowItem {
                label: "余额".into(),
                used_percent: 10.0,
                remaining_percent: 90.0,
                reset_at_unix: None,
                reset_text: String::new(),
                balance_text: Some("$90.00".into()),
                burn_rate_per_hour: None,
            }],
            error_message: None,
            updated_at_ms: 1_700_000_000_100,
            has_credential: true,
            credential_source: "custom_plan".into(),
            unavailable_reason: None,
            billing_mode: "payg".into(),
            native_balance: Some(90.0),
            native_currency: Some("USD".into()),
            console_url: Some("https://api.example.com/".into()),
            cred_fingerprint: None,
        };
        engine.update_limits(vec![direct_status.clone()]);

        // Also bind a browser_push record with the exact same ID `plan-dual`
        let mut web_status = direct_status.clone();
        web_status.label = "Dual Web Console".into();
        web_status.credential_source = "browser_push".into();
        web_status.native_balance = Some(15.0);
        let (web_bind, _) = engine
            .push_plan_quota_with_meta(crate::monitor::PlanPushRequest {
                status: web_status.clone(),
                binding_id: None,
                seq: Some(1),
                explicit_bind: true,
                origin: Some("https://console.example.com".into()),
                source_host: Some("console.example.com".into()),
            })
            .expect("bind web plan-dual");

        // 1. Legacy 1-arg delete (no source, no binding_id) MUST reject ambiguity and touch NOTHING!
        let ambig_err =
            delete_custom_api_plan_with_source(&store, &engine, "plan-dual", None, None)
                .unwrap_err();
        assert!(ambig_err.to_string().contains("同时存在"));
        assert_eq!(store.read_custom_api_plans().len(), 1);
        assert_eq!(
            store
                .creds
                .lock()
                .unwrap()
                .get("plan-dual")
                .map(|c| c.secret.as_str()),
            Some("sk-dual-secret-keep")
        );
        assert!(engine.pushed_store().has_active_provider("plan-dual"));

        // 2. Deleting `browser_push` removes ONLY the web binding (and writes tombstone), keeping direct config & secret intact!
        let snap_after_web_del = delete_custom_api_plan_with_source(
            &store,
            &engine,
            "plan-dual",
            Some("browser_push"),
            Some(&web_bind.binding_id),
        )
        .expect("delete browser_push only");
        assert!(!engine.pushed_store().has_active_provider("plan-dual"));
        assert_eq!(engine.list_pending_plan_revocations().len(), 1);
        assert_eq!(store.read_custom_api_plans().len(), 1);
        assert_eq!(
            store
                .creds
                .lock()
                .unwrap()
                .get("plan-dual")
                .map(|c| c.secret.as_str()),
            Some("sk-dual-secret-keep")
        );
        let direct_still_there = snap_after_web_del
            .limits
            .iter()
            .find(|l| l.id == "plan-dual")
            .expect("direct card must remain");
        assert_eq!(direct_still_there.credential_source, "custom_plan");
        assert_eq!(direct_still_there.native_balance, Some(90.0));

        // 3. Rebind web `plan-dual` explicitly, then delete `custom_plan` -> removes ONLY direct config & secret, web card surfaces!
        engine
            .push_plan_quota_with_meta(crate::monitor::PlanPushRequest {
                status: web_status,
                binding_id: None,
                seq: Some(1),
                explicit_bind: true,
                origin: Some("https://console.example.com".into()),
                source_host: Some("console.example.com".into()),
            })
            .expect("rebind web plan-dual");
        direct_status.updated_at_ms += 10;
        let snap_after_direct_del = delete_custom_api_plan_with_source(
            &store,
            &engine,
            "plan-dual",
            Some("custom_plan"),
            None,
        )
        .expect("delete custom_plan only");
        assert!(store.read_custom_api_plans().is_empty());
        assert!(!store.creds.lock().unwrap().contains_key("plan-dual"));
        assert!(engine.pushed_store().has_active_provider("plan-dual"));
        let web_surfaced = snap_after_direct_del
            .limits
            .iter()
            .find(|l| l.id == "plan-dual")
            .expect("web card must surface after direct probe is deleted");
        assert_eq!(web_surfaced.credential_source, "browser_push");
        assert_eq!(web_surfaced.native_balance, Some(15.0));
    }
}
