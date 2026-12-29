use crate::config::{BudgetMode, GuardMode};
use crate::webquota::budget::apply_three_layer_budget;
use crate::webquota::client_tx::fmt_err;
use crate::webquota::discovery::bind_exclusive_tokio;
use crate::webquota::guard::{
    extract_declared_tool_names, parse_tool_contract_spec, validate_nonstream_completion_contract,
    AttemptLedger, SseStreamInspector, StreamOutcome, ToolContractSpec, MAX_TOOL_ARGS_TOTAL_BYTES,
};
use crate::webquota::instance::OwnConversationTracker;
use crate::webquota::normalize::{
    detect_upstream_context_length_exceeded, enrich_models_response_body,
    is_proxy_unavailable_error, is_retryable_sse_error, is_transient_502_error,
    normalize_chat_request_body_with_media_scrub, sanitize_upstream_400_message,
    sanitize_upstream_502_detail,
    DEFAULT_CONTEXT_LENGTH, MAX_INLINE_PROMPT_BYTES,
};
use crate::webquota::supervisor::{
    reset_cooled_proxies_detailed, tcp_probe_addr, ProxyCooldownResetOutcome,
};
use crate::webquota::usage::WebQuotaUsageStore;
use axum::{
    body::Body,
    extract::{Request, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::any,
    Json, Router,
};
use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex, RwLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
#[cfg(test)]
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// 入口读取上限：允许中继从本地客户端读取并尝试规范化裁剪的最大原始请求体字节数（7.6 MB）。
/// 与最终转发硬上限 `MAX_INLINE_PROMPT_BYTES`（3,800,000 字节）严格区分。
pub const MAX_RELAY_BODY_BYTES: usize = MAX_INLINE_PROMPT_BYTES * 2;
const DEFAULT_TRANSIENT_RETRY_DELAY: Duration = Duration::from_millis(1500);
const DEFAULT_UPSTREAM_REQUEST_TIMEOUT: Duration = Duration::from_secs(360);
const DEFAULT_STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(180);

fn is_safe_idempotent_method(method: &Method) -> bool {
    matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
}

fn build_single_shot_upstream_client(
    connect_timeout: Duration,
    timeout: Option<Duration>,
) -> Result<reqwest::Client, String> {
    let mut b = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(connect_timeout);
    if let Some(to) = timeout {
        b = b.timeout(to);
    }
    b.build()
        .map_err(|e| fmt_err("初始化网页额度中继单发 HTTP 客户端失败", &e))
}

pub fn constant_time_str_eq(a: &str, b: &str) -> bool {
    !a.is_empty()
        && !b.is_empty()
        && a.len() == b.len()
        && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

fn parse_proxy_host_port(proxy_url: Option<&str>) -> Option<(String, u16)> {
    let raw = proxy_url?.trim();
    if raw.is_empty() {
        return None;
    }
    let with_scheme = if raw.contains("://") {
        raw.to_string()
    } else {
        format!("http://{}", raw)
    };
    let parsed = reqwest::Url::parse(&with_scheme).ok()?;
    let host = parsed.host_str()?.to_string();
    let port = parsed.port_or_known_default()?;
    Some((host, port))
}

pub struct RelayHandle {
    pub bound_addr: SocketAddr,
    shutdown_tx: Option<oneshot::Sender<()>>,
    ct: CancellationToken,
    task: JoinHandle<()>,
}

impl RelayHandle {
    pub async fn shutdown(mut self) {
        self.ct.cancel();
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        let _ = tokio::time::timeout(Duration::from_secs(3), self.task).await;
    }
}

pub struct WebQuotaRemoteGate {
    enabled: AtomicBool,
    key: RwLock<String>,
    relay: RwLock<Option<Arc<RelayRuntime>>>,
    cloudflare_only: AtomicBool,
}

impl Default for WebQuotaRemoteGate {
    fn default() -> Self {
        Self::new(false, String::new())
    }
}

impl WebQuotaRemoteGate {
    pub fn new(enabled: bool, key: String) -> Self {
        Self {
            enabled: AtomicBool::new(enabled),
            key: RwLock::new(key.trim().to_string()),
            relay: RwLock::new(None),
            cloudflare_only: AtomicBool::new(false),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::SeqCst);
    }

    pub fn set_key(&self, key: String) {
        *self.key.write().unwrap_or_else(|p| p.into_inner()) = key.trim().to_string();
    }

    pub fn key(&self) -> String {
        self.key
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn matches_key(&self, candidate: &str) -> bool {
        let guard = self.key.read().unwrap_or_else(|p| p.into_inner());
        constant_time_str_eq(&guard, candidate)
    }

    pub fn set_relay(&self, relay: Option<Arc<RelayRuntime>>) {
        *self.relay.write().unwrap_or_else(|p| p.into_inner()) = relay;
    }

    pub fn relay(&self) -> Option<Arc<RelayRuntime>> {
        self.relay
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn set_cloudflare_only(&self, cf_only: bool) {
        self.cloudflare_only.store(cf_only, Ordering::SeqCst);
    }

    pub fn is_cloudflare_only(&self) -> bool {
        self.cloudflare_only.load(Ordering::SeqCst)
    }
}

#[derive(Clone)]
struct WebQuotaRemoteRouteState {
    gate: Arc<WebQuotaRemoteGate>,
    auth: Arc<crate::mcp::auth::AuthContext>,
    service: Arc<crate::mcp::tools::AxonMcpService>,
}

/// Pluggable HTTP extension mounting `/webquota/{key}` and `/webquota/{key}/{*rest}`
/// onto the core MCP axum router without creating any core -> webquota dependency.
pub struct WebQuotaRemoteExtension {
    gate: Arc<WebQuotaRemoteGate>,
    auth: Arc<crate::mcp::auth::AuthContext>,
    service: Arc<crate::mcp::tools::AxonMcpService>,
}

impl WebQuotaRemoteExtension {
    pub fn new(
        gate: Arc<WebQuotaRemoteGate>,
        auth: Arc<crate::mcp::auth::AuthContext>,
        service: Arc<crate::mcp::tools::AxonMcpService>,
    ) -> Self {
        Self {
            gate,
            auth,
            service,
        }
    }
}

impl crate::mcp::server::HttpExtension for WebQuotaRemoteExtension {
    fn mount(&self, router: Router) -> Router {
        let ext_state = WebQuotaRemoteRouteState {
            gate: Arc::clone(&self.gate),
            auth: Arc::clone(&self.auth),
            service: Arc::clone(&self.service),
        };
        let ext_router = Router::new()
            .route("/webquota/{key}", any(webquota_remote_root_handler))
            .route("/webquota/{key}/{*rest}", any(webquota_remote_subpath_handler))
            .with_state(ext_state);
        router.merge(ext_router)
    }
}

async fn webquota_remote_root_handler(
    State(state): State<WebQuotaRemoteRouteState>,
    axum::extract::Path(key): axum::extract::Path<String>,
    req: Request,
) -> Response {
    handle_webquota_remote(state, key, None, req).await
}

async fn webquota_remote_subpath_handler(
    State(state): State<WebQuotaRemoteRouteState>,
    axum::extract::Path((key, rest)): axum::extract::Path<(String, String)>,
    req: Request,
) -> Response {
    handle_webquota_remote(state, key, Some(rest), req).await
}

fn webquota_404() -> Response {
    (StatusCode::NOT_FOUND, "not found").into_response()
}

async fn handle_webquota_remote(
    state: WebQuotaRemoteRouteState,
    path_key: String,
    subpath: Option<String>,
    req: Request,
) -> Response {
    use crate::mcp::auth::CorsDecision;
    use crate::mcp::server::{
        apply_cors_headers, extract_client_ip, has_tunnel_forward_headers, header_str,
    };

    let redacted_path = if subpath.is_some() {
        "/webquota/[REDACTED]/..."
    } else {
        "/webquota/[REDACTED]"
    };

    // 1. Duplicate Host / DNS Rebinding protection
    if req.headers().get_all(header::HOST).iter().count() > 1 {
        state.service.inner().log_vault.emit_log(
            "WARN",
            "webquota_remote",
            &format!("404 {} {} blocked: multiple Host headers", req.method(), redacted_path),
        );
        return webquota_404();
    }

    let (host, origin, req_cors_hdrs, has_tunnel_fwd, client_ip) = {
        let headers = req.headers();
        (
            header_str(headers, header::HOST).map(ToString::to_string),
            header_str(headers, header::ORIGIN).map(ToString::to_string),
            header_str(headers, header::ACCESS_CONTROL_REQUEST_HEADERS).map(ToString::to_string),
            has_tunnel_forward_headers(headers),
            extract_client_ip(headers, &state.auth),
        )
    };

    let cors = state.auth.check_host_and_cors(
        host.as_deref(),
        origin.as_deref(),
        has_tunnel_fwd,
        true,
    );
    if let CorsDecision::RejectDnsRebinding(reason) = cors {
        state.service.inner().log_vault.emit_log(
            "WARN",
            "webquota_remote",
            &format!("404 {} {} blocked: {}", req.method(), redacted_path, reason),
        );
        return webquota_404();
    }

    // 2. Kill switch
    if state.service.inner().approval_gate.is_kill_switched() {
        return webquota_404();
    }

    // 3. Reject Cloudflare quick-tunnel / Cf-Connecting-Ip anonymous tunnel requests
    if req.headers().contains_key("cf-connecting-ip") || state.gate.is_cloudflare_only() {
        state.service.inner().log_vault.emit_log(
            "WARN",
            "webquota_remote",
            &format!("404 {} {} blocked: cloudflare tunnel rejected", req.method(), redacted_path),
        );
        return webquota_404();
    }

    // 4. Rate limit
    if state.auth.is_auth_rate_limited(&client_ip) {
        return webquota_404();
    }

    // 5. Gate enabled + relay present + constant-time key verification
    let enabled = state.gate.is_enabled();
    let relay_opt = state.gate.relay();
    let key_ok = state.gate.matches_key(&path_key);
    let Some(relay) = relay_opt.filter(|_| enabled && key_ok) else {
        state.auth.record_auth_failure(&client_ip);
        state.service.inner().log_vault.emit_log(
            "WARN",
            "webquota_remote",
            &format!("404 {} {}", req.method(), redacted_path),
        );
        return webquota_404();
    };

    if *req.method() == Method::OPTIONS {
        let mut resp = StatusCode::NO_CONTENT.into_response();
        if origin.is_some() {
            apply_cors_headers(
                resp.headers_mut(),
                origin.as_deref(),
                req_cors_hdrs.as_deref(),
            );
        }
        return resp;
    }

    let content_length = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());
    if content_length.is_some_and(|n| n > MAX_RELAY_BODY_BYTES as u64) {
        return (StatusCode::PAYLOAD_TOO_LARGE, "request payload exceeds limit").into_response();
    }

    let base_sub = match subpath {
        Some(rest) if !rest.is_empty() => format!("/{}", rest.trim_start_matches('/')),
        _ => "/".to_string(),
    };
    let forward_path = match req.uri().query() {
        Some(q) if !q.is_empty() => format!("{}?{}", base_sub, q),
        _ => base_sub,
    };

    let (parts, body) = req.into_parts();
    let body_bytes = match axum::body::to_bytes(body, MAX_RELAY_BODY_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            return (StatusCode::PAYLOAD_TOO_LARGE, "request payload exceeds limit").into_response();
        }
    };

    let mut resp = relay
        .forward_authorized(parts.method, forward_path, parts.headers, body_bytes)
        .await;
    if matches!(cors, CorsDecision::AllowTunnelCors)
        || (matches!(cors, CorsDecision::AllowLocal) && origin.is_some())
    {
        apply_cors_headers(
            resp.headers_mut(),
            origin.as_deref(),
            req_cors_hdrs.as_deref(),
        );
    }
    resp
}

pub const DEFAULT_LOCAL_INFLIGHT_LIMIT: usize = 16;
pub const DEFAULT_LOCAL_RPM_LIMIT: usize = 60;
pub const DEFAULT_LOCAL_RPH_LIMIT: usize = 1200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayLoadSnapshot {
    pub rph: usize,
    pub rph_limit: usize,
    pub rpm: usize,
    pub rpm_limit: usize,
    pub inflight: usize,
    pub inflight_limit: usize,
    pub local_rejected_count: u64,
    pub empty_frame_count: u64,
    #[serde(default)]
    pub incomplete_stream_count: u64,
    #[serde(default)]
    pub guard_contract_error_count: u64,
}

pub struct GatewayLoadCounters {
    inflight_limit: usize,
    rpm_limit: usize,
    rph_limit: usize,
    inflight: Arc<AtomicUsize>,
    timestamps: StdMutex<VecDeque<Instant>>,
    local_rejected_count: AtomicU64,
    empty_frame_count: AtomicU64,
    incomplete_stream_count: AtomicU64,
    guard_contract_error_count: AtomicU64,
}

impl Default for GatewayLoadCounters {
    fn default() -> Self {
        Self::new(
            DEFAULT_LOCAL_INFLIGHT_LIMIT,
            DEFAULT_LOCAL_RPM_LIMIT,
            DEFAULT_LOCAL_RPH_LIMIT,
        )
    }
}

impl GatewayLoadCounters {
    pub fn new(inflight_limit: usize, rpm_limit: usize, rph_limit: usize) -> Self {
        Self {
            inflight_limit: inflight_limit.max(1),
            rpm_limit: rpm_limit.max(1),
            rph_limit: rph_limit.max(1),
            inflight: Arc::new(AtomicUsize::new(0)),
            timestamps: StdMutex::new(VecDeque::new()),
            local_rejected_count: AtomicU64::new(0),
            empty_frame_count: AtomicU64::new(0),
            incomplete_stream_count: AtomicU64::new(0),
            guard_contract_error_count: AtomicU64::new(0),
        }
    }

    fn prune_locked(q: &mut VecDeque<Instant>, now: Instant) {
        let one_hour = Duration::from_secs(3600);
        while let Some(&front) = q.front() {
            if now.duration_since(front) >= one_hour {
                q.pop_front();
            } else {
                break;
            }
        }
    }

    pub fn try_acquire_metered(&self) -> Result<InflightSlotGuard, &'static str> {
        let now = Instant::now();
        let one_min = Duration::from_secs(60);

        let mut q = self.timestamps.lock().unwrap_or_else(|p| p.into_inner());
        Self::prune_locked(&mut q, now);

        let cur_inflight = self.inflight.load(Ordering::SeqCst);
        if cur_inflight >= self.inflight_limit {
            self.local_rejected_count.fetch_add(1, Ordering::SeqCst);
            return Err("本地网关并发请求已达上限（16 并发），请稍后重试。");
        }

        let rph = q.len();
        if rph >= self.rph_limit {
            self.local_rejected_count.fetch_add(1, Ordering::SeqCst);
            return Err("本地网关每小时请求已达上限（1200 RPH），请稍后重试。");
        }

        let rpm = q.iter().rev().take_while(|t| now.duration_since(**t) < one_min).count();
        if rpm >= self.rpm_limit {
            self.local_rejected_count.fetch_add(1, Ordering::SeqCst);
            return Err("本地网关每分钟请求已达上限（60 RPM），请稍后重试。");
        }

        self.inflight.fetch_add(1, Ordering::SeqCst);
        q.push_back(now);
        Ok(InflightSlotGuard {
            inflight: Arc::clone(&self.inflight),
        })
    }

    pub fn record_empty_frame(&self) {
        self.empty_frame_count.fetch_add(1, Ordering::SeqCst);
    }

    pub fn record_incomplete_stream(&self) {
        self.incomplete_stream_count.fetch_add(1, Ordering::SeqCst);
    }

    pub fn record_guard_contract_error(&self) {
        self.guard_contract_error_count
            .fetch_add(1, Ordering::SeqCst);
    }

    pub fn snapshot(&self) -> GatewayLoadSnapshot {
        let now = Instant::now();
        let one_min = Duration::from_secs(60);
        let mut q = self.timestamps.lock().unwrap_or_else(|p| p.into_inner());
        Self::prune_locked(&mut q, now);
        let rph = q.len();
        let rpm = q.iter().rev().take_while(|t| now.duration_since(**t) < one_min).count();
        GatewayLoadSnapshot {
            rph,
            rph_limit: self.rph_limit,
            rpm,
            rpm_limit: self.rpm_limit,
            inflight: self.inflight.load(Ordering::SeqCst),
            inflight_limit: self.inflight_limit,
            local_rejected_count: self.local_rejected_count.load(Ordering::SeqCst),
            empty_frame_count: self.empty_frame_count.load(Ordering::SeqCst),
            incomplete_stream_count: self.incomplete_stream_count.load(Ordering::SeqCst),
            guard_contract_error_count: self.guard_contract_error_count.load(Ordering::SeqCst),
        }
    }
}

pub struct InflightSlotGuard {
    inflight: Arc<AtomicUsize>,
}

impl Drop for InflightSlotGuard {
    fn drop(&mut self) {
        self.inflight.fetch_sub(1, Ordering::SeqCst);
    }
}

pub struct RelayRuntime {
    instance_id: RwLock<String>,
    upstream: String,
    upstream_api_key: String,
    admin_token: String,
    local_key: RwLock<String>,
    usage: Arc<WebQuotaUsageStore>,
    proxy_host_port: Option<(String, u16)>,
    http_client: reqwest::Client,
    transient_retry_delay: Duration,
    request_timeout: Duration,
    stream_idle_timeout: Duration,
    load: Arc<GatewayLoadCounters>,
    disconnected: AtomicBool,
    conv_tracker: RwLock<Option<Arc<OwnConversationTracker>>>,
    budget_mode: RwLock<BudgetMode>,
    guard_mode: RwLock<GuardMode>,
    scrub_upload_metadata: AtomicBool,
    strict_media_scrub: AtomicBool,
    last_stream_outcome: Arc<RwLock<Option<StreamOutcome>>>,
    recent_warnings: StdMutex<VecDeque<String>>,
}

impl RelayRuntime {
    pub fn new(
        upstream: String,
        upstream_api_key: String,
        admin_token: String,
        local_key: String,
        usage: Arc<WebQuotaUsageStore>,
        proxy_url: Option<&str>,
    ) -> Result<Self, String> {
        Self::new_with_retry_delay(
            upstream,
            upstream_api_key,
            admin_token,
            local_key,
            usage,
            proxy_url,
            DEFAULT_TRANSIENT_RETRY_DELAY,
        )
    }

    pub fn new_with_retry_delay(
        upstream: String,
        upstream_api_key: String,
        admin_token: String,
        local_key: String,
        usage: Arc<WebQuotaUsageStore>,
        proxy_url: Option<&str>,
        transient_retry_delay: Duration,
    ) -> Result<Self, String> {
        let http_client = build_single_shot_upstream_client(Duration::from_secs(5), None)?;
        Ok(Self {
            instance_id: RwLock::new("default".to_string()),
            upstream: upstream.trim_end_matches('/').to_string(),
            upstream_api_key: upstream_api_key.trim().to_string(),
            admin_token: admin_token.trim().to_string(),
            local_key: RwLock::new(local_key.trim().to_string()),
            usage,
            proxy_host_port: parse_proxy_host_port(proxy_url),
            http_client,
            transient_retry_delay,
            request_timeout: DEFAULT_UPSTREAM_REQUEST_TIMEOUT,
            stream_idle_timeout: DEFAULT_STREAM_IDLE_TIMEOUT,
            load: Arc::new(GatewayLoadCounters::default()),
            disconnected: AtomicBool::new(false),
            conv_tracker: RwLock::new(None),
            budget_mode: RwLock::new(BudgetMode::Apply),
            guard_mode: RwLock::new(GuardMode::Observe),
            scrub_upload_metadata: AtomicBool::new(true),
            strict_media_scrub: AtomicBool::new(false),
            last_stream_outcome: Arc::new(RwLock::new(None)),
            recent_warnings: StdMutex::new(VecDeque::with_capacity(64)),
        })
    }

    pub fn with_v23_modes(self, budget_mode: BudgetMode, guard_mode: GuardMode) -> Self {
        self.set_v23_modes(budget_mode, guard_mode);
        self
    }

    pub fn set_v23_modes(&self, budget_mode: BudgetMode, guard_mode: GuardMode) {
        *self.budget_mode.write().unwrap_or_else(|p| p.into_inner()) = budget_mode;
        *self.guard_mode.write().unwrap_or_else(|p| p.into_inner()) = guard_mode;
    }

    pub fn with_media_scrub_policy(
        self,
        scrub_upload_metadata: bool,
        strict_media_scrub: bool,
    ) -> Self {
        self.set_media_scrub_policy(scrub_upload_metadata, strict_media_scrub);
        self
    }

    pub fn set_media_scrub_policy(&self, scrub_upload_metadata: bool, strict_media_scrub: bool) {
        self.scrub_upload_metadata
            .store(scrub_upload_metadata, Ordering::SeqCst);
        self.strict_media_scrub
            .store(strict_media_scrub, Ordering::SeqCst);
    }

    pub fn budget_mode(&self) -> BudgetMode {
        *self.budget_mode.read().unwrap_or_else(|p| p.into_inner())
    }

    pub fn guard_mode(&self) -> GuardMode {
        *self.guard_mode.read().unwrap_or_else(|p| p.into_inner())
    }

    pub fn last_stream_outcome(&self) -> Option<StreamOutcome> {
        self.last_stream_outcome
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    fn set_last_stream_outcome(&self, outcome: StreamOutcome) {
        *self
            .last_stream_outcome
            .write()
            .unwrap_or_else(|p| p.into_inner()) = Some(outcome);
    }

    pub fn recent_warnings(&self) -> Vec<String> {
        self.recent_warnings
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    fn emit_relay_warn(&self, code: &str, detail: &str) {
        let redacted =
            crate::log_vault::LogVault::redact(&format!("[webquota_relay] {} {}", code, detail));
        let mut guard = self
            .recent_warnings
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if guard.len() >= 64 {
            guard.pop_front();
        }
        guard.push_back(redacted);
    }

    pub fn with_timeouts(mut self, request_timeout: Duration, stream_idle_timeout: Duration) -> Self {
        self.request_timeout = request_timeout.max(Duration::from_millis(1));
        self.stream_idle_timeout = stream_idle_timeout.max(Duration::from_millis(1));
        self
    }

    pub fn with_load_limits(mut self, inflight_limit: usize, rpm_limit: usize, rph_limit: usize) -> Self {
        self.load = Arc::new(GatewayLoadCounters::new(inflight_limit, rpm_limit, rph_limit));
        self
    }

    pub fn set_instance_id(&self, id: String) {
        *self.instance_id.write().unwrap_or_else(|p| p.into_inner()) = id;
    }

    pub fn set_conversation_tracker(&self, tracker: Option<Arc<OwnConversationTracker>>) {
        *self.conv_tracker.write().unwrap_or_else(|p| p.into_inner()) = tracker;
    }

    pub fn mark_disconnected(&self, disconnected: bool) {
        self.disconnected.store(disconnected, Ordering::SeqCst);
    }

    pub fn load_snapshot(&self) -> GatewayLoadSnapshot {
        self.load.snapshot()
    }

    pub fn upstream(&self) -> &str {
        &self.upstream
    }

    pub fn set_local_key(&self, new_key: String) {
        *self.local_key.write().unwrap_or_else(|p| p.into_inner()) = new_key.trim().to_string();
    }

    pub fn local_key_matches(&self, candidate: &str) -> bool {
        let guard = self.local_key.read().unwrap_or_else(|p| p.into_inner());
        let clean = candidate.trim().trim_start_matches('\u{feff}');
        constant_time_str_eq(&guard, clean)
    }

    fn record_owned_conversation_if_present(&self, val: &Value) {
        let Some(cid) = val
            .get("conversation_id")
            .or_else(|| val.get("chat_id"))
            .and_then(|v| v.as_str())
        else {
            return;
        };
        if let Some(ref tracker) = *self.conv_tracker.read().unwrap_or_else(|p| p.into_inner()) {
            tracker.record_owned(cid);
        }
    }

    pub async fn probe_upstream_health(&self) -> bool {
        let Ok(client) = build_single_shot_upstream_client(
            Duration::from_millis(800),
            Some(Duration::from_millis(800)),
        ) else {
            return false;
        };
        let url = format!("{}/v1/models", self.upstream);
        let mut req = client.get(&url);
        if !self.upstream_api_key.is_empty() {
            req = req.header(
                reqwest::header::AUTHORIZATION,
                format!("Bearer {}", self.upstream_api_key),
            );
        }
        if let Ok(resp) = req.send().await {
            if resp.status().is_success() {
                return true;
            }
        }
        if self.upstream_api_key.is_empty() {
            let health_url = format!("{}/_relay/health", self.upstream);
            if let Ok(resp) = client.get(&health_url).send().await {
                return resp.status().is_success();
            }
        }
        false
    }

    async fn send_upstream_once(
        &self,
        method: &Method,
        target_url: &str,
        req_headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<reqwest::Response, reqwest::Error> {
        let req_method = reqwest::Method::from_bytes(method.as_str().as_bytes())
            .unwrap_or(reqwest::Method::POST);
        let mut connection_tokens: Vec<String> = Vec::new();
        for val in req_headers.get_all(header::CONNECTION) {
            if let Ok(s) = val.to_str() {
                for item in s.split(',') {
                    let tok = item.trim().to_ascii_lowercase();
                    if !tok.is_empty() {
                        connection_tokens.push(tok);
                    }
                }
            }
        }

        let mut builder = self.http_client.request(req_method, target_url);
        for (name, value) in req_headers.iter() {
            let lower = name.as_str().to_ascii_lowercase();
            if should_strip_request_header(&lower, &connection_tokens) {
                continue;
            }
            if let (Ok(rn), Ok(rv)) = (
                reqwest::header::HeaderName::from_bytes(name.as_str().as_bytes()),
                reqwest::header::HeaderValue::from_bytes(value.as_bytes()),
            ) {
                builder = builder.header(rn, rv);
            }
        }

        if !self.upstream_api_key.is_empty() {
            builder = builder.header(
                reqwest::header::AUTHORIZATION,
                format!("Bearer {}", self.upstream_api_key),
            );
        }
        if !body.is_empty() {
            builder = builder.body(body.clone());
        }
        builder.send().await
    }

    pub async fn forward_authorized(
        self: &Arc<Self>,
        method: Method,
        path_and_query: String,
        req_headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        if self.disconnected.load(Ordering::SeqCst) {
            return relay_err(
                StatusCode::SERVICE_UNAVAILABLE,
                "route_disconnected",
                Some("route_disconnected"),
                "网页额度链路已断开，已拒绝新请求。",
            );
        }

        if body.len() > MAX_RELAY_BODY_BYTES {
            return relay_err(
                StatusCode::PAYLOAD_TOO_LARGE,
                "invalid_request_error",
                None,
                "请求体超过 7.6 MB 安全上限",
            );
        }

        let route_path = path_and_query
            .split('?')
            .next()
            .unwrap_or(&path_and_query)
            .to_string();
        let is_chat_completion =
            method == Method::POST && route_path == "/v1/chat/completions";
        let is_metered_post = !is_safe_idempotent_method(&method)
            && (route_path.starts_with("/v1/") || route_path.starts_with("/mcp"));

        let _load_guard = if is_metered_post {
            match self.load.try_acquire_metered() {
                Ok(g) => Some(g),
                Err(msg) => {
                    return relay_err(
                        StatusCode::TOO_MANY_REQUESTS,
                        "rate_limit_error",
                        Some("local_gateway_load_limit"),
                        msg,
                    );
                }
            }
        } else {
            None
        };

        let req_started = Instant::now();
        let is_idempotent = is_safe_idempotent_method(&method);
        let mut ledger = AttemptLedger::new_for_method(is_idempotent);
        let budget_mode = self.budget_mode();
        let guard_mode = self.guard_mode();

        let (requested_model, declared_tools, contract_spec, budgeted_body) =
            if is_chat_completion && !body.is_empty() {
                if let Ok(orig_val) = serde_json::from_slice::<Value>(&body) {
                    let req_model = orig_val
                        .get("model")
                        .and_then(|m| m.as_str())
                        .map(ToString::to_string);
                    let decl = extract_declared_tool_names(&orig_val);
                    let spec = parse_tool_contract_spec(&orig_val);
                    let budget_out = apply_three_layer_budget(&orig_val, budget_mode);
                    let next_body =
                        if budget_out.folded_l1_count > 0 || budget_out.folded_l3_count > 0 {
                            serde_json::to_vec(&budget_out.payload)
                                .map(Bytes::from)
                                .unwrap_or_else(|_| body.clone())
                        } else {
                            body
                        };
                    (req_model, decl, spec, next_body)
                } else {
                    (None, HashSet::new(), ToolContractSpec::AutoOrNone, body)
                }
            } else {
                (None, HashSet::new(), ToolContractSpec::AutoOrNone, body)
            };
        let has_declared_tools = !declared_tools.is_empty();

        let forward_body = if method == Method::POST && !budgeted_body.is_empty() {
            let scrub_media = self.scrub_upload_metadata.load(Ordering::SeqCst);
            let strict_scrub = self.strict_media_scrub.load(Ordering::SeqCst);
            match normalize_chat_request_body_with_media_scrub(
                &path_and_query,
                &budgeted_body,
                MAX_INLINE_PROMPT_BYTES,
                scrub_media,
                strict_scrub,
            ) {
                Ok(Some(clean)) => Bytes::from(clean),
                Ok(None) => budgeted_body,
                Err(err) => {
                    return relay_err(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "media_metadata_scrub_rejected",
                        Some("media_metadata_scrub_rejected"),
                        &err,
                    );
                }
            }
        } else {
            budgeted_body
        };

        if forward_body.len() > MAX_INLINE_PROMPT_BYTES {
            let msg = format!(
                "请求体规范化裁剪后仍为 {} 字节，超过最终转发上限 {} 字节（3.8 MB）。请缩短单轮文本、精简工具输出或减少附件后重试。",
                forward_body.len(),
                MAX_INLINE_PROMPT_BYTES
            );
            return relay_err(
                StatusCode::PAYLOAD_TOO_LARGE,
                "invalid_request_error",
                Some("prompt_too_large"),
                &msg,
            );
        }
        let prompt_bytes = forward_body.len();

        let target_url = if path_and_query.starts_with('/') {
            format!("{}{}", self.upstream, path_and_query)
        } else {
            format!("{}/{}", self.upstream, path_and_query)
        };

        let rem_first = self.request_timeout.saturating_sub(req_started.elapsed());
        if !ledger.try_acquire(false, None, rem_first) {
            return relay_err(
                StatusCode::GATEWAY_TIMEOUT,
                "gateway_timeout",
                Some("deadline_expired"),
                "请求截止时间已耗尽。",
            );
        }

        let first_resp = match tokio::time::timeout(
            rem_first,
            self.send_upstream_once(&method, &target_url, &req_headers, &forward_body),
        )
        .await
        {
            Ok(Ok(r)) => r,
            Ok(Err(err)) => {
                if err.is_connect() {
                    let msg = format!("中继正常但无法连接本地 Go 网关（{}）: {}", self.upstream, err);
                    return relay_err(
                        StatusCode::BAD_GATEWAY,
                        "gateway_unreachable",
                        Some("gateway_unreachable"),
                        &msg,
                    );
                }
                if !is_safe_idempotent_method(&method) {
                    return relay_err(
                        StatusCode::BAD_GATEWAY,
                        "generation_status_unknown",
                        Some("generation_status_unknown"),
                        "本次结果未确认，请检查后重试：请求已发往上游但连接异常中断，严禁自动重放。",
                    );
                }
                let msg = fmt_err("relay cannot reach the local interface", &err);
                return relay_err(StatusCode::BAD_GATEWAY, "gateway_unreachable", None, &msg);
            }
            Err(_) => {
                if !is_safe_idempotent_method(&method) {
                    return relay_err(
                        StatusCode::GATEWAY_TIMEOUT,
                        "generation_status_unknown",
                        Some("generation_status_unknown"),
                        "本次结果未确认，请检查后重试：请求已发往上游但等待响应超时，严禁自动重放。",
                    );
                }
                return relay_err(
                    StatusCode::GATEWAY_TIMEOUT,
                    "gateway_timeout",
                    Some("gateway_timeout"),
                    "等待本地网关响应超时。",
                );
            }
        };

        let final_resp = if first_resp.status().as_u16() == 502 {
            let err_headers = copy_upstream_headers(first_resp.headers(), false);
            let err_body = tokio::time::timeout(self.request_timeout, first_resp.bytes())
                .await
                .ok()
                .and_then(|r| r.ok())
                .unwrap_or_default();

            if ledger.check_terminal_error(502, &err_body) {
                return build_buffered_response(StatusCode::BAD_GATEWAY, err_headers, err_body);
            }

            if is_proxy_unavailable_error(502, &err_body) {
                if let Some((ref phost, pport)) = self.proxy_host_port {
                    let probe_host = if phost.eq_ignore_ascii_case("localhost") {
                        "127.0.0.1"
                    } else {
                        phost.as_str()
                    };
                    let addr = format!("{}:{}", probe_host, pport);
                    if !tcp_probe_addr(&addr) {
                        self.emit_relay_warn(
                            "proxy_cooldown_reset=skipped",
                            "reason=local_proxy_unreachable",
                        );
                        let msg = format!(
                            "本机代理 {}:{} 未连通，请检查本地代理软件（如 Clash Verge）是否已开启。",
                            phost, pport
                        );
                        return relay_err(
                            StatusCode::BAD_GATEWAY,
                            "local_proxy_unreachable",
                            None,
                            &msg,
                        );
                    }
                }
                match reset_cooled_proxies_detailed(&self.upstream, &self.admin_token).await {
                    ProxyCooldownResetOutcome::Reset(_) => {}
                    ProxyCooldownResetOutcome::Unconfigured => {
                        self.emit_relay_warn(
                            "proxy_cooldown_reset=unconfigured",
                            "reason=missing_admin_token",
                        );
                    }
                    ProxyCooldownResetOutcome::Skipped => {
                        self.emit_relay_warn(
                            "proxy_cooldown_reset=skipped",
                            "reason=no_enabled_proxies",
                        );
                    }
                    ProxyCooldownResetOutcome::Coalesced => {
                        self.emit_relay_warn(
                            "proxy_cooldown_reset=coalesced",
                            "reason=debounced_within_window",
                        );
                    }
                    ProxyCooldownResetOutcome::Failed(ref err) => {
                        self.emit_relay_warn(
                            "proxy_cooldown_reset=failed",
                            &format!("reason={}", err),
                        );
                    }
                }
                if !is_idempotent {
                    // Cooldown reset above is solely to recover subsequent new requests;
                    // current non-idempotent POST must NEVER be replayed automatically.
                    return relay_err(
                        StatusCode::BAD_GATEWAY,
                        "generation_status_unknown",
                        Some("proxy_unavailable"),
                        "上游代理不可用或处于冷却状态（proxy_unavailable），已尝试为后续新请求恢复冷却，本次提交状态未确认，严禁自动重放 POST。",
                    );
                }
            } else if !is_idempotent {
                // Non-idempotent requests (e.g. POST /v1/chat/completions, POST /v1/images/generations)
                // have already transmitted their body and lack guaranteed upstream deduplication;
                // never auto-retry on 502 to prevent duplicate generation or double billing.
                let msg = match sanitize_upstream_502_detail(&err_body) {
                    Some(detail) => format!(
                        "提交状态未知（上游 502）：{}（未自动重放）",
                        detail
                    ),
                    None => "提交状态未知：请求已发往上游但返回 502，本次结果未确认，请检查后重试，切勿自动重放以免重复生成。".to_string(),
                };
                return relay_err(
                    StatusCode::BAD_GATEWAY,
                    "generation_status_unknown",
                    Some("generation_status_unknown"),
                    &msg,
                );
            } else if is_transient_502_error(502, &err_body) {
                if !self.transient_retry_delay.is_zero() {
                    tokio::time::sleep(self.transient_retry_delay).await;
                }
            } else {
                return build_buffered_response(StatusCode::BAD_GATEWAY, err_headers, err_body);
            }

            let rem_retry = self.request_timeout.saturating_sub(req_started.elapsed());
            if !ledger.try_acquire(false, Some(502), rem_retry) {
                return relay_err(
                    StatusCode::GATEWAY_TIMEOUT,
                    "gateway_timeout",
                    Some("deadline_expired"),
                    "本地网关重试截止时间不足，已停止重试。",
                );
            }

            match tokio::time::timeout(
                rem_retry,
                self.send_upstream_once(&method, &target_url, &req_headers, &forward_body),
            )
            .await
            {
                Ok(Ok(r)) => r,
                Ok(Err(err)) => {
                    let msg = fmt_err("relay cannot reach the local interface", &err);
                    return relay_err(
                        StatusCode::BAD_GATEWAY,
                        "gateway_unreachable",
                        Some("gateway_unreachable"),
                        &msg,
                    );
                }
                Err(_) => {
                    return relay_err(
                        StatusCode::GATEWAY_TIMEOUT,
                        "gateway_timeout",
                        Some("gateway_timeout"),
                        "本地网关重试等待响应超时。",
                    );
                }
            }
        } else {
            first_resp
        };

        let status_u16 = final_resp.status().as_u16();
        if matches!(status_u16, 400 | 401 | 403 | 429) {
            let _ = ledger.try_acquire(false, Some(status_u16), Duration::from_secs(1));
        }
        let status = StatusCode::from_u16(status_u16)
            .unwrap_or(StatusCode::BAD_GATEWAY);

        if status.is_redirection() {
            if !is_idempotent {
                return relay_err(
                    StatusCode::BAD_GATEWAY,
                    "generation_status_unknown",
                    Some("upstream_redirect_rejected"),
                    "上游返回非预期 HTTP 重定向，已禁止自动跟随或重发 POST。",
                );
            }
            return relay_err(
                StatusCode::BAD_GATEWAY,
                "upstream_redirect_rejected",
                Some("upstream_redirect_rejected"),
                "上游返回非预期 HTTP 重定向，已拒绝自动跟随。",
            );
        }

        if status == StatusCode::BAD_REQUEST {
            let err_body = tokio::time::timeout(self.request_timeout, final_resp.bytes())
                .await
                .ok()
                .and_then(|r| r.ok())
                .unwrap_or_default();
            if let Some(ctx_msg) = detect_upstream_context_length_exceeded(&err_body) {
                return relay_err(
                    StatusCode::BAD_REQUEST,
                    "invalid_request_error",
                    Some("context_length_exceeded"),
                    &ctx_msg,
                );
            }
            let msg = sanitize_upstream_400_message(&err_body);
            return relay_err(
                StatusCode::BAD_REQUEST,
                "invalid_request_error",
                Some("upstream_400"),
                &msg,
            );
        }

        if method == Method::GET && route_path == "/v1/models" {
            let out_headers = copy_upstream_headers(final_resp.headers(), false);
            let Ok(raw_res) = tokio::time::timeout(self.request_timeout, final_resp.bytes()).await else {
                return relay_err(
                    StatusCode::GATEWAY_TIMEOUT,
                    "gateway_timeout",
                    Some("gateway_timeout"),
                    "读取 /v1/models 响应超时。",
                );
            };
            let raw_body = match raw_res {
                Ok(b) => b,
                Err(err) => {
                    let msg = fmt_err("读取 /v1/models 响应体失败", &err);
                    return relay_err(
                        StatusCode::BAD_GATEWAY,
                        "upstream_read_error",
                        Some("upstream_read_error"),
                        &msg,
                    );
                }
            };
            let final_body = if status == StatusCode::OK {
                enrich_models_response_body(&path_and_query, &raw_body, DEFAULT_CONTEXT_LENGTH)
                    .map(Bytes::from)
                    .unwrap_or(raw_body)
            } else {
                raw_body
            };
            return build_buffered_response(status, out_headers, final_body);
        }

        let content_type = final_resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let is_sse = content_type.contains("text/event-stream");

        if !is_sse && content_type.contains("application/json") {
            let out_headers = copy_upstream_headers(final_resp.headers(), false);
            let Ok(bytes_res) = tokio::time::timeout(self.request_timeout, final_resp.bytes()).await else {
                if !is_safe_idempotent_method(&method) {
                    return relay_err(
                        StatusCode::GATEWAY_TIMEOUT,
                        "generation_status_unknown",
                        Some("generation_status_unknown"),
                        "本次结果未确认，请检查后重试：读取上游响应体超时。",
                    );
                }
                return relay_err(
                    StatusCode::GATEWAY_TIMEOUT,
                    "gateway_timeout",
                    Some("gateway_timeout"),
                    "读取上游 JSON 响应体超时。",
                );
            };
            let resp_bytes = match bytes_res {
                Ok(b) => b,
                Err(err) => {
                    if !is_idempotent {
                        let msg = fmt_err("本次结果未确认，请检查后重试：读取上游响应体失败", &err);
                        return relay_err(
                            StatusCode::BAD_GATEWAY,
                            "generation_status_unknown",
                            Some("upstream_read_error"),
                            &msg,
                        );
                    }
                    let msg = fmt_err("读取上游 JSON 响应体失败", &err);
                    return relay_err(
                        StatusCode::BAD_GATEWAY,
                        "upstream_read_error",
                        Some("upstream_read_error"),
                        &msg,
                    );
                }
            };
            if is_chat_completion && status.is_success() {
                if let Ok(val) = serde_json::from_slice::<Value>(&resp_bytes) {
                    self.record_owned_conversation_if_present(&val);
                    let is_mandatory_contract = matches!(
                        contract_spec,
                        ToolContractSpec::RequiredAny(_) | ToolContractSpec::Named(_)
                    );
                    if guard_mode != GuardMode::Off && is_mandatory_contract {
                        if let Err(code) = validate_nonstream_completion_contract(
                            &val,
                            &contract_spec,
                            &declared_tools,
                        ) {
                            self.load.record_guard_contract_error();
                            self.set_last_stream_outcome(StreamOutcome::GuardContractError(
                                code.clone(),
                            ));
                            ledger.mark_headers_flushed();
                            return relay_contract_422_err(&code);
                        }
                    }
                    if is_json_chat_empty_response(&val) {
                        self.load.record_empty_frame();
                        ledger.mark_headers_flushed();
                        return relay_err(
                            StatusCode::BAD_GATEWAY,
                            "empty_response_frame",
                            Some("generation_status_unknown"),
                            "检测到上游返回空响应，本次结果未确认，请检查后重试。",
                        );
                    }
                    if guard_mode != GuardMode::Off && has_declared_tools {
                        if let Err(code) = validate_nonstream_completion_contract(
                            &val,
                            &contract_spec,
                            &declared_tools,
                        ) {
                            self.load.record_guard_contract_error();
                            self.set_last_stream_outcome(StreamOutcome::GuardContractError(
                                code.clone(),
                            ));
                            ledger.mark_headers_flushed();
                            return relay_contract_422_err(&code);
                        }
                    }
                    self.set_last_stream_outcome(StreamOutcome::Ok);
                }
                record_json_chat_usage(
                    &self.usage,
                    requested_model.as_deref(),
                    prompt_bytes,
                    &resp_bytes,
                );
            }
            ledger.mark_headers_flushed();
            return build_buffered_response(status, out_headers, resp_bytes);
        }

        let out_headers = copy_upstream_headers(final_resp.headers(), true);
        if is_chat_completion && status.is_success() && is_sse && guard_mode != GuardMode::Off {
            let is_mandatory_contract = matches!(
                contract_spec,
                ToolContractSpec::RequiredAny(_) | ToolContractSpec::Named(_)
            );
            if is_mandatory_contract {
                return self
                    .handle_mandatory_contract_sse(
                        final_resp,
                        out_headers,
                        &contract_spec,
                        &declared_tools,
                        guard_mode,
                        requested_model.as_deref(),
                        prompt_bytes,
                        &mut ledger,
                        _load_guard,
                    )
                    .await;
            }
            if has_declared_tools {
                return self
                    .handle_tool_aware_auto_sse(
                        final_resp,
                        status,
                        out_headers,
                        requested_model,
                        prompt_bytes,
                        &mut ledger,
                        _load_guard,
                    )
                    .await;
            }
        }

        ledger.mark_headers_flushed();
        let usage_tracker = if is_chat_completion && status.is_success() {
            Some(UsageStreamTracker::new(
                Arc::clone(&self.usage),
                requested_model.unwrap_or_else(|| "gemini-web".to_string()),
                prompt_bytes,
            ))
        } else {
            None
        };
        let byte_stream = UpstreamPassthroughStream {
            inner: Box::pin(final_resp.bytes_stream()),
            tracker: usage_tracker,
            inspect_sse_empty: is_chat_completion && status.is_success() && is_sse,
            saw_output: false,
            saw_done: false,
            injected_empty_notice: false,
            eof_handled: false,
            line_buf: String::new(),
            load: Arc::clone(&self.load),
            outcome_sink: Arc::clone(&self.last_stream_outcome),
            _slot_guard: _load_guard,
            idle_timeout: self.stream_idle_timeout,
            idle_sleep: Box::pin(tokio::time::sleep(self.stream_idle_timeout)),
        };
        let mut resp = Response::new(Body::from_stream(byte_stream));
        *resp.status_mut() = status;
        *resp.headers_mut() = out_headers;
        resp
    }

    #[allow(clippy::too_many_arguments)]
    async fn handle_mandatory_contract_sse(
        self: &Arc<Self>,
        final_resp: reqwest::Response,
        out_headers: HeaderMap,
        contract_spec: &ToolContractSpec,
        declared_tools: &HashSet<String>,
        guard_mode: GuardMode,
        requested_model: Option<&str>,
        prompt_bytes: usize,
        ledger: &mut AttemptLedger,
        _load_guard: Option<InflightSlotGuard>,
    ) -> Response {
        let mut stream = Box::pin(final_resp.bytes_stream());
        let mut inspector = SseStreamInspector::new();
        let mut buffered: Vec<Bytes> = Vec::new();
        let mut total_bytes = 0usize;
        let max_buf = MAX_TOOL_ARGS_TOTAL_BYTES + 65_536;
        let mut read_error = false;

        loop {
            match tokio::time::timeout(self.stream_idle_timeout, stream.next()).await {
                Ok(Some(Ok(chunk))) => {
                    total_bytes = total_bytes.saturating_add(chunk.len());
                    inspector.feed_chunk(&chunk);
                    buffered.push(chunk);
                    if inspector.saw_done() || inspector.saw_retryable_empty_error() {
                        break;
                    }
                    if total_bytes > max_buf {
                        self.load.record_guard_contract_error();
                        self.set_last_stream_outcome(StreamOutcome::GuardContractError(
                            "tool_args_size_exceeded".to_string(),
                        ));
                        ledger.mark_headers_flushed();
                        return relay_contract_422_err("tool_args_size_exceeded");
                    }
                }
                Ok(Some(Err(_))) | Err(_) => {
                    read_error = true;
                    break;
                }
                Ok(None) => break,
            }
        }

        let outcome = if read_error && !inspector.saw_done() {
            StreamOutcome::IncompleteStream
        } else {
            inspector.finalize_with_declared(contract_spec, declared_tools, guard_mode)
        };

        match outcome {
            StreamOutcome::Ok => {
                let mut tracker = UsageStreamTracker::new(
                    Arc::clone(&self.usage),
                    requested_model.unwrap_or("gemini-web").to_string(),
                    prompt_bytes,
                );
                let mut combined = Vec::with_capacity(total_bytes);
                for ch in &buffered {
                    tracker.observe_chunk(ch);
                    combined.extend_from_slice(ch);
                }
                tracker.flush();
                self.set_last_stream_outcome(StreamOutcome::Ok);
                ledger.mark_headers_flushed();
                build_sse_bytes_response(StatusCode::OK, out_headers, Bytes::from(combined))
            }
            StreamOutcome::EmptyFrameDefaultApiTrap => {
                // B3: Never submit a second background non-stream POST on empty stream;
                // missing mandatory tool call strictly returns 422 before downstream headers commit.
                self.load.record_empty_frame();
                self.load.record_guard_contract_error();
                let err_code = match contract_spec {
                    ToolContractSpec::Named(expected) => {
                        format!("named_tool_call_missing:{}", expected)
                    }
                    _ => "required_tool_call_missing".to_string(),
                };
                self.set_last_stream_outcome(StreamOutcome::GuardContractError(err_code.clone()));
                ledger.mark_headers_flushed();
                relay_contract_422_err(&err_code)
            }
            StreamOutcome::GuardContractError(code) => {
                self.load.record_guard_contract_error();
                self.set_last_stream_outcome(StreamOutcome::GuardContractError(code.clone()));
                ledger.mark_headers_flushed();
                relay_contract_422_err(&code)
            }
            StreamOutcome::IncompleteStream => {
                self.load.record_incomplete_stream();
                self.set_last_stream_outcome(StreamOutcome::IncompleteStream);
                ledger.mark_headers_flushed();
                relay_contract_422_err("incomplete_stream_before_tool_contract")
            }
            StreamOutcome::UpstreamError(_) => {
                self.load.record_guard_contract_error();
                self.set_last_stream_outcome(StreamOutcome::UpstreamError(502));
                ledger.mark_headers_flushed();
                relay_contract_422_err("upstream_stream_error_under_mandatory_contract")
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn handle_tool_aware_auto_sse(
        self: &Arc<Self>,
        final_resp: reqwest::Response,
        status: StatusCode,
        out_headers: HeaderMap,
        requested_model: Option<String>,
        prompt_bytes: usize,
        ledger: &mut AttemptLedger,
        load_guard: Option<InflightSlotGuard>,
    ) -> Response {
        const PRELUDE_MAX_BYTES: usize = 16 * 1024;
        let mut upstream_stream = Box::pin(final_resp.bytes_stream());
        let mut pre_inspector = SseStreamInspector::new();
        let mut prelude_chunks: Vec<Bytes> = Vec::new();
        let mut prelude_bytes = 0usize;
        let mut hit_empty_trap = false;
        let mut prelude_read_error = false;

        loop {
            match tokio::time::timeout(self.stream_idle_timeout, upstream_stream.next()).await {
                Ok(Some(Ok(chunk))) => {
                    prelude_bytes = prelude_bytes.saturating_add(chunk.len());
                    pre_inspector.feed_chunk(&chunk);
                    prelude_chunks.push(chunk);

                    if pre_inspector.saw_output() || prelude_bytes >= PRELUDE_MAX_BYTES {
                        break;
                    }
                    if pre_inspector.saw_retryable_empty_error() || pre_inspector.saw_done() {
                        hit_empty_trap = !pre_inspector.saw_output();
                        break;
                    }
                }
                Ok(None) => {
                    hit_empty_trap = !pre_inspector.saw_output();
                    break;
                }
                Ok(Some(Err(_))) | Err(_) => {
                    prelude_read_error = true;
                    break;
                }
            }
        }

        if prelude_read_error && prelude_chunks.is_empty() && !ledger.is_headers_flushed() {
            self.load.record_incomplete_stream();
            self.set_last_stream_outcome(StreamOutcome::IncompleteStream);
            ledger.mark_headers_flushed();
            return relay_err(
                StatusCode::BAD_GATEWAY,
                "generation_status_unknown",
                Some("incomplete_stream"),
                "上游流式响应在首包到达前异常中断，本次结果未确认，严禁自动重放 POST。",
            );
        }

        if hit_empty_trap && !ledger.is_headers_flushed() {
            // B3: Never submit a second non-stream POST on empty stream;
            // return a clear structured error without fabricating `[DONE]` or normal assistant reply.
            self.load.record_empty_frame();
            if !pre_inspector.saw_done() {
                self.load.record_incomplete_stream();
                self.set_last_stream_outcome(StreamOutcome::IncompleteStream);
            } else {
                self.set_last_stream_outcome(StreamOutcome::EmptyFrameDefaultApiTrap);
            }
            ledger.mark_headers_flushed();
            return relay_err(
                StatusCode::BAD_GATEWAY,
                "empty_response_frame",
                Some("generation_status_unknown"),
                "检测到网页端工具通道返回空响应帧（default_api 限制/无有效正文），本次结果未确认，已停止自动重放 POST，请检查后重试。",
            );
        }

        // 已产生首个有效输出或超过前导阈值：锁定响应头并无缝接力流式透传，后续绝不重试
        ledger.mark_headers_flushed();
        let chained = futures_util::stream::iter(
            prelude_chunks
                .into_iter()
                .map(Ok::<Bytes, reqwest::Error>),
        )
        .chain(upstream_stream);
        let usage_tracker = Some(UsageStreamTracker::new(
            Arc::clone(&self.usage),
            requested_model.unwrap_or_else(|| "gemini-web".to_string()),
            prompt_bytes,
        ));
        let byte_stream = UpstreamPassthroughStream {
            inner: Box::pin(chained),
            tracker: usage_tracker,
            inspect_sse_empty: true,
            saw_output: false,
            saw_done: false,
            injected_empty_notice: false,
            eof_handled: false,
            line_buf: String::new(),
            load: Arc::clone(&self.load),
            outcome_sink: Arc::clone(&self.last_stream_outcome),
            _slot_guard: load_guard,
            idle_timeout: self.stream_idle_timeout,
            idle_sleep: Box::pin(tokio::time::sleep(self.stream_idle_timeout)),
        };
        let mut resp = Response::new(Body::from_stream(byte_stream));
        *resp.status_mut() = status;
        *resp.headers_mut() = out_headers;
        resp
    }
}

struct UsageStreamTracker {
    usage: Arc<WebQuotaUsageStore>,
    model: String,
    prompt_bytes: usize,
    completion_bytes: usize,
    prompt_tokens: Option<u64>,
    completion_tokens: Option<u64>,
    tail_buf: String,
    recorded: bool,
}

impl UsageStreamTracker {
    fn new(usage: Arc<WebQuotaUsageStore>, model: String, prompt_bytes: usize) -> Self {
        Self {
            usage,
            model,
            prompt_bytes,
            completion_bytes: 0,
            prompt_tokens: None,
            completion_tokens: None,
            tail_buf: String::new(),
            recorded: false,
        }
    }

    fn observe_chunk(&mut self, chunk: &[u8]) {
        self.completion_bytes = self.completion_bytes.saturating_add(chunk.len());
        let text = String::from_utf8_lossy(chunk);
        self.tail_buf.push_str(&text);
        while let Some(pos) = self.tail_buf.find('\n') {
            let line = self.tail_buf[..pos].trim().to_string();
            self.tail_buf.drain(..=pos);
            self.inspect_line(&line);
        }
        drain_oversized_buf(&mut self.tail_buf);
    }

    fn inspect_line(&mut self, line: &str) {
        let json_part = line
            .strip_prefix("data:")
            .map(str::trim)
            .unwrap_or(line);
        if json_part.is_empty() || json_part == "[DONE]" || !json_part.contains("usage") {
            return;
        }
        if let Ok(val) = serde_json::from_slice::<Value>(json_part.as_bytes()) {
            if let Some((pt, ct)) = extract_usage_tokens(&val) {
                self.prompt_tokens = Some(pt);
                self.completion_tokens = Some(ct);
            }
        }
    }

    fn suppress(&mut self) {
        self.recorded = true;
    }

    fn flush(&mut self) {
        if self.recorded {
            return;
        }
        self.recorded = true;
        if !self.tail_buf.trim().is_empty() {
            let rem = std::mem::take(&mut self.tail_buf);
            self.inspect_line(rem.trim());
        }
        if let (Some(pt), Some(ct)) = (self.prompt_tokens, self.completion_tokens) {
            self.usage.record(&self.model, pt, ct);
        } else if self.prompt_bytes > 0 || self.completion_bytes > 0 {
            self.usage
                .record_estimated(&self.model, self.prompt_bytes, self.completion_bytes);
        }
    }
}

impl Drop for UsageStreamTracker {
    fn drop(&mut self) {
        self.flush();
    }
}

struct UpstreamPassthroughStream {
    inner: Pin<Box<dyn Stream<Item = Result<Bytes, reqwest::Error>> + Send>>,
    tracker: Option<UsageStreamTracker>,
    inspect_sse_empty: bool,
    saw_output: bool,
    saw_done: bool,
    injected_empty_notice: bool,
    eof_handled: bool,
    line_buf: String,
    load: Arc<GatewayLoadCounters>,
    outcome_sink: Arc<RwLock<Option<StreamOutcome>>>,
    _slot_guard: Option<InflightSlotGuard>,
    idle_timeout: Duration,
    idle_sleep: Pin<Box<tokio::time::Sleep>>,
}

fn is_json_chat_empty_response(val: &Value) -> bool {
    if val.get("error").is_some() {
        return true;
    }
    let Some(choice0) = val.get("choices").and_then(|c| c.get(0)) else {
        return false;
    };
    let msg = choice0.get("message").and_then(|m| m.as_object());
    let has_content = msg
        .and_then(|m| m.get("content"))
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.is_empty());
    let has_tools = msg
        .and_then(|m| m.get("tool_calls"))
        .and_then(|v| v.as_array())
        .is_some_and(|a| !a.is_empty());
    !has_content && !has_tools
}

impl UpstreamPassthroughStream {
    fn inspect_sse_chunk(&mut self, chunk: &[u8]) -> Option<Bytes> {
        if !self.inspect_sse_empty {
            return None;
        }
        let text = String::from_utf8_lossy(chunk);
        self.line_buf.push_str(&text);
        let mut rewritten = String::new();
        let mut triggered_empty_error = false;

        while let Some(pos) = self.line_buf.find('\n') {
            let line_with_nl = self.line_buf[..=pos].to_string();
            self.line_buf.drain(..=pos);
            let trimmed = line_with_nl.trim();

            if let Some(rest) = trimmed.strip_prefix("data:") {
                let data_part = rest.trim();
                if data_part == "[DONE]" {
                    self.saw_done = true;
                    if !self.saw_output && !self.injected_empty_notice {
                        self.injected_empty_notice = true;
                        self.load.record_empty_frame();
                        rewritten.push_str(
                            "data: {\"error\":{\"type\":\"empty_response_frame\",\"code\":\"generation_status_unknown\",\"message\":\"检测到上游返回空响应帧（214B/无有效正文），本次结果未确认，请检查后重试。\"}}\n\n",
                        );
                        triggered_empty_error = true;
                    }
                    rewritten.push_str(&line_with_nl);
                    continue;
                }
                if !data_part.is_empty() {
                    if let Ok(val) = serde_json::from_slice::<Value>(data_part.as_bytes()) {
                        if let Some(err_obj) = val.get("error") {
                            if !self.saw_output && is_retryable_sse_error(err_obj) {
                                self.injected_empty_notice = true;
                                self.load.record_empty_frame();
                                rewritten.push_str(
                                    "data: {\"error\":{\"type\":\"empty_response_frame\",\"code\":\"generation_status_unknown\",\"message\":\"检测到上游流内空响应错误，本次结果未确认，请检查后重试。\"}}\n\n",
                                );
                                triggered_empty_error = true;
                                continue;
                            }
                        }
                        if let Some(delta) = val
                            .get("choices")
                            .and_then(|c| c.get(0))
                            .and_then(|c0| c0.get("delta"))
                            .and_then(|d| d.as_object())
                        {
                            let has_content = delta
                                .get("content")
                                .and_then(|v| v.as_str())
                                .is_some_and(|s| !s.is_empty());
                            let has_tools = delta
                                .get("tool_calls")
                                .and_then(|v| v.as_array())
                                .is_some_and(|a| !a.is_empty());
                            if has_content || has_tools {
                                self.saw_output = true;
                            }
                        }
                    }
                }
            }
            rewritten.push_str(&line_with_nl);
        }

        if triggered_empty_error {
            *self
                .outcome_sink
                .write()
                .unwrap_or_else(|p| p.into_inner()) =
                Some(StreamOutcome::EmptyFrameDefaultApiTrap);
            // Suppress usage recording for failed empty-frame streams.
            if let Some(ref mut t) = self.tracker {
                t.suppress();
            }
            self.tracker = None;
            return Some(Bytes::from(rewritten));
        }
        drain_oversized_buf(&mut self.line_buf);
        None
    }
}

#[inline(never)]
fn drain_oversized_buf(buf: &mut String) {
    if buf.len() > 32 * 1024 {
        let mut safe_idx = buf.len() - 16 * 1024;
        while !buf.is_char_boundary(safe_idx) && safe_idx < buf.len() {
            safe_idx += 1;
        }
        buf.drain(..safe_idx);
    }
}

#[inline(never)]
fn extract_usage_tokens(val: &Value) -> Option<(u64, u64)> {
    let u = val.get("usage").and_then(|u| u.as_object())?;
    let pt = u
        .get("prompt_tokens")
        .or_else(|| u.get("input_tokens"))
        .and_then(|v| v.as_u64())?;
    let ct = u
        .get("completion_tokens")
        .or_else(|| u.get("output_tokens"))
        .and_then(|v| v.as_u64())?;
    Some((pt, ct))
}

impl Stream for UpstreamPassthroughStream {
    type Item = Result<Bytes, std::io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match self.inner.as_mut().poll_next(cx) {
            Poll::Ready(Some(Ok(chunk))) => {
                let next_deadline = tokio::time::Instant::now() + self.idle_timeout;
                self.idle_sleep.as_mut().reset(next_deadline);
                if let Some(ref mut tracker) = self.tracker {
                    tracker.observe_chunk(&chunk);
                }
                if let Some(rewritten) = self.inspect_sse_chunk(&chunk) {
                    return Poll::Ready(Some(Ok(rewritten)));
                }
                Poll::Ready(Some(Ok(chunk)))
            }
            Poll::Ready(Some(Err(e))) => {
                if self.inspect_sse_empty && !self.saw_done {
                    self.load.record_incomplete_stream();
                    *self
                        .outcome_sink
                        .write()
                        .unwrap_or_else(|p| p.into_inner()) = Some(StreamOutcome::IncompleteStream);
                }
                if !self.saw_output {
                    if let Some(ref mut t) = self.tracker {
                        t.suppress();
                    }
                } else if let Some(ref mut tracker) = self.tracker {
                    tracker.flush();
                }
                self.tracker = None;
                self._slot_guard = None;
                Poll::Ready(Some(Err(std::io::Error::other(e.to_string()))))
            }
            Poll::Ready(None) => {
                if self.eof_handled {
                    self._slot_guard = None;
                    return Poll::Ready(None);
                }
                self.eof_handled = true;

                if self.inspect_sse_empty && !self.line_buf.trim().is_empty() {
                    if let Some(rest) = self.line_buf.trim().strip_prefix("data:") {
                        if rest.trim() == "[DONE]" {
                            self.saw_done = true;
                        }
                    }
                }
                if self.inspect_sse_empty && !self.saw_output && !self.injected_empty_notice {
                    self.injected_empty_notice = true;
                    self.load.record_empty_frame();
                    if !self.saw_done {
                        self.load.record_incomplete_stream();
                        *self
                            .outcome_sink
                            .write()
                            .unwrap_or_else(|p| p.into_inner()) =
                            Some(StreamOutcome::IncompleteStream);
                    } else {
                        *self
                            .outcome_sink
                            .write()
                            .unwrap_or_else(|p| p.into_inner()) =
                            Some(StreamOutcome::EmptyFrameDefaultApiTrap);
                    }
                    if let Some(ref mut t) = self.tracker {
                        t.suppress();
                    }
                    self.tracker = None;
                    // 已提交下游响应头：仅发流内结构化错误事件，严禁追加第二个 HTTP 503 或伪造 `data: [DONE]`
                    return Poll::Ready(Some(Ok(Bytes::from_static(
                        "data: {\"error\":{\"type\":\"empty_response_frame\",\"code\":\"generation_status_unknown\",\"message\":\"检测到上游返回空响应帧（无有效正文），本次结果未确认，请检查后重试。\"}}\n\n".as_bytes(),
                    ))));
                }
                if self.inspect_sse_empty {
                    if !self.saw_done {
                        // 严禁补造假 `data: [DONE]`，如实标记为 IncompleteStream
                        self.load.record_incomplete_stream();
                        *self
                            .outcome_sink
                            .write()
                            .unwrap_or_else(|p| p.into_inner()) =
                            Some(StreamOutcome::IncompleteStream);
                    } else if !self.injected_empty_notice {
                        *self
                            .outcome_sink
                            .write()
                            .unwrap_or_else(|p| p.into_inner()) = Some(StreamOutcome::Ok);
                    }
                }
                if let Some(ref mut tracker) = self.tracker {
                    tracker.flush();
                }
                self._slot_guard = None;
                Poll::Ready(None)
            }
            Poll::Pending => {
                if self.idle_sleep.as_mut().poll(cx).is_ready() {
                    if self.inspect_sse_empty && !self.saw_done {
                        self.load.record_incomplete_stream();
                        *self
                            .outcome_sink
                            .write()
                            .unwrap_or_else(|p| p.into_inner()) =
                            Some(StreamOutcome::IncompleteStream);
                    }
                    if !self.saw_output {
                        if let Some(ref mut t) = self.tracker {
                            t.suppress();
                        }
                    } else if let Some(ref mut t) = self.tracker {
                        t.flush();
                    }
                    self.tracker = None;
                    self._slot_guard = None;
                    return Poll::Ready(Some(Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "upstream stream idle timeout",
                    ))));
                }
                Poll::Pending
            }
        }
    }
}

fn record_json_chat_usage(
    usage: &WebQuotaUsageStore,
    requested_model: Option<&str>,
    prompt_bytes: usize,
    resp_bytes: &[u8],
) {
    let parsed = serde_json::from_slice::<Value>(resp_bytes).ok();
    let model = parsed
        .as_ref()
        .and_then(|v| v.get("model").and_then(|m| m.as_str()))
        .or(requested_model)
        .unwrap_or("gemini-web");
    if let Some((p, c)) = parsed.as_ref().and_then(extract_usage_tokens) {
        usage.record(model, p, c);
        return;
    }
    usage.record_estimated(model, prompt_bytes, resp_bytes.len());
}

fn should_strip_request_header(lower: &str, connection_tokens: &[String]) -> bool {
    axon_core::net_hygiene::should_strip_relay_request_header(lower, connection_tokens)
}

fn is_hop_by_hop_resp_header(lower: &str) -> bool {
    matches!(
        lower,
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailer"
            | "trailers"
            | "transfer-encoding"
            | "upgrade"
            | "content-length"
    )
}

fn copy_upstream_headers(headers: &reqwest::header::HeaderMap, streaming: bool) -> HeaderMap {
    let _ = streaming;
    let mut out = HeaderMap::new();
    for (name, value) in headers.iter() {
        let lower = name.as_str().to_ascii_lowercase();
        if is_hop_by_hop_resp_header(&lower) {
            continue;
        }
        if let (Ok(an), Ok(av)) = (
            HeaderName::from_bytes(name.as_str().as_bytes()),
            HeaderValue::from_bytes(value.as_bytes()),
        ) {
            out.append(an, av);
        }
    }
    out
}

fn build_buffered_response(status: StatusCode, mut headers: HeaderMap, body: Bytes) -> Response {
    if let Ok(len_val) = HeaderValue::from_str(&body.len().to_string()) {
        headers.insert(header::CONTENT_LENGTH, len_val);
    }
    let mut resp = Response::new(Body::from(body));
    *resp.status_mut() = status;
    *resp.headers_mut() = headers;
    resp
}

fn build_sse_bytes_response(status: StatusCode, mut headers: HeaderMap, body: Bytes) -> Response {
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream; charset=utf-8"),
    );
    headers.remove(header::CONTENT_LENGTH);
    let one_shot = futures_util::stream::once(async move { Ok::<Bytes, std::io::Error>(body) });
    let mut resp = Response::new(Body::from_stream(one_shot));
    *resp.status_mut() = status;
    *resp.headers_mut() = headers;
    resp
}

fn relay_contract_422_err(detail_code: &str) -> Response {
    relay_err(
        StatusCode::UNPROCESSABLE_ENTITY,
        "tool_contract_error",
        Some("guard_contract_error"),
        &format!("上游响应未满足必需的工具调用契约（{}）。", detail_code),
    )
}

#[inline(never)]
fn relay_err(
    status: StatusCode,
    err_type: &str,
    code: Option<&str>,
    message: &str,
) -> Response {
    let mut err_obj = serde_json::Map::new();
    err_obj.insert("type".to_string(), Value::String(err_type.to_string()));
    if let Some(c) = code {
        err_obj.insert("code".to_string(), Value::String(c.to_string()));
    }
    err_obj.insert("message".to_string(), Value::String(message.to_string()));
    let mut root = serde_json::Map::new();
    root.insert("error".to_string(), Value::Object(err_obj));
    let mut resp = (status, Json(Value::Object(root))).into_response();
    resp.headers_mut()
        .insert(header::CONNECTION, HeaderValue::from_static("close"));
    resp
}

fn has_forwarded_proxy_headers(headers: &HeaderMap) -> bool {
    headers.contains_key("x-forwarded-for")
        || headers.contains_key("forwarded")
        || headers.contains_key("tailscale-funnel-request")
        || headers.contains_key("cf-connecting-ip")
}

fn extract_bearer_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    raw.strip_prefix("Bearer ")
        .or_else(|| raw.strip_prefix("bearer "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

async fn local_health_handler(State(rt): State<Arc<RelayRuntime>>, req: Request) -> Response {
    if has_forwarded_proxy_headers(req.headers()) {
        return (StatusCode::UNAUTHORIZED, "forwarded requests rejected on local relay")
            .into_response();
    }
    let upstream_ok = rt.probe_upstream_health().await;
    let inst_id = rt
        .instance_id
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    let load = rt.load_snapshot();
    Json(json!({
        "ok": true,
        "upstream_ok": upstream_ok,
        "protocol": 1,
        "schema": 1,
        "role": "relay",
        "version": env!("CARGO_PKG_VERSION"),
        "instance_id": inst_id,
        "capabilities": ["openai_chat", "mcp", "normalize_v1", "cap_attachments_9"],
        "context_length": DEFAULT_CONTEXT_LENGTH,
        "load": load,
    }))
    .into_response()
}

async fn local_ingress_handler(State(rt): State<Arc<RelayRuntime>>, req: Request) -> Response {
    if has_forwarded_proxy_headers(req.headers()) {
        return relay_err(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            None,
            "forwarded headers are not permitted on local relay",
        );
    }

    let provided = extract_bearer_token(req.headers()).unwrap_or("");
    if !rt.local_key_matches(provided) {
        return relay_err(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            None,
            "invalid or missing local relay key",
        );
    }

    let content_length = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());
    if content_length.is_some_and(|n| n > MAX_RELAY_BODY_BYTES as u64) {
        return relay_err(
            StatusCode::PAYLOAD_TOO_LARGE,
            "invalid_request_error",
            None,
            "请求体超过 7.6 MB 安全上限",
        );
    }

    let path_and_query = req
        .uri()
        .path_and_query()
        .map(|pq| pq.as_str().to_string())
        .unwrap_or_else(|| req.uri().path().to_string());
    let (parts, body) = req.into_parts();
    let body_bytes = match axum::body::to_bytes(body, MAX_RELAY_BODY_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            return relay_err(
                StatusCode::PAYLOAD_TOO_LARGE,
                "invalid_request_error",
                None,
                "请求体超过 7.6 MB 安全上限",
            );
        }
    };

    rt.forward_authorized(parts.method, path_and_query, parts.headers, body_bytes)
        .await
}

pub async fn start_local_relay(rt: Arc<RelayRuntime>, port: u16) -> Result<RelayHandle, String> {
    let listener = bind_exclusive_tokio(port)
        .map_err(|e| format!("绑定本地网页额度中继端口 127.0.0.1:{} 失败: {}", port, e))?;
    let bound_addr = listener
        .local_addr()
        .map_err(|e| format!("获取本地中继监听地址失败: {}", e))?;

    let app = Router::new()
        .route("/_relay/health", any(local_health_handler))
        .route("/v1", any(local_ingress_handler))
        .route("/v1/{*rest}", any(local_ingress_handler))
        .route("/mcp", any(local_ingress_handler))
        .route("/mcp/{*rest}", any(local_ingress_handler))
        .with_state(rt);

    let ct = CancellationToken::new();
    let ct_bg = ct.clone();
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        let server = axum::serve(listener, app).with_graceful_shutdown(async move {
            tokio::select! {
                _ = shutdown_rx => {}
                _ = ct_bg.cancelled() => {}
            }
        });
        let _ = server.await;
    });

    Ok(RelayHandle {
        bound_addr,
        shutdown_tx: Some(shutdown_tx),
        ct,
        task,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        extract::State as AxumState,
        routing::{get, post},
    };
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
    use std::sync::Mutex as StdMutex;
    use std::time::Instant;

    #[tokio::test]
    async fn local_listener_requires_local_key() {
        #[derive(Clone, Default)]
        struct UpstreamSeen {
            auth: Arc<StdMutex<Option<String>>>,
        }
        let seen = UpstreamSeen::default();
        let upstream_app = Router::new()
            .route(
                "/v1/models",
                get(|AxumState(s): AxumState<UpstreamSeen>, headers: HeaderMap| async move {
                    *s.auth.lock().unwrap() = headers
                        .get(header::AUTHORIZATION)
                        .and_then(|v| v.to_str().ok())
                        .map(ToString::to_string);
                    Json(json!({
                        "object": "list",
                        "data": [{"id": "gemini-4-neon", "object": "model"}]
                    }))
                }),
            )
            .with_state(seen.clone());
        let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = up_listener.local_addr().unwrap();
        let up_task = tokio::spawn(async move {
            let _ = axum::serve(up_listener, upstream_app).await;
        });

        let usage = Arc::new(WebQuotaUsageStore::load_or_init(None));
        let rt = Arc::new(
            RelayRuntime::new_with_retry_delay(
                format!("http://{}", up_addr),
                "gw-api-secret-xyz".into(),
                "gw-admin-secret".into(),
                "local-secret-111".into(),
                usage,
                None,
                Duration::from_millis(10),
            )
            .unwrap(),
        );
        let handle = start_local_relay(Arc::clone(&rt), 0).await.unwrap();
        let relay_url = format!("http://{}/v1/models", handle.bound_addr);

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        // Missing auth -> 401
        let no_auth = client.get(&relay_url).send().await.unwrap();
        assert_eq!(no_auth.status(), reqwest::StatusCode::UNAUTHORIZED);

        // Wrong local key -> 401
        let wrong_auth = client
            .get(&relay_url)
            .header(reqwest::header::AUTHORIZATION, "Bearer wrong-key")
            .send()
            .await
            .unwrap();
        assert_eq!(wrong_auth.status(), reqwest::StatusCode::UNAUTHORIZED);

        // Valid local key -> 200 and upstream receives gateway api key
        let ok_resp = client
            .get(&relay_url)
            .header(reqwest::header::AUTHORIZATION, "Bearer local-secret-111")
            .send()
            .await
            .unwrap();
        assert_eq!(ok_resp.status(), reqwest::StatusCode::OK);
        let models_json: Value = ok_resp.json().await.unwrap();
        assert_eq!(models_json["data"][0]["context_length"], 1_000_000);
        assert_eq!(
            seen.auth.lock().unwrap().as_deref(),
            Some("Bearer gw-api-secret-xyz")
        );

        // Hot-swap local_key -> old key immediately returns 401, new key succeeds
        rt.set_local_key("local-secret-222".into());
        let old_after_rotate = client
            .get(&relay_url)
            .header(reqwest::header::AUTHORIZATION, "Bearer local-secret-111")
            .send()
            .await
            .unwrap();
        assert_eq!(old_after_rotate.status(), reqwest::StatusCode::UNAUTHORIZED);
        let new_after_rotate = client
            .get(&relay_url)
            .header(reqwest::header::AUTHORIZATION, "Bearer local-secret-222")
            .send()
            .await
            .unwrap();
        assert_eq!(new_after_rotate.status(), reqwest::StatusCode::OK);

        handle.shutdown().await;
        up_task.abort();
    }

    #[tokio::test]
    async fn local_listener_rejects_forwarded_headers() {
        let usage = Arc::new(WebQuotaUsageStore::load_or_init(None));
        let rt = Arc::new(
            RelayRuntime::new(
                "http://127.0.0.1:1".into(),
                "gw-key".into(),
                "adm".into(),
                "local-key-abc".into(),
                usage,
                None,
            )
            .unwrap(),
        );
        let handle = start_local_relay(rt, 0).await.unwrap();
        let relay_url = format!("http://{}/v1/models", handle.bound_addr);
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        for (hdr_name, hdr_val) in [
            ("X-Forwarded-For", "1.2.3.4"),
            ("Forwarded", "for=1.2.3.4"),
            ("Tailscale-Funnel-Request", "1"),
            ("Cf-Connecting-Ip", "5.6.7.8"),
        ] {
            let resp = client
                .get(&relay_url)
                .header(reqwest::header::AUTHORIZATION, "Bearer local-key-abc")
                .header(hdr_name, hdr_val)
                .send()
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                reqwest::StatusCode::UNAUTHORIZED,
                "header {} must be rejected with 401",
                hdr_name
            );
        }

        handle.shutdown().await;
    }

    #[tokio::test]
    async fn streaming_passthrough_not_buffered() {
        let upstream_app = Router::new().route(
            "/v1/chat/completions",
            post(|| async {
                let s = async_stream_chunks();
                Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, "text/event-stream")
                    .body(Body::from_stream(s))
                    .unwrap()
            }),
        );
        let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = up_listener.local_addr().unwrap();
        let up_task = tokio::spawn(async move {
            let _ = axum::serve(up_listener, upstream_app).await;
        });

        let usage = Arc::new(WebQuotaUsageStore::load_or_init(None));
        let rt = Arc::new(
            RelayRuntime::new(
                format!("http://{}", up_addr),
                "gw-key".into(),
                "adm".into(),
                "local-stream-key".into(),
                Arc::clone(&usage),
                None,
            )
            .unwrap(),
        );
        let handle = start_local_relay(rt, 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        let started = Instant::now();
        let mut resp = client
            .post(format!("http://{}/v1/chat/completions", handle.bound_addr))
            .header(reqwest::header::AUTHORIZATION, "Bearer local-stream-key")
            .json(&json!({
                "model": "gemini-4-neon",
                "messages": [{"role": "user", "content": "hi"}],
                "stream": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);

        let first_chunk = resp.chunk().await.unwrap().expect("first SSE chunk");
        let elapsed_first = started.elapsed();
        assert!(
            elapsed_first < Duration::from_millis(300),
            "first chunk took {:?}, expected immediate passthrough",
            elapsed_first
        );
        assert!(String::from_utf8_lossy(&first_chunk).contains("chunk1"));

        while let Some(_c) = resp.chunk().await.unwrap() {}
        // Give drop/flush a tick if needed, and verify usage was recorded
        assert_eq!(usage.today_tokens(), 15);

        handle.shutdown().await;
        up_task.abort();
    }

    fn async_stream_chunks(
    ) -> impl Stream<Item = Result<Bytes, std::convert::Infallible>> + Send {
        futures_util::stream::unfold(0u8, |step| async move {
            match step {
                0 => Some((
                    Ok(Bytes::from_static(b"data: {\"choices\":[{\"delta\":{\"content\":\"chunk1\"}}]}\n\n")),
                    1,
                )),
                1 => {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    Some((
                        Ok(Bytes::from_static(b"data: {\"choices\":[{\"delta\":{\"content\":\"chunk2\"}}]}\n\n")),
                        2,
                    ))
                }
                2 => {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    Some((
                        Ok(Bytes::from_static(
                            b"data: {\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":5}}\n\ndata: [DONE]\n\n",
                        )),
                        3,
                    ))
                }
                _ => None,
            }
        })
    }

    #[tokio::test]
    async fn transient_502_retried_once() {
        // Safe idempotent read operation (GET /v1/models) may retry once on transient 502.
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = Arc::clone(&hits);
        let upstream_app = Router::new().route(
            "/v1/models",
            get(move || {
                let h = Arc::clone(&hits_clone);
                async move {
                    let n = h.fetch_add(1, AtomicOrdering::SeqCst);
                    if n == 0 {
                        (
                            StatusCode::BAD_GATEWAY,
                            "stream error: unexpected EOF",
                        )
                            .into_response()
                    } else {
                        (
                            StatusCode::OK,
                            Json(json!({
                                "object": "list",
                                "data": [{"id": "gemini-4-neon", "object": "model"}]
                            })),
                        )
                            .into_response()
                    }
                }
            }),
        );
        let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = up_listener.local_addr().unwrap();
        let up_task = tokio::spawn(async move {
            let _ = axum::serve(up_listener, upstream_app).await;
        });

        let usage = Arc::new(WebQuotaUsageStore::load_or_init(None));
        let rt = Arc::new(
            RelayRuntime::new_with_retry_delay(
                format!("http://{}", up_addr),
                "gw-key".into(),
                "adm".into(),
                "local-retry-key".into(),
                usage,
                None,
                Duration::from_millis(20),
            )
            .unwrap(),
        );
        let handle = start_local_relay(rt, 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        let resp = client
            .get(format!("http://{}/v1/models", handle.bound_addr))
            .header(reqwest::header::AUTHORIZATION, "Bearer local-retry-key")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let body: Value = resp.json().await.unwrap();
        assert_eq!(body["data"][0]["id"], "gemini-4-neon");
        assert_eq!(hits.load(AtomicOrdering::SeqCst), 2);

        handle.shutdown().await;
        up_task.abort();
    }

    #[tokio::test]
    async fn post_generation_502_never_retried_and_returns_generation_status_unknown() {
        let chat_hits = Arc::new(AtomicUsize::new(0));
        let chat_hits_clone = Arc::clone(&chat_hits);
        let img_hits = Arc::new(AtomicUsize::new(0));
        let img_hits_clone = Arc::clone(&img_hits);

        let upstream_app = Router::new()
            .route(
                "/v1/chat/completions",
                post(move || {
                    let h = Arc::clone(&chat_hits_clone);
                    async move {
                        h.fetch_add(1, AtomicOrdering::SeqCst);
                        (StatusCode::BAD_GATEWAY, "stream error: unexpected EOF").into_response()
                    }
                }),
            )
            .route(
                "/v1/images/generations",
                post(move || {
                    let h = Arc::clone(&img_hits_clone);
                    async move {
                        h.fetch_add(1, AtomicOrdering::SeqCst);
                        (StatusCode::BAD_GATEWAY, "no content frame").into_response()
                    }
                }),
            );

        let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = up_listener.local_addr().unwrap();
        let up_task = tokio::spawn(async move {
            let _ = axum::serve(up_listener, upstream_app).await;
        });

        let usage = Arc::new(WebQuotaUsageStore::load_or_init(None));
        let rt = Arc::new(
            RelayRuntime::new_with_retry_delay(
                format!("http://{}", up_addr),
                "gw-key".into(),
                "adm".into(),
                "local-no-retry-key".into(),
                usage,
                None,
                Duration::from_millis(10),
            )
            .unwrap(),
        );
        let handle = start_local_relay(rt, 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        let chat_resp = client
            .post(format!("http://{}/v1/chat/completions", handle.bound_addr))
            .header(reqwest::header::AUTHORIZATION, "Bearer local-no-retry-key")
            .json(&json!({
                "model": "gemini-4-neon",
                "messages": [{"role": "user", "content": "generate once"}]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(chat_resp.status(), reqwest::StatusCode::BAD_GATEWAY);
        let chat_err: Value = chat_resp.json().await.unwrap();
        assert_eq!(chat_err["error"]["type"], "generation_status_unknown");
        assert!(chat_err["error"]["message"]
            .as_str()
            .unwrap()
            .contains("提交状态未知"));
        assert!(chat_err["error"]["message"]
            .as_str()
            .unwrap()
            .contains("unexpected EOF"));
        assert_eq!(
            chat_hits.load(AtomicOrdering::SeqCst),
            1,
            "POST /v1/chat/completions must hit upstream strictly once on 502"
        );

        let img_resp = client
            .post(format!("http://{}/v1/images/generations", handle.bound_addr))
            .header(reqwest::header::AUTHORIZATION, "Bearer local-no-retry-key")
            .json(&json!({"model": "imagen-3", "prompt": "a cat"}))
            .send()
            .await
            .unwrap();
        assert_eq!(img_resp.status(), reqwest::StatusCode::BAD_GATEWAY);
        let img_err: Value = img_resp.json().await.unwrap();
        assert_eq!(img_err["error"]["type"], "generation_status_unknown");
        assert_eq!(
            img_hits.load(AtomicOrdering::SeqCst),
            1,
            "POST /v1/images/generations must hit upstream strictly once on 502"
        );

        handle.shutdown().await;
        up_task.abort();
    }

    #[tokio::test]
    async fn streaming_mid_stream_disconnect_never_replayed() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = up_listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = Arc::clone(&hits);

        let up_task = tokio::spawn(async move {
            while let Ok((mut sock, _)) = up_listener.accept().await {
                hits_clone.fetch_add(1, AtomicOrdering::SeqCst);
                let mut buf = vec![0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let partial_http = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n38\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"chunk1\"}}]}\n\n\r\n";
                let _ = sock.write_all(partial_http.as_bytes()).await;
                let _ = sock.shutdown().await;
            }
        });

        let usage = Arc::new(WebQuotaUsageStore::load_or_init(None));
        let rt = Arc::new(
            RelayRuntime::new(
                format!("http://{}", up_addr),
                "gw-key".into(),
                "adm".into(),
                "local-mid-stream-key".into(),
                usage,
                None,
            )
            .unwrap(),
        );
        let handle = start_local_relay(rt, 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        let mut resp = client
            .post(format!("http://{}/v1/chat/completions", handle.bound_addr))
            .header(reqwest::header::AUTHORIZATION, "Bearer local-mid-stream-key")
            .json(&json!({
                "model": "gemini-4-neon",
                "messages": [{"role": "user", "content": "hi"}],
                "stream": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);

        let mut received = Vec::new();
        while let Ok(Some(chunk)) = resp.chunk().await {
            received.extend_from_slice(&chunk);
        }
        let text = String::from_utf8_lossy(&received);
        assert_eq!(text.matches("chunk1").count(), 1);
        assert_eq!(
            hits.load(AtomicOrdering::SeqCst),
            1,
            "mid-stream drop must never trigger upstream replay"
        );

        handle.shutdown().await;
        up_task.abort();
    }

    #[tokio::test]
    async fn health_has_no_secrets() {
        let upstream_app = Router::new().route(
            "/v1/models",
            get(|| async { Json(json!({"object": "list", "data": []})) }),
        );
        let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = up_listener.local_addr().unwrap();
        let up_task = tokio::spawn(async move {
            let _ = axum::serve(up_listener, upstream_app).await;
        });

        let usage = Arc::new(WebQuotaUsageStore::load_or_init(None));
        let rt = Arc::new(
            RelayRuntime::new(
                format!("http://{}", up_addr),
                "SECRET_GW_API_KEY_999".into(),
                "SECRET_ADMIN_TOK_888".into(),
                "SECRET_LOCAL_KEY_777".into(),
                usage,
                None,
            )
            .unwrap(),
        );
        let handle = start_local_relay(rt, 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let resp = client
            .get(format!("http://{}/_relay/health", handle.bound_addr))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let text = resp.text().await.unwrap();
        assert!(!text.contains("SECRET_GW_API_KEY_999"));
        assert!(!text.contains("SECRET_ADMIN_TOK_888"));
        assert!(!text.contains("SECRET_LOCAL_KEY_777"));
        let val: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(val["ok"], true);
        assert_eq!(val["upstream_ok"], true);
        assert_eq!(val["context_length"], 1_000_000);

        handle.shutdown().await;
        up_task.abort();
    }

    #[tokio::test]
    async fn relay_returns_413_when_body_exceeds_limit() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let usage = Arc::new(WebQuotaUsageStore::load_or_init(None));
        let rt = Arc::new(
            RelayRuntime::new(
                "http://127.0.0.1:1".into(),
                "gw-key".into(),
                "adm".into(),
                "local-413-key".into(),
                usage,
                None,
            )
            .unwrap(),
        );
        let handle = start_local_relay(rt, 0).await.unwrap();

        let mut stream = tokio::net::TcpStream::connect(handle.bound_addr)
            .await
            .unwrap();
        let body_len = MAX_RELAY_BODY_BYTES + 128;
        let head = format!(
            "POST /v1/chat/completions HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer local-413-key\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            handle.bound_addr, body_len
        );
        stream.write_all(head.as_bytes()).await.unwrap();
        stream.flush().await.unwrap();
        let mut resp_buf = Vec::new();
        let mut chunk = [0u8; 4096];
        while let Ok(n) = stream.read(&mut chunk).await {
            if n == 0 {
                break;
            }
            resp_buf.extend_from_slice(&chunk[..n]);
        }
        let resp_text = String::from_utf8_lossy(&resp_buf);
        assert!(
            resp_text.starts_with("HTTP/1.1 413"),
            "expected HTTP/1.1 413, got: {}",
            resp_text.lines().next().unwrap_or("")
        );

        handle.shutdown().await;
    }

    #[tokio::test]
    async fn proxy_unavailable_skips_admin_reset_when_external_relay() {
        let admin_hits = Arc::new(AtomicUsize::new(0));
        let admin_hits_clone = Arc::clone(&admin_hits);
        let chat_hits = Arc::new(AtomicUsize::new(0));
        let chat_hits_clone = Arc::clone(&chat_hits);
        let upstream_app = Router::new()
            .route(
                "/admin/api/proxies",
                get(move || {
                    let h = Arc::clone(&admin_hits_clone);
                    async move {
                        h.fetch_add(1, AtomicOrdering::SeqCst);
                        Json(json!({"items": []}))
                    }
                }),
            )
            .route(
                "/v1/chat/completions",
                post(move || {
                    let c = Arc::clone(&chat_hits_clone);
                    async move {
                        let n = c.fetch_add(1, AtomicOrdering::SeqCst);
                        if n == 0 {
                            (StatusCode::BAD_GATEWAY, "proxy_unavailable: cooldown").into_response()
                        } else {
                            (
                                StatusCode::OK,
                                Json(json!({
                                    "model": "gemini-4-neon",
                                    "choices": [{"message": {"role": "assistant", "content": "OK"}}]
                                })),
                            )
                                .into_response()
                        }
                    }
                }),
            );
        let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = up_listener.local_addr().unwrap();
        let up_task = tokio::spawn(async move {
            let _ = axum::serve(up_listener, upstream_app).await;
        });

        let usage = Arc::new(WebQuotaUsageStore::load_or_init(None));
        // Empty admin_token simulates ReuseExternalRelay mode
        let rt = Arc::new(
            RelayRuntime::new(
                format!("http://{}", up_addr),
                String::new(),
                String::new(),
                "local-ext-key".into(),
                usage,
                None,
            )
            .unwrap(),
        );
        let handle = start_local_relay(Arc::clone(&rt), 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let resp = client
            .post(format!("http://{}/v1/chat/completions", handle.bound_addr))
            .header(reqwest::header::AUTHORIZATION, "Bearer local-ext-key")
            .json(&json!({"model": "gemini-4-neon", "messages": [{"role": "user", "content": "hi"}]}))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::BAD_GATEWAY);
        let err_json: Value = resp.json().await.unwrap();
        assert_eq!(err_json["error"]["type"], "generation_status_unknown");
        assert_eq!(err_json["error"]["code"], "proxy_unavailable");
        assert_eq!(
            chat_hits.load(AtomicOrdering::SeqCst),
            1,
            "B3: POST must never automatically replay on proxy_unavailable 502"
        );
        assert_eq!(
            admin_hits.load(AtomicOrdering::SeqCst),
            0,
            "external relay reuse must never fire /admin/api/* without admin_token"
        );
        assert!(
            rt.recent_warnings()
                .iter()
                .any(|w| w.contains("proxy_cooldown_reset=unconfigured")),
            "must record searchable sanitized warning when admin_token is unconfigured"
        );

        handle.shutdown().await;
        up_task.abort();
    }

    fn build_exact_single_turn_json(target_bytes: usize) -> Vec<u8> {
        let mut val = json!({
            "model": "gemini-4-neon",
            "messages": [{"role": "user", "content": "中文PAD"}]
        });
        let base_len = serde_json::to_vec(&val).unwrap().len();
        let pad_len = target_bytes
            .checked_sub(base_len - 3)
            .expect("target_bytes must exceed template size");
        val["messages"][0]["content"] = Value::String(format!("中文{}", "a".repeat(pad_len)));
        let raw = serde_json::to_vec(&val).unwrap();
        assert_eq!(raw.len(), target_bytes);
        raw
    }

    #[tokio::test]
    async fn relay_forwarding_budget_hard_check_3800000_boundaries() {
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_chat = Arc::clone(&hits);
        let hits_img = Arc::clone(&hits);
        let last_len = Arc::new(AtomicUsize::new(0));
        let last_len_chat = Arc::clone(&last_len);
        let last_len_img = Arc::clone(&last_len);

        let upstream_app = Router::new()
            .route(
                "/v1/chat/completions",
                post(move |body: Bytes| {
                    let h = Arc::clone(&hits_chat);
                    let l = Arc::clone(&last_len_chat);
                    async move {
                        h.fetch_add(1, AtomicOrdering::SeqCst);
                        l.store(body.len(), AtomicOrdering::SeqCst);
                        Json(json!({
                            "model": "gemini-4-neon",
                            "choices": [{"message": {"role": "assistant", "content": "OK"}}]
                        }))
                    }
                }),
            )
            .route(
                "/v1/images/generations",
                post(move |body: Bytes| {
                    let h = Arc::clone(&hits_img);
                    let l = Arc::clone(&last_len_img);
                    async move {
                        h.fetch_add(1, AtomicOrdering::SeqCst);
                        l.store(body.len(), AtomicOrdering::SeqCst);
                        Json(json!({"data": []}))
                    }
                }),
            )
            .layer(axum::extract::DefaultBodyLimit::max(8 * 1024 * 1024));

        let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = up_listener.local_addr().unwrap();
        let up_task = tokio::spawn(async move {
            let _ = axum::serve(up_listener, upstream_app).await;
        });

        let usage = Arc::new(WebQuotaUsageStore::load_or_init(None));
        let rt = Arc::new(
            RelayRuntime::new(
                format!("http://{}", up_addr),
                "gw-key".into(),
                "adm".into(),
                "local-budget-key".into(),
                usage,
                None,
            )
            .unwrap(),
        );
        let handle = start_local_relay(rt, 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let chat_url = format!("http://{}/v1/chat/completions", handle.bound_addr);

        // 1) 3,799,999 bytes -> allowed and forwarded
        let resp_under = client
            .post(&chat_url)
            .header(reqwest::header::AUTHORIZATION, "Bearer local-budget-key")
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(build_exact_single_turn_json(3_799_999))
            .send()
            .await
            .unwrap();
        assert_eq!(resp_under.status(), reqwest::StatusCode::OK);
        assert_eq!(hits.load(AtomicOrdering::SeqCst), 1);
        assert_eq!(last_len.load(AtomicOrdering::SeqCst), 3_799_999);

        // 2) 3,800,000 bytes -> exact limit allowed and forwarded
        let resp_exact = client
            .post(&chat_url)
            .header(reqwest::header::AUTHORIZATION, "Bearer local-budget-key")
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(build_exact_single_turn_json(3_800_000))
            .send()
            .await
            .unwrap();
        assert_eq!(resp_exact.status(), reqwest::StatusCode::OK);
        assert_eq!(hits.load(AtomicOrdering::SeqCst), 2);
        assert_eq!(last_len.load(AtomicOrdering::SeqCst), 3_800_000);

        // 3) 3,800,001 bytes single untrimmable turn -> hard blocked with 413, never sent to upstream
        let resp_over = client
            .post(&chat_url)
            .header(reqwest::header::AUTHORIZATION, "Bearer local-budget-key")
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(build_exact_single_turn_json(3_800_001))
            .send()
            .await
            .unwrap();
        assert_eq!(resp_over.status(), reqwest::StatusCode::PAYLOAD_TOO_LARGE);
        let err_json: Value = resp_over.json().await.unwrap();
        assert_eq!(err_json["error"]["code"], "prompt_too_large");
        assert_eq!(hits.load(AtomicOrdering::SeqCst), 2);

        // 4) Non-chat POST > 3,800,000 bytes -> hard blocked with 413, never sent to upstream
        let resp_img_over = client
            .post(format!("http://{}/v1/images/generations", handle.bound_addr))
            .header(reqwest::header::AUTHORIZATION, "Bearer local-budget-key")
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(build_exact_single_turn_json(3_800_001))
            .send()
            .await
            .unwrap();
        assert_eq!(resp_img_over.status(), reqwest::StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(hits.load(AtomicOrdering::SeqCst), 2);

        // 5) Multi-turn 4,500,000 bytes (< 7,600,000 ingress limit) trims old turn down to <= 3,800,000
        let multi_turn = serde_json::to_vec(&json!({
            "model": "gemini-4-neon",
            "messages": [
                {"role": "system", "content": "SYS"},
                {"role": "user", "content": "a".repeat(2_500_000)},
                {"role": "assistant", "content": "b".repeat(1_500_000)},
                {"role": "user", "content": "最新中文问题"}
            ]
        }))
        .unwrap();
        assert!(multi_turn.len() > MAX_INLINE_PROMPT_BYTES && multi_turn.len() < MAX_RELAY_BODY_BYTES);
        let resp_trimmed = client
            .post(&chat_url)
            .header(reqwest::header::AUTHORIZATION, "Bearer local-budget-key")
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(multi_turn)
            .send()
            .await
            .unwrap();
        assert_eq!(resp_trimmed.status(), reqwest::StatusCode::OK);
        assert_eq!(hits.load(AtomicOrdering::SeqCst), 3);
        assert!(last_len.load(AtomicOrdering::SeqCst) <= MAX_INLINE_PROMPT_BYTES);

        handle.shutdown().await;
        up_task.abort();
    }

    #[tokio::test]
    async fn sse_214b_empty_frame_and_in_stream_error_never_replay_post_and_emit_unconfirmed() {
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_c = Arc::clone(&hits);
        let err_hits = Arc::new(AtomicUsize::new(0));
        let err_hits_c = Arc::clone(&err_hits);

        let upstream_app = Router::new()
            .route(
                "/v1/chat/completions",
                post(move |body: Bytes| {
                    let h = Arc::clone(&hits_c);
                    let eh = Arc::clone(&err_hits_c);
                    async move {
                        let txt = String::from_utf8_lossy(&body);
                        if txt.contains("trigger-in-stream-error") {
                            eh.fetch_add(1, AtomicOrdering::SeqCst);
                            let s = futures_util::stream::iter(vec![Ok::<_, std::convert::Infallible>(
                                Bytes::from_static(
                                    b"data: {\"error\":{\"type\":\"upstream_error\",\"message\":\"no content frame (inner[31])\"}}\n\ndata: [DONE]\n\n",
                                ),
                            )]);
                            return Response::builder()
                                .status(StatusCode::OK)
                                .header(header::CONTENT_TYPE, "text/event-stream")
                                .body(Body::from_stream(s))
                                .unwrap();
                        }
                        h.fetch_add(1, AtomicOrdering::SeqCst);
                        // ~214B empty SSE frame: role + finish_reason=stop + [DONE], zero content
                        let empty_214 = concat!(
                            "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\"},\"finish_reason\":null}]}\n\n",
                            "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                            "data: [DONE]\n\n"
                        );
                        let s = futures_util::stream::iter(vec![Ok::<_, std::convert::Infallible>(
                            Bytes::from(empty_214.as_bytes().to_vec()),
                        )]);
                        Response::builder()
                            .status(StatusCode::OK)
                            .header(header::CONTENT_TYPE, "text/event-stream")
                            .body(Body::from_stream(s))
                            .unwrap()
                    }
                }),
            );

        let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = up_listener.local_addr().unwrap();
        let up_task = tokio::spawn(async move {
            let _ = axum::serve(up_listener, upstream_app).await;
        });

        let usage = Arc::new(WebQuotaUsageStore::load_or_init(None));
        let rt = Arc::new(
            RelayRuntime::new(
                format!("http://{}", up_addr),
                "gw-key".into(),
                "adm".into(),
                "local-empty-key".into(),
                Arc::clone(&usage),
                None,
            )
            .unwrap(),
        );
        let handle = start_local_relay(Arc::clone(&rt), 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let chat_url = format!("http://{}/v1/chat/completions", handle.bound_addr);

        // 1) 214B empty SSE frame
        let resp1 = client
            .post(&chat_url)
            .header(reqwest::header::AUTHORIZATION, "Bearer local-empty-key")
            .json(&json!({"model": "gemini-4-neon", "messages": [{"role": "user", "content": "hi"}], "stream": true}))
            .send()
            .await
            .unwrap();
        assert_eq!(resp1.status(), reqwest::StatusCode::OK);
        let body1 = resp1.text().await.unwrap();
        assert!(body1.contains("empty_response_frame"));
        assert!(body1.contains("本次结果未确认，请检查后重试"));
        assert_eq!(hits.load(AtomicOrdering::SeqCst), 1, "POST 214B empty frame must never replay");

        // 2) In-stream error (no content frame / inner[31])
        let resp2 = client
            .post(&chat_url)
            .header(reqwest::header::AUTHORIZATION, "Bearer local-empty-key")
            .json(&json!({"model": "gemini-4-neon", "messages": [{"role": "user", "content": "trigger-in-stream-error"}], "stream": true}))
            .send()
            .await
            .unwrap();
        let body2 = resp2.text().await.unwrap();
        assert!(body2.contains("empty_response_frame"));
        assert!(body2.contains("本次结果未确认，请检查后重试"));
        assert_eq!(err_hits.load(AtomicOrdering::SeqCst), 1, "POST in-stream error must never replay");

        assert_eq!(usage.today_tokens(), 0, "empty frame streams must not record usage");
        assert_eq!(rt.load_snapshot().empty_frame_count, 2);

        handle.shutdown().await;
        up_task.abort();
    }

    #[tokio::test]
    async fn gateway_unreachable_and_400_sanitized_and_load_limits_enforced() {
        let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_addr = up_listener.local_addr().unwrap();
        drop(up_listener);

        let usage = Arc::new(WebQuotaUsageStore::load_or_init(None));
        let rt_dead = Arc::new(
            RelayRuntime::new(
                format!("http://{}", dead_addr),
                "gw".into(),
                "adm".into(),
                "loc-dead".into(),
                Arc::clone(&usage),
                None,
            )
            .unwrap(),
        );
        let h_dead = start_local_relay(rt_dead, 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let r_conn = client
            .post(format!("http://{}/v1/chat/completions", h_dead.bound_addr))
            .header(reqwest::header::AUTHORIZATION, "Bearer loc-dead")
            .json(&json!({"model": "gemini-4-neon", "messages": [{"role": "user", "content": "hi"}]}))
            .send()
            .await
            .unwrap();
        assert_eq!(r_conn.status(), reqwest::StatusCode::BAD_GATEWAY);
        let j_conn: Value = r_conn.json().await.unwrap();
        assert_eq!(j_conn["error"]["code"], "gateway_unreachable");
        h_dead.shutdown().await;

        // Live upstream returning abnormal HTML 400 + load counter check (rpm_limit = 2)
        let upstream_app = Router::new()
            .route(
                "/v1/models",
                get(|| async { Json(json!({"object": "list", "data": [{"id": "gemini-4-neon"}]})) }),
            )
            .route(
                "/v1/chat/completions",
                post(|| async { (StatusCode::BAD_REQUEST, "<html>bad gateway input</html>") }),
            );
        let up_l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_a = up_l.local_addr().unwrap();
        let up_t = tokio::spawn(async move {
            let _ = axum::serve(up_l, upstream_app).await;
        });

        let rt = Arc::new(
            RelayRuntime::new(
                format!("http://{}", up_a),
                "gw".into(),
                "adm".into(),
                "loc-lim".into(),
                usage,
                None,
            )
            .unwrap()
            .with_load_limits(16, 2, 1200),
        );
        let handle = start_local_relay(Arc::clone(&rt), 0).await.unwrap();

        // Free local probes (/v1/models and /_relay/health) must NOT consume RPM/RPH
        for _ in 0..5 {
            let m = client
                .get(format!("http://{}/v1/models", handle.bound_addr))
                .header(reqwest::header::AUTHORIZATION, "Bearer loc-lim")
                .send()
                .await
                .unwrap();
            assert_eq!(m.status(), reqwest::StatusCode::OK);
            let h = client
                .get(format!("http://{}/_relay/health", handle.bound_addr))
                .send()
                .await
                .unwrap();
            assert_eq!(h.status(), reqwest::StatusCode::OK);
        }
        assert_eq!(rt.load_snapshot().rpm, 0);

        // 2 metered POSTs succeed (receiving sanitized 400), 3rd hits local RPM limit -> 429
        for _ in 0..2 {
            let resp = client
                .post(format!("http://{}/v1/chat/completions", handle.bound_addr))
                .header(reqwest::header::AUTHORIZATION, "Bearer loc-lim")
                .json(&json!({"model": "gemini-4-neon", "messages": [{"role": "user", "content": "hi"}]}))
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), reqwest::StatusCode::BAD_REQUEST);
            let err: Value = resp.json().await.unwrap();
            assert_eq!(err["error"]["code"], "upstream_400");
            assert!(err["error"]["message"].as_str().unwrap().contains("网页错误页"));
        }
        let resp3 = client
            .post(format!("http://{}/v1/chat/completions", handle.bound_addr))
            .header(reqwest::header::AUTHORIZATION, "Bearer loc-lim")
            .json(&json!({"model": "gemini-4-neon", "messages": [{"role": "user", "content": "hi"}]}))
            .send()
            .await
            .unwrap();
        assert_eq!(resp3.status(), reqwest::StatusCode::TOO_MANY_REQUESTS);
        let snap = rt.load_snapshot();
        assert_eq!(snap.rpm, 2);
        assert_eq!(snap.local_rejected_count, 1);
        assert_eq!(snap.inflight, 0);

        handle.shutdown().await;
        up_t.abort();
    }

    #[tokio::test]
    async fn upstream_request_and_stream_idle_timeouts_release_inflight_slots() {
        let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = up_listener.local_addr().unwrap();
        let up_app = Router::new()
            .route(
                "/v1/chat/completions",
                any(|req: Request| async move {
                    let body = axum::body::to_bytes(req.into_body(), 1024 * 64)
                        .await
                        .unwrap();
                    if String::from_utf8_lossy(&body).contains("hang-headers") {
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        return Response::new(Body::from("late"));
                    }
                    // Send SSE headers immediately, then stall forever before closing stream
                    let stalled_stream = futures_util::stream::pending::<Result<Bytes, std::io::Error>>();
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_TYPE, "text/event-stream")
                        .body(Body::from_stream(stalled_stream))
                        .unwrap()
                }),
            );
        let up_t = tokio::spawn(async move {
            let _ = axum::serve(up_listener, up_app).await;
        });

        let usage = Arc::new(WebQuotaUsageStore::load_or_init(None));
        let rt = Arc::new(
            RelayRuntime::new(
                format!("http://{}", up_addr),
                "gw-k".into(),
                "".into(),
                "loc-to".into(),
                usage,
                None,
            )
            .unwrap()
            .with_load_limits(16, 60, 1200)
            .with_timeouts(Duration::from_millis(80), Duration::from_millis(80)),
        );
        let handle = start_local_relay(Arc::clone(&rt), 0).await.unwrap();
        let client = reqwest::Client::new();

        // 1. Hanging upstream headers must time out without replaying POST and must free slot
        let resp1 = client
            .post(format!("http://{}/v1/chat/completions", handle.bound_addr))
            .header(reqwest::header::AUTHORIZATION, "Bearer loc-to")
            .json(&json!({"model": "gemini-4-neon", "messages": [{"role": "user", "content": "hang-headers"}]}))
            .send()
            .await
            .unwrap();
        assert_eq!(resp1.status(), reqwest::StatusCode::GATEWAY_TIMEOUT);
        let err1: Value = resp1.json().await.unwrap();
        assert_eq!(err1["error"]["code"], "generation_status_unknown");
        assert_eq!(rt.load_snapshot().inflight, 0);

        // 2. Stalled SSE stream must hit idle timeout and drop InflightSlotGuard
        let resp2 = client
            .post(format!("http://{}/v1/chat/completions", handle.bound_addr))
            .header(reqwest::header::AUTHORIZATION, "Bearer loc-to")
            .json(&json!({"model": "gemini-4-neon", "stream": true, "messages": [{"role": "user", "content": "hang-stream"}]}))
            .send()
            .await
            .unwrap();
        assert_eq!(resp2.status(), reqwest::StatusCode::OK);
        let _ = resp2.bytes().await;
        // Wait briefly for server task drop cleanup
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(rt.load_snapshot().inflight, 0);

        handle.shutdown().await;
        up_t.abort();
    }

    #[tokio::test]
    async fn v23_relay_enforces_422_contract_escapes_default_api_trap_and_marks_incomplete_stream() {
        let up_hits = Arc::new(AtomicUsize::new(0));
        let up_hits_c = Arc::clone(&up_hits);
        let seen_bodies: Arc<StdMutex<Vec<Value>>> = Arc::new(StdMutex::new(Vec::new()));
        let seen_bodies_c = Arc::clone(&seen_bodies);

        let upstream_app = Router::new().route(
            "/v1/chat/completions",
            post(move |body: Bytes| {
                let h = Arc::clone(&up_hits_c);
                let sb = Arc::clone(&seen_bodies_c);
                async move {
                    let call_no = h.fetch_add(1, AtomicOrdering::SeqCst) + 1;
                    let req_json: Value = serde_json::from_slice(&body).unwrap();
                    sb.lock().unwrap().push(req_json.clone());

                    let last_text = req_json["messages"]
                        .as_array()
                        .and_then(|a| a.last())
                        .and_then(|m| m.get("content"))
                        .and_then(|c| c.as_str())
                        .unwrap_or("")
                        .to_string();
                    let is_stream = req_json.get("stream").and_then(|v| v.as_bool()) == Some(true);

                    // Case 1: required tool contract violated with plain text -> relay must block with 422
                    if last_text.contains("violate-required-sse") {
                        let s = futures_util::stream::iter(vec![Ok::<_, std::convert::Infallible>(
                            Bytes::from_static(
                                b"data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"plain answer\"}}]}\n\ndata: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
                            ),
                        )]);
                        return Response::builder()
                            .status(StatusCode::OK)
                            .header(header::CONTENT_TYPE, "text/event-stream")
                            .body(Body::from_stream(s))
                            .unwrap();
                    }

                    // Case 2: default_api empty-frame trap on streaming first attempt, recovered on non-stream stage 1
                    if last_text.contains("trigger-default-api-escape") {
                        if is_stream {
                            let s = futures_util::stream::iter(vec![Ok::<_, std::convert::Infallible>(
                                Bytes::from_static(
                                    b"data: {\"error\":{\"type\":\"upstream_error\",\"message\":\"upstream returned no content frame\"}}\n\n",
                                ),
                            )]);
                            return Response::builder()
                                .status(StatusCode::OK)
                                .header(header::CONTENT_TYPE, "text/event-stream")
                                .body(Body::from_stream(s))
                                .unwrap();
                        }
                        assert!(
                            last_text.contains("default_api"),
                            "escape call #{} must carry anti-default_api reminder",
                            call_no
                        );
                        return Json(json!({
                            "id": "chatcmpl-escaped-1",
                            "object": "chat.completion",
                            "model": "gemini-4-neon",
                            "choices": [{
                                "index": 0,
                                "message": {
                                    "role": "assistant",
                                    "tool_calls": [{
                                        "id": "call_ok_1",
                                        "type": "function",
                                        "function": {
                                            "name": "read_file",
                                            "arguments": "{\"path\":\"Cargo.toml\"}"
                                        }
                                    }]
                                },
                                "finish_reason": "tool_calls"
                            }]
                        }))
                        .into_response();
                    }

                    // Case 3: SSE flushes first chunk then terminates without `data: [DONE]`
                    let partial = futures_util::stream::iter(vec![Ok::<_, std::convert::Infallible>(
                        Bytes::from_static(
                            b"data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"half-reply\"}}]}\n\n",
                        ),
                    )]);
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_TYPE, "text/event-stream")
                        .body(Body::from_stream(partial))
                        .unwrap()
                }
            }),
        );

        let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = up_listener.local_addr().unwrap();
        let up_task = tokio::spawn(async move {
            let _ = axum::serve(up_listener, upstream_app).await;
        });

        let usage = Arc::new(WebQuotaUsageStore::load_or_init(None));
        let rt = Arc::new(
            RelayRuntime::new_with_retry_delay(
                format!("http://{}", up_addr),
                "gw-key".into(),
                "adm".into(),
                "loc-v23-key".into(),
                usage,
                None,
                Duration::from_millis(5),
            )
            .unwrap()
            .with_v23_modes(BudgetMode::Apply, GuardMode::Observe),
        );
        let handle = start_local_relay(Arc::clone(&rt), 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let chat_url = format!("http://{}/v1/chat/completions", handle.bound_addr);

        let tools_decl = json!([{
            "type": "function",
            "function": {"name": "read_file", "parameters": {"type": "object"}}
        }]);

        // 1) Observe mode still blocks required tool violation with HTTP 422 + folds historical read_file > 4096B
        let big_hist = "历史只读文件行_1234567890\n".repeat(400);
        let r_422 = client
            .post(&chat_url)
            .header(reqwest::header::AUTHORIZATION, "Bearer loc-v23-key")
            .json(&json!({
                "model": "gemini-4-neon",
                "stream": true,
                "tools": tools_decl,
                "tool_choice": "required",
                "messages": [
                    {"role": "user", "content": "先读旧文件"},
                    {"role": "assistant", "tool_calls": [{"id": "c_old", "type": "function", "function": {"name": "read_file", "arguments": "{}"}}]},
                    {"role": "tool", "tool_call_id": "c_old", "name": "read_file", "content": big_hist},
                    {"role": "user", "content": "violate-required-sse"}
                ]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(r_422.status(), reqwest::StatusCode::UNPROCESSABLE_ENTITY);
        let err_422: Value = r_422.json().await.unwrap();
        assert_eq!(err_422["error"]["code"], "guard_contract_error");
        assert_eq!(up_hits.load(AtomicOrdering::SeqCst), 1);
        let forwarded_old_tool = seen_bodies.lock().unwrap()[0]["messages"][2]["content"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(forwarded_old_tool.contains("[上下文预算L1折叠:"));

        // 2) B3: Pre-commit default_api empty-frame trap NEVER submits a second non-stream POST;
        // missing mandatory Named("read_file") tool call returns HTTP 422 with up_hits == 2 (1 + 1).
        let r_esc = client
            .post(&chat_url)
            .header(reqwest::header::AUTHORIZATION, "Bearer loc-v23-key")
            .json(&json!({
                "model": "gemini-4-neon",
                "stream": true,
                "tools": tools_decl,
                "tool_choice": {"type": "function", "function": {"name": "read_file"}},
                "messages": [{"role": "user", "content": "trigger-default-api-escape"}]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(r_esc.status(), reqwest::StatusCode::UNPROCESSABLE_ENTITY);
        let esc_err: Value = r_esc.json().await.unwrap();
        assert_eq!(esc_err["error"]["code"], "guard_contract_error");
        assert!(
            esc_err["error"]["message"]
                .as_str()
                .unwrap_or("")
                .contains("named_tool_call_missing:read_file"),
            "expected named_tool_call_missing:read_file, got {:?}",
            esc_err
        );
        assert_eq!(
            up_hits.load(AtomicOrdering::SeqCst),
            2,
            "B3: empty-stream trap must NEVER fire a second POST"
        );

        // 3) Mid-stream EOF after first chunk flushed: never retries, never fabricates `[DONE]`, marks IncompleteStream
        let r_inc = client
            .post(&chat_url)
            .header(reqwest::header::AUTHORIZATION, "Bearer loc-v23-key")
            .json(&json!({
                "model": "gemini-4-neon",
                "stream": true,
                "tools": tools_decl,
                "messages": [{"role": "user", "content": "partial-missing-done"}]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(r_inc.status(), reqwest::StatusCode::OK);
        let inc_text = r_inc.text().await.unwrap();
        assert!(inc_text.contains("half-reply"));
        assert!(
            !inc_text.contains("[DONE]"),
            "relay must NEVER fabricate missing [DONE] marker"
        );
        assert_eq!(
            up_hits.load(AtomicOrdering::SeqCst),
            3,
            "must NOT retry after headers/first chunk flushed"
        );
        assert_eq!(rt.last_stream_outcome(), Some(StreamOutcome::IncompleteStream));
        assert_eq!(rt.load_snapshot().incomplete_stream_count, 1);

        handle.shutdown().await;
        up_task.abort();
    }

    #[tokio::test]
    async fn relay_preserves_v437_context_length_exceeded_without_retry() {
        let up_hits = Arc::new(AtomicUsize::new(0));
        let hits_c = Arc::clone(&up_hits);
        let app = Router::new().route(
            "/v1/chat/completions",
            any(move || {
                let hits_c = Arc::clone(&hits_c);
                async move {
                    hits_c.fetch_add(1, AtomicOrdering::SeqCst);
                    (
                        StatusCode::BAD_REQUEST,
                        Json(json!({
                            "error": {
                                "type": "invalid_request_error",
                                "code": "context_length_exceeded",
                                "message": "prompt is too long: 112400 tokens exceeds free tier limit"
                            }
                        })),
                    )
                        .into_response()
                }
            }),
        );
        let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = up_listener.local_addr().unwrap();
        let up_task = tokio::spawn(async move {
            let _ = axum::serve(up_listener, app).await;
        });

        let usage = Arc::new(WebQuotaUsageStore::load_or_init(None));
        let rt = Arc::new(
            RelayRuntime::new_with_retry_delay(
                format!("http://{}", up_addr),
                "up-key".into(),
                "adm".into(),
                "loc-v437-key".into(),
                usage,
                None,
                Duration::from_millis(5),
            )
            .unwrap(),
        );
        let handle = start_local_relay(Arc::clone(&rt), 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let resp = client
            .post(format!("http://{}/v1/chat/completions", handle.bound_addr))
            .header(reqwest::header::AUTHORIZATION, "Bearer loc-v437-key")
            .json(&json!({
                "model": "gemini-4-neon",
                "messages": [{"role": "user", "content": "oversized prompt"}]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::BAD_REQUEST);
        let body: Value = resp.json().await.unwrap();
        assert_eq!(body["error"]["code"], "context_length_exceeded");
        assert!(
            body["error"]["message"]
                .as_str()
                .unwrap_or("")
                .starts_with("prompt is too long"),
            "must preserve 'prompt is too long' prefix for automatic client compaction: {:?}",
            body
        );
        assert_eq!(up_hits.load(AtomicOrdering::SeqCst), 1, "400 context overflow must never retry");

        handle.shutdown().await;
        up_task.abort();
    }

    #[tokio::test]
    async fn b3_post_at_most_once_across_proxy502_redirects_empty_stream_abort_and_401_429() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        #[derive(Clone, Default)]
        struct FakeGwState {
            chat_hits: Arc<AtomicUsize>,
            admin_list_hits: Arc<AtomicUsize>,
            admin_reset_hits: Arc<AtomicUsize>,
            admin_mode: Arc<AtomicUsize>,
        }

        let st = FakeGwState::default();
        let up_app = Router::new()
            .route(
                "/admin/api/proxies",
                get(|AxumState(s): AxumState<FakeGwState>| async move {
                    s.admin_list_hits.fetch_add(1, AtomicOrdering::SeqCst);
                    match s.admin_mode.load(AtomicOrdering::SeqCst) {
                        0 => (StatusCode::OK, Json(json!({"items": [{"id": 1, "enabled": true}]}))).into_response(),
                        1 => (StatusCode::OK, Json(json!({"items": []}))).into_response(),
                        _ => (StatusCode::INTERNAL_SERVER_ERROR, "admin db locked admin_token=SECRET_ADM_B3").into_response(),
                    }
                }),
            )
            .route(
                "/admin/api/proxies/{id}/reset",
                post(|AxumState(s): AxumState<FakeGwState>| async move {
                    s.admin_reset_hits.fetch_add(1, AtomicOrdering::SeqCst);
                    StatusCode::OK
                }),
            )
            .route(
                "/v1/chat/completions",
                post(|AxumState(s): AxumState<FakeGwState>, body: Bytes| async move {
                    s.chat_hits.fetch_add(1, AtomicOrdering::SeqCst);
                    let v: Value = serde_json::from_slice(&body).unwrap_or_default();
                    let tag = v["messages"][0]["content"].as_str().unwrap_or("");
                    match tag {
                        "case-proxy-502" => {
                            (StatusCode::BAD_GATEWAY, "proxy_unavailable: cooldown").into_response()
                        }
                        "case-307" => Response::builder()
                            .status(StatusCode::TEMPORARY_REDIRECT)
                            .header(header::LOCATION, "/v1/chat/completions")
                            .body(Body::empty())
                            .unwrap(),
                        "case-308" => Response::builder()
                            .status(StatusCode::PERMANENT_REDIRECT)
                            .header(header::LOCATION, "/v1/chat/completions")
                            .body(Body::empty())
                            .unwrap(),
                        "case-empty-auto-tools" => {
                            let s = futures_util::stream::iter(vec![
                                Ok::<_, std::convert::Infallible>(Bytes::from_static(
                                    b"data: {\"error\":{\"type\":\"upstream_error\",\"message\":\"no content frame\"}}\n\n",
                                )),
                            ]);
                            Response::builder()
                                .status(StatusCode::OK)
                                .header(header::CONTENT_TYPE, "text/event-stream")
                                .body(Body::from_stream(s))
                                .unwrap()
                        }
                        "case-401" => (
                            StatusCode::UNAUTHORIZED,
                            Json(json!({"error": {"type": "authentication_error", "message": "invalid key"}})),
                        )
                            .into_response(),
                        "case-429" => (
                            StatusCode::TOO_MANY_REQUESTS,
                            Json(json!({"error": {"type": "rate_limit_error", "message": "too many requests"}})),
                        )
                            .into_response(),
                        _ => StatusCode::OK.into_response(),
                    }
                }),
            )
            .with_state(st.clone());

        let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = up_listener.local_addr().unwrap();
        let up_task = tokio::spawn(async move {
            let _ = axum::serve(up_listener, up_app).await;
        });

        let usage = Arc::new(WebQuotaUsageStore::load_or_init(None));
        let rt = Arc::new(
            RelayRuntime::new_with_retry_delay(
                format!("http://{}", up_addr),
                "SECRET_GW_B3".into(),
                "SECRET_ADM_B3".into(),
                "loc-b3-key".into(),
                Arc::clone(&usage),
                None,
                Duration::from_millis(5),
            )
            .unwrap()
            .with_v23_modes(BudgetMode::Apply, GuardMode::Observe),
        );
        let handle = start_local_relay(Arc::clone(&rt), 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let chat_url = format!("http://{}/v1/chat/completions", handle.bound_addr);

        let send_case = |tag: &'static str, with_tools: bool| {
            let cli = client.clone();
            let url = chat_url.clone();
            async move {
                let mut payload = json!({
                    "model": "gemini-4-neon",
                    "stream": tag == "case-empty-auto-tools",
                    "messages": [{"role": "user", "content": tag}]
                });
                if with_tools {
                    payload["tools"] = json!([{"type": "function", "function": {"name": "ping", "parameters": {"type": "object"}}}]);
                }
                cli.post(&url)
                    .header(reqwest::header::AUTHORIZATION, "Bearer loc-b3-key")
                    .json(&payload)
                    .send()
                    .await
                    .unwrap()
            }
        };

        // 1. Proxy 502 with admin_token -> resets cooldown for future requests, does NOT replay current POST!
        st.chat_hits.store(0, AtomicOrdering::SeqCst);
        let r_502 = send_case("case-proxy-502", false).await;
        assert_eq!(r_502.status(), reqwest::StatusCode::BAD_GATEWAY);
        let j_502: Value = r_502.json().await.unwrap();
        assert_eq!(j_502["error"]["code"], "proxy_unavailable");
        assert_eq!(st.chat_hits.load(AtomicOrdering::SeqCst), 1);
        assert_eq!(st.admin_reset_hits.load(AtomicOrdering::SeqCst), 1);

        // Immediate 2nd proxy 502 within debounce window -> logs coalesced warning, still 1 POST hit & preserves 502!
        st.chat_hits.store(0, AtomicOrdering::SeqCst);
        let r_502_coal = send_case("case-proxy-502", false).await;
        assert_eq!(r_502_coal.status(), reqwest::StatusCode::BAD_GATEWAY);
        assert_eq!(st.chat_hits.load(AtomicOrdering::SeqCst), 1);
        assert!(rt
            .recent_warnings()
            .iter()
            .any(|w| w.contains("proxy_cooldown_reset=coalesced")));

        // Separate upstream port testing admin 500 failure -> redacted warning, never overwrites 502!
        let up_l2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_a2 = up_l2.local_addr().unwrap();
        let st2 = st.clone();
        let up_app2 = Router::new()
            .route(
                "/admin/api/proxies",
                get(|AxumState(s): AxumState<FakeGwState>| async move {
                    s.admin_list_hits.fetch_add(1, AtomicOrdering::SeqCst);
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "admin failed admin_token=SECRET_ADM_B3",
                    )
                }),
            )
            .route(
                "/v1/chat/completions",
                post(|AxumState(s): AxumState<FakeGwState>| async move {
                    s.chat_hits.fetch_add(1, AtomicOrdering::SeqCst);
                    (StatusCode::BAD_GATEWAY, "proxy_unavailable: cooldown")
                }),
            )
            .with_state(st2);
        let up_t2 = tokio::spawn(async move {
            let _ = axum::serve(up_l2, up_app2).await;
        });
        let rt_fail = Arc::new(
            RelayRuntime::new(
                format!("http://{}", up_a2),
                "SECRET_GW_B3".into(),
                "SECRET_ADM_B3".into(),
                "loc-b3-fail".into(),
                Arc::clone(&usage),
                None,
            )
            .unwrap(),
        );
        let h_fail = start_local_relay(Arc::clone(&rt_fail), 0).await.unwrap();
        st.chat_hits.store(0, AtomicOrdering::SeqCst);
        let r_adm_fail = client
            .post(format!("http://{}/v1/chat/completions", h_fail.bound_addr))
            .header(reqwest::header::AUTHORIZATION, "Bearer loc-b3-fail")
            .json(&json!({"model": "gemini-4-neon", "messages": [{"role": "user", "content": "hi"}]}))
            .send()
            .await
            .unwrap();
        assert_eq!(r_adm_fail.status(), reqwest::StatusCode::BAD_GATEWAY);
        let j_adm_fail: Value = r_adm_fail.json().await.unwrap();
        assert_eq!(j_adm_fail["error"]["code"], "proxy_unavailable");
        assert_eq!(st.chat_hits.load(AtomicOrdering::SeqCst), 1);
        let fail_warns = rt_fail.recent_warnings();
        assert!(fail_warns
            .iter()
            .any(|w| w.contains("proxy_cooldown_reset=failed")));
        assert!(fail_warns.iter().all(|w| !w.contains("SECRET_ADM_B3")));
        h_fail.shutdown().await;
        up_t2.abort();

        // Separate upstream port testing empty proxy list (`skipped`) -> logs skipped warning, still 1 POST hit!
        let up_l3 = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_a3 = up_l3.local_addr().unwrap();
        let st3 = st.clone();
        let up_app3 = Router::new()
            .route(
                "/admin/api/proxies",
                get(|| async { Json(json!({"items": []})) }),
            )
            .route(
                "/v1/chat/completions",
                post(|AxumState(s): AxumState<FakeGwState>| async move {
                    s.chat_hits.fetch_add(1, AtomicOrdering::SeqCst);
                    (StatusCode::BAD_GATEWAY, "proxy_unavailable: cooldown")
                }),
            )
            .with_state(st3);
        let up_t3 = tokio::spawn(async move {
            let _ = axum::serve(up_l3, up_app3).await;
        });
        let rt_skip = Arc::new(
            RelayRuntime::new(
                format!("http://{}", up_a3),
                "SECRET_GW_B3".into(),
                "SECRET_ADM_B3".into(),
                "loc-b3-skip".into(),
                Arc::clone(&usage),
                None,
            )
            .unwrap(),
        );
        let h_skip = start_local_relay(Arc::clone(&rt_skip), 0).await.unwrap();
        st.chat_hits.store(0, AtomicOrdering::SeqCst);
        let r_skip = client
            .post(format!("http://{}/v1/chat/completions", h_skip.bound_addr))
            .header(reqwest::header::AUTHORIZATION, "Bearer loc-b3-skip")
            .json(&json!({"model": "gemini-4-neon", "messages": [{"role": "user", "content": "hi"}]}))
            .send()
            .await
            .unwrap();
        assert_eq!(r_skip.status(), reqwest::StatusCode::BAD_GATEWAY);
        assert_eq!(st.chat_hits.load(AtomicOrdering::SeqCst), 1);
        assert!(rt_skip
            .recent_warnings()
            .iter()
            .any(|w| w.contains("proxy_cooldown_reset=skipped")));
        h_skip.shutdown().await;
        up_t3.abort();

        // 2. 307 and 308 redirects -> never followed, chat_hits == 1 each!
        for redir_case in ["case-307", "case-308"] {
            st.chat_hits.store(0, AtomicOrdering::SeqCst);
            let r_redir = send_case(redir_case, false).await;
            assert_eq!(r_redir.status(), reqwest::StatusCode::BAD_GATEWAY);
            assert!(r_redir.headers().get(reqwest::header::LOCATION).is_none());
            let j_redir: Value = r_redir.json().await.unwrap();
            assert_eq!(j_redir["error"]["code"], "upstream_redirect_rejected");
            assert_eq!(
                st.chat_hits.load(AtomicOrdering::SeqCst),
                1,
                "{} must hit upstream strictly once",
                redir_case
            );
        }

        // 3. Empty stream under AutoOrNone with declared tools -> chat_hits == 1, clear 502 error
        st.chat_hits.store(0, AtomicOrdering::SeqCst);
        let r_empty = send_case("case-empty-auto-tools", true).await;
        assert_eq!(r_empty.status(), reqwest::StatusCode::BAD_GATEWAY);
        let j_empty: Value = r_empty.json().await.unwrap();
        assert_eq!(j_empty["error"]["type"], "empty_response_frame");
        assert_eq!(st.chat_hits.load(AtomicOrdering::SeqCst), 1);

        // 4. 401 and 429 -> chat_hits == 1, known 4xx status & body preserved
        st.chat_hits.store(0, AtomicOrdering::SeqCst);
        let r_401 = send_case("case-401", false).await;
        assert_eq!(r_401.status(), reqwest::StatusCode::UNAUTHORIZED);
        assert_eq!(st.chat_hits.load(AtomicOrdering::SeqCst), 1);

        st.chat_hits.store(0, AtomicOrdering::SeqCst);
        let r_429 = send_case("case-429", false).await;
        assert_eq!(r_429.status(), reqwest::StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(st.chat_hits.load(AtomicOrdering::SeqCst), 1);

        handle.shutdown().await;
        up_task.abort();

        // 5. Raw TCP fake gateway: (a) SSE heartbeat flushed then disconnected -> no 2nd HTTP 503, no [DONE], IncompleteStream, hits == 1;
        //    (b) Non-stream JSON truncated mid-body -> propagates 502 upstream_read_error instead of 200 empty bytes, hits == 1.
        let raw_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let raw_addr = raw_listener.local_addr().unwrap();
        let raw_hits = Arc::new(AtomicUsize::new(0));
        let raw_hits_c = Arc::clone(&raw_hits);
        let raw_task = tokio::spawn(async move {
            while let Ok((mut sock, _)) = raw_listener.accept().await {
                let n_hit = raw_hits_c.fetch_add(1, AtomicOrdering::SeqCst);
                let mut buf = vec![0u8; 4096];
                let _ = sock.read(&mut buf).await;
                if n_hit == 0 {
                    let sse_hb = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\nF\r\n: keep-alive\n\n\n\r\n";
                    let _ = sock.write_all(sse_hb.as_bytes()).await;
                    let _ = sock.shutdown().await;
                } else {
                    let trunc_json = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 200\r\nConnection: close\r\n\r\n{\"choices\":[";
                    let _ = sock.write_all(trunc_json.as_bytes()).await;
                    let _ = sock.shutdown().await;
                }
            }
        });

        let rt_raw = Arc::new(
            RelayRuntime::new(
                format!("http://{}", raw_addr),
                "gw".into(),
                "".into(),
                "loc-raw".into(),
                usage,
                None,
            )
            .unwrap(),
        );
        let h_raw = start_local_relay(Arc::clone(&rt_raw), 0).await.unwrap();

        let r_hb = client
            .post(format!("http://{}/v1/chat/completions", h_raw.bound_addr))
            .header(reqwest::header::AUTHORIZATION, "Bearer loc-raw")
            .json(&json!({"model": "gemini-4-neon", "stream": true, "messages": [{"role": "user", "content": "hb"}]}))
            .send()
            .await
            .unwrap();
        assert_eq!(r_hb.status(), reqwest::StatusCode::OK);
        let hb_body = r_hb.text().await.unwrap_or_default();
        assert!(!hb_body.contains("[DONE]"), "must never fabricate [DONE] on heartbeat-then-abort");
        assert!(!hb_body.contains("HTTP/1.1 503"), "must never append second HTTP 503 status");
        assert_eq!(raw_hits.load(AtomicOrdering::SeqCst), 1);
        assert_eq!(rt_raw.last_stream_outcome(), Some(StreamOutcome::IncompleteStream));

        let r_trunc = client
            .post(format!("http://{}/v1/chat/completions", h_raw.bound_addr))
            .header(reqwest::header::AUTHORIZATION, "Bearer loc-raw")
            .json(&json!({"model": "gemini-4-neon", "stream": false, "messages": [{"role": "user", "content": "trunc"}]}))
            .send()
            .await
            .unwrap();
        assert_eq!(r_trunc.status(), reqwest::StatusCode::BAD_GATEWAY);
        let j_trunc: Value = r_trunc.json().await.unwrap();
        assert_eq!(j_trunc["error"]["code"], "upstream_read_error");
        assert_eq!(raw_hits.load(AtomicOrdering::SeqCst), 2);

        h_raw.shutdown().await;
        raw_task.abort();
    }
}
