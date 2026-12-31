pub mod budget;
pub mod client_tx;
pub mod connect;
pub mod discovery;
pub mod gateway_bin;
pub mod guard;
pub mod health;
pub mod instance;
pub mod metrics;
pub mod normalize;
pub mod real_quota;
pub mod relay;
pub mod route;
pub mod session;
pub mod slots;
pub mod supervisor;
pub mod usage;

use crate::config::{QuotaSourceMode, SecretsBundle, WebQuotaConfig};
use crate::infra::time::now_unix_ms;
use crate::webquota::client_tx::{
    build_local_http_client, ferr, fmt_err, ClientTxCoordinator, FusionError, FusionErrorCode,
};
use crate::webquota::discovery::{allocate_compat_relay_port, plan_stack};
use crate::webquota::gateway_bin::{
    ensure_gateway_binary, locate_gateway_binary, validate_gateway_binary_path,
};
use crate::webquota::health::{run_12_health_checks, HealthCheckInput, WebQuotaCheckItem};
use crate::webquota::instance::{
    load_instance_config, sanitize_instance_id, ClickDeduplicator, InstanceLockGuard,
    InstancePaths, OwnConversationTracker,
};
use crate::webquota::metrics::{
    attach_cached_real_quotas, build_account_rows, build_gateway_load_view, compute_rolling_5h,
    now_utc_unix_ms, sanitize_account_alias, AccountRowState, CapabilityFlags, EffectiveConfigView,
    WebQuotaSnapshot, WqAction, WqPlanCoordinator,
};
use crate::webquota::real_quota::RealQuotaGovernor;
pub use axon_core::quota_types::{
    AccountRealQuota, SlotAlertSummaryDto, SlotSyncAlert, TierGroup as AccountTierGroup,
};
#[cfg(feature = "fusion-b04")]
use crate::webquota::metrics::{
    compute_12h_hourly_trend, compute_5h_breakdown, ingest_epoch_guarded_event,
    BatchAccountOutcome, BatchOutcomeStatus, EpochIngestOutcome, EpochUsageEvent,
};
use crate::webquota::normalize::CHAT_MEDIA_EXCLUDE_KEYWORDS;
use crate::webquota::relay::{start_local_relay, RelayHandle, RelayRuntime, WebQuotaRemoteGate};
use crate::webquota::route::{
    ReadyAcceptOutcome, ReadyChannelState, ReadyV1, RouteTable, WebQuotaMode,
};
use crate::webquota::session::WebQuotaSessionPayload;
use crate::webquota::supervisor::{
    reconcile_runtime_config_verified, resolve_webquota_proxy, GatewaySupervisor,
};
use crate::webquota::usage::WebQuotaUsageStore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Instant;
use tokio::sync::Mutex as AsyncMutex;

#[derive(Clone, Default, PartialEq, Eq)]
pub struct WebQuotaSecrets {
    pub local_key: String,
    pub remote_key: String,
    pub gateway_api_key: String,
    pub admin_token: String,
}

impl WebQuotaSecrets {
    pub fn from_bundle(bundle: &SecretsBundle) -> Self {
        Self {
            local_key: bundle.webquota_local_key.clone().unwrap_or_default(),
            remote_key: bundle.webquota_remote_key.clone().unwrap_or_default(),
            gateway_api_key: bundle.webquota_gateway_api_key.clone().unwrap_or_default(),
            admin_token: bundle.webquota_admin_token.clone().unwrap_or_default(),
        }
    }
}

impl fmt::Debug for WebQuotaSecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn mask(v: &str) -> &'static str {
            if v.is_empty() {
                "<empty>"
            } else {
                "[REDACTED]"
            }
        }
        f.debug_struct("WebQuotaSecrets")
            .field("local_key", &mask(&self.local_key))
            .field("remote_key", &mask(&self.remote_key))
            .field("gateway_api_key", &mask(&self.gateway_api_key))
            .field("admin_token", &mask(&self.admin_token))
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StackPlan {
    ReuseExternalRelay { relay_base: String },
    OwnGateway { gateway_port: u16, relay_port: u16 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum GatewayStatus {
    Stopped,
    Starting,
    Running { pid: u32, port: u16 },
    Backoff { retry_in_secs: u64, last_error: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebQuotaAccountStatus {
    pub label: String,
    pub authuser: u32,
    pub health: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebQuotaStatus {
    pub enabled: bool,
    pub stage: String,
    pub gateway: GatewayStatus,
    pub relay_port: u16,
    pub local_base_url: String,
    pub remote_enabled: bool,
    pub remote_url: Option<String>,
    pub accounts: Vec<WebQuotaAccountStatus>,
    pub models: Vec<String>,
    pub today_tokens: u64,
    pub last_error: Option<String>,
    pub proxy_ok: bool,
    pub extension_last_sync_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub real_quotas: Option<Vec<AccountRealQuota>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot_alerts: Option<Vec<SlotAlertSummaryDto>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebQuotaTestPromptResult {
    pub ok: boolean_alias::Bool,
    pub model: String,
    pub latency_ms: u64,
    pub reply_preview: String,
}

mod boolean_alias {
    pub type Bool = bool;
}

pub struct WebQuotaManager {
    instance_id: String,
    exe_dir: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    instance_paths: Option<InstancePaths>,
    instance_lock: AsyncMutex<Option<InstanceLockGuard>>,
    click_dedup: Arc<ClickDeduplicator>,
    route_table: Arc<RouteTable>,
    conv_tracker: Arc<OwnConversationTracker>,
    supervisor: Arc<GatewaySupervisor>,
    usage: Arc<WebQuotaUsageStore>,
    remote_gate: Arc<WebQuotaRemoteGate>,
    relay_runtime: RwLock<Option<Arc<RelayRuntime>>>,
    relay_handle: AsyncMutex<Option<RelayHandle>>,
    plan: RwLock<Option<StackPlan>>,
    relay_port: AtomicU16,
    downloading: AtomicBool,
    starting: AtomicBool,
    last_error: Arc<RwLock<Option<String>>>,
    proxy_ok: AtomicBool,
    models_cache: RwLock<Vec<String>>,
    accounts_cache: RwLock<Vec<WebQuotaAccountStatus>>,
    account_ids_cache: RwLock<HashMap<String, u64>>,
    actual_web_channel: Arc<RwLock<Option<bool>>>,
    actual_auto_delete: Arc<RwLock<Option<bool>>>,
    last_cleanup_status: RwLock<String>,
    last_live_probe_ok: RwLock<Option<bool>>,
    extension_last_sync_ms: AtomicU64,
    last_metadata_refresh_ms: AtomicU64,
    lifecycle_lock: AsyncMutex<()>,
    reconcile_channel: Arc<AsyncMutex<ReadyChannelState>>,
    config_degraded: Arc<AtomicBool>,
    http_client: Result<reqwest::Client, String>,
    client_tx: Arc<ClientTxCoordinator>,
    wq_planner: Arc<WqPlanCoordinator>,
    real_quota: Arc<RealQuotaGovernor>,
}

fn build_strict_manager_local_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(std::time::Duration::from_secs(3))
        .timeout(std::time::Duration::from_secs(6))
        .build()
        .map_err(|e| crate::log_vault::LogVault::redact(&fmt_err("初始化本地无代理 HTTP 客户端失败", &e)))
}

impl WebQuotaManager {
    pub fn new(
        exe_dir: Option<PathBuf>,
        data_dir: Option<PathBuf>,
        remote_gate: Arc<WebQuotaRemoteGate>,
    ) -> Self {
        Self::new_for_instance("default", exe_dir, data_dir, remote_gate)
    }

    pub fn new_for_instance(
        instance_id: &str,
        exe_dir: Option<PathBuf>,
        data_dir: Option<PathBuf>,
        remote_gate: Arc<WebQuotaRemoteGate>,
    ) -> Self {
        let clean_id = sanitize_instance_id(instance_id).unwrap_or_else(|_| "default".to_string());
        let instance_paths = data_dir
            .as_deref()
            .and_then(|root| InstancePaths::from_state_root(root, &clean_id).ok());
        let usage = match (&instance_paths, clean_id.as_str()) {
            (Some(ip), id) if id != "default" => Arc::new(
                WebQuotaUsageStore::load_or_init_for_instance(
                    Some(ip.root.join("webquota_usage.json")),
                    &clean_id,
                ),
            ),
            _ => Arc::new(WebQuotaUsageStore::from_data_dir_for_instance(
                data_dir.as_deref(),
                &clean_id,
            )),
        };
        let state_root = data_dir
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join("axon-webquota-ephemeral"));
        let client_tx = Arc::new(ClientTxCoordinator::new(&state_root, "host-webquota"));
        if data_dir.is_some() {
            let _ = client_tx.recover_unfinished_transactions();
        }
        let conv_tracker = Arc::new(OwnConversationTracker::new(
            clean_id.clone(),
            instance_paths.as_ref().map(|p| p.conversations_file.clone()),
        ));
        let http_client = build_strict_manager_local_client();
        let real_quota_root = instance_paths
            .as_ref()
            .filter(|_| clean_id != "default")
            .map(|ip| ip.root.clone())
            .or_else(|| data_dir.clone());
        let real_quota = Arc::new(RealQuotaGovernor::new(real_quota_root));
        let reconcile_channel = Arc::new(AsyncMutex::new(ReadyChannelState::new(
            clean_id.clone(),
            0,
        )));
        Self {
            instance_id: clean_id,
            exe_dir,
            data_dir,
            instance_paths,
            instance_lock: AsyncMutex::new(None),
            click_dedup: Arc::new(ClickDeduplicator::default()),
            route_table: Arc::new(RouteTable::new()),
            conv_tracker,
            supervisor: Arc::new(GatewaySupervisor::new()),
            usage,
            remote_gate,
            relay_runtime: RwLock::new(None),
            relay_handle: AsyncMutex::new(None),
            plan: RwLock::new(None),
            relay_port: AtomicU16::new(18084),
            downloading: AtomicBool::new(false),
            starting: AtomicBool::new(false),
            last_error: Arc::new(RwLock::new(None)),
            proxy_ok: AtomicBool::new(true),
            models_cache: RwLock::new(Vec::new()),
            accounts_cache: RwLock::new(Vec::new()),
            account_ids_cache: RwLock::new(HashMap::new()),
            actual_web_channel: Arc::new(RwLock::new(None)),
            actual_auto_delete: Arc::new(RwLock::new(None)),
            last_cleanup_status: RwLock::new("none".to_string()),
            last_live_probe_ok: RwLock::new(None),
            extension_last_sync_ms: AtomicU64::new(0),
            last_metadata_refresh_ms: AtomicU64::new(0),
            lifecycle_lock: AsyncMutex::new(()),
            reconcile_channel,
            config_degraded: Arc::new(AtomicBool::new(false)),
            http_client,
            client_tx,
            wq_planner: Arc::new(WqPlanCoordinator::default()),
            real_quota,
        }
    }

    fn local_http_client(&self) -> Result<&reqwest::Client, String> {
        self.http_client
            .as_ref()
            .map_err(|e| crate::log_vault::LogVault::redact(e))
    }

    pub fn is_managed_route_verified(&self) -> bool {
        !self.config_degraded.load(Ordering::SeqCst)
            && self.route_table.has_verified_managed_route()
    }

    pub fn real_quota_governor(&self) -> &Arc<RealQuotaGovernor> {
        &self.real_quota
    }

    /// 显式按需刷新真实 5h/7d 剩余额度（受 15 分钟防封节流与 `panel_visible` 保护）。
    pub async fn refresh_real_quota_if_allowed(
        &self,
        cfg: &WebQuotaConfig,
        admin_token: &str,
        panel_visible: bool,
    ) -> Result<Vec<AccountRealQuota>, String> {
        if cfg.quota_source == QuotaSourceMode::Local {
            return Ok(Vec::new());
        }
        let plan_opt = self.plan.read().unwrap_or_else(|p| p.into_inner()).clone();
        let Some(StackPlan::OwnGateway { gateway_port, .. }) = plan_opt else {
            return Ok(self.real_quota.cached_snapshot());
        };
        if !matches!(self.supervisor.status(), GatewayStatus::Running { .. })
            || !self.is_managed_route_verified()
        {
            return Ok(self.real_quota.cached_snapshot());
        }
        let gw_base = format!("http://127.0.0.1:{}", gateway_port);
        self.real_quota
            .refresh_if_allowed(&gw_base, admin_token, now_unix_ms(), panel_visible)
            .await
    }

    pub fn wq_planner(&self) -> &Arc<WqPlanCoordinator> {
        &self.wq_planner
    }

    pub fn sync_media_scrub_policy(&self, scrub_upload_metadata: bool, strict_media_scrub: bool) {
        if let Some(ref rt) = *self.relay_runtime.read().unwrap_or_else(|p| p.into_inner()) {
            rt.set_media_scrub_policy(scrub_upload_metadata, strict_media_scrub);
        }
    }

    pub fn observed_tier_for_label(&self, label: &str) -> self::real_quota::AccountTierGroup {
        let cached = self.real_quota.cached_snapshot();
        if cached.is_empty() {
            return self::real_quota::AccountTierGroup::Unknown;
        }
        let clean = label.trim();
        if !clean.is_empty() {
            if let Some(&aid) = self
                .account_ids_cache
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .get(clean)
            {
                if let Some(found) = cached.iter().find(|q| q.account_id == aid as i64) {
                    return found.tier_group;
                }
            }
        }
        if cached.len() == 1 {
            cached[0].tier_group
        } else {
            self::real_quota::AccountTierGroup::Unknown
        }
    }

    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }

    pub fn mode(&self) -> WebQuotaMode {
        self.route_table.mode()
    }

    pub fn route_table(&self) -> &Arc<RouteTable> {
        &self.route_table
    }

    pub fn click_dedup(&self) -> &Arc<ClickDeduplicator> {
        &self.click_dedup
    }

    pub fn conv_tracker(&self) -> &Arc<OwnConversationTracker> {
        &self.conv_tracker
    }

    pub fn client_tx(&self) -> &Arc<ClientTxCoordinator> {
        &self.client_tx
    }

    pub fn usage_store(&self) -> Arc<WebQuotaUsageStore> {
        Arc::clone(&self.usage)
    }

    pub fn remote_gate(&self) -> &Arc<WebQuotaRemoteGate> {
        &self.remote_gate
    }

    pub fn current_relay_port(&self, cfg: &WebQuotaConfig) -> u16 {
        let p = self.relay_port.load(Ordering::SeqCst);
        if p > 0 {
            p
        } else if cfg.relay_port > 0 {
            cfg.relay_port
        } else {
            18084
        }
    }

    pub fn cached_models(&self) -> Vec<String> {
        self.models_cache
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    fn set_last_error(&self, err: Option<String>) {
        *self.last_error.write().unwrap_or_else(|p| p.into_inner()) = err;
    }

    async fn stop_inner(&self) {
        // 1. Bump epoch, close route, reject new requests before tearing down processes.
        self.supervisor.set_on_recovered_hook(None);
        self.route_table.clear_route(WebQuotaMode::Unavailable);
        self.remote_gate.set_relay(None);
        if let Some(rt) = self
            .relay_runtime
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .take()
        {
            rt.mark_disconnected(true);
        }
        // 2. Reverse shutdown order: relay -> Go gateway.
        if let Some(handle) = self.relay_handle.lock().await.take() {
            handle.shutdown().await;
        }
        self.supervisor.stop().await;
        *self.instance_lock.lock().await = None;
        *self.plan.write().unwrap_or_else(|p| p.into_inner()) = None;
        *self.actual_web_channel.write().unwrap_or_else(|p| p.into_inner()) = None;
        *self.actual_auto_delete.write().unwrap_or_else(|p| p.into_inner()) = None;
        *self.last_live_probe_ok.write().unwrap_or_else(|p| p.into_inner()) = None;
        self.config_degraded.store(false, Ordering::SeqCst);
        self.downloading.store(false, Ordering::SeqCst);
        self.starting.store(false, Ordering::SeqCst);
    }

    /// Emergency disconnect (KillSwitch): immediately bumps epoch, rejects new requests,
    /// cancels supervisor/waiters, and cleans up own process tree in `relay -> Go` order.
    pub async fn emergency_disconnect(&self) -> u64 {
        self.supervisor.set_on_recovered_hook(None);
        let new_epoch = self.route_table.emergency_disconnect();
        self.remote_gate.set_enabled(false);
        self.remote_gate.set_relay(None);
        if let Some(rt) = self
            .relay_runtime
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
        {
            rt.mark_disconnected(true);
        }
        let _guard = self.lifecycle_lock.lock().await;
        self.stop_inner().await;
        new_epoch
    }

    #[allow(clippy::too_many_arguments)]
    async fn start_and_bind_relay(
        &self,
        upstream: String,
        gateway_key: String,
        admin_token: String,
        local_key: String,
        proxy_url: Option<&str>,
        relay_port: u16,
        stack_plan: &StackPlan,
        with_conv_tracker: bool,
    ) -> Result<(Arc<RelayRuntime>, u16), String> {
        let rt = RelayRuntime::new(
            upstream,
            gateway_key,
            admin_token,
            local_key,
            Arc::clone(&self.usage),
            proxy_url,
        )?;
        rt.set_instance_id(self.instance_id.clone());
        if with_conv_tracker {
            rt.set_conversation_tracker(Some(Arc::clone(&self.conv_tracker)));
        }
        let rt = Arc::new(rt);
        let handle = start_local_relay(Arc::clone(&rt), relay_port).await?;
        let bound = handle.bound_addr.port();
        self.relay_port.store(bound, Ordering::SeqCst);
        *self.relay_runtime.write().unwrap_or_else(|p| p.into_inner()) = Some(Arc::clone(&rt));
        *self.relay_handle.lock().await = Some(handle);
        if matches!(stack_plan, StackPlan::ReuseExternalRelay { .. }) {
            self.remote_gate.set_relay(Some(Arc::clone(&rt)));
        }
        *self.plan.write().unwrap_or_else(|p| p.into_inner()) = Some(stack_plan.clone());
        Ok((rt, bound))
    }

    pub async fn enable(
        &self,
        cfg: &WebQuotaConfig,
        secrets: &WebQuotaSecrets,
        tunnel_url: Option<&str>,
    ) -> WebQuotaStatus {
        self.enable_with_request_id("", cfg, secrets, tunnel_url).await
    }

    pub async fn enable_with_request_id(
        &self,
        request_id: &str,
        cfg: &WebQuotaConfig,
        secrets: &WebQuotaSecrets,
        tunnel_url: Option<&str>,
    ) -> WebQuotaStatus {
        let cur_epoch = self.route_table.current_epoch();
        let Some(_click_guard) = self
            .click_dedup
            .try_begin(&self.instance_id, request_id, cur_epoch)
        else {
            return self.build_status(cfg, tunnel_url);
        };

        let _guard = self.lifecycle_lock.lock().await;
        self.stop_inner().await;
        self.set_last_error(None);
        self.remote_gate.set_enabled(cfg.remote_enabled);
        self.remote_gate.set_key(secrets.remote_key.clone());

        if let Some(ref paths) = self.instance_paths {
            match InstanceLockGuard::try_acquire(paths) {
                Ok(Some(lock_guard)) => {
                    *self.instance_lock.lock().await = Some(lock_guard);
                }
                Ok(None) => {
                    self.set_last_error(Some(format!(
                        "实例 {} 已被另一个进程占用，无法重复启动",
                        self.instance_id
                    )));
                    return self.build_status(cfg, tunnel_url);
                }
                Err(err) => {
                    self.set_last_error(Some(err));
                    return self.build_status(cfg, tunnel_url);
                }
            }
        }

        let proxy_cfg = cfg.proxy_url.clone();
        let resolved_proxy = tokio::task::spawn_blocking(move || resolve_webquota_proxy(&proxy_cfg))
            .await
            .ok()
            .flatten();
        let proxy_is_ok = if cfg.proxy_url.trim().eq_ignore_ascii_case("none")
            || cfg.proxy_url.trim().eq_ignore_ascii_case("direct")
        {
            true
        } else {
            resolved_proxy.is_some()
        };
        self.proxy_ok.store(proxy_is_ok, Ordering::SeqCst);

        let stack_plan = plan_stack(cfg).await;
        match &stack_plan {
            StackPlan::ReuseExternalRelay { relay_base } => {
                let compat_port = allocate_compat_relay_port(cfg.relay_port);
                match self
                    .start_and_bind_relay(
                        relay_base.clone(),
                        String::new(),
                        String::new(),
                        secrets.local_key.clone(),
                        resolved_proxy.as_deref(),
                        compat_port,
                        &stack_plan,
                        false,
                    )
                    .await
                {
                    Ok((rt, bound)) => {
                        rt.set_v23_modes(cfg.budget_mode, cfg.guard_mode);
                        rt.set_media_scrub_policy(cfg.scrub_upload_metadata, false);
                        self.route_table.publish_route(
                            self.instance_id.clone(),
                            WebQuotaMode::Attached,
                            rt,
                            None,
                            bound,
                            vec!["attached_external".to_string()],
                        );
                        self.refresh_metadata_inner(&secrets.local_key, &secrets.admin_token)
                            .await;
                    }
                    Err(err) => self.set_last_error(Some(err)),
                }
            }
            StackPlan::OwnGateway {
                gateway_port,
                relay_port,
            } => {
                self.downloading.store(true, Ordering::SeqCst);
                let bin_res = ensure_gateway_binary(
                    self.exe_dir.as_deref(),
                    self.data_dir.as_deref(),
                    resolved_proxy.as_deref(),
                )
                .await;
                self.downloading.store(false, Ordering::SeqCst);

                let bin_path = match bin_res.and_then(|p| {
                    validate_gateway_binary_path(
                        &p,
                        self.exe_dir.as_deref(),
                        self.data_dir.as_deref(),
                    )
                }) {
                    Ok(p) => p,
                    Err(err) => {
                        self.set_last_error(Some(err));
                        return self.build_status(cfg, tunnel_url);
                    }
                };

                let Some(ref data_dir) = self.data_dir else {
                    self.set_last_error(Some("缺少数据目录，无法启动网页额度网关".to_string()));
                    return self.build_status(cfg, tunnel_url);
                };

                let db_path = if let Some(ref ip) = self.instance_paths {
                    let _ = ip.ensure_dirs();
                    ip.db_file.clone()
                } else {
                    data_dir.join("webquota").join("gemini.db")
                };

                let next_epoch = self.route_table.next_epoch();
                {
                    let mut ch = self.reconcile_channel.lock().await;
                    ch.reset_epoch(self.instance_id.clone(), next_epoch);
                }
                self.config_degraded.store(false, Ordering::SeqCst);
                let gw_base = format!("http://127.0.0.1:{}", gateway_port);

                let relay_bound = match self
                    .start_and_bind_relay(
                        gw_base.clone(),
                        secrets.gateway_api_key.clone(),
                        secrets.admin_token.clone(),
                        secrets.local_key.clone(),
                        resolved_proxy.as_deref(),
                        *relay_port,
                        &stack_plan,
                        true,
                    )
                    .await
                {
                    Ok((rt, bound)) => {
                        rt.set_v23_modes(cfg.budget_mode, cfg.guard_mode);
                        rt.set_media_scrub_policy(cfg.scrub_upload_metadata, false);
                        Some((rt, bound))
                    }
                    Err(err) => {
                        self.set_last_error(Some(err));
                        return self.build_status(cfg, tunnel_url);
                    }
                };

                self.starting.store(true, Ordering::SeqCst);
                let start_res = self
                    .supervisor
                    .start_for_instance(
                        &self.instance_id,
                        next_epoch,
                        &bin_path,
                        *gateway_port,
                        &db_path,
                        secrets,
                        resolved_proxy.clone(),
                    )
                    .await;
                self.starting.store(false, Ordering::SeqCst);

                let initial_start_failed = match start_res {
                    Ok(()) => false,
                    Err(err) => {
                        self.set_last_error(Some(err));
                        true
                    }
                };

                if let Some((rt, bound)) = relay_bound {
                    if !initial_start_failed {
                        if let Some(ready) = self.supervisor.last_ready() {
                            self.reconcile_managed_ready_event(
                                ready,
                                &rt,
                                bound,
                                &gw_base,
                                &secrets.admin_token,
                                &secrets.local_key,
                                next_epoch,
                            )
                            .await;
                        }
                    }
                    self.install_recovery_route_publisher(
                        Arc::clone(&rt),
                        bound,
                        gw_base,
                        secrets.admin_token.clone(),
                        secrets.local_key.clone(),
                        next_epoch,
                    );
                    if !initial_start_failed && self.is_managed_route_verified() {
                        self.refresh_metadata_inner(
                            &secrets.local_key,
                            &secrets.admin_token,
                        )
                        .await;
                    }
                }
            }
        }

        self.build_status(cfg, tunnel_url)
    }

    #[allow(clippy::too_many_arguments)]
    async fn reconcile_managed_ready_event(
        &self,
        ready: ReadyV1,
        rt: &Arc<RelayRuntime>,
        relay_port: u16,
        gw_base: &str,
        admin_token: &str,
        local_key: &str,
        expected_start_epoch: u64,
    ) -> bool {
        let http_client = match self.local_http_client() {
            Ok(c) => c.clone(),
            Err(err) => {
                self.config_degraded.store(true, Ordering::SeqCst);
                self.set_last_error(Some(err));
                self.route_table.clear_route(WebQuotaMode::Unavailable);
                self.remote_gate.set_relay(None);
                return false;
            }
        };
        reconcile_managed_ready_with_context(
            &self.reconcile_channel,
            &self.supervisor,
            &self.route_table,
            &self.remote_gate,
            &self.plan,
            &self.actual_web_channel,
            &self.actual_auto_delete,
            &self.config_degraded,
            &self.last_error,
            &http_client,
            &self.instance_id,
            ready,
            rt,
            relay_port,
            gw_base,
            admin_token,
            local_key,
            expected_start_epoch,
        )
        .await
    }

    fn install_recovery_route_publisher(
        &self,
        rt: Arc<RelayRuntime>,
        relay_port: u16,
        gw_base: String,
        admin_token: String,
        local_key: String,
        expected_start_epoch: u64,
    ) {
        let Ok(http_client) = self.local_http_client().cloned() else {
            return;
        };
        let (tx, mut rx) = tokio::sync::mpsc::channel::<ReadyV1>(8);
        let tx_hook = tx.clone();
        self.supervisor.set_on_recovered_hook(Some(Arc::new(move |ready| {
            let _ = tx_hook.try_send(ready);
        })));

        // Catch up if background readiness completed before hook installation;
        // ReadyChannelState `(instance_id, epoch, role, seq)` guarantees zero duplicate config writes.
        if matches!(self.supervisor.status(), GatewayStatus::Running { .. }) {
            if let Some(ready) = self.supervisor.last_ready() {
                if ready.epoch == expected_start_epoch {
                    let _ = tx.try_send(ready);
                }
            }
        }
        drop(tx);

        let reconcile_channel = Arc::clone(&self.reconcile_channel);
        let supervisor = Arc::clone(&self.supervisor);
        let route_table = Arc::clone(&self.route_table);
        let remote_gate = Arc::clone(&self.remote_gate);
        let plan_lock = {
            // Snapshot whether current plan is attached external (must never write admin config)
            self.plan
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .clone()
        };
        let plan_cell = Arc::new(RwLock::new(plan_lock));
        let instance_id = self.instance_id.clone();
        let actual_web_channel = Arc::clone(&self.actual_web_channel);
        let actual_auto_delete = Arc::clone(&self.actual_auto_delete);
        let config_degraded = Arc::clone(&self.config_degraded);
        let last_error = Arc::clone(&self.last_error);

        tokio::spawn(async move {
            while let Some(ready) = rx.recv().await {
                let _ = reconcile_managed_ready_with_context(
                    &reconcile_channel,
                    &supervisor,
                    &route_table,
                    &remote_gate,
                    &plan_cell,
                    &actual_web_channel,
                    &actual_auto_delete,
                    &config_degraded,
                    &last_error,
                    &http_client,
                    &instance_id,
                    ready,
                    &rt,
                    relay_port,
                    &gw_base,
                    &admin_token,
                    &local_key,
                    expected_start_epoch,
                )
                .await;
            }
        });
    }

    #[allow(dead_code)]
    async fn verify_local_relay_roundtrip(&self, relay_port: u16, local_key: &str) -> bool {
        let Ok(client) = self.local_http_client() else {
            return false;
        };
        verify_local_relay_roundtrip_with_client(client, relay_port, local_key).await
    }

    pub async fn disable(&self, cfg: &WebQuotaConfig, tunnel_url: Option<&str>) -> WebQuotaStatus {
        let _guard = self.lifecycle_lock.lock().await;
        self.stop_inner().await;
        self.set_last_error(None);
        self.remote_gate.set_enabled(false);
        self.build_status(cfg, tunnel_url)
    }

    pub async fn shutdown(&self) {
        let _guard = self.lifecycle_lock.lock().await;
        self.stop_inner().await;
        let _ = self.usage.flush_now();
    }

    pub fn set_remote(&self, enabled: bool, remote_key: Option<&str>, cloudflare_only: bool) {
        self.remote_gate.set_enabled(enabled);
        if let Some(k) = remote_key {
            self.remote_gate.set_key(k.to_string());
        }
        self.remote_gate.set_cloudflare_only(cloudflare_only);
    }

    pub fn rotate_key(
        &self,
        kind: &str,
        secrets: &mut SecretsBundle,
    ) -> Result<(), String> {
        let new_key = generate_hex_256bit();
        match kind.trim().to_ascii_lowercase().as_str() {
            "local" => {
                secrets.webquota_local_key = Some(new_key.clone());
                if let Some(rt) = self
                    .relay_runtime
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .as_ref()
                {
                    rt.set_local_key(new_key);
                }
                Ok(())
            }
            "remote" => {
                secrets.webquota_remote_key = Some(new_key.clone());
                self.remote_gate.set_key(new_key);
                Ok(())
            }
            _ => Err("不支持的密钥类型，仅支持 local 或 remote".to_string()),
        }
    }

    pub async fn refresh_metadata_if_due(&self, local_key: &str, admin_token: &str) {
        let now = now_unix_ms();
        let prev = self.last_metadata_refresh_ms.load(Ordering::Relaxed);
        if now.saturating_sub(prev) < 4_000 {
            return;
        }
        let has_relay = self
            .relay_runtime
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .is_some();
        if !has_relay {
            return;
        }
        self.last_metadata_refresh_ms.store(now, Ordering::Relaxed);
        self.refresh_metadata_inner(local_key, admin_token).await;
    }

    async fn refresh_metadata_inner(&self, local_key: &str, admin_token: &str) {
        let Ok(http_client) = self.local_http_client() else {
            return;
        };
        let start_epoch = self.route_table.current_epoch();
        let port = self.relay_port.load(Ordering::SeqCst);
        if port > 0 && !local_key.trim().is_empty() {
            let url = format!("http://127.0.0.1:{}/v1/models", port);
            if let Some(val) = fetch_bearer_json(http_client, &url, local_key).await {
                if self.route_table.current_epoch() != start_epoch {
                    return;
                }
                if matches!(self.supervisor.status(), GatewayStatus::Running { .. })
                    && self.is_managed_route_verified()
                {
                    self.set_last_error(None);
                }
                if let Some(arr) = val.get("data").and_then(|v| v.as_array()) {
                    let models: Vec<String> = arr
                        .iter()
                        .filter_map(|item| item.get("id").and_then(|v| v.as_str()))
                        .filter(|id| {
                            let lower = id.to_ascii_lowercase();
                            !CHAT_MEDIA_EXCLUDE_KEYWORDS.iter().any(|kw| lower.contains(kw))
                        })
                        .map(ToString::to_string)
                        .collect();
                    if !models.is_empty() {
                        *self.models_cache.write().unwrap_or_else(|p| p.into_inner()) = models;
                    }
                }
            }
        }

        if self.route_table.current_epoch() != start_epoch {
            return;
        }
        let plan_opt = self.plan.read().unwrap_or_else(|p| p.into_inner()).clone();
        if let Some(StackPlan::OwnGateway { gateway_port, .. }) = plan_opt {
            if !admin_token.trim().is_empty() {
                let acc_url = format!("http://127.0.0.1:{}/admin/api/cookies", gateway_port);
                if let Some(val) = fetch_bearer_json(http_client, &acc_url, admin_token).await {
                    if self.route_table.current_epoch() != start_epoch {
                        return;
                    }
                    let parsed = parse_accounts_status(&val);
                    let id_map = parse_account_id_map(&val);
                    *self.accounts_cache.write().unwrap_or_else(|p| p.into_inner()) = parsed;
                    *self.account_ids_cache.write().unwrap_or_else(|p| p.into_inner()) = id_map;
                }
                if self.route_table.current_epoch() != start_epoch {
                    return;
                }
                let cfg_url = format!("http://127.0.0.1:{}/admin/api/config", gateway_port);
                if let Some(val) = fetch_bearer_json(http_client, &cfg_url, admin_token).await {
                    if self.route_table.current_epoch() != start_epoch {
                        return;
                    }
                    let obj = val.get("config").and_then(|v| v.as_object()).or_else(|| val.as_object());
                    if let Some(c) = obj {
                        if let Some(wc) = c.get("web_channel").and_then(|v| v.as_bool()) {
                            *self.actual_web_channel.write().unwrap_or_else(|p| p.into_inner()) = Some(wc);
                        }
                        if let Some(ad) = c.get("auto_delete_conversation").and_then(|v| v.as_bool()) {
                            *self.actual_auto_delete.write().unwrap_or_else(|p| p.into_inner()) = Some(ad);
                        }
                    }
                }
            }
        }
    }

    pub async fn sync_session(
        &self,
        payload: WebQuotaSessionPayload,
        disabled_accounts: &[String],
        admin_token: &str,
    ) -> Result<Value, String> {
        if !payload.label.is_empty()
            && disabled_accounts.iter().any(|d| d == &payload.label)
        {
            return Ok(json!({ "ok": true, "action": "skipped" }));
        }

        let plan_opt = self.plan.read().unwrap_or_else(|p| p.into_inner()).clone();
        match plan_opt {
            None => Err("网页额度引擎未启动，请在智枢里打开网页额度".to_string()),
            Some(StackPlan::ReuseExternalRelay { .. }) => Ok(json!({
                "ok": true,
                "action": "skipped_external",
                "message": "正在复用本机已有中继服务，已跳过内置网关同步"
            })),
            Some(StackPlan::OwnGateway { gateway_port, .. }) => {
                if matches!(self.supervisor.status(), GatewayStatus::Stopped) {
                    return Err("网页额度引擎未启动，请在智枢里打开网页额度".to_string());
                }
                if self.config_degraded.load(Ordering::SeqCst)
                    || !self.is_managed_route_verified()
                {
                    return Err("网页额度网关配置尚未通过校验或处于降级状态，已暂停同步登录凭证".to_string());
                }
                if admin_token.trim().is_empty() {
                    return Err("网页额度管理凭证缺失，请重启智枢后重试".to_string());
                }
                let http_client = self.local_http_client()?;

                let url = format!("http://127.0.0.1:{}/admin/api/cookies/sync", gateway_port);
                let req_body = json!({
                    "label": payload.label,
                    "authuser": payload.authuser,
                    "cookie": payload.cookies,
                });

                let start_epoch = self.route_table.current_epoch();
                let resp = crate::crypto_util::send_json_value(
                    http_client.post(&url).header(
                        reqwest::header::AUTHORIZATION,
                        format!("Bearer {}", admin_token.trim()),
                    ),
                    &req_body,
                )
                .await
                .map_err(|e| format!("连接网页额度网关同步登录状态失败: {}", e))?;

                if self.route_table.current_epoch() != start_epoch {
                    return Err("网页额度实例状态代次已变更，已忽略旧代次同步结果".to_string());
                }

                let status_code = resp.status();
                let resp_val: Value = crate::crypto_util::read_json_value(resp)
                    .await
                    .unwrap_or_else(|_| json!({ "success": status_code.is_success() }));

                if !status_code.is_success()
                    || resp_val.get("success").and_then(|v| v.as_bool()) == Some(false)
                {
                    let err_msg = resp_val
                        .get("error")
                        .or_else(|| resp_val.get("message"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("网关拒绝了登录状态同步")
                        .to_string();
                    return Err(err_msg);
                }

                let action = resp_val
                    .get("action")
                    .and_then(|v| v.as_str())
                    .unwrap_or("synced")
                    .to_string();

                let now_ms = now_unix_ms();
                self.extension_last_sync_ms.store(now_ms, Ordering::SeqCst);

                {
                    let mut accs = self
                        .accounts_cache
                        .write()
                        .unwrap_or_else(|p| p.into_inner());
                    let label = if payload.label.is_empty() {
                        format!("账号 {}", payload.authuser)
                    } else {
                        payload.label.clone()
                    };
                    if let Some(existing) = accs.iter_mut().find(|a| a.authuser == payload.authuser) {
                        existing.label = label;
                        existing.health = "ok".to_string();
                        existing.last_error = None;
                    } else {
                        accs.push(WebQuotaAccountStatus {
                            label,
                            authuser: payload.authuser,
                            health: "ok".to_string(),
                            last_error: None,
                        });
                    }
                }

                Ok(json!({
                    "ok": true,
                    "action": action,
                }))
            }
        }
    }

    pub async fn test_prompt(&self, local_key: &str) -> Result<WebQuotaTestPromptResult, String> {
        let has_relay = self
            .relay_runtime
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .is_some();
        if !has_relay {
            return Err("网页额度中继未运行，请先开启网页额度".to_string());
        }
        let port = self.relay_port.load(Ordering::SeqCst);
        if port == 0 {
            return Err("网页额度中继端口未就绪".to_string());
        }

        let model = {
            let guard = self.models_cache.read().unwrap_or_else(|p| p.into_inner());
            pick_fast_test_model(&guard)
        };

        let url = format!("http://127.0.0.1:{}/v1/chat/completions", port);
        let started = Instant::now();
        let client = build_local_http_client(5, 45)?;

        let start_epoch = self.route_table.current_epoch();
        let resp = crate::crypto_util::send_json_value(
            client.post(&url).header(
                reqwest::header::AUTHORIZATION,
                format!("Bearer {}", local_key.trim()),
            ),
            &json!({
                "model": model,
                "messages": [{ "role": "user", "content": "回复 OK 两个字母" }],
                "stream": false,
                "max_tokens": 32
            }),
        )
        .await
        .map_err(|e| fmt_err("测通请求发送失败", &e))?;

        let latency_ms = started.elapsed().as_millis() as u64;
        let status = resp.status();
        let body_bytes = resp.bytes().await.unwrap_or_default();
        let parsed = serde_json::from_slice::<Value>(&body_bytes).ok();

        if !status.is_success() {
            if self.route_table.current_epoch() == start_epoch {
                *self.last_live_probe_ok.write().unwrap_or_else(|p| p.into_inner()) = Some(false);
            }
            let msg = parsed
                .as_ref()
                .and_then(|v| v.get("error").and_then(|e| e.get("message")).and_then(|m| m.as_str()))
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("测通返回 HTTP {}", status.as_u16()));
            return Ok(WebQuotaTestPromptResult {
                ok: false,
                model,
                latency_ms,
                reply_preview: msg.chars().take(200).collect(),
            });
        }

        let reply_text = parsed
            .as_ref()
            .and_then(|v| {
                v.get("choices")
                    .and_then(|c| c.get(0))
                    .and_then(|c0| c0.get("message"))
                    .and_then(|m| m.get("content"))
                    .and_then(|s| s.as_str())
            })
            .unwrap_or("")
            .trim()
            .to_string();

        let ok = !reply_text.is_empty();
        if self.route_table.current_epoch() == start_epoch {
            *self.last_live_probe_ok.write().unwrap_or_else(|p| p.into_inner()) = Some(ok);
        }

        Ok(WebQuotaTestPromptResult {
            ok,
            model,
            latency_ms,
            reply_preview: reply_text.chars().take(40).collect(),
        })
    }

    pub fn effective_mode(&self, cfg: &WebQuotaConfig) -> WebQuotaMode {
        let rt_mode = self.route_table.mode();
        if rt_mode != WebQuotaMode::Unavailable {
            return rt_mode;
        }
        let plan_opt = self.plan.read().unwrap_or_else(|p| p.into_inner()).clone();
        match plan_opt {
            Some(StackPlan::ReuseExternalRelay { .. }) => WebQuotaMode::Attached,
            Some(StackPlan::OwnGateway { .. }) => WebQuotaMode::Managed,
            None if cfg.enabled => WebQuotaMode::Legacy,
            None => WebQuotaMode::Unavailable,
        }
    }

    /// Returns a strictly local, cached, privacy-sanitized WebQuotaSnapshot without triggering
    /// engine start, reconnect, or upstream network requests.
    pub fn build_wq_snapshot(
        &self,
        cfg: &WebQuotaConfig,
        instance_id: &str,
    ) -> Result<WebQuotaSnapshot, FusionError> {
        let clean_id = sanitize_instance_id(instance_id)
            .map_err(|e| ferr(FusionErrorCode::Denied, &e, false, "check_instance"))?;
        if clean_id != self.instance_id {
            return Err(ferr(
                FusionErrorCode::Unavailable,
                "未找到目标实例",
                false,
                "check_instance",
            ));
        }

        let mode = self.effective_mode(cfg);
        let epoch = self.route_table.current_epoch();
        let now_ms = now_utc_unix_ms();
        let (events, confirmed_baseline) = self.usage.events_snapshot();
        let is_attached = mode == WebQuotaMode::Attached;
        let rolling = compute_rolling_5h(&events, &self.instance_id, now_ms, confirmed_baseline, is_attached);
        #[cfg(feature = "fusion-b04")]
        let (trend_12h, breakdown, last_batch_outcomes) = (
            compute_12h_hourly_trend(&events, &self.instance_id, now_ms, is_attached),
            compute_5h_breakdown(&events, &self.instance_id, now_ms, is_attached),
            self.wq_planner.last_batch_outcomes(),
        );

        let load_snap = self
            .relay_runtime
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .map(|rt| rt.load_snapshot());
        let gateway_load = build_gateway_load_view(load_snap.as_ref());

        let accounts_raw = self
            .accounts_cache
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let mut accounts =
            build_account_rows(&accounts_raw, &rolling.by_account, &cfg.disabled_accounts);
        let (effective_quota_source, real_quotas) =
            if is_attached || cfg.quota_source == QuotaSourceMode::Local {
                (QuotaSourceMode::Local, Vec::new())
            } else {
                let src = self.real_quota.effective_quota_source();
                let cached = if src == QuotaSourceMode::WebReal {
                    self.real_quota.cached_snapshot()
                } else {
                    Vec::new()
                };
                (src, cached)
            };
        if !real_quotas.is_empty() {
            let id_map = self
                .account_ids_cache
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            attach_cached_real_quotas(&mut accounts, &id_map, &real_quotas);
        }

        let actual_wc = if is_attached {
            None
        } else {
            *self.actual_web_channel.read().unwrap_or_else(|p| p.into_inner())
        };
        let actual_ad = if is_attached {
            None
        } else {
            *self.actual_auto_delete.read().unwrap_or_else(|p| p.into_inner())
        };
        let cleanup_status = if is_attached {
            "unknown".to_string()
        } else {
            self.last_cleanup_status
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .clone()
        };

        let is_managed = mode == WebQuotaMode::Managed;
        let has_relay = self
            .relay_runtime
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .is_some();
        let state_fresh = !cfg.enabled || has_relay || mode != WebQuotaMode::Unavailable;

        Ok(WebQuotaSnapshot {
            instance_id: self.instance_id.clone(),
            epoch,
            mode,
            state_fresh,
            checked_at: now_ms,
            rolling_5h: rolling.summary,
            gateway_load,
            effective_config: EffectiveConfigView {
                expected_web_channel: is_managed,
                actual_web_channel: actual_wc,
                expected_auto_delete: is_managed,
                actual_auto_delete: actual_ad,
                last_cleanup_status: cleanup_status,
            },
            capability_flags: CapabilityFlags {
                can_start_stop_engine: !is_attached,
                can_toggle_account: is_managed,
                can_run_active_probe: has_relay,
                can_manage_client: true,
            },
            accounts,
            quota_source: effective_quota_source,
            real_quotas,
            #[cfg(feature = "fusion-b04")]
            trend_12h,
            #[cfg(feature = "fusion-b04")]
            breakdown,
            #[cfg(feature = "fusion-b04")]
            last_batch_outcomes,
        })
    }

    #[cfg(feature = "fusion-b04")]
    pub fn record_epoch_usage_event(
        &self,
        event_epoch: u64,
        event: crate::webquota::usage::UsageEventRecord,
        also_daily_tokens: bool,
    ) -> Result<EpochIngestOutcome, String> {
        let current_epoch = self.route_table.current_epoch();
        ingest_epoch_guarded_event(
            &self.usage,
            current_epoch,
            EpochUsageEvent {
                epoch: event_epoch,
                event,
            },
            also_daily_tokens,
        )
    }

    /// Runs the 12-item local-only, zero-billing, zero-write health check.
    pub fn run_wq_health_check(
        &self,
        cfg: &WebQuotaConfig,
        instance_id: &str,
        host_healthy: bool,
        kill_switched: bool,
        permission_epoch_valid: bool,
    ) -> Result<Vec<WebQuotaCheckItem>, FusionError> {
        let snap = self.build_wq_snapshot(cfg, instance_id)?;
        let (events, confirmed_baseline) = self.usage.events_snapshot();
        let now_ms = now_utc_unix_ms();
        let rolling = compute_rolling_5h(
            &events,
            &self.instance_id,
            now_ms,
            confirmed_baseline,
            snap.mode == WebQuotaMode::Attached,
        );

        let (config_valid, config_ro) = match self.instance_paths {
            Some(ref ip) => match load_instance_config(ip) {
                Ok((_, ro)) => (true, ro),
                Err(_) => (false, false),
            },
            None => (true, false),
        };
        let binary_present =
            locate_gateway_binary(self.exe_dir.as_deref(), self.data_dir.as_deref()).is_some();
        let instance_dirs_ok = self
            .instance_paths
            .as_ref()
            .is_some_and(|ip| ip.root.is_dir() && ip.db_dir.is_dir());
        let active_route = self.route_table.active_route();
        let route_published = active_route
            .as_ref()
            .is_some_and(|r| r.mode != WebQuotaMode::Unavailable)
            && !self.config_degraded.load(Ordering::SeqCst);
        let gateway_ready = match snap.mode {
            WebQuotaMode::Attached => true,
            WebQuotaMode::Managed => {
                !self.config_degraded.load(Ordering::SeqCst)
                    && matches!(self.supervisor.status(), GatewayStatus::Running { .. })
                    && self.route_table.has_verified_managed_route()
            }
            _ => false,
        };
        let relay_ready = self
            .relay_runtime
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .is_some();
        let accounts_ready = snap
            .accounts
            .iter()
            .filter(|a| matches!(a.state, crate::webquota::metrics::AccountRowState::Ready))
            .count();

        let (client_drift_or_conflict, client_foreign_owner) =
            read_client_tx_health_flags(&self.client_tx);
        let remote_isolation_ok = (!cfg.remote_enabled && !self.remote_gate.is_enabled())
            || (cfg.remote_enabled
                && self.remote_gate.is_enabled()
                && !self.remote_gate.is_cloudflare_only());

        let input = HealthCheckInput {
            instance_id: snap.instance_id,
            host_healthy,
            kill_switched,
            permission_epoch_valid,
            enabled: cfg.enabled,
            mode: snap.mode,
            config_valid,
            config_read_only_schema: config_ro,
            binary_present,
            external_identity_verified: snap.mode == WebQuotaMode::Attached && relay_ready,
            instance_dirs_ok,
            instance_lock_conflict: self
                .last_error
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .as_deref()
                .is_some_and(|e| e.contains("已被另一个进程占用")),
            loopback_only: true,
            port_conflict: self
                .last_error
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .as_deref()
                .is_some_and(|e| e.contains("端口") && e.contains("占用")),
            gateway_ready,
            gateway_epoch_matched: !gateway_ready || self.supervisor.last_ready().is_some(),
            relay_ready,
            route_published,
            actual_web_channel: snap.effective_config.actual_web_channel,
            actual_auto_delete: snap.effective_config.actual_auto_delete,
            last_cleanup_status: snap.effective_config.last_cleanup_status,
            proxy_ok: self.proxy_ok.load(Ordering::SeqCst),
            accounts_ready,
            accounts_total: snap.accounts.len(),
            explicit_live_probe_ok: *self
                .last_live_probe_ok
                .read()
                .unwrap_or_else(|p| p.into_inner()),
            gateway_load: snap.gateway_load,
            rolling_5h: snap.rolling_5h,
            clock_anomaly: rolling.clock_anomaly,
            has_any_events: !events.is_empty(),
            client_drift_or_conflict,
            client_foreign_owner,
            remote_isolation_ok,
        };
        Ok(run_12_health_checks(&input))
    }

    pub async fn toggle_gateway_account(
        &self,
        account_alias: &str,
        enabled: bool,
        admin_token: &str,
    ) -> Result<bool, FusionError> {
        #[cfg(feature = "fusion-b04")]
        let action = if enabled {
            WqAction::Enable
        } else {
            WqAction::Disable
        };
        #[cfg(feature = "fusion-b04")]
        let record_outcome = |status: BatchOutcomeStatus, reason_code: &str, message: &str| {
            self.wq_planner.record_batch_outcome(BatchAccountOutcome {
                account_alias: account_alias.to_string(),
                action,
                status,
                reason_code: reason_code.to_string(),
                message: message.to_string(),
            });
        };
        #[cfg(not(feature = "fusion-b04"))]
        let _ = (WqAction::Enable, WqAction::Disable);

        let cached_state = {
            let accs = self
                .accounts_cache
                .read()
                .unwrap_or_else(|p| p.into_inner());
            accs.iter()
                .find(|a| {
                    a.label == account_alias
                        || sanitize_account_alias(&a.label, a.authuser) == account_alias
                })
                .map(|a| crate::webquota::metrics::map_account_state(&a.health).0)
        };
        if let Some(st) = cached_state {
            if st == AccountRowState::Busy {
                #[cfg(feature = "fusion-b04")]
                record_outcome(
                    BatchOutcomeStatus::Busy,
                    "account_busy",
                    "账号正忙，未执行切换，未自动切号重试",
                );
                return Ok(false);
            }
            if (enabled && st == AccountRowState::Ready)
                || (!enabled && st == AccountRowState::Stopped)
            {
                #[cfg(feature = "fusion-b04")]
                record_outcome(
                    BatchOutcomeStatus::Unchanged,
                    "unchanged",
                    if enabled {
                        "账号已处于启用状态，未改变"
                    } else {
                        "账号已处于停用状态，未改变"
                    },
                );
                return Ok(false);
            }
        }

        let plan_opt = self.plan.read().unwrap_or_else(|p| p.into_inner()).clone();
        let Some(StackPlan::OwnGateway { gateway_port, .. }) = plan_opt else {
            #[cfg(feature = "fusion-b04")]
            record_outcome(
                if enabled {
                    BatchOutcomeStatus::Succeeded
                } else {
                    BatchOutcomeStatus::Stopped
                },
                "config_saved",
                if enabled {
                    "已记录启用配置（引擎启动后生效）"
                } else {
                    "已记录停用配置（账号已保留）"
                },
            );
            return Ok(false);
        };
        if admin_token.trim().is_empty() {
            #[cfg(feature = "fusion-b04")]
            record_outcome(
                BatchOutcomeStatus::Failed,
                "missing_admin_token",
                "管理凭证缺失，切换失败",
            );
            return Ok(false);
        }
        let cookie_id = {
            let map = self
                .account_ids_cache
                .read()
                .unwrap_or_else(|p| p.into_inner());
            map.get(account_alias).copied()
        };
        let Some(id) = cookie_id else {
            #[cfg(feature = "fusion-b04")]
            record_outcome(
                BatchOutcomeStatus::Failed,
                "account_not_found",
                "网关缓存中未找到该账号，未自动切号重试",
            );
            return Ok(false);
        };
        let Ok(http_client) = self.local_http_client() else {
            #[cfg(feature = "fusion-b04")]
            record_outcome(
                BatchOutcomeStatus::Failed,
                "client_unavailable",
                "本地管理客户端未就绪，切换失败",
            );
            return Ok(false);
        };
        let url = format!("http://127.0.0.1:{}/admin/api/cookies/{}", gateway_port, id);
        let status_str = if enabled { "enabled" } else { "disabled" };
        let resp = match crate::crypto_util::send_json_value(
            http_client.patch(&url).header(
                reqwest::header::AUTHORIZATION,
                format!("Bearer {}", admin_token.trim()),
            ),
            &json!({ "status": status_str }),
        )
        .await
        {
            Ok(r) => r,
            Err(_) => {
                #[cfg(feature = "fusion-b04")]
                record_outcome(
                    BatchOutcomeStatus::Failed,
                    "gateway_unreachable",
                    "无法连接本地网关，切换失败（未自动重试）",
                );
                return Ok(false);
            }
        };
        let code = resp.status().as_u16();
        if !resp.status().is_success() {
            #[cfg(feature = "fusion-b04")]
            if code == 409 || code == 423 {
                record_outcome(
                    BatchOutcomeStatus::Busy,
                    &format!("http_{}", code),
                    "账号正忙或被锁定，未执行切换",
                );
            } else {
                record_outcome(
                    BatchOutcomeStatus::Failed,
                    &format!("http_{}", code),
                    &format!("网关拒绝切换 (HTTP {})，未自动重试", code),
                );
            }
            #[cfg(not(feature = "fusion-b04"))]
            let _ = code;
            return Ok(false);
        }

        {
            let mut accs = self
                .accounts_cache
                .write()
                .unwrap_or_else(|p| p.into_inner());
            for a in accs.iter_mut() {
                if a.label == account_alias
                    || sanitize_account_alias(&a.label, a.authuser) == account_alias
                {
                    a.health = if enabled {
                        "ok".to_string()
                    } else {
                        "disabled".to_string()
                    };
                }
            }
        }
        #[cfg(feature = "fusion-b04")]
        record_outcome(
            if enabled {
                BatchOutcomeStatus::Succeeded
            } else {
                BatchOutcomeStatus::Stopped
            },
            "ok",
            if enabled { "已启用" } else { "已停用（账号已保留）" },
        );
        Ok(true)
    }

    pub fn build_status(
        &self,
        cfg: &WebQuotaConfig,
        tunnel_url: Option<&str>,
    ) -> WebQuotaStatus {
        let gw_status = self.supervisor.status();
        let plan_opt = self.plan.read().unwrap_or_else(|p| p.into_inner()).clone();
        let has_relay = self
            .relay_runtime
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .is_some();
        let last_err = self
            .last_error
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();

        let stage = if !cfg.enabled {
            if locate_gateway_binary(self.exe_dir.as_deref(), self.data_dir.as_deref()).is_some() {
                "stopped".to_string()
            } else {
                "not_installed".to_string()
            }
        } else if self.downloading.load(Ordering::SeqCst) {
            "downloading".to_string()
        } else if self.starting.load(Ordering::SeqCst) {
            "starting".to_string()
        } else if matches!(plan_opt, Some(StackPlan::ReuseExternalRelay { .. })) && has_relay {
            "reusing_external".to_string()
        } else {
            match &gw_status {
                GatewayStatus::Running { .. } => {
                    if self.is_managed_route_verified() {
                        "running".to_string()
                    } else if self.config_degraded.load(Ordering::SeqCst) || last_err.is_some() {
                        "degraded".to_string()
                    } else {
                        "starting".to_string()
                    }
                }
                GatewayStatus::Starting => "starting".to_string(),
                GatewayStatus::Backoff { .. } => "backoff".to_string(),
                GatewayStatus::Stopped => {
                    if last_err.is_some() {
                        "error".to_string()
                    } else if locate_gateway_binary(
                        self.exe_dir.as_deref(),
                        self.data_dir.as_deref(),
                    )
                    .is_none()
                    {
                        "not_installed".to_string()
                    } else {
                        "starting".to_string()
                    }
                }
            }
        };

        let relay_port = self.current_relay_port(cfg);
        let local_base_url = format!("http://127.0.0.1:{}/v1", relay_port);

        let remote_url = if cfg.remote_enabled && !self.remote_gate.is_cloudflare_only() {
            tunnel_url
                .map(str::trim)
                .filter(|u| !u.is_empty())
                .map(|u| format!("{}/webquota/<remote-key>/v1", u.trim_end_matches('/')))
        } else {
            None
        };

        let sync_ms = self.extension_last_sync_ms.load(Ordering::SeqCst);
        let extension_last_sync_ms = if sync_ms > 0 { Some(sync_ms) } else { None };
        let cached_rq = self.real_quota.cached_snapshot();
        let real_quotas = if cached_rq.is_empty() {
            None
        } else {
            Some(cached_rq)
        };

        WebQuotaStatus {
            enabled: cfg.enabled,
            stage,
            gateway: gw_status,
            relay_port,
            local_base_url,
            remote_enabled: cfg.remote_enabled,
            remote_url,
            accounts: self
                .accounts_cache
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .clone(),
            models: self
                .models_cache
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .clone(),
            today_tokens: self.usage.today_tokens(),
            last_error: last_err,
            proxy_ok: self.proxy_ok.load(Ordering::SeqCst),
            extension_last_sync_ms,
            real_quotas,
            slot_alerts: None,
        }
    }

    pub fn live_rate_tok_per_min(&self) -> u64 {
        self.usage.live_rate_tok_per_min()
    }

    pub fn build_remote_base_url(
        &self,
        cfg: &WebQuotaConfig,
        remote_key: &str,
        tunnel_url: Option<&str>,
    ) -> Option<String> {
        if !cfg.remote_enabled || self.remote_gate.is_cloudflare_only() {
            return None;
        }
        let key = remote_key.trim();
        let base = tunnel_url.map(str::trim).filter(|u| !u.is_empty())?;
        if key.is_empty() {
            return None;
        }
        Some(format!("{}/webquota/{}/v1", base.trim_end_matches('/'), key))
    }
}

#[allow(clippy::too_many_arguments)]
async fn reconcile_managed_ready_with_context(
    reconcile_channel: &Arc<AsyncMutex<ReadyChannelState>>,
    supervisor: &Arc<GatewaySupervisor>,
    route_table: &Arc<RouteTable>,
    remote_gate: &Arc<WebQuotaRemoteGate>,
    plan_lock: &RwLock<Option<StackPlan>>,
    actual_web_channel: &Arc<RwLock<Option<bool>>>,
    actual_auto_delete: &Arc<RwLock<Option<bool>>>,
    config_degraded: &Arc<AtomicBool>,
    last_error: &Arc<RwLock<Option<String>>>,
    http_client: &reqwest::Client,
    instance_id: &str,
    ready: ReadyV1,
    rt: &Arc<RelayRuntime>,
    relay_port: u16,
    gw_base: &str,
    admin_token: &str,
    local_key: &str,
    expected_start_epoch: u64,
) -> bool {
    // Hard attached-mode guard: never execute admin writes in external relay reuse mode.
    if matches!(
        *plan_lock.read().unwrap_or_else(|p| p.into_inner()),
        Some(StackPlan::ReuseExternalRelay { .. })
    ) {
        return false;
    }

    // Hold single-reconciler lock per instance and enforce `(instance_id, epoch, role, seq)` ordering.
    let mut ch = reconcile_channel.lock().await;
    if ch.ingest(ready.clone()) != ReadyAcceptOutcome::Accepted {
        return false;
    }

    let is_still_live = || {
        matches!(supervisor.status(), GatewayStatus::Running { port, .. } if port == ready.port)
            && supervisor.last_ready().is_some_and(|r| {
                r.epoch == expected_start_epoch && r.instance_id == instance_id
            })
    };

    if !is_still_live() {
        return false;
    }

    let report = match reconcile_runtime_config_verified(gw_base, admin_token).await {
        Ok(rep) => {
            *actual_web_channel.write().unwrap_or_else(|p| p.into_inner()) = Some(rep.web_channel);
            *actual_auto_delete.write().unwrap_or_else(|p| p.into_inner()) =
                Some(rep.auto_delete_conversation);
            rep
        }
        Err(err) => {
            // Config mismatch / verification failure: mark degraded, revoke any unverified route,
            // and NEVER publish web_channel / auto_delete_conversation even if roundtrip_ok is true!
            config_degraded.store(true, Ordering::SeqCst);
            *actual_web_channel.write().unwrap_or_else(|p| p.into_inner()) =
                err.observed_web_channel;
            *actual_auto_delete.write().unwrap_or_else(|p| p.into_inner()) =
                err.observed_auto_delete;
            *last_error.write().unwrap_or_else(|p| p.into_inner()) = Some(err.message);
            route_table.clear_route(WebQuotaMode::Unavailable);
            remote_gate.set_relay(None);
            return false;
        }
    };

    let roundtrip_ok =
        verify_local_relay_roundtrip_with_client(http_client, relay_port, local_key).await;
    if !roundtrip_ok || !is_still_live() {
        config_degraded.store(true, Ordering::SeqCst);
        if !roundtrip_ok {
            *last_error.write().unwrap_or_else(|p| p.into_inner()) =
                Some("本地网页额度中继回环校验未通过，未发布就绪路由".to_string());
        }
        route_table.clear_route(WebQuotaMode::Unavailable);
        remote_gate.set_relay(None);
        return false;
    }

    let mut verified_caps = Vec::with_capacity(2);
    if report.web_channel {
        verified_caps.push("web_channel".to_string());
    }
    if report.auto_delete_conversation {
        verified_caps.push("auto_delete_conversation".to_string());
    }
    config_degraded.store(false, Ordering::SeqCst);
    *last_error.write().unwrap_or_else(|p| p.into_inner()) = None;
    route_table.publish_route(
        instance_id.to_string(),
        WebQuotaMode::Managed,
        Arc::clone(rt),
        Some(ready.port),
        relay_port,
        verified_caps,
    );
    remote_gate.set_relay(Some(Arc::clone(rt)));
    true
}

fn generate_hex_256bit() -> String {
    let mut bytes = [0u8; 32];
    crate::crypto_util::random_bytes(&mut bytes);
    crate::crypto_util::hex_encode(&bytes)
}

async fn verify_local_relay_roundtrip_with_client(
    http_client: &reqwest::Client,
    relay_port: u16,
    local_key: &str,
) -> bool {
    let health_url = format!("http://127.0.0.1:{}/_relay/health", relay_port);
    let Ok(h_resp) = http_client.get(&health_url).send().await else {
        return false;
    };
    if !h_resp.status().is_success() {
        return false;
    }
    if local_key.trim().is_empty() {
        return true;
    }
    let models_url = format!("http://127.0.0.1:{}/v1/models", relay_port);
    match http_client
        .get(&models_url)
        .header(
            reqwest::header::AUTHORIZATION,
            format!("Bearer {}", local_key.trim()),
        )
        .send()
        .await
    {
        Ok(r) => r.status().is_success(),
        Err(_) => false,
    }
}

fn read_client_tx_health_flags(coord: &ClientTxCoordinator) -> (bool, bool) {
    coord.inspect_health_flags()
}

async fn fetch_bearer_json(
    client: &reqwest::Client,
    url: &str,
    token: &str,
) -> Option<Value> {
    let resp = client
        .get(url)
        .header(
            reqwest::header::AUTHORIZATION,
            format!("Bearer {}", token.trim()),
        )
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    crate::crypto_util::read_json_value(resp).await.ok()
}

fn extract_items_slice(val: &Value) -> &[Value] {
    val.as_array()
        .or_else(|| val.get("items").and_then(|v| v.as_array()))
        .or_else(|| val.get("accounts").and_then(|v| v.as_array()))
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn parse_account_id_map(val: &Value) -> HashMap<String, u64> {
    let mut out = HashMap::new();
    for item in extract_items_slice(val) {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(id) = obj.get("id").and_then(|v| v.as_u64()) else {
            continue;
        };
        let authuser = obj.get("authuser").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let raw_label = obj
            .get("label")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("账号 {}", authuser));
        let alias = sanitize_account_alias(&raw_label, authuser);
        out.insert(alias, id);
        out.insert(raw_label, id);
    }
    out
}

fn parse_accounts_status(val: &Value) -> Vec<WebQuotaAccountStatus> {
    let mut out = Vec::new();
    for item in extract_items_slice(val) {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let authuser = obj
            .get("authuser")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;
        let label = obj
            .get("label")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("账号 {}", authuser));
        let status_str = obj
            .get("status")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("");
        let health = if status_str.eq_ignore_ascii_case("disabled") {
            "disabled".to_string()
        } else {
            obj.get("health")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| if status_str.is_empty() { None } else { Some(status_str) })
                .unwrap_or("ok")
                .to_string()
        };
        let raw_err = obj
            .get("last_error")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let missing_osid = obj.get("has_osid").and_then(|v| v.as_bool()) == Some(false);
        let last_error = if let Some(raw) = raw_err {
            crate::webquota::normalize::sanitize_upstream_502_detail(raw.as_bytes()).or_else(|| {
                let clean: String = crate::log_vault::LogVault::redact(raw)
                    .chars()
                    .filter(|c| !c.is_control() || *c == ' ')
                    .take(120)
                    .collect();
                if clean.trim().is_empty() {
                    None
                } else {
                    Some(clean.trim().to_string())
                }
            })
        } else if missing_osid {
            Some("缺少 OSID（请先在浏览器打开 gemini.google.com 再同步）".to_string())
        } else {
            None
        };
        out.push(WebQuotaAccountStatus {
            label,
            authuser,
            health,
            last_error,
        });
    }
    out
}

fn pick_fast_test_model(models: &[String]) -> String {
    if models.is_empty() {
        return "gemini-3.6-flash".to_string();
    }
    let is_thinking = |m: &str| m.to_ascii_lowercase().contains("thinking");
    models
        .iter()
        .find(|m| m.eq_ignore_ascii_case("gemini-3.6-flash"))
        .or_else(|| {
            models.iter().find(|m| {
                let l = m.to_ascii_lowercase();
                l.contains("flash") && !l.contains("flash-lite") && !is_thinking(m)
            })
        })
        .or_else(|| {
            models.iter().find(|m| {
                let l = m.to_ascii_lowercase();
                (l.contains("helium") || l.contains("hydrogen")) && !is_thinking(m)
            })
        })
        .or_else(|| {
            models.iter().find(|m| {
                let l = m.to_ascii_lowercase();
                l.contains("flash-lite") && !is_thinking(m)
            })
        })
        .or_else(|| models.iter().find(|m| !is_thinking(m)))
        .or_else(|| models.first())
        .cloned()
        .unwrap_or_else(|| "gemini-3.6-flash".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ensure_webquota_secrets;

    #[test]
    fn webquota_secrets_debug_redacts_all_keys() {
        let s = WebQuotaSecrets {
            local_key: "local-secret-111".into(),
            remote_key: "remote-secret-222".into(),
            gateway_api_key: "gw-secret-333".into(),
            admin_token: "admin-secret-444".into(),
        };
        let dbg = format!("{:?}", s);
        assert!(!dbg.contains("local-secret-111"));
        assert!(!dbg.contains("remote-secret-222"));
        assert!(!dbg.contains("gw-secret-333"));
        assert!(!dbg.contains("admin-secret-444"));
        assert!(dbg.contains("[REDACTED]"));
    }

    #[test]
    fn status_serialization_has_no_secret_fields() {
        let mut bundle = SecretsBundle::default();
        ensure_webquota_secrets(&mut bundle);
        let secrets = WebQuotaSecrets::from_bundle(&bundle);

        let gate = Arc::new(WebQuotaRemoteGate::new(true, secrets.remote_key.clone()));
        let mgr = WebQuotaManager::new(None, None, gate);
        let cfg = WebQuotaConfig {
            enabled: true,
            remote_enabled: true,
            ..Default::default()
        };
        let status = mgr.build_status(&cfg, Some("https://demo.ts.net"));
        assert!(status.remote_url.is_some());

        let json_str = serde_json::to_string(&status).unwrap();
        for secret in [
            &secrets.local_key,
            &secrets.remote_key,
            &secrets.gateway_api_key,
            &secrets.admin_token,
        ] {
            assert!(
                !json_str.contains(secret),
                "WebQuotaStatus serialized JSON leaked secret key!"
            );
        }
        assert!(!json_str.contains("local_key"));
        assert!(!json_str.contains("remote_key"));
        assert!(!json_str.contains("gateway_api_key"));
        assert!(!json_str.contains("admin_token"));
        assert!(status.remote_url.as_deref().unwrap().ends_with("/webquota/<remote-key>/v1"));
        assert_eq!(
            mgr.build_remote_base_url(&cfg, &secrets.remote_key, Some("https://demo.ts.net/")),
            Some(format!("https://demo.ts.net/webquota/{}/v1", secrets.remote_key))
        );
    }

    #[test]
    fn parse_accounts_handles_real_admin_cookies_envelope_and_disabled_status() {
        let payload = json!({
            "total": 2,
            "enabled": 1,
            "items": [
                { "id": 7, "label": "主号", "authuser": 0, "status": "enabled", "health": "ok" },
                { "id": 8, "label": "备用号", "authuser": 1, "status": "disabled", "health": "ok" }
            ]
        });
        let parsed = parse_accounts_status(&payload);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].label, "主号");
        assert_eq!(parsed[0].authuser, 0);
        assert_eq!(parsed[0].health, "ok");
        assert_eq!(parsed[1].label, "备用号");
        assert_eq!(parsed[1].authuser, 1);
        assert_eq!(parsed[1].health, "disabled");
    }

    #[test]
    fn pick_fast_test_model_prefers_non_thinking_flash() {
        let with_default_flash = vec![
            "gemini-4-argon-thinking-medium".to_string(),
            "gemini-4-hydrogen".to_string(),
            "gemini-3.8-flash".to_string(),
            "gemini-3.6-flash".to_string(),
            "gemini-3.5-flash-lite".to_string(),
        ];
        assert_eq!(pick_fast_test_model(&with_default_flash), "gemini-3.6-flash");

        let models = vec![
            "gemini-4-argon-thinking-medium".to_string(),
            "gemini-4-hydrogen".to_string(),
            "gemini-3.8-flash".to_string(),
            "gemini-3.5-flash-lite".to_string(),
        ];
        assert_eq!(pick_fast_test_model(&models), "gemini-3.8-flash");

        let only_lite = vec![
            "gemini-3.5-flash-lite-thinking".to_string(),
            "gemini-3.5-flash-lite".to_string(),
        ];
        assert_eq!(pick_fast_test_model(&only_lite), "gemini-3.5-flash-lite");
    }

    #[tokio::test]
    async fn b02a_multi_instance_isolation_and_attached_boundary() {
        let state_root = tempfile::tempdir().unwrap();
        let gate_a = Arc::new(WebQuotaRemoteGate::default());
        let gate_b = Arc::new(WebQuotaRemoteGate::default());
        let mgr_a = WebQuotaManager::new_for_instance(
            "inst-alpha",
            None,
            Some(state_root.path().to_path_buf()),
            gate_a,
        );
        let mgr_b = WebQuotaManager::new_for_instance(
            "inst-beta",
            None,
            Some(state_root.path().to_path_buf()),
            gate_b,
        );

        assert_eq!(mgr_a.instance_id(), "inst-alpha");
        assert_eq!(mgr_b.instance_id(), "inst-beta");
        assert_eq!(mgr_a.mode(), WebQuotaMode::Unavailable);
        assert_eq!(mgr_b.mode(), WebQuotaMode::Unavailable);

        let pa = mgr_a.instance_paths.as_ref().unwrap();
        let pb = mgr_b.instance_paths.as_ref().unwrap();
        assert_ne!(pa.root, pb.root);
        assert_ne!(pa.db_file, pb.db_file);
        assert_ne!(pa.lock_file, pb.lock_file);

        // Attached mode (`ReuseExternalRelay`) must never call external admin sync endpoints.
        *mgr_a.plan.write().unwrap() = Some(StackPlan::ReuseExternalRelay {
            relay_base: "http://127.0.0.1:8084".to_string(),
        });
        let payload = WebQuotaSessionPayload {
            authuser: 0,
            label: "acc0".to_string(),
            account_id: None,
            cookies: vec![],
        };
        let res = mgr_a.sync_session(payload, &[], "secret").await.unwrap();
        assert_eq!(res["action"], "skipped_external");
    }

    #[tokio::test]
    async fn b02b_emergency_disconnect_and_job_object_leave_zero_listeners_and_processes() {
        let state_root = tempfile::tempdir().unwrap();
        let gate = Arc::new(WebQuotaRemoteGate::default());
        let mgr = WebQuotaManager::new_for_instance(
            "inst-kill",
            None,
            Some(state_root.path().to_path_buf()),
            gate,
        );

        let rt = Arc::new(
            RelayRuntime::new(
                "http://127.0.0.1:18083".into(),
                "gw".into(),
                "adm".into(),
                "loc-kill".into(),
                mgr.usage_store(),
                None,
            )
            .unwrap(),
        );
        let handle = start_local_relay(Arc::clone(&rt), 0).await.unwrap();
        let bound_port = handle.bound_addr.port();
        *mgr.relay_runtime.write().unwrap() = Some(Arc::clone(&rt));
        *mgr.relay_handle.lock().await = Some(handle);
        let ep1 = mgr.route_table().publish_route(
            "inst-kill".into(),
            WebQuotaMode::Managed,
            Arc::clone(&rt),
            Some(18083),
            bound_port,
            vec!["web_channel".into()],
        );
        let pinned = mgr.route_table().pin_request().unwrap();
        assert_eq!(pinned.epoch, ep1);

        let ep2 = mgr.emergency_disconnect().await;
        assert!(ep2 > ep1);
        assert_eq!(mgr.mode(), WebQuotaMode::Unavailable);
        assert!(mgr.route_table().pin_request().is_err());

        // Listener port must be completely released immediately after emergency_disconnect.
        let rebound = crate::webquota::discovery::bind_exclusive_loopback(bound_port)
            .expect("relay port must have zero residual listeners after emergency disconnect");
        drop(rebound);
        drop(pinned);

        #[cfg(windows)]
        {
            use crate::platform::win::{terminate_job, KillOnCloseJob};
            use std::os::windows::io::AsRawHandle;

            let job = KillOnCloseJob::create_kill_on_close().unwrap();
            let mut cmd = std::process::Command::new("cmd");
            cmd.args(["/C", "ping", "127.0.0.1", "-n", "10"]);
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000);
            }
            let mut child = cmd.spawn().unwrap();
            job.assign_process(child.as_raw_handle() as isize).unwrap();
            terminate_job(&job).unwrap();
            let status = child.wait().unwrap();
            assert!(!status.success() || status.code().is_some());
        }
    }

    #[test]
    fn b02c_rust_constants_align_with_python_reference_contracts() {
        assert_eq!(crate::webquota::normalize::DEFAULT_CONTEXT_LENGTH, 1_000_000);
        assert_eq!(crate::webquota::normalize::MAX_INLINE_PROMPT_BYTES, 3_800_000);
        assert_eq!(crate::webquota::relay::MAX_RELAY_BODY_BYTES, 7_600_000);
        assert_eq!(crate::webquota::normalize::MAX_ATTACHMENTS_PER_REQUEST, 9);
        assert_eq!(crate::webquota::relay::DEFAULT_LOCAL_INFLIGHT_LIMIT, 16);
        assert_eq!(crate::webquota::relay::DEFAULT_LOCAL_RPM_LIMIT, 60);
        assert_eq!(crate::webquota::relay::DEFAULT_LOCAL_RPH_LIMIT, 1200);

        let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let py_relay = repo_root.join("vendor").join("webquota").join("tools").join("local-relay.py");
        let py_cfg = repo_root.join("vendor").join("webquota").join("tools").join("runtime_config.py");
        if py_relay.is_file() && py_cfg.is_file() {
            let relay_src = std::fs::read_to_string(&py_relay).unwrap();
            let cfg_src = std::fs::read_to_string(&py_cfg).unwrap();
            assert!(relay_src.contains("MAX_INLINE_PROMPT_BYTES = 3800000"));
            assert!(relay_src.contains("MAX_ATTACHMENTS_PER_REQUEST = 9"));
            assert!(relay_src.contains("DEFAULT_CONTEXT_LENGTH = 1000000"));
            assert!(cfg_src.contains("DEFAULT_MAX_INLINE_PROMPT_BYTES = 3800000"));
            assert!(cfg_src.contains("DEFAULT_CONTEXT_LENGTH = 1000000"));
        }
    }

    #[tokio::test]
    async fn b03_manager_snapshot_and_health_check_zero_side_effects() {
        let state_root = tempfile::tempdir().unwrap();
        let gate = Arc::new(WebQuotaRemoteGate::default());
        let mgr = WebQuotaManager::new_for_instance(
            "inst-b03",
            None,
            Some(state_root.path().to_path_buf()),
            gate,
        );
        let cfg = WebQuotaConfig {
            enabled: true,
            ..Default::default()
        };

        // Pre-populate runtime state in memory to verify Managed snapshot & 12-item check.
        let rt = Arc::new(
            RelayRuntime::new(
                "http://127.0.0.1:18093".into(),
                "gw".into(),
                "adm".into(),
                "loc-b03".into(),
                mgr.usage_store(),
                None,
            )
            .unwrap(),
        );
        *mgr.relay_runtime.write().unwrap() = Some(Arc::clone(&rt));
        mgr.route_table().publish_route(
            "inst-b03".into(),
            WebQuotaMode::Managed,
            Arc::clone(&rt),
            Some(18093),
            18094,
            vec!["web_channel".into()],
        );
        *mgr.accounts_cache.write().unwrap() = vec![WebQuotaAccountStatus {
            label: "user@example.com".into(),
            authuser: 0,
            health: "ready".into(),
            last_error: None,
        }];
        *mgr.actual_web_channel.write().unwrap() = Some(true);
        *mgr.actual_auto_delete.write().unwrap() = Some(true);
        *mgr.last_cleanup_status.write().unwrap() = "ok".into();

        let now_ms = now_utc_unix_ms();
        mgr.usage_store()
            .record_event_tx(
                crate::webquota::usage::UsageEventRecord {
                    instance_id: "inst-b03".into(),
                    account_alias: "acc-0".into(),
                    model_key: "gemini-2.5-pro".into(),
                    unit: "units".into(),
                    event_id: "evt-1".into(),
                    event_time_ms: now_ms - 60_000,
                    amount: 7,
                    input_tokens: 100,
                    output_tokens: 50,
                    success: true,
                    rolling_rule_confirmed: true,
                    upstream_reset_at_ms: None,
                },
                false,
            )
            .unwrap();

        let snap = mgr.build_wq_snapshot(&cfg, "inst-b03").unwrap();
        assert_eq!(snap.mode, WebQuotaMode::Managed);
        assert_eq!(snap.rolling_5h.total_units, 7);
        assert_eq!(snap.rolling_5h.total_success_requests, 1);
        assert!(snap.capability_flags.can_toggle_account);
        assert!(snap.accounts.iter().all(|a| !a.account_alias.contains('@')));

        // Running 12-item check must write nothing new and create no journal/config files.
        let before_count = std::fs::read_dir(state_root.path()).unwrap().count();
        let items = mgr
            .run_wq_health_check(&cfg, "inst-b03", true, false, true)
            .unwrap();
        let after_count = std::fs::read_dir(state_root.path()).unwrap().count();
        assert_eq!(items.len(), 12);
        assert_eq!(before_count, after_count);
        assert_eq!(mgr.mode(), WebQuotaMode::Managed);

        // Attached mode forces read-only flags, zero unsupported toggles, and hides policy internals.
        mgr.route_table().publish_route(
            "inst-b03".into(),
            WebQuotaMode::Attached,
            Arc::clone(&rt),
            None,
            18094,
            vec!["attached".into()],
        );
        let attached_snap = mgr.build_wq_snapshot(&cfg, "inst-b03").unwrap();
        assert_eq!(attached_snap.mode, WebQuotaMode::Attached);
        assert!(!attached_snap.capability_flags.can_toggle_account);
        assert!(!attached_snap.capability_flags.can_start_stop_engine);
        assert_eq!(attached_snap.effective_config.actual_web_channel, None);
        assert_eq!(attached_snap.effective_config.actual_auto_delete, None);
        assert_eq!(attached_snap.effective_config.last_cleanup_status, "unknown");
    }

    #[cfg(feature = "fusion-b04")]
    #[tokio::test]
    async fn b04_manager_exposes_trend_breakdown_epoch_isolation_and_batch_outcomes() {
        let state_root = tempfile::tempdir().unwrap();
        let gate = Arc::new(WebQuotaRemoteGate::default());
        let mgr = WebQuotaManager::new_for_instance(
            "inst-b04",
            None,
            Some(state_root.path().to_path_buf()),
            gate,
        );
        let rt = Arc::new(
            RelayRuntime::new(
                "http://127.0.0.1:18095".into(),
                "gw".into(),
                "adm".into(),
                "loc-b04".into(),
                mgr.usage_store(),
                None,
            )
            .unwrap(),
        );
        *mgr.relay_runtime.write().unwrap() = Some(Arc::clone(&rt));
        let ep2 = {
            mgr.route_table().next_epoch();
            mgr.route_table().publish_route(
                "inst-b04".into(),
                WebQuotaMode::Managed,
                Arc::clone(&rt),
                Some(18095),
                18096,
                vec!["web_channel".into()],
            )
        };
        assert_eq!(ep2, 2);

        let now_ms = now_utc_unix_ms();
        // Old epoch=1 event must be rejected without polluting snapshot
        let dropped = mgr
            .record_epoch_usage_event(
                1,
                crate::webquota::usage::UsageEventRecord {
                    instance_id: "inst-b04".into(),
                    account_alias: "acc-0".into(),
                    model_key: "gemini-4-neon".into(),
                    unit: "units".into(),
                    event_id: "stale-ep1".into(),
                    event_time_ms: now_ms - 5_000,
                    amount: 50,
                    input_tokens: 100,
                    output_tokens: 50,
                    success: true,
                    rolling_rule_confirmed: true,
                    upstream_reset_at_ms: None,
                },
                false,
            )
            .unwrap();
        assert_eq!(dropped, EpochIngestOutcome::DroppedStaleEpoch);

        // Current epoch=2 event accepted
        let accepted = mgr
            .record_epoch_usage_event(
                ep2,
                crate::webquota::usage::UsageEventRecord {
                    instance_id: "inst-b04".into(),
                    account_alias: "acc-0".into(),
                    model_key: "gemini-4-neon".into(),
                    unit: "units".into(),
                    event_id: "cur-ep2".into(),
                    event_time_ms: now_ms - 5_000,
                    amount: 9,
                    input_tokens: 100,
                    output_tokens: 50,
                    success: true,
                    rolling_rule_confirmed: true,
                    upstream_reset_at_ms: None,
                },
                false,
            )
            .unwrap();
        assert_eq!(accepted, EpochIngestOutcome::Accepted);

        // Populate accounts cache with one busy, one stopped, one ready-without-cookie-id
        *mgr.accounts_cache.write().unwrap() = vec![
            WebQuotaAccountStatus {
                label: "acc-0".into(),
                authuser: 0,
                health: "busy".into(),
                last_error: None,
            },
            WebQuotaAccountStatus {
                label: "acc-1".into(),
                authuser: 1,
                health: "disabled".into(),
                last_error: None,
            },
            WebQuotaAccountStatus {
                label: "acc-2".into(),
                authuser: 2,
                health: "ok".into(),
                last_error: None,
            },
        ];
        *mgr.plan.write().unwrap() = Some(StackPlan::OwnGateway {
            gateway_port: 18095,
            relay_port: 18096,
        });
        assert!(!mgr.toggle_gateway_account("acc-0", false, "adm").await.unwrap());
        assert!(!mgr.toggle_gateway_account("acc-1", false, "adm").await.unwrap());
        assert!(!mgr.toggle_gateway_account("acc-2", false, "adm").await.unwrap());

        let cfg = WebQuotaConfig {
            enabled: true,
            ..Default::default()
        };
        let snap = mgr.build_wq_snapshot(&cfg, "inst-b04").unwrap();
        assert_eq!(snap.rolling_5h.total_units, 9);
        assert_eq!(snap.trend_12h.len(), 12);
        assert_eq!(snap.trend_12h.iter().map(|b| b.units).sum::<u64>(), 9);
        assert_eq!(snap.breakdown.len(), 1);
        assert_eq!(snap.breakdown[0].account_alias, "acc-0");
        assert_eq!(snap.breakdown[0].model_key, "gemini-4-neon");
        assert_eq!(snap.last_batch_outcomes.len(), 3);
        assert_eq!(snap.last_batch_outcomes[0].status, BatchOutcomeStatus::Busy);
        assert_eq!(snap.last_batch_outcomes[1].status, BatchOutcomeStatus::Unchanged);
        assert_eq!(snap.last_batch_outcomes[2].status, BatchOutcomeStatus::Failed);
    }

    #[tokio::test]
    async fn toggle_gateway_account_returns_true_only_on_2xx_and_false_otherwise() {
        use axum::{extract::Path as AxumPath, http::StatusCode, routing::patch, Json, Router};
        let app = Router::new().route(
            "/admin/api/cookies/{id}",
            patch(|AxumPath(id): AxumPath<u64>| async move {
                match id {
                    10 => (StatusCode::OK, Json(json!({"ok": true}))),
                    11 => (StatusCode::CONFLICT, Json(json!({"error": "busy"}))),
                    _ => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": "err"}))),
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let gate = Arc::new(WebQuotaRemoteGate::new(false, "rk".into()));
        let tmp = tempfile::tempdir().unwrap();
        let mgr = WebQuotaManager::new_for_instance("inst-toggle", None, Some(tmp.path().to_path_buf()), gate);
        *mgr.accounts_cache.write().unwrap() = vec![
            WebQuotaAccountStatus { label: "acc-ok".into(), authuser: 0, health: "ok".into(), last_error: None },
            WebQuotaAccountStatus { label: "acc-409".into(), authuser: 1, health: "ok".into(), last_error: None },
            WebQuotaAccountStatus { label: "acc-500".into(), authuser: 2, health: "ok".into(), last_error: None },
        ];
        *mgr.account_ids_cache.write().unwrap() = HashMap::from([
            ("acc-ok".into(), 10u64),
            ("acc-409".into(), 11u64),
            ("acc-500".into(), 12u64),
        ]);
        *mgr.plan.write().unwrap() = Some(StackPlan::OwnGateway {
            gateway_port: addr.port(),
            relay_port: 18099,
        });

        assert!(mgr.toggle_gateway_account("acc-ok", false, "adm").await.unwrap());
        assert!(!mgr.toggle_gateway_account("acc-409", false, "adm").await.unwrap());
        assert!(!mgr.toggle_gateway_account("acc-500", false, "adm").await.unwrap());
        assert!(!mgr.toggle_gateway_account("acc-missing", false, "adm").await.unwrap());

        srv.abort();
    }

    #[test]
    fn health_check_item_12_detects_encrypted_foreign_owner_and_tx_conflict() {
        let tmp = tempfile::tempdir().unwrap();
        let gate = Arc::new(WebQuotaRemoteGate::new(false, "rk".into()));
        let mgr = WebQuotaManager::new_for_instance(
            "inst-health12",
            None,
            Some(tmp.path().to_path_buf()),
            gate,
        );
        let cfg = WebQuotaConfig {
            enabled: true,
            ..Default::default()
        };

        // Initially healthy item 12
        let items_ok = mgr
            .run_wq_health_check(&cfg, "inst-health12", true, false, true)
            .unwrap();
        assert_eq!(items_ok.len(), 12);
        assert_eq!(
            items_ok[11].state,
            crate::webquota::health::HealthCheckState::Ok
        );

        // Seed encrypted foreign owner ledger -> item 12 must fail with client_foreign_owner
        mgr.client_tx
            .seed_encrypted_foreign_owner_for_test("t-foreign", "other-app");
        let items_foreign = mgr
            .run_wq_health_check(&cfg, "inst-health12", true, false, true)
            .unwrap();
        assert_eq!(
            items_foreign[11].state,
            crate::webquota::health::HealthCheckState::Fail
        );
        assert_eq!(items_foreign[11].reason_code, "client_foreign_owner");
    }

    #[tokio::test]
    async fn background_recovery_route_publisher_publishes_managed_route_when_running() {
        use axum::{http::StatusCode, routing::get, Json, Router};

        let cfg_body = Arc::new(RwLock::new(json!({
            "config": {
                "web_channel": false,
                "multi_turn": true,
                "max_prompt_bytes": 64000,
                "stream_idle_timeout_sec": 30,
                "request_timeout_sec": 60,
                "auto_delete_conversation": false,
                "proxy_cooldown_min": 5,
                "per_ip_concurrent": 4,
                "per_ip_rpm": 10,
                "per_ip_rph": 100
            }
        })));
        let cfg_put = Arc::clone(&cfg_body);
        let cfg_get = Arc::clone(&cfg_body);
        let up_app = Router::new()
            .route(
                "/admin/api/config",
                get(move || {
                    let c = cfg_get.read().unwrap().clone();
                    async move { (StatusCode::OK, Json(c)) }
                })
                .put(move |Json(payload): Json<Value>| {
                    *cfg_put.write().unwrap() = json!({ "config": payload });
                    async move { (StatusCode::OK, Json(json!({ "ok": true }))) }
                }),
            )
            .route(
                "/v1/models",
                get(|| async move {
                    (
                        StatusCode::OK,
                        Json(json!({"data": [{"id": "gemini-4-neon"}]})),
                    )
                }),
            );
        let up_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = up_listener.local_addr().unwrap();
        let up_srv = tokio::spawn(async move {
            let _ = axum::serve(up_listener, up_app).await;
        });

        let tmp = tempfile::tempdir().unwrap();
        let gate = Arc::new(WebQuotaRemoteGate::new(false, "rk".into()));
        let mgr = WebQuotaManager::new_for_instance(
            "inst-bgrec",
            None,
            Some(tmp.path().to_path_buf()),
            gate,
        );
        let gw_base = format!("http://{}", up_addr);
        let plan = StackPlan::OwnGateway {
            gateway_port: up_addr.port(),
            relay_port: 0,
        };
        let (rt, bound) = mgr
            .start_and_bind_relay(
                gw_base.clone(),
                "gw-k".into(),
                "adm".into(),
                "loc".into(),
                None,
                0,
                &plan,
                true,
            )
            .await
            .unwrap();

        mgr.supervisor
            .seed_running_ready_for_test("inst-bgrec", 1, up_addr.port());
        {
            let mut ch = mgr.reconcile_channel.lock().await;
            ch.reset_epoch("inst-bgrec", 1);
        }
        mgr.install_recovery_route_publisher(
            rt,
            bound,
            gw_base,
            "adm".into(),
            "loc".into(),
            1,
        );

        let mut published = false;
        for _ in 0..40 {
            if mgr.route_table.mode() == WebQuotaMode::Managed {
                published = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert!(
            published,
            "recovery publisher must publish WebQuotaMode::Managed route"
        );
        assert_eq!(*mgr.actual_web_channel.read().unwrap(), Some(true));

        mgr.shutdown().await;
        up_srv.abort();
    }

    #[tokio::test]
    async fn b4_m7_single_reconciler_dedups_seq_and_revokes_route_when_config_verify_fails() {
        use axum::{http::StatusCode, routing::get, Json, Router};
        use crate::webquota::route::ReadyRole;
        use std::sync::atomic::AtomicUsize;

        let admin_cfg_hits = Arc::new(AtomicUsize::new(0));
        let hits_get = Arc::clone(&admin_cfg_hits);
        let hits_put = Arc::clone(&admin_cfg_hits);
        let reject_config = Arc::new(AtomicBool::new(true));
        let rej_get = Arc::clone(&reject_config);
        let cfg_store = Arc::new(RwLock::new(json!({
            "config": {
                "web_channel": false,
                "auto_delete_conversation": false,
                "max_prompt_bytes": 64000
            }
        })));
        let store_get = Arc::clone(&cfg_store);
        let store_put = Arc::clone(&cfg_store);

        let up_app = Router::new()
            .route(
                "/admin/api/config",
                get(move || {
                    let h = Arc::clone(&hits_get);
                    let r = Arc::clone(&rej_get);
                    let s = Arc::clone(&store_get);
                    async move {
                        h.fetch_add(1, Ordering::SeqCst);
                        if r.load(Ordering::SeqCst) {
                            // Ignores PUT and keeps returning web_channel=false!
                            (
                                StatusCode::OK,
                                Json(json!({
                                    "config": {
                                        "web_channel": false,
                                        "auto_delete_conversation": false,
                                        "max_prompt_bytes": 64000
                                    }
                                })),
                            )
                        } else {
                            (StatusCode::OK, Json(s.read().unwrap().clone()))
                        }
                    }
                })
                .put(move |Json(payload): Json<Value>| {
                    let h = Arc::clone(&hits_put);
                    let s = Arc::clone(&store_put);
                    async move {
                        h.fetch_add(1, Ordering::SeqCst);
                        *s.write().unwrap() = json!({ "config": payload });
                        (StatusCode::OK, Json(json!({ "ok": true })))
                    }
                }),
            )
            .route(
                "/v1/models",
                get(|| async {
                    (
                        StatusCode::OK,
                        Json(json!({"data": [{"id": "gemini-4-neon"}]})),
                    )
                }),
            );

        let up_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = up_listener.local_addr().unwrap();
        let up_srv = tokio::spawn(async move {
            let _ = axum::serve(up_listener, up_app).await;
        });

        let tmp = tempfile::tempdir().unwrap();
        let gate = Arc::new(WebQuotaRemoteGate::new(true, "rk".into()));
        let mgr = WebQuotaManager::new_for_instance(
            "inst-reconcile",
            None,
            Some(tmp.path().to_path_buf()),
            Arc::clone(&gate),
        );
        let gw_base = format!("http://{}", up_addr);
        let plan = StackPlan::OwnGateway {
            gateway_port: up_addr.port(),
            relay_port: 0,
        };
        let (rt, bound) = mgr
            .start_and_bind_relay(
                gw_base.clone(),
                "gw-k".into(),
                "adm".into(),
                "loc".into(),
                None,
                0,
                &plan,
                true,
            )
            .await
            .unwrap();
        // Pre-seed an unverified route to confirm failure actively revokes it!
        mgr.route_table.publish_route(
            "inst-reconcile".into(),
            WebQuotaMode::Managed,
            Arc::clone(&rt),
            Some(up_addr.port()),
            bound,
            vec!["web_channel".into(), "auto_delete_conversation".into()],
        );
        mgr.supervisor
            .seed_running_ready_for_test("inst-reconcile", 5, up_addr.port());
        {
            let mut ch = mgr.reconcile_channel.lock().await;
            ch.reset_epoch("inst-reconcile", 5);
        }

        // 1) Roundtrip /v1/models is 200 OK, BUT config readback mismatches -> MUST revoke route & degrade!
        let ev_seq1 = ReadyV1 {
            schema: 1,
            instance_id: "inst-reconcile".into(),
            epoch: 5,
            role: ReadyRole::Gateway,
            seq: 1,
            port: up_addr.port(),
            capabilities: vec!["models_v1".into()],
        };
        let ok1 = mgr
            .reconcile_managed_ready_event(ev_seq1.clone(), &rt, bound, &gw_base, "adm", "loc", 5)
            .await;
        assert!(!ok1);
        assert_eq!(mgr.route_table.mode(), WebQuotaMode::Unavailable);
        assert!(!mgr.route_table.has_verified_managed_route());
        assert!(gate.relay().is_none(), "remote gate must not expose unverified gateway");
        assert_eq!(*mgr.actual_web_channel.read().unwrap(), Some(false));
        let cfg = WebQuotaConfig {
            enabled: true,
            ..Default::default()
        };
        assert_eq!(mgr.build_status(&cfg, None).stage, "degraded");
        let hc = mgr
            .run_wq_health_check(&cfg, "inst-reconcile", true, false, true)
            .unwrap();
        assert_eq!(
            hc[4].state,
            crate::webquota::health::HealthCheckState::Fail,
            "Running PID with unverified config must NOT report gateway_ready=Ok"
        );

        // 2) Duplicate seq=1 or stale epoch=4 event MUST be dropped by ReadyChannelState with 0 admin hits!
        let hits_before_dup = admin_cfg_hits.load(Ordering::SeqCst);
        let dup_res = mgr
            .reconcile_managed_ready_event(ev_seq1, &rt, bound, &gw_base, "adm", "loc", 5)
            .await;
        let stale_ep = ReadyV1 {
            schema: 1,
            instance_id: "inst-reconcile".into(),
            epoch: 4,
            role: ReadyRole::Gateway,
            seq: 2,
            port: up_addr.port(),
            capabilities: vec!["models_v1".into()],
        };
        let stale_res = mgr
            .reconcile_managed_ready_event(stale_ep, &rt, bound, &gw_base, "adm", "loc", 5)
            .await;
        assert!(!dup_res && !stale_res);
        assert_eq!(admin_cfg_hits.load(Ordering::SeqCst), hits_before_dup);

        // 3) Next valid seq=2 after gateway honors config -> verifies readback and publishes Managed route!
        reject_config.store(false, Ordering::SeqCst);
        let ev_seq2 = ReadyV1 {
            schema: 1,
            instance_id: "inst-reconcile".into(),
            epoch: 5,
            role: ReadyRole::Gateway,
            seq: 2,
            port: up_addr.port(),
            capabilities: vec!["models_v1".into()],
        };
        let ok2 = mgr
            .reconcile_managed_ready_event(ev_seq2, &rt, bound, &gw_base, "adm", "loc", 5)
            .await;
        assert!(ok2);
        assert!(mgr.route_table.has_verified_managed_route());
        assert_eq!(mgr.build_status(&cfg, None).stage, "running");

        // 4) Attached external mode NEVER executes any admin config requests even if sent a ReadyV1!
        let hits_before_att = admin_cfg_hits.load(Ordering::SeqCst);
        *mgr.plan.write().unwrap() = Some(StackPlan::ReuseExternalRelay {
            relay_base: gw_base.clone(),
        });
        let ev_seq3 = ReadyV1 {
            schema: 1,
            instance_id: "inst-reconcile".into(),
            epoch: 5,
            role: ReadyRole::Gateway,
            seq: 3,
            port: up_addr.port(),
            capabilities: vec![],
        };
        assert!(
            !mgr.reconcile_managed_ready_event(ev_seq3, &rt, bound, &gw_base, "adm", "loc", 5)
                .await
        );
        assert_eq!(admin_cfg_hits.load(Ordering::SeqCst), hits_before_att);

        mgr.shutdown().await;
        up_srv.abort();
    }
}
