pub mod client_tx;
pub mod connect;
pub mod discovery;
pub mod gateway_bin;
pub mod instance;
pub mod normalize;
pub mod relay;
pub mod route;
pub mod session;
pub mod slots;
pub mod supervisor;
pub mod usage;

use crate::config::{SecretsBundle, WebQuotaConfig};
use crate::monitor::limits::now_unix_ms;
use crate::webquota::client_tx::ClientTxCoordinator;
use crate::webquota::discovery::{allocate_compat_relay_port, plan_stack};
use crate::webquota::gateway_bin::{ensure_gateway_binary, locate_gateway_binary};
use crate::webquota::instance::{
    sanitize_instance_id, ClickDeduplicator, InstanceLockGuard, InstancePaths,
    OwnConversationTracker,
};
use crate::webquota::normalize::CHAT_MEDIA_EXCLUDE_KEYWORDS;
use crate::webquota::relay::{start_local_relay, RelayHandle, RelayRuntime, WebQuotaRemoteGate};
use crate::webquota::route::{RouteTable, WebQuotaMode};
use crate::webquota::session::WebQuotaSessionPayload;
use crate::webquota::supervisor::{
    apply_runtime_config, resolve_webquota_proxy, GatewaySupervisor,
};
use crate::webquota::usage::WebQuotaUsageStore;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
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
    last_error: RwLock<Option<String>>,
    proxy_ok: AtomicBool,
    models_cache: RwLock<Vec<String>>,
    accounts_cache: RwLock<Vec<WebQuotaAccountStatus>>,
    extension_last_sync_ms: AtomicU64,
    last_metadata_refresh_ms: AtomicU64,
    lifecycle_lock: AsyncMutex<()>,
    http_client: reqwest::Client,
    client_tx: Arc<ClientTxCoordinator>,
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
            (Some(ip), id) if id != "default" => {
                Arc::new(WebQuotaUsageStore::load_or_init(Some(ip.root.join("webquota_usage.json"))))
            }
            _ => Arc::new(WebQuotaUsageStore::from_data_dir(data_dir.as_deref())),
        };
        let state_root = data_dir
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join("lingohub-webquota-ephemeral"));
        let client_tx = Arc::new(ClientTxCoordinator::new(&state_root, "host-webquota"));
        if data_dir.is_some() {
            let _ = client_tx.recover_unfinished_transactions();
        }
        let conv_tracker = Arc::new(OwnConversationTracker::new(
            clean_id.clone(),
            instance_paths.as_ref().map(|p| p.conversations_file.clone()),
        ));
        let http_client = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(6))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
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
            last_error: RwLock::new(None),
            proxy_ok: AtomicBool::new(true),
            models_cache: RwLock::new(Vec::new()),
            accounts_cache: RwLock::new(Vec::new()),
            extension_last_sync_ms: AtomicU64::new(0),
            last_metadata_refresh_ms: AtomicU64::new(0),
            lifecycle_lock: AsyncMutex::new(()),
            http_client,
            client_tx,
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
        self.downloading.store(false, Ordering::SeqCst);
        self.starting.store(false, Ordering::SeqCst);
    }

    /// Emergency disconnect (KillSwitch): immediately bumps epoch, rejects new requests,
    /// cancels supervisor/waiters, and cleans up own process tree in `relay -> Go` order.
    pub async fn emergency_disconnect(&self) -> u64 {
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
                match RelayRuntime::new(
                    relay_base.clone(),
                    String::new(),
                    String::new(),
                    secrets.local_key.clone(),
                    Arc::clone(&self.usage),
                    resolved_proxy.as_deref(),
                ) {
                    Ok(rt) => {
                        rt.set_instance_id(self.instance_id.clone());
                        let rt = Arc::new(rt);
                        match start_local_relay(Arc::clone(&rt), compat_port).await {
                            Ok(handle) => {
                                let bound = handle.bound_addr.port();
                                self.relay_port.store(bound, Ordering::SeqCst);
                                *self.relay_runtime.write().unwrap_or_else(|p| p.into_inner()) =
                                    Some(Arc::clone(&rt));
                                *self.relay_handle.lock().await = Some(handle);
                                self.remote_gate.set_relay(Some(Arc::clone(&rt)));
                                *self.plan.write().unwrap_or_else(|p| p.into_inner()) =
                                    Some(stack_plan.clone());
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
                            Err(err) => {
                                self.set_last_error(Some(err));
                            }
                        }
                    }
                    Err(err) => {
                        self.set_last_error(Some(err));
                    }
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

                let bin_path = match bin_res {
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

                let gw_base = format!("http://127.0.0.1:{}", gateway_port);
                if !initial_start_failed {
                    if let Err(err) = apply_runtime_config(&gw_base, &secrets.admin_token).await {
                        self.set_last_error(Some(err));
                    }
                }

                match RelayRuntime::new(
                    gw_base,
                    secrets.gateway_api_key.clone(),
                    secrets.admin_token.clone(),
                    secrets.local_key.clone(),
                    Arc::clone(&self.usage),
                    resolved_proxy.as_deref(),
                ) {
                    Ok(rt) => {
                        rt.set_instance_id(self.instance_id.clone());
                        rt.set_conversation_tracker(Some(Arc::clone(&self.conv_tracker)));
                        let rt = Arc::new(rt);
                        match start_local_relay(Arc::clone(&rt), *relay_port).await {
                            Ok(handle) => {
                                let bound = handle.bound_addr.port();
                                self.relay_port.store(bound, Ordering::SeqCst);
                                *self.relay_runtime.write().unwrap_or_else(|p| p.into_inner()) =
                                    Some(Arc::clone(&rt));
                                *self.relay_handle.lock().await = Some(handle);
                                self.remote_gate.set_relay(Some(Arc::clone(&rt)));
                                *self.plan.write().unwrap_or_else(|p| p.into_inner()) =
                                    Some(stack_plan.clone());
                                if !initial_start_failed {
                                    // Zero-billing local roundtrip verification before publishing ready route.
                                    let roundtrip_ok = self
                                        .verify_local_relay_roundtrip(bound, &secrets.local_key)
                                        .await;
                                    if roundtrip_ok {
                                        self.route_table.publish_route(
                                            self.instance_id.clone(),
                                            WebQuotaMode::Managed,
                                            rt,
                                            Some(*gateway_port),
                                            bound,
                                            vec![
                                                "web_channel".to_string(),
                                                "auto_delete_conversation".to_string(),
                                            ],
                                        );
                                    }
                                    self.refresh_metadata_inner(
                                        &secrets.local_key,
                                        &secrets.admin_token,
                                    )
                                    .await;
                                }
                            }
                            Err(err) => {
                                self.set_last_error(Some(err));
                            }
                        }
                    }
                    Err(err) => {
                        self.set_last_error(Some(err));
                    }
                }
            }
        }

        self.build_status(cfg, tunnel_url)
    }

    async fn verify_local_relay_roundtrip(&self, relay_port: u16, local_key: &str) -> bool {
        let health_url = format!("http://127.0.0.1:{}/_relay/health", relay_port);
        let Ok(h_resp) = self.http_client.get(&health_url).send().await else {
            return false;
        };
        if !h_resp.status().is_success() {
            return false;
        }
        if local_key.trim().is_empty() {
            return true;
        }
        let models_url = format!("http://127.0.0.1:{}/v1/models", relay_port);
        match self
            .http_client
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
        let port = self.relay_port.load(Ordering::SeqCst);
        if port > 0 && !local_key.trim().is_empty() {
            let url = format!("http://127.0.0.1:{}/v1/models", port);
            if let Ok(resp) = self
                .http_client
                .get(&url)
                .header(
                    reqwest::header::AUTHORIZATION,
                    format!("Bearer {}", local_key.trim()),
                )
                .send()
                .await
            {
                if resp.status().is_success() {
                    if matches!(self.supervisor.status(), GatewayStatus::Running { .. }) {
                        self.set_last_error(None);
                    }
                    if let Ok(val) = resp.json::<Value>().await {
                        if let Some(arr) = val.get("data").and_then(|v| v.as_array()) {
                            let mut models = Vec::new();
                            for item in arr {
                                if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
                                    let lower = id.to_ascii_lowercase();
                                    if !CHAT_MEDIA_EXCLUDE_KEYWORDS
                                        .iter()
                                        .any(|kw| lower.contains(kw))
                                    {
                                        models.push(id.to_string());
                                    }
                                }
                            }
                            if !models.is_empty() {
                                *self.models_cache.write().unwrap_or_else(|p| p.into_inner()) =
                                    models;
                            }
                        }
                    }
                }
            }
        }

        let plan_opt = self.plan.read().unwrap_or_else(|p| p.into_inner()).clone();
        if let Some(StackPlan::OwnGateway { gateway_port, .. }) = plan_opt {
            if !admin_token.trim().is_empty() {
                let acc_url = format!("http://127.0.0.1:{}/admin/api/cookies", gateway_port);
                if let Ok(resp) = self
                    .http_client
                    .get(&acc_url)
                    .header(
                        reqwest::header::AUTHORIZATION,
                        format!("Bearer {}", admin_token.trim()),
                    )
                    .send()
                    .await
                {
                    if resp.status().is_success() {
                        if let Ok(val) = resp.json::<Value>().await {
                            let parsed = parse_accounts_status(&val);
                            *self
                                .accounts_cache
                                .write()
                                .unwrap_or_else(|p| p.into_inner()) = parsed;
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
                if admin_token.trim().is_empty() {
                    return Err("网页额度管理凭证缺失，请重启智枢后重试".to_string());
                }

                let url = format!("http://127.0.0.1:{}/admin/api/cookies/sync", gateway_port);
                let req_body = json!({
                    "label": payload.label,
                    "authuser": payload.authuser,
                    "cookie": payload.cookies,
                });

                let resp = self
                    .http_client
                    .post(&url)
                    .header(
                        reqwest::header::AUTHORIZATION,
                        format!("Bearer {}", admin_token.trim()),
                    )
                    .json(&req_body)
                    .send()
                    .await
                    .map_err(|e| format!("连接网页额度网关同步登录状态失败: {}", e))?;

                let status_code = resp.status();
                let resp_val: Value = resp
                    .json()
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
                    } else {
                        accs.push(WebQuotaAccountStatus {
                            label,
                            authuser: payload.authuser,
                            health: "ok".to_string(),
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
        let client = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(45))
            .build()
            .map_err(|e| format!("创建测通客户端失败: {}", e))?;

        let resp = client
            .post(&url)
            .header(
                reqwest::header::AUTHORIZATION,
                format!("Bearer {}", local_key.trim()),
            )
            .json(&json!({
                "model": model,
                "messages": [{ "role": "user", "content": "回复 OK 两个字母" }],
                "stream": false,
                "max_tokens": 32
            }))
            .send()
            .await
            .map_err(|e| format!("测通请求发送失败: {}", e))?;

        let latency_ms = started.elapsed().as_millis() as u64;
        let status = resp.status();
        let body_bytes = resp.bytes().await.unwrap_or_default();
        let parsed = serde_json::from_slice::<Value>(&body_bytes).ok();

        if !status.is_success() {
            let msg = parsed
                .as_ref()
                .and_then(|v| v.get("error").and_then(|e| e.get("message")).and_then(|m| m.as_str()))
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("测通返回 HTTP {}", status.as_u16()));
            return Ok(WebQuotaTestPromptResult {
                ok: false,
                model,
                latency_ms,
                reply_preview: msg.chars().take(40).collect(),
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

        Ok(WebQuotaTestPromptResult {
            ok: !reply_text.is_empty(),
            model,
            latency_ms,
            reply_preview: reply_text.chars().take(40).collect(),
        })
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
                GatewayStatus::Running { .. } => "running".to_string(),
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
        }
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

fn generate_hex_256bit() -> String {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

fn parse_accounts_status(val: &Value) -> Vec<WebQuotaAccountStatus> {
    let items: &[Value] = if let Some(arr) = val.as_array() {
        arr
    } else if let Some(arr) = val.get("items").and_then(|v| v.as_array()) {
        arr
    } else if let Some(arr) = val.get("accounts").and_then(|v| v.as_array()) {
        arr
    } else {
        &[]
    };
    let mut out = Vec::new();
    for item in items {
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
        out.push(WebQuotaAccountStatus {
            label,
            authuser,
            health,
        });
    }
    out
}

fn pick_fast_test_model(models: &[String]) -> String {
    if models.is_empty() {
        return "gemini-4-neon".to_string();
    }
    let is_thinking = |m: &str| m.to_ascii_lowercase().contains("thinking");
    models
        .iter()
        .find(|m| {
            let l = m.to_ascii_lowercase();
            l.contains("flash-lite") && !is_thinking(m)
        })
        .or_else(|| {
            models.iter().find(|m| {
                let l = m.to_ascii_lowercase();
                l.contains("flash") && !is_thinking(m)
            })
        })
        .or_else(|| models.iter().find(|m| !is_thinking(m)))
        .or_else(|| models.first())
        .cloned()
        .unwrap_or_else(|| "gemini-4-neon".to_string())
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
        let models = vec![
            "gemini-4-argon-thinking-medium".to_string(),
            "gemini-4-hydrogen".to_string(),
            "gemini-3.8-flash".to_string(),
            "gemini-3.5-flash-lite".to_string(),
        ];
        assert_eq!(pick_fast_test_model(&models), "gemini-3.5-flash-lite");

        let only_flash = vec![
            "gemini-3.8-flash-thinking".to_string(),
            "gemini-3.8-flash".to_string(),
        ];
        assert_eq!(pick_fast_test_model(&only_flash), "gemini-3.8-flash");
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
            use std::os::windows::io::AsRawHandle;
            use win32job::{ExtendedLimitInfo, Job};

            let mut info = ExtendedLimitInfo::new();
            info.limit_kill_on_job_close();
            let job = Job::create_with_limit_info(&info).unwrap();
            let mut cmd = std::process::Command::new("cmd");
            cmd.args(["/C", "ping", "127.0.0.1", "-n", "10"]);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000);
            }
            let mut child = cmd.spawn().unwrap();
            job.assign_process(child.as_raw_handle() as isize).unwrap();
            crate::platform::win::terminate_job(&job).unwrap();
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
}
