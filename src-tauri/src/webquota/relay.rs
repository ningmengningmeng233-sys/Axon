use crate::webquota::discovery::bind_exclusive_tokio;
use crate::webquota::instance::OwnConversationTracker;
use crate::webquota::normalize::{
    enrich_models_response_body, is_proxy_unavailable_error, is_retryable_sse_error,
    is_transient_502_error, normalize_chat_request_body, sanitize_upstream_400_message,
    DEFAULT_CONTEXT_LENGTH, MAX_INLINE_PROMPT_BYTES,
};
use crate::webquota::supervisor::{reset_cooled_proxies, tcp_probe_addr};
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
use futures_util::Stream;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::VecDeque;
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

fn is_safe_idempotent_method(method: &Method) -> bool {
    matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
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
}

pub struct GatewayLoadCounters {
    inflight_limit: usize,
    rpm_limit: usize,
    rph_limit: usize,
    inflight: Arc<AtomicUsize>,
    timestamps: StdMutex<VecDeque<Instant>>,
    local_rejected_count: AtomicU64,
    empty_frame_count: AtomicU64,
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
    load: Arc<GatewayLoadCounters>,
    disconnected: AtomicBool,
    conv_tracker: RwLock<Option<Arc<OwnConversationTracker>>>,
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
        let http_client = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(5))
            .build()
            .map_err(|e| format!("初始化网页额度中继 HTTP 客户端失败: {}", e))?;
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
            load: Arc::new(GatewayLoadCounters::default()),
            disconnected: AtomicBool::new(false),
            conv_tracker: RwLock::new(None),
        })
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
        let Ok(client) = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_millis(800))
            .timeout(Duration::from_millis(800))
            .build()
        else {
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
            return json_error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({
                    "error": {
                        "type": "route_disconnected",
                        "code": "route_disconnected",
                        "message": "网页额度链路已断开，已拒绝新请求。"
                    }
                }),
            );
        }

        if body.len() > MAX_RELAY_BODY_BYTES {
            return json_error_response(
                StatusCode::PAYLOAD_TOO_LARGE,
                json!({
                    "error": {
                        "type": "invalid_request_error",
                        "message": "请求体超过 7.6 MB 安全上限"
                    }
                }),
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
                    return json_error_response(
                        StatusCode::TOO_MANY_REQUESTS,
                        json!({
                            "error": {
                                "type": "rate_limit_error",
                                "code": "local_gateway_load_limit",
                                "message": msg
                            }
                        }),
                    );
                }
            }
        } else {
            None
        };

        let requested_model = if is_chat_completion && !body.is_empty() {
            serde_json::from_slice::<Value>(&body)
                .ok()
                .and_then(|v| v.get("model").and_then(|m| m.as_str()).map(ToString::to_string))
        } else {
            None
        };

        let forward_body = if method == Method::POST && !body.is_empty() {
            normalize_chat_request_body(&path_and_query, &body, MAX_INLINE_PROMPT_BYTES)
                .map(Bytes::from)
                .unwrap_or(body)
        } else {
            body
        };

        if forward_body.len() > MAX_INLINE_PROMPT_BYTES {
            return json_error_response(
                StatusCode::PAYLOAD_TOO_LARGE,
                json!({
                    "error": {
                        "type": "invalid_request_error",
                        "code": "prompt_too_large",
                        "message": format!(
                            "请求体规范化裁剪后仍为 {} 字节，超过最终转发上限 {} 字节（3.8 MB）。请缩短单轮文本、精简工具输出或减少附件后重试。",
                            forward_body.len(),
                            MAX_INLINE_PROMPT_BYTES
                        )
                    }
                }),
            );
        }
        let prompt_bytes = forward_body.len();

        let target_url = if path_and_query.starts_with('/') {
            format!("{}{}", self.upstream, path_and_query)
        } else {
            format!("{}/{}", self.upstream, path_and_query)
        };

        let first_resp = match self
            .send_upstream_once(&method, &target_url, &req_headers, &forward_body)
            .await
        {
            Ok(r) => r,
            Err(err) => {
                if err.is_connect() {
                    return json_error_response(
                        StatusCode::BAD_GATEWAY,
                        json!({
                            "error": {
                                "type": "gateway_unreachable",
                                "code": "gateway_unreachable",
                                "message": format!("中继正常但无法连接本地 Go 网关（{}）: {}", self.upstream, err)
                            }
                        }),
                    );
                }
                if !is_safe_idempotent_method(&method) {
                    return json_error_response(
                        StatusCode::BAD_GATEWAY,
                        json!({
                            "error": {
                                "type": "generation_status_unknown",
                                "code": "generation_status_unknown",
                                "message": "本次结果未确认，请检查后重试：请求已发往上游但连接异常中断，严禁自动重放。"
                            }
                        }),
                    );
                }
                return json_error_response(
                    StatusCode::BAD_GATEWAY,
                    json!({
                        "error": {
                            "type": "gateway_unreachable",
                            "message": format!("relay cannot reach the local interface: {}", err)
                        }
                    }),
                );
            }
        };

        let final_resp = if first_resp.status().as_u16() == 502 {
            let err_headers = copy_upstream_headers(first_resp.headers(), false);
            let err_body = first_resp.bytes().await.unwrap_or_default();

            if is_proxy_unavailable_error(502, &err_body) {
                if let Some((ref phost, pport)) = self.proxy_host_port {
                    let probe_host = if phost.eq_ignore_ascii_case("localhost") {
                        "127.0.0.1"
                    } else {
                        phost.as_str()
                    };
                    let addr = format!("{}:{}", probe_host, pport);
                    if !tcp_probe_addr(&addr) {
                        return json_error_response(
                            StatusCode::BAD_GATEWAY,
                            json!({
                                "error": {
                                    "type": "local_proxy_unreachable",
                                    "message": format!(
                                        "本机代理 {}:{} 未连通，请检查本地代理软件（如 Clash Verge）是否已开启。",
                                        phost, pport
                                    )
                                }
                            }),
                        );
                    }
                }
                if !self.admin_token.is_empty() {
                    let _ = reset_cooled_proxies(&self.upstream, &self.admin_token).await;
                }
            } else if !is_safe_idempotent_method(&method) {
                // Non-idempotent requests (e.g. POST /v1/chat/completions, POST /v1/images/generations)
                // have already transmitted their body and lack guaranteed upstream deduplication;
                // never auto-retry on 502 to prevent duplicate generation or double billing.
                return json_error_response(
                    StatusCode::BAD_GATEWAY,
                    json!({
                        "error": {
                            "type": "generation_status_unknown",
                            "code": "generation_status_unknown",
                            "message": "提交状态未知：请求已发往上游但返回 502，本次结果未确认，请检查后重试，切勿自动重放以免重复生成。"
                        }
                    }),
                );
            } else if is_transient_502_error(502, &err_body) {
                if !self.transient_retry_delay.is_zero() {
                    tokio::time::sleep(self.transient_retry_delay).await;
                }
            } else {
                return build_buffered_response(StatusCode::BAD_GATEWAY, err_headers, err_body);
            }

            match self
                .send_upstream_once(&method, &target_url, &req_headers, &forward_body)
                .await
            {
                Ok(r) => r,
                Err(err) => {
                    return json_error_response(
                        StatusCode::BAD_GATEWAY,
                        json!({
                            "error": {
                                "type": "gateway_unreachable",
                                "code": "gateway_unreachable",
                                "message": format!("relay cannot reach the local interface: {}", err)
                            }
                        }),
                    );
                }
            }
        } else {
            first_resp
        };

        let status = StatusCode::from_u16(final_resp.status().as_u16())
            .unwrap_or(StatusCode::BAD_GATEWAY);

        if status == StatusCode::BAD_REQUEST {
            let err_body = final_resp.bytes().await.unwrap_or_default();
            let msg = sanitize_upstream_400_message(&err_body);
            return json_error_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "error": {
                        "type": "invalid_request_error",
                        "code": "upstream_400",
                        "message": msg
                    }
                }),
            );
        }

        if method == Method::GET && route_path == "/v1/models" {
            let out_headers = copy_upstream_headers(final_resp.headers(), false);
            let raw_body = final_resp.bytes().await.unwrap_or_default();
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
            let resp_bytes = final_resp.bytes().await.unwrap_or_default();
            if is_chat_completion && status.is_success() {
                if let Ok(val) = serde_json::from_slice::<Value>(&resp_bytes) {
                    self.record_owned_conversation_if_present(&val);
                    if is_json_chat_empty_response(&val) {
                        self.load.record_empty_frame();
                        return json_error_response(
                            StatusCode::BAD_GATEWAY,
                            json!({
                                "error": {
                                    "type": "empty_response_frame",
                                    "code": "generation_status_unknown",
                                    "message": "检测到上游返回空响应，本次结果未确认，请检查后重试。"
                                }
                            }),
                        );
                    }
                }
                record_json_chat_usage(
                    &self.usage,
                    requested_model.as_deref(),
                    prompt_bytes,
                    &resp_bytes,
                );
            }
            return build_buffered_response(status, out_headers, resp_bytes);
        }

        let out_headers = copy_upstream_headers(final_resp.headers(), true);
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
            injected_empty_notice: false,
            line_buf: String::new(),
            load: Arc::clone(&self.load),
            _slot_guard: _load_guard,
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
        if self.tail_buf.len() > 32 * 1024 {
            let drop_len = self.tail_buf.len() - 16 * 1024;
            let mut safe_idx = drop_len;
            while !self.tail_buf.is_char_boundary(safe_idx) && safe_idx < self.tail_buf.len() {
                safe_idx += 1;
            }
            self.tail_buf.drain(..safe_idx);
        }
    }

    fn inspect_line(&mut self, line: &str) {
        let json_part = line
            .strip_prefix("data:")
            .map(str::trim)
            .unwrap_or(line);
        if json_part.is_empty() || json_part == "[DONE]" || !json_part.contains("usage") {
            return;
        }
        if let Ok(val) = serde_json::from_str::<Value>(json_part) {
            if let Some(usage) = val.get("usage").and_then(|u| u.as_object()) {
                let pt = usage
                    .get("prompt_tokens")
                    .or_else(|| usage.get("input_tokens"))
                    .and_then(|v| v.as_u64());
                let ct = usage
                    .get("completion_tokens")
                    .or_else(|| usage.get("output_tokens"))
                    .and_then(|v| v.as_u64());
                if pt.is_some() || ct.is_some() {
                    self.prompt_tokens = pt;
                    self.completion_tokens = ct;
                }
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
    injected_empty_notice: bool,
    line_buf: String,
    load: Arc<GatewayLoadCounters>,
    _slot_guard: Option<InflightSlotGuard>,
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
                    if let Ok(val) = serde_json::from_str::<Value>(data_part) {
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
            // Suppress usage recording for failed empty-frame streams.
            if let Some(ref mut t) = self.tracker {
                t.suppress();
            }
            self.tracker = None;
            return Some(Bytes::from(rewritten));
        }
        if self.line_buf.len() > 32 * 1024 {
            let drop_len = self.line_buf.len() - 16 * 1024;
            let mut safe_idx = drop_len;
            while !self.line_buf.is_char_boundary(safe_idx) && safe_idx < self.line_buf.len() {
                safe_idx += 1;
            }
            self.line_buf.drain(..safe_idx);
        }
        None
    }
}

impl Stream for UpstreamPassthroughStream {
    type Item = Result<Bytes, std::io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match self.inner.as_mut().poll_next(cx) {
            Poll::Ready(Some(Ok(chunk))) => {
                if let Some(ref mut tracker) = self.tracker {
                    tracker.observe_chunk(&chunk);
                }
                if let Some(rewritten) = self.inspect_sse_chunk(&chunk) {
                    return Poll::Ready(Some(Ok(rewritten)));
                }
                Poll::Ready(Some(Ok(chunk)))
            }
            Poll::Ready(Some(Err(e))) => {
                if let Some(ref mut tracker) = self.tracker {
                    tracker.flush();
                }
                Poll::Ready(Some(Err(std::io::Error::other(e.to_string()))))
            }
            Poll::Ready(None) => {
                if self.inspect_sse_empty && !self.saw_output && !self.injected_empty_notice {
                    self.injected_empty_notice = true;
                    self.load.record_empty_frame();
                    if let Some(ref mut t) = self.tracker {
                        t.suppress();
                    }
                    self.tracker = None;
                    return Poll::Ready(Some(Ok(Bytes::from_static(
                        "data: {\"error\":{\"type\":\"empty_response_frame\",\"code\":\"generation_status_unknown\",\"message\":\"检测到上游返回空响应帧（无有效正文），本次结果未确认，请检查后重试。\"}}\n\ndata: [DONE]\n\n".as_bytes(),
                    ))));
                }
                if let Some(ref mut tracker) = self.tracker {
                    tracker.flush();
                }
                Poll::Ready(None)
            }
            Poll::Pending => Poll::Pending,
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
    if let Some(u) = parsed
        .as_ref()
        .and_then(|v| v.get("usage"))
        .and_then(|u| u.as_object())
    {
        let pt = u
            .get("prompt_tokens")
            .or_else(|| u.get("input_tokens"))
            .and_then(|v| v.as_u64());
        let ct = u
            .get("completion_tokens")
            .or_else(|| u.get("output_tokens"))
            .and_then(|v| v.as_u64());
        if let (Some(p), Some(c)) = (pt, ct) {
            usage.record(model, p, c);
            return;
        }
    }
    usage.record_estimated(model, prompt_bytes, resp_bytes.len());
}

fn should_strip_request_header(lower: &str, connection_tokens: &[String]) -> bool {
    matches!(
        lower,
        "connection"
            | "keep-alive"
            | "host"
            | "content-length"
            | "authorization"
            | "x-api-key"
            | "x-goog-api-key"
            | "accept-encoding"
            | "transfer-encoding"
            | "te"
            | "trailer"
            | "trailers"
            | "upgrade"
            | "x-lingo-token"
            | "cookie"
    ) || lower.starts_with("proxy-")
        || connection_tokens.iter().any(|t| t == lower)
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

fn json_error_response(status: StatusCode, payload: Value) -> Response {
    let mut resp = (status, Json(payload)).into_response();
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
        return json_error_response(
            StatusCode::UNAUTHORIZED,
            json!({
                "error": {
                    "type": "unauthorized",
                    "message": "forwarded headers are not permitted on local relay"
                }
            }),
        );
    }

    let provided = extract_bearer_token(req.headers()).unwrap_or("");
    if !rt.local_key_matches(provided) {
        return json_error_response(
            StatusCode::UNAUTHORIZED,
            json!({
                "error": {
                    "type": "unauthorized",
                    "message": "invalid or missing local relay key"
                }
            }),
        );
    }

    let content_length = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());
    if content_length.is_some_and(|n| n > MAX_RELAY_BODY_BYTES as u64) {
        return json_error_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            json!({
                "error": {
                    "type": "invalid_request_error",
                    "message": "请求体超过 7.6 MB 安全上限"
                }
            }),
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
            return json_error_response(
                StatusCode::PAYLOAD_TOO_LARGE,
                json!({
                    "error": {
                        "type": "invalid_request_error",
                        "message": "请求体超过 7.6 MB 安全上限"
                    }
                }),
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
        let handle = start_local_relay(rt, 0).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let resp = client
            .post(format!("http://{}/v1/chat/completions", handle.bound_addr))
            .header(reqwest::header::AUTHORIZATION, "Bearer local-ext-key")
            .json(&json!({"model": "gemini-4-neon", "messages": [{"role": "user", "content": "hi"}]}))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        assert_eq!(chat_hits.load(AtomicOrdering::SeqCst), 2);
        assert_eq!(
            admin_hits.load(AtomicOrdering::SeqCst),
            0,
            "external relay reuse must never fire /admin/api/* without admin_token"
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
}
