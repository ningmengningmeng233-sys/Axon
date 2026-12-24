use crate::mcp::auth::{is_loopback_host, AuthContext, AuthResult, CorsDecision, OAuthError};
use crate::mcp::tools::LingoMcpService;
use crate::webquota::relay::{WebQuotaRemoteGate, MAX_RELAY_BODY_BYTES};
use crate::AppError;
use axum::{
    body::Body,
    extract::{Path as AxumPath, Request, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{any, get},
    Json, Router,
};
use bytes::Bytes;
use futures_util::StreamExt;
use rmcp::transport::streamable_http_server::{
    session::never::NeverSessionManager, StreamableHttpServerConfig, StreamableHttpService,
};
use serde::Deserialize;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

const MAX_MCP_POST_BODY_BYTES: usize = 512 * 1024;
const MAX_PINKY_UPLOAD_BYTES: usize = 100 * 1024 * 1024;
const PINKY_SSE_IDLE_TIMEOUT: Duration = Duration::from_secs(120);

pub struct PinkyProxyRuntime {
    enabled: AtomicBool,
    agent_token: RwLock<Option<String>>,
    upstream_port: AtomicU16,
    allowed_tunnel_host: RwLock<Option<String>>,
}

impl Default for PinkyProxyRuntime {
    fn default() -> Self {
        Self::new(false, None, crate::hub::PINKY_DEFAULT_HTTP_PORT)
    }
}

impl PinkyProxyRuntime {
    pub fn new(enabled: bool, agent_token: Option<String>, upstream_port: u16) -> Self {
        let clean_tok = agent_token
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        Self {
            enabled: AtomicBool::new(enabled),
            agent_token: RwLock::new(clean_tok),
            upstream_port: AtomicU16::new(upstream_port),
            allowed_tunnel_host: RwLock::new(None),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::SeqCst);
    }

    pub fn agent_token(&self) -> Option<String> {
        self.agent_token
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn set_agent_token(&self, token: Option<String>) {
        let clean = token
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        *self.agent_token.write().unwrap_or_else(|p| p.into_inner()) = clean;
    }

    pub fn upstream_port(&self) -> u16 {
        self.upstream_port.load(Ordering::SeqCst)
    }

    pub fn set_allowed_tunnel_host(&self, host_or_url: Option<&str>) {
        let parsed = host_or_url.and_then(normalize_tunnel_host_authority);
        *self
            .allowed_tunnel_host
            .write()
            .unwrap_or_else(|p| p.into_inner()) = parsed;
    }

    pub fn allowed_tunnel_host(&self) -> Option<String> {
        self.allowed_tunnel_host
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

fn normalize_tunnel_host_authority(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("https://{}", trimmed)
    };
    let parsed = reqwest::Url::parse(&with_scheme).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    if is_loopback_host(&host) {
        return None;
    }
    Some(match parsed.port() {
        Some(p) => format!("{}:{}", host, p),
        None => host,
    })
}

pub struct McpServerHandle {
    pub bound_addr: SocketAddr,
    shutdown_tx: Option<oneshot::Sender<()>>,
    ct: CancellationToken,
    task: JoinHandle<()>,
}

impl McpServerHandle {
    pub async fn shutdown(mut self) {
        self.ct.cancel();
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        let _ = tokio::time::timeout(Duration::from_secs(5), self.task).await;
    }
}

#[derive(Clone)]
struct ServerState {
    auth: Arc<AuthContext>,
    service: Arc<LingoMcpService>,
    sse_keepalive: Option<Duration>,
    ct: CancellationToken,
    pinky_proxy: Arc<PinkyProxyRuntime>,
    webquota_remote: Arc<WebQuotaRemoteGate>,
    http_client: reqwest::Client,
}

#[derive(Debug, Deserialize)]
struct OAuthRegisterBody {
    #[serde(default)]
    client_name: Option<String>,
    #[serde(default)]
    redirect_uris: Vec<String>,
    #[serde(default)]
    grant_types: Option<Vec<String>>,
    #[serde(default)]
    response_types: Option<Vec<String>>,
    #[serde(default)]
    token_endpoint_auth_method: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OAuthAuthorizeBody {
    pin: String,
    #[serde(default)]
    tx_id: Option<String>,
    #[serde(default)]
    client_id: Option<String>,
    #[serde(default)]
    redirect_uri: Option<String>,
    #[serde(default)]
    code_challenge: Option<String>,
    #[serde(default)]
    code_challenge_method: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    read_only: Option<bool>,
    #[serde(default)]
    resource: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OAuthTokenBody {
    grant_type: String,
    code: String,
    code_verifier: String,
    client_id: String,
    redirect_uri: String,
    #[serde(default)]
    resource: Option<String>,
}

pub async fn start_mcp_http_server(
    preferred_port: u16,
    service: Arc<LingoMcpService>,
    auth: Arc<AuthContext>,
    sse_keepalive_secs: u64,
) -> Result<McpServerHandle, AppError> {
    start_mcp_http_server_with_pinky(
        preferred_port,
        service,
        auth,
        sse_keepalive_secs,
        Arc::new(PinkyProxyRuntime::default()),
    )
    .await
}

pub async fn start_mcp_http_server_with_pinky(
    preferred_port: u16,
    service: Arc<LingoMcpService>,
    auth: Arc<AuthContext>,
    sse_keepalive_secs: u64,
    pinky_proxy: Arc<PinkyProxyRuntime>,
) -> Result<McpServerHandle, AppError> {
    start_mcp_http_server_with_runtimes(
        preferred_port,
        service,
        auth,
        sse_keepalive_secs,
        pinky_proxy,
        Arc::new(WebQuotaRemoteGate::default()),
    )
    .await
}

pub async fn start_mcp_http_server_with_runtimes(
    preferred_port: u16,
    service: Arc<LingoMcpService>,
    auth: Arc<AuthContext>,
    sse_keepalive_secs: u64,
    pinky_proxy: Arc<PinkyProxyRuntime>,
    webquota_remote: Arc<WebQuotaRemoteGate>,
) -> Result<McpServerHandle, AppError> {
    let listener = bind_with_fallback(preferred_port).await?;
    let bound_addr = listener
        .local_addr()
        .map_err(|e| AppError::Mcp(format!("local_addr failed: {}", e)))?;

    let ct = CancellationToken::new();
    let keep_alive = if sse_keepalive_secs == 0 {
        None
    } else {
        Some(Duration::from_secs(sse_keepalive_secs))
    };

    let http_client = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| AppError::Mcp(format!("build proxy http client failed: {}", e)))?;

    let state = ServerState {
        auth,
        service,
        sse_keepalive: keep_alive,
        ct: ct.clone(),
        pinky_proxy,
        webquota_remote,
        http_client,
    };

    let app = Router::new()
        .route("/health", get(health_handler))
        .route("/mcp", any(mcp_root_handler))
        .route("/mcp/", any(mcp_root_handler))
        .route("/mcp/{token}", any(mcp_token_handler))
        .route("/mcp/{token}/", any(mcp_token_handler))
        .route("/pinky-mcp", any(pinky_mcp_root_handler))
        .route("/pinky-mcp/", any(pinky_mcp_root_handler))
        .route("/pinky-mcp/{token}", any(pinky_mcp_token_handler))
        .route("/pinky-mcp/{token}/", any(pinky_mcp_token_handler))
        .route("/pinky-mcp/{token}/{*rest}", any(pinky_mcp_token_subpath_handler))
        .route("/webquota/{key}", any(webquota_remote_root_handler))
        .route("/webquota/{key}/{*rest}", any(webquota_remote_subpath_handler))
        .route("/upload", any(pinky_bad_ot_handler))
        .route("/upload/", any(pinky_bad_ot_handler))
        .route("/upload/{*rest}", any(pinky_upload_handler))
        .route("/download", any(pinky_bad_ot_handler))
        .route("/download/", any(pinky_bad_ot_handler))
        .route("/download/{*rest}", any(pinky_download_handler))
        .route(
            "/.well-known/oauth-protected-resource",
            any(oauth_metadata_handler),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            any(oauth_auth_server_metadata_handler),
        )
        .route("/register", any(oauth_register_handler))
        .route("/authorize", any(oauth_authorize_handler))
        .route("/token", any(oauth_token_handler))
        .with_state(state);

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let ct_bg = ct.clone();
    let task = tokio::spawn(async move {
        let server = axum::serve(listener, app).with_graceful_shutdown(async move {
            tokio::select! {
                _ = shutdown_rx => {}
                _ = ct_bg.cancelled() => {}
            }
        });
        let _ = server.await;
    });

    Ok(McpServerHandle {
        bound_addr,
        shutdown_tx: Some(shutdown_tx),
        ct,
        task,
    })
}

fn bind_exclusive_tokio_loopback(port: u16) -> std::io::Result<TcpListener> {
    let std_listener = lingo_core::net_hygiene::bind_exclusive_v4([127, 0, 0, 1], port)?;
    std_listener.set_nonblocking(true)?;
    TcpListener::from_std(std_listener)
}

async fn bind_with_fallback(preferred_port: u16) -> Result<TcpListener, AppError> {
    if preferred_port == 0 {
        return bind_exclusive_tokio_loopback(0)
            .map_err(|e| AppError::Mcp(format!("bind ephemeral port failed: {}", e)));
    }
    for offset in 0..=32u16 {
        let port = preferred_port.saturating_add(offset);
        if port == 0 {
            continue;
        }
        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
        match bind_exclusive_tokio_loopback(port) {
            Ok(listener) => return Ok(listener),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => continue,
            Err(e) => return Err(AppError::Mcp(format!("bind {} failed: {}", addr, e))),
        }
    }
    bind_exclusive_tokio_loopback(0)
        .map_err(|e| AppError::Mcp(format!("bind fallback :0 failed: {}", e)))
}

async fn health_handler() -> impl IntoResponse {
    (StatusCode::OK, "ok")
}

async fn mcp_root_handler(State(state): State<ServerState>, req: Request) -> Response {
    handle_mcp_dispatch(state, None, req).await
}

async fn mcp_token_handler(
    State(state): State<ServerState>,
    AxumPath(token): AxumPath<String>,
    req: Request,
) -> Response {
    handle_mcp_dispatch(state, Some(token), req).await
}

struct GuardedRequest {
    method: Method,
    redacted_path: String,
    host: Option<String>,
    origin: Option<String>,
    req_cors_hdrs: Option<String>,
    cors: CorsDecision,
    auth_res: AuthResult,
}

fn attach_allowed_cors(resp: &mut Response, g: &GuardedRequest) {
    if matches!(g.cors, CorsDecision::AllowTunnelCors)
        || (matches!(g.cors, CorsDecision::AllowLocal) && g.origin.is_some())
    {
        apply_cors_headers(
            resp.headers_mut(),
            g.origin.as_deref(),
            g.req_cors_hdrs.as_deref(),
        );
    }
}

fn guard_tunnel_request(
    state: &ServerState,
    req: &Request,
    path_token: Option<&str>,
    redacted_path: &str,
    resource_path: &str,
    require_auth: bool,
) -> Result<GuardedRequest, Response> {
    let method = req.method().clone();
    if req.headers().get_all(header::HOST).iter().count() > 1 {
        let reason = "multiple Host headers rejected";
        state.service.inner().log_vault.emit_log(
            "WARN",
            "mcp_http",
            &format!("403 {} {} blocked: {}", method, redacted_path, reason),
        );
        return Err((StatusCode::FORBIDDEN, reason).into_response());
    }
    let (host, origin, req_cors_hdrs, has_tunnel_fwd, auth_hdr, client_ip) = {
        let headers = req.headers();
        (
            header_str(headers, header::HOST).map(ToString::to_string),
            header_str(headers, header::ORIGIN).map(ToString::to_string),
            header_str(headers, header::ACCESS_CONTROL_REQUEST_HEADERS).map(ToString::to_string),
            has_tunnel_forward_headers(headers),
            header_str(headers, header::AUTHORIZATION)
                .or_else(|| headers.get("x-lingo-token").and_then(|v| v.to_str().ok()))
                .map(ToString::to_string),
            extract_client_ip(headers, &state.auth),
        )
    };
    if require_auth && method != Method::OPTIONS && state.auth.is_auth_rate_limited(&client_ip) {
        return Err((
            StatusCode::TOO_MANY_REQUESTS,
            "too many unauthorized requests; please retry shortly",
        )
            .into_response());
    }

    let auth_res = if require_auth {
        state.auth.verify_bearer_or_path_for_resource(
            path_token,
            auth_hdr.as_deref(),
            Some(resource_path),
        )
    } else {
        AuthResult {
            authorized: true,
            read_only_scope: false,
            client_id: None,
            client_tag: None,
        }
    };

    let cors = state.auth.check_host_and_cors(
        host.as_deref(),
        origin.as_deref(),
        has_tunnel_fwd,
        auth_res.authorized,
    );

    if method == Method::OPTIONS {
        return Err(match cors {
            CorsDecision::RejectDnsRebinding(reason) => {
                state.service.inner().log_vault.emit_log(
                    "WARN",
                    "mcp_http",
                    &format!("403 OPTIONS {} blocked: {}", redacted_path, reason),
                );
                (StatusCode::FORBIDDEN, reason.to_string()).into_response()
            }
            CorsDecision::AllowTunnelCors | CorsDecision::Unauthorized | CorsDecision::AllowLocal => {
                let mut resp = StatusCode::NO_CONTENT.into_response();
                if origin.is_some() {
                    apply_cors_headers(
                        resp.headers_mut(),
                        origin.as_deref(),
                        req_cors_hdrs.as_deref(),
                    );
                }
                resp
            }
        });
    }

    if let CorsDecision::RejectDnsRebinding(reason) = cors {
        state.service.inner().log_vault.emit_log(
            "WARN",
            "mcp_http",
            &format!("403 {} {} blocked: {}", method, redacted_path, reason),
        );
        return Err((StatusCode::FORBIDDEN, reason.to_string()).into_response());
    }

    if require_auth && !auth_res.authorized {
        if state.auth.is_token_forbidden_for_resource(
            path_token,
            auth_hdr.as_deref(),
            resource_path,
        ) {
            state.service.inner().log_vault.emit_log(
                "WARN",
                "mcp_http",
                &format!(
                    "403 {} {} blocked: token not permitted for resource {}",
                    method, redacted_path, resource_path
                ),
            );
            let mut resp = (
                StatusCode::FORBIDDEN,
                "token is not permitted for this endpoint",
            )
                .into_response();
            if origin.is_some() {
                apply_cors_headers(
                    resp.headers_mut(),
                    origin.as_deref(),
                    req_cors_hdrs.as_deref(),
                );
            }
            return Err(resp);
        }

        let throttled = state.auth.record_auth_failure(&client_ip);
        state.auth.notify_unauthorized(redacted_path);
        state.service.inner().log_vault.emit_log(
            "WARN",
            "mcp_http",
            &format!(
                "401 {} {} 未授权（请检查 AI 客户端是否仍填着旧版连接地址/连接密码，需重新点「复制」粘贴最新地址）",
                method, redacted_path
            ),
        );
        let status = if throttled {
            StatusCode::TOO_MANY_REQUESTS
        } else {
            StatusCode::UNAUTHORIZED
        };
        let mut resp = (status, "unauthorized").into_response();
        if origin.is_some() {
            apply_cors_headers(resp.headers_mut(), origin.as_deref(), req_cors_hdrs.as_deref());
        }
        return Err(resp);
    }

    Ok(GuardedRequest {
        method,
        redacted_path: redacted_path.to_string(),
        host,
        origin,
        req_cors_hdrs,
        cors,
        auth_res,
    })
}

async fn handle_mcp_dispatch(
    state: ServerState,
    path_token: Option<String>,
    mut req: Request,
) -> Response {
    let redacted_path = if path_token.is_some() {
        "/mcp/[REDACTED]"
    } else {
        "/mcp"
    };
    let guarded = match guard_tunnel_request(
        &state,
        &req,
        path_token.as_deref(),
        redacted_path,
        "/mcp",
        true,
    ) {
        Ok(g) => g,
        Err(resp) => return resp,
    };

    let content_length = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());

    if guarded.method == Method::POST && content_length.is_some_and(|n| n > MAX_MCP_POST_BODY_BYTES as u64) {
        let mut resp = (StatusCode::PAYLOAD_TOO_LARGE, "request payload exceeds 512KB limit").into_response();
        resp.headers_mut()
            .insert(header::CONNECTION, HeaderValue::from_static("close"));
        attach_allowed_cors(&mut resp, &guarded);
        return resp;
    }

    // Passive bridge peer fingerprinting: observe headers + bounded JSON-RPC body peek.
    {
        let ua = header_str(req.headers(), header::USER_AGENT).map(ToString::to_string);
        let obs_origin = header_str(req.headers(), header::ORIGIN).map(ToString::to_string);
        let remote_ip = req
            .headers()
            .get("cf-connecting-ip")
            .and_then(|v| v.to_str().ok())
            .map(ToString::to_string)
            .or_else(|| {
                req.headers()
                    .get("x-forwarded-for")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.split(',').next())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
            .or_else(|| {
                req.headers()
                    .get("x-real-ip")
                    .and_then(|v| v.to_str().ok())
                    .map(ToString::to_string)
            });
        let mcp_proto_hdr = req
            .headers()
            .get("mcp-protocol-version")
            .and_then(|v| v.to_str().ok())
            .map(ToString::to_string);
        let wants_sse_for_fp = accept_header_contains(req.headers(), "text/event-stream");

        let engine = state.service.bridge_fp();
        let changed = if guarded.method == Method::POST {
            let (parts, body) = req.into_parts();
            match axum::body::to_bytes(body, MAX_MCP_POST_BODY_BYTES).await {
                Ok(bytes) => {
                    let changed = engine.observe_mcp_http(
                        ua.as_deref(),
                        obs_origin.as_deref(),
                        remote_ip.as_deref(),
                        mcp_proto_hdr.as_deref(),
                        wants_sse_for_fp,
                        Some(&bytes),
                    );
                    req = Request::from_parts(parts, Body::from(bytes));
                    changed
                }
                Err(_) => {
                    let mut resp = (
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "request payload exceeds 512KB limit",
                    )
                        .into_response();
                    resp.headers_mut()
                        .insert(header::CONNECTION, HeaderValue::from_static("close"));
                    attach_allowed_cors(&mut resp, &guarded);
                    return resp;
                }
            }
        } else {
            engine.observe_mcp_http(
                ua.as_deref(),
                obs_origin.as_deref(),
                remote_ip.as_deref(),
                mcp_proto_hdr.as_deref(),
                wants_sse_for_fp,
                None,
            )
        };
        if changed {
            state.service.notify_bridge_fp();
        }
    }

    // Compatibility with web & JSON-only MCP clients (e.g. Muse / browsers):
    // rmcp requires POST Accept to include both application/json and text/event-stream;
    // normalize Accept when either is missing and reply with plain JSON unless client asked for SSE.
    let wants_sse = accept_header_contains(req.headers(), "text/event-stream");
    if guarded.method == Method::POST {
        let has_json = accept_header_contains(req.headers(), "application/json");
        if !has_json || !wants_sse {
            req.headers_mut().insert(
                header::ACCEPT,
                HeaderValue::from_static("application/json, text/event-stream"),
            );
        }
    }

    let per_req_service = state.service.with_request_context(
        guarded.auth_res.read_only_scope,
        guarded.auth_res.client_tag.clone(),
    );
    let mut config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_sse_keep_alive(state.sse_keepalive)
        .with_cancellation_token(state.ct.clone())
        .disable_allowed_hosts();
    if guarded.method == Method::POST && !wants_sse {
        config = config.with_json_response(true);
    }
    let handler = StreamableHttpService::new(
        move || Ok(per_req_service.clone()),
        Arc::new(NeverSessionManager::default()),
        config,
    );
    let rmcp_resp = handler.handle(req).await;

    let (mut parts, boxed_body) = rmcp_resp.into_parts();
    if parts.status.is_client_error() || parts.status.is_server_error() {
        state.service.inner().log_vault.emit_log(
            "WARN",
            "mcp_http",
            &format!(
                "HTTP {} {} {}",
                parts.status.as_u16(),
                guarded.method,
                guarded.redacted_path
            ),
        );
    }
    let is_sse = parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.contains("text/event-stream"));

    if matches!(guarded.cors, CorsDecision::AllowTunnelCors)
        || (matches!(guarded.cors, CorsDecision::AllowLocal) && guarded.origin.is_some())
    {
        apply_cors_headers(
            &mut parts.headers,
            guarded.origin.as_deref(),
            guarded.req_cors_hdrs.as_deref(),
        );
    }

    let body = if is_sse {
        let data_stream = Body::new(boxed_body).into_data_stream().map(|chunk_res| {
            chunk_res.map(normalize_sse_keepalive_chunk)
        });
        Body::from_stream(data_stream)
    } else {
        Body::new(boxed_body)
    };

    Response::from_parts(parts, body)
}

async fn pinky_mcp_root_handler(State(state): State<ServerState>, req: Request) -> Response {
    handle_pinky_mcp(state, None, None, req).await
}

async fn pinky_mcp_token_handler(
    State(state): State<ServerState>,
    AxumPath(token): AxumPath<String>,
    req: Request,
) -> Response {
    handle_pinky_mcp(state, Some(token), None, req).await
}

async fn pinky_mcp_token_subpath_handler(
    State(state): State<ServerState>,
    AxumPath((token, rest)): AxumPath<(String, String)>,
    req: Request,
) -> Response {
    handle_pinky_mcp(state, Some(token), Some(rest), req).await
}

async fn pinky_bad_ot_handler() -> Response {
    (StatusCode::BAD_REQUEST, "invalid one-time token").into_response()
}

async fn pinky_upload_handler(
    State(state): State<ServerState>,
    AxumPath(rest): AxumPath<String>,
    req: Request,
) -> Response {
    handle_pinky_transfer(state, rest, true, req).await
}

async fn pinky_download_handler(
    State(state): State<ServerState>,
    AxumPath(rest): AxumPath<String>,
    req: Request,
) -> Response {
    handle_pinky_transfer(state, rest, false, req).await
}

fn has_pinky_subpath_traversal(raw_path: &str, decoded_subpath: Option<&str>) -> bool {
    let raw_lower = raw_path.to_ascii_lowercase();
    if raw_lower.contains("..")
        || raw_lower.contains("%2e%2e")
        || raw_lower.contains("%2e.")
        || raw_lower.contains(".%2e")
        || raw_lower.contains('\\')
        || raw_lower.contains("%5c")
        || raw_lower.contains("%00")
    {
        return true;
    }
    if let Some(sub) = decoded_subpath {
        if sub.contains("..") || sub.contains('\\') || sub.contains('\0') {
            return true;
        }
    }
    false
}

async fn handle_pinky_mcp(
    state: ServerState,
    path_token: Option<String>,
    subpath: Option<String>,
    req: Request,
) -> Response {
    if has_pinky_subpath_traversal(req.uri().path(), subpath.as_deref()) {
        return (StatusCode::BAD_REQUEST, "invalid Pinky subpath").into_response();
    }
    let redacted_path = if path_token.is_some() {
        "/pinky-mcp/[REDACTED]"
    } else {
        "/pinky-mcp"
    };
    let guarded = match guard_tunnel_request(
        &state,
        &req,
        path_token.as_deref(),
        redacted_path,
        "/pinky-mcp",
        true,
    ) {
        Ok(g) => g,
        Err(resp) => return resp,
    };

    // Security redline: only the primary owner token (`client_tag == Some("default")`) may access Pinky.
    // All `oauth:*` (even legacy tokens without `resource`) and `gemini` tokens are strictly 403 Forbidden.
    if guarded.auth_res.client_tag.as_deref() != Some("default") {
        let mut resp = (
            StatusCode::FORBIDDEN,
            "only primary owner token may access Pinky bridge",
        )
            .into_response();
        attach_allowed_cors(&mut resp, &guarded);
        return resp;
    }

    if state.service.inner().approval_gate.is_kill_switched() {
        let mut resp = (
            StatusCode::SERVICE_UNAVAILABLE,
            "Pinky bridge blocked: disconnected",
        )
            .into_response();
        attach_allowed_cors(&mut resp, &guarded);
        return resp;
    }

    if !state.pinky_proxy.is_enabled() {
        let mut resp = (StatusCode::FORBIDDEN, "Pinky bridge is disabled").into_response();
        attach_allowed_cors(&mut resp, &guarded);
        return resp;
    }

    let ws_read_only = state
        .service
        .inner()
        .workspace
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .read_only;
    if guarded.auth_res.read_only_scope || ws_read_only {
        let mut resp = (
            StatusCode::FORBIDDEN,
            "Pinky device control is blocked in read-only mode",
        )
            .into_response();
        attach_allowed_cors(&mut resp, &guarded);
        return resp;
    }

    let Some(pinky_token) = state.pinky_proxy.agent_token() else {
        let mut resp = (
            StatusCode::SERVICE_UNAVAILABLE,
            "Pinky agent token is not configured",
        )
            .into_response();
        attach_allowed_cors(&mut resp, &guarded);
        return resp;
    };

    let port = state.pinky_proxy.upstream_port();
    let upstream_url = format!("http://127.0.0.1:{}/mcp", port);
    forward_to_pinky(&state, &guarded, &upstream_url, port, &pinky_token, req, 2 * 1024 * 1024).await
}

async fn handle_pinky_transfer(
    state: ServerState,
    decoded_rest: String,
    is_upload: bool,
    req: Request,
) -> Response {
    let prefix = if is_upload { "/upload/" } else { "/download/" };
    let raw_tail = req
        .uri()
        .path()
        .strip_prefix(prefix)
        .unwrap_or("");
    if raw_tail != decoded_rest
        || !crate::hub::validate_pinky_one_time_token(raw_tail)
        || !crate::hub::validate_pinky_one_time_token(&decoded_rest)
    {
        return (StatusCode::BAD_REQUEST, "invalid one-time token").into_response();
    }

    let redacted_path = if is_upload {
        "/upload/[OT]"
    } else {
        "/download/[OT]"
    };
    let resource_path = if is_upload { "/upload" } else { "/download" };
    let guarded = match guard_tunnel_request(
        &state,
        &req,
        None,
        redacted_path,
        resource_path,
        false,
    ) {
        Ok(g) => g,
        Err(resp) => return resp,
    };

    if state.service.inner().approval_gate.is_kill_switched() {
        let mut resp = (
            StatusCode::SERVICE_UNAVAILABLE,
            "Pinky transfer blocked: disconnected",
        )
            .into_response();
        attach_allowed_cors(&mut resp, &guarded);
        return resp;
    }

    if !state.pinky_proxy.is_enabled() {
        let mut resp = (StatusCode::FORBIDDEN, "Pinky bridge is disabled").into_response();
        attach_allowed_cors(&mut resp, &guarded);
        return resp;
    }

    if is_upload {
        let ws_read_only = state
            .service
            .inner()
            .workspace
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .read_only;
        if ws_read_only {
            let mut resp = (
                StatusCode::FORBIDDEN,
                "Pinky upload is blocked in read-only mode",
            )
                .into_response();
            attach_allowed_cors(&mut resp, &guarded);
            return resp;
        }
    }

    let Some(pinky_token) = state.pinky_proxy.agent_token() else {
        let mut resp = (
            StatusCode::SERVICE_UNAVAILABLE,
            "Pinky agent token is not configured",
        )
            .into_response();
        attach_allowed_cors(&mut resp, &guarded);
        return resp;
    };

    let port = state.pinky_proxy.upstream_port();
    let upstream_url = format!(
        "http://127.0.0.1:{}/{}/{}",
        port,
        if is_upload { "upload" } else { "download" },
        raw_tail
    );
    forward_to_pinky(
        &state,
        &guarded,
        &upstream_url,
        port,
        &pinky_token,
        req,
        MAX_PINKY_UPLOAD_BYTES,
    )
    .await
}

fn is_hop_by_hop_header(name_lower: &str) -> bool {
    matches!(
        name_lower,
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailers"
            | "transfer-encoding"
            | "upgrade"
    )
}

async fn forward_to_pinky(
    state: &ServerState,
    guarded: &GuardedRequest,
    upstream_url: &str,
    upstream_port: u16,
    pinky_token: &str,
    req: Request,
    max_req_body_bytes: usize,
) -> Response {
    let content_length = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());
    if content_length.is_some_and(|n| n > max_req_body_bytes as u64) {
        let mut resp = (
            StatusCode::PAYLOAD_TOO_LARGE,
            "request payload exceeds limit",
        )
            .into_response();
        attach_allowed_cors(&mut resp, guarded);
        return resp;
    }

    let Ok(req_method) = reqwest::Method::from_bytes(guarded.method.as_str().as_bytes()) else {
        return (StatusCode::METHOD_NOT_ALLOWED, "unsupported method").into_response();
    };

    let (parts, body) = req.into_parts();
    let mut connection_tokens: Vec<String> = Vec::new();
    for val in parts.headers.get_all(header::CONNECTION) {
        if let Ok(s) = val.to_str() {
            for item in s.split(',') {
                let tok = item.trim().to_ascii_lowercase();
                if !tok.is_empty() {
                    connection_tokens.push(tok);
                }
            }
        }
    }

    let mut req_builder = state.http_client.request(req_method, upstream_url);
    for (name, value) in parts.headers.iter() {
        let lower = name.as_str().to_ascii_lowercase();
        if is_hop_by_hop_header(&lower)
            || connection_tokens.iter().any(|t| t == &lower)
            || matches!(
                lower.as_str(),
                "authorization"
                    | "x-lingo-token"
                    | "cookie"
                    | "host"
                    | "content-length"
                    | "x-forwarded-host"
                    | "x-forwarded-proto"
                    | "x-forwarded-for"
                    | "forwarded"
                    | "cf-connecting-ip"
                    | "ngrok-forwarded-for"
            )
        {
            continue;
        }
        if let (Ok(rn), Ok(rv)) = (
            reqwest::header::HeaderName::from_bytes(name.as_str().as_bytes()),
            reqwest::header::HeaderValue::from_bytes(value.as_bytes()),
        ) {
            req_builder = req_builder.header(rn, rv);
        }
    }

    req_builder = req_builder
        .header(
            reqwest::header::HOST,
            format!("127.0.0.1:{}", upstream_port),
        )
        .header(
            reqwest::header::AUTHORIZATION,
            format!("Bearer {}", pinky_token),
        );

    let forwarded_host = state.pinky_proxy.allowed_tunnel_host().or_else(|| {
        guarded
            .host
            .as_deref()
            .filter(|h| state.auth.matches_active_tunnel_host(Some(h)))
            .map(ToString::to_string)
    });
    if let Some(ref fhost) = forwarded_host {
        req_builder = req_builder
            .header("x-forwarded-host", fhost.as_str())
            .header("x-forwarded-proto", "https");
    } else {
        req_builder = req_builder.header("x-forwarded-proto", "http");
    }

    if max_req_body_bytes <= 2 * 1024 * 1024 {
        let bytes = match axum::body::to_bytes(body, max_req_body_bytes).await {
            Ok(b) => b,
            Err(_) => {
                let mut resp = (
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "request payload exceeds limit",
                )
                    .into_response();
                attach_allowed_cors(&mut resp, guarded);
                return resp;
            }
        };
        if !bytes.is_empty() {
            req_builder = req_builder.body(bytes);
        }
    } else {
        let byte_count = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&byte_count);
        let limited_stream = body.into_data_stream().map(move |chunk_res| match chunk_res {
            Ok(chunk) => {
                let next = counter.fetch_add(chunk.len(), Ordering::SeqCst) + chunk.len();
                if next > max_req_body_bytes {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "upload payload exceeds 100MB limit",
                    ))
                } else {
                    Ok(chunk)
                }
            }
            Err(e) => Err(std::io::Error::other(e.to_string())),
        });
        req_builder = req_builder.body(reqwest::Body::wrap_stream(limited_stream));
    }

    let upstream_resp = match req_builder.send().await {
        Ok(r) => r,
        Err(e) => {
            let msg = e.to_string();
            let status = if msg.contains("upload payload exceeds") {
                StatusCode::PAYLOAD_TOO_LARGE
            } else {
                StatusCode::BAD_GATEWAY
            };
            let mut resp = (status, format!("Pinky local service error: {}", msg)).into_response();
            attach_allowed_cors(&mut resp, guarded);
            return resp;
        }
    };

    let status = StatusCode::from_u16(upstream_resp.status().as_u16())
        .unwrap_or(StatusCode::BAD_GATEWAY);
    let mut out_headers = HeaderMap::new();
    for (name, value) in upstream_resp.headers().iter() {
        let lower = name.as_str().to_ascii_lowercase();
        if is_hop_by_hop_header(&lower) || lower == "content-length" {
            continue;
        }
        if let (Ok(an), Ok(av)) = (
            HeaderName::from_bytes(name.as_str().as_bytes()),
            HeaderValue::from_bytes(value.as_bytes()),
        ) {
            out_headers.append(an, av);
        }
    }
    if matches!(guarded.cors, CorsDecision::AllowTunnelCors)
        || (matches!(guarded.cors, CorsDecision::AllowLocal) && guarded.origin.is_some())
    {
        apply_cors_headers(
            &mut out_headers,
            guarded.origin.as_deref(),
            guarded.req_cors_hdrs.as_deref(),
        );
    }

    let stream = futures_util::stream::unfold(upstream_resp.bytes_stream(), |mut s| async move {
        match tokio::time::timeout(PINKY_SSE_IDLE_TIMEOUT, s.next()).await {
            Ok(Some(item)) => Some((
                item.map_err(|e| std::io::Error::other(e.to_string())),
                s,
            )),
            Ok(None) | Err(_) => None,
        }
    });
    let mut resp = Response::new(Body::from_stream(stream));
    *resp.status_mut() = status;
    *resp.headers_mut() = out_headers;
    resp
}

fn normalize_sse_keepalive_chunk(chunk: Bytes) -> Bytes {
    // Normalize rmcp/sse-stream bare comment keepalive frames into explicit `: keepalive\n\n`
    if let Ok(s) = std::str::from_utf8(&chunk) {
        if s == ":\n\n" || s == ": \n\n" || s == ": keep-alive\n\n" || s == ":\r\n\r\n" {
            return Bytes::from_static(b": keepalive\n\n");
        }
        if s.contains("\n:\n\n") || s.contains(": keep-alive\n\n") {
            let replaced = s
                .replace("\n:\n\n", "\n: keepalive\n\n")
                .replace(": keep-alive\n\n", ": keepalive\n\n");
            return Bytes::from(replaced);
        }
    }
    chunk
}

fn extract_oauth_headers(
    state: &ServerState,
    headers: &HeaderMap,
    method: &Method,
    allowed_methods: &[Method],
) -> Result<(Option<String>, Option<String>, Option<String>), Response> {
    if headers.get_all(header::HOST).iter().count() > 1 {
        return Err((StatusCode::FORBIDDEN, "multiple Host headers rejected").into_response());
    }
    let host = header_str(headers, header::HOST).map(ToString::to_string);
    let origin = header_str(headers, header::ORIGIN).map(ToString::to_string);
    let req_cors_hdrs =
        header_str(headers, header::ACCESS_CONTROL_REQUEST_HEADERS).map(ToString::to_string);
    let has_tunnel_fwd = has_tunnel_forward_headers(headers);

    if let CorsDecision::RejectDnsRebinding(reason) = state.auth.check_host_and_cors(
        host.as_deref(),
        origin.as_deref(),
        has_tunnel_fwd,
        true,
    ) {
        return Err((StatusCode::FORBIDDEN, reason.to_string()).into_response());
    }
    if *method == Method::OPTIONS {
        let mut resp = StatusCode::NO_CONTENT.into_response();
        if origin.is_some() {
            apply_cors_headers(resp.headers_mut(), origin.as_deref(), req_cors_hdrs.as_deref());
        }
        return Err(resp);
    }
    if !allowed_methods.contains(method) {
        return Err((StatusCode::METHOD_NOT_ALLOWED, "method not allowed").into_response());
    }
    Ok((host, origin, req_cors_hdrs))
}

async fn oauth_metadata_handler(State(state): State<ServerState>, req: Request) -> Response {
    let (_host, origin, req_cors_hdrs) =
        match extract_oauth_headers(&state, req.headers(), req.method(), &[Method::GET]) {
            Ok(meta) => meta,
            Err(resp) => return resp,
        };
    if !state.auth.oauth().is_window_open() {
        return (
            StatusCode::FORBIDDEN,
            "OAuth pairing window is closed; open it from LingoHub desktop panel",
        )
            .into_response();
    }
    let mut resp = Json(serde_json::json!({
        "resource": "/mcp",
        "authorization_servers": ["/"],
        "registration_endpoint": "/register",
        "authorization_endpoint": "/authorize",
        "token_endpoint": "/token",
        "code_challenge_methods_supported": ["S256"],
        "scopes_supported": ["read", "read_write"],
    }))
    .into_response();
    if origin.is_some() {
        apply_cors_headers(resp.headers_mut(), origin.as_deref(), req_cors_hdrs.as_deref());
    }
    resp
}

async fn oauth_auth_server_metadata_handler(
    State(state): State<ServerState>,
    req: Request,
) -> Response {
    let (host, origin, req_cors_hdrs) =
        match extract_oauth_headers(&state, req.headers(), req.method(), &[Method::GET]) {
            Ok(meta) => meta,
            Err(resp) => return resp,
        };
    if !state.auth.oauth().is_window_open() {
        return (
            StatusCode::FORBIDDEN,
            "OAuth pairing window is closed; open it from LingoHub desktop panel",
        )
            .into_response();
    }
    let base = host
        .as_deref()
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .map(|h| {
            let scheme = if is_loopback_host(h) { "http" } else { "https" };
            format!("{}://{}", scheme, h)
        })
        .unwrap_or_default();
    let endpoint = |path: &str| {
        if base.is_empty() {
            path.to_string()
        } else {
            format!("{}{}", base, path)
        }
    };
    let mut resp = Json(serde_json::json!({
        "issuer": if base.is_empty() { "/" } else { base.as_str() },
        "registration_endpoint": endpoint("/register"),
        "authorization_endpoint": endpoint("/authorize"),
        "token_endpoint": endpoint("/token"),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none"],
        "scopes_supported": ["read", "read_write"],
    }))
    .into_response();
    if origin.is_some() {
        apply_cors_headers(resp.headers_mut(), origin.as_deref(), req_cors_hdrs.as_deref());
    }
    resp
}

async fn oauth_register_handler(State(state): State<ServerState>, req: Request) -> Response {
    let (_host, origin, req_cors_hdrs) =
        match extract_oauth_headers(&state, req.headers(), req.method(), &[Method::POST]) {
            Ok(meta) => meta,
            Err(resp) => return resp,
        };
    if !state.auth.oauth().is_window_open() {
        return (StatusCode::FORBIDDEN, "OAuth pairing window is closed").into_response();
    }
    let Ok(bytes) = axum::body::to_bytes(req.into_body(), 16 * 1024).await else {
        return (StatusCode::BAD_REQUEST, "invalid request body").into_response();
    };
    let Ok(body) = serde_json::from_slice::<OAuthRegisterBody>(&bytes) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "invalid_client_metadata",
                "error_description": "invalid JSON payload"
            })),
        )
            .into_response();
    };
    let mut resp = match state.auth.oauth().register_client(
        body.client_name.as_deref(),
        body.redirect_uris,
        body.grant_types,
        body.response_types,
        body.token_endpoint_auth_method.as_deref(),
    ) {
        Ok(reg) => (
            StatusCode::CREATED,
            Json(serde_json::json!({
                "client_id": reg.client_id,
                "client_name": reg.client_name,
                "redirect_uris": reg.redirect_uris,
                "token_endpoint_auth_method": "none",
                "grant_types": ["authorization_code"],
                "response_types": ["code"],
            })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "invalid_client_metadata",
                "error_description": err.to_string(),
            })),
        )
            .into_response(),
    };
    if origin.is_some() {
        apply_cors_headers(resp.headers_mut(), origin.as_deref(), req_cors_hdrs.as_deref());
    }
    resp
}

async fn oauth_authorize_handler(
    State(state): State<ServerState>,
    req: Request,
) -> Response {
    let client_ip = extract_client_ip(req.headers(), &state.auth);
    let (_host, origin, req_cors_hdrs) = match extract_oauth_headers(
        &state,
        req.headers(),
        req.method(),
        &[Method::GET, Method::POST],
    ) {
        Ok(meta) => meta,
        Err(resp) => return resp,
    };
    if state.auth.is_auth_rate_limited(&client_ip) {
        return (StatusCode::TOO_MANY_REQUESTS, "too many attempts").into_response();
    }
    if !state.auth.oauth().is_window_open() {
        return (StatusCode::FORBIDDEN, "OAuth pairing window is closed").into_response();
    }

    if *req.method() == Method::GET {
        let query = req.uri().query().unwrap_or("");
        let params = parse_form_urlencoded(query.as_bytes());
        let response_type = params.get("response_type").map(String::as_str).unwrap_or("");
        let client_id = params.get("client_id").map(String::as_str).unwrap_or("");
        let redirect_uri = params.get("redirect_uri").map(String::as_str).unwrap_or("");
        let code_challenge = params.get("code_challenge").map(String::as_str).unwrap_or("");
        let code_challenge_method = params
            .get("code_challenge_method")
            .map(String::as_str)
            .unwrap_or("");
        let oauth_state = params.get("state").cloned().filter(|s| !s.is_empty());
        let resource = params.get("resource").map(String::as_str);

        if response_type != "code" {
            return (StatusCode::BAD_REQUEST, "unsupported response_type").into_response();
        }
        let mut resp = match state.auth.oauth().begin_authorize_tx_with_resource(
            client_id,
            redirect_uri,
            code_challenge,
            code_challenge_method,
            oauth_state,
            resource,
        ) {
            Ok((tx_id, client_name)) => {
                let html = format!(
                    concat!(
                        "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\">",
                        "<title>智枢授权配对</title></head><body style=\"font-family:sans-serif;max-width:420px;margin:40px auto;padding:16px;\">",
                        "<h2>允许「{name}」连接智枢</h2>",
                        "<p>请输入智枢桌面端显示的 6 位配对码，并在电脑弹窗中确认。</p>",
                        "<form method=\"POST\" action=\"/authorize\">",
                        "<input type=\"hidden\" name=\"tx_id\" value=\"{tx}\" />",
                        "<p><label>6 位配对码：<input name=\"pin\" maxlength=\"6\" required autocomplete=\"off\" /></label></p>",
                        "<p><label><input type=\"radio\" name=\"read_only\" value=\"true\" checked /> 仅允许查看文件（只让 AI 看）</label><br/>",
                        "<label><input type=\"radio\" name=\"read_only\" value=\"false\" /> 允许修改文件与执行命令（需按规则审批）</label></p>",
                        "<button type=\"submit\">确认授权</button></form></body></html>"
                    ),
                    name = escape_html(&client_name),
                    tx = escape_html(&tx_id),
                );
                (StatusCode::OK, Html(html)).into_response()
            }
            Err(OAuthError::WindowClosed) => {
                (StatusCode::FORBIDDEN, "OAuth pairing window is closed").into_response()
            }
            Err(err) => (StatusCode::BAD_REQUEST, err.to_string()).into_response(),
        };
        if origin.is_some() {
            apply_cors_headers(resp.headers_mut(), origin.as_deref(), req_cors_hdrs.as_deref());
        }
        return resp;
    }

    let content_type = header_str(req.headers(), header::CONTENT_TYPE)
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_json_req = content_type.contains("application/json");
    let Ok(bytes) = axum::body::to_bytes(req.into_body(), 16 * 1024).await else {
        return (StatusCode::BAD_REQUEST, "invalid request body").into_response();
    };
    let body = if is_json_req {
        let Ok(parsed) = serde_json::from_slice::<OAuthAuthorizeBody>(&bytes) else {
            return (StatusCode::BAD_REQUEST, "invalid JSON payload").into_response();
        };
        parsed
    } else {
        let form = parse_form_urlencoded(&bytes);
        let Some(pin) = form.get("pin").cloned() else {
            return (StatusCode::BAD_REQUEST, "missing pin").into_response();
        };
        OAuthAuthorizeBody {
            pin,
            tx_id: form.get("tx_id").cloned().filter(|s| !s.is_empty()),
            client_id: form.get("client_id").cloned().filter(|s| !s.is_empty()),
            redirect_uri: form.get("redirect_uri").cloned().filter(|s| !s.is_empty()),
            code_challenge: form.get("code_challenge").cloned().filter(|s| !s.is_empty()),
            code_challenge_method: form
                .get("code_challenge_method")
                .cloned()
                .filter(|s| !s.is_empty()),
            state: form.get("state").cloned().filter(|s| !s.is_empty()),
            read_only: form.get("read_only").map(|v| v != "false" && v != "0"),
            resource: form.get("resource").cloned().filter(|s| !s.is_empty()),
        }
    };

    let read_only = body.read_only.unwrap_or(true);
    let svc = Arc::clone(&state.service);
    let ws_id = svc
        .inner()
        .workspace
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .workspace_id
        .clone();

    let confirm_fn = move |client_name_cb: String, ro: bool| {
        let svc_inner = Arc::clone(&svc);
        let ws = ws_id.clone();
        async move {
            let gate = svc_inner.inner().approval_gate.clone();
            let sink = svc_inner
                .inner()
                .approval_sink
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            let req = crate::security::approval::ApprovalRequest {
                id: uuid::Uuid::new_v4().to_string(),
                workspace_id: ws,
                kind: crate::security::approval::ApprovalKind::OAuthPairing,
                title: format!("连接授权确认: {}", client_name_cb),
                detail: format!(
                    "允许远程软件「{}」以「{}」权限连接电脑？",
                    client_name_cb,
                    if ro { "只让 AI 看" } else { "允许 AI 改文件" }
                ),
                diff_preview: None,
                allow_session_grant: false,
                allow_similar_prefix: None,
                editable_command: None,
                ai_reason: None,
                verified_facts: crate::security::approval::VerifiedApprovalFacts {
                    action_label: "远程客户端 OAuth 配对授权".to_string(),
                    files_preview: Vec::new(),
                    total_files: 0,
                    risk_level: crate::security::cmd_guard::RiskLevel::Red,
                    risk_reason: "授权后该远程客户端将持有访问此电脑的独立凭证，仅限本人主动配对时确认。".to_string(),
                    raw_command: None,
                    raw_diff: None,
                },
                fingerprint: None,
            };
            matches!(
                gate.request(req, sink.as_ref()).await,
                crate::security::approval::ApprovalDecision::ApprovedOnce
                    | crate::security::approval::ApprovalDecision::ApprovedSession { .. }
            )
        }
    };

    let res = if let Some(tx_id) = body.tx_id.as_deref() {
        state
            .auth
            .oauth()
            .issue_auth_code_for_tx(tx_id, &body.pin, read_only, confirm_fn)
            .await
    } else {
        let (Some(cid), Some(ruri), Some(cc), Some(ccm)) = (
            body.client_id.as_deref(),
            body.redirect_uri.as_deref(),
            body.code_challenge.as_deref(),
            body.code_challenge_method.as_deref(),
        ) else {
            return (
                StatusCode::BAD_REQUEST,
                "missing tx_id or PKCE authorization parameters",
            )
                .into_response();
        };
        state
            .auth
            .oauth()
            .issue_auth_code_direct_with_resource(
                cid,
                ruri,
                cc,
                ccm,
                &body.pin,
                read_only,
                body.state.clone(),
                body.resource.as_deref(),
                confirm_fn,
            )
            .await
    };

    let mut resp = match res {
        Ok((code, redirect_uri, oauth_state)) => {
            let redirect_target = build_oauth_redirect_url(&redirect_uri, &code, oauth_state.as_deref());
            if is_json_req {
                (
                    StatusCode::OK,
                    Json(serde_json::json!({
                        "code": code,
                        "redirect_uri": redirect_target,
                        "state": oauth_state,
                    })),
                )
                    .into_response()
            } else {
                let mut r = StatusCode::FOUND.into_response();
                if let Ok(loc) = HeaderValue::from_str(&redirect_target) {
                    r.headers_mut().insert(header::LOCATION, loc);
                }
                r
            }
        }
        Err(err) => {
            if matches!(err, OAuthError::InvalidPin) {
                state.auth.record_auth_failure(&client_ip);
            }
            let status = match err {
                OAuthError::InvalidClientOrRedirect
                | OAuthError::InvalidPkce
                | OAuthError::InvalidRequest(_) => StatusCode::BAD_REQUEST,
                _ => StatusCode::FORBIDDEN,
            };
            (status, err.to_string()).into_response()
        }
    };
    if origin.is_some() {
        apply_cors_headers(resp.headers_mut(), origin.as_deref(), req_cors_hdrs.as_deref());
    }
    resp
}

async fn oauth_token_handler(State(state): State<ServerState>, req: Request) -> Response {
    let client_ip = extract_client_ip(req.headers(), &state.auth);
    let (_host, origin, req_cors_hdrs) =
        match extract_oauth_headers(&state, req.headers(), req.method(), &[Method::POST]) {
            Ok(meta) => meta,
            Err(resp) => return resp,
        };
    if state.auth.is_auth_rate_limited(&client_ip) {
        return (StatusCode::TOO_MANY_REQUESTS, "too many attempts").into_response();
    }
    let content_type = header_str(req.headers(), header::CONTENT_TYPE)
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_json_req = content_type.contains("application/json");
    let Ok(bytes) = axum::body::to_bytes(req.into_body(), 16 * 1024).await else {
        return (StatusCode::BAD_REQUEST, "invalid request body").into_response();
    };
    let body = if is_json_req {
        let Ok(parsed) = serde_json::from_slice::<OAuthTokenBody>(&bytes) else {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": "invalid_request" })),
            )
                .into_response();
        };
        parsed
    } else {
        let form = parse_form_urlencoded(&bytes);
        OAuthTokenBody {
            grant_type: form.get("grant_type").cloned().unwrap_or_default(),
            code: form.get("code").cloned().unwrap_or_default(),
            code_verifier: form.get("code_verifier").cloned().unwrap_or_default(),
            client_id: form.get("client_id").cloned().unwrap_or_default(),
            redirect_uri: form.get("redirect_uri").cloned().unwrap_or_default(),
            resource: form.get("resource").cloned().filter(|s| !s.is_empty()),
        }
    };

    let mut resp = if body.grant_type != "authorization_code" {
        state.auth.record_auth_failure(&client_ip);
        (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "unsupported_grant_type",
                "error_description": "only authorization_code is supported"
            })),
        )
            .into_response()
    } else {
        match state.auth.oauth().exchange_auth_code_with_resource(
            &body.code,
            &body.client_id,
            &body.redirect_uri,
            &body.code_verifier,
            body.resource.as_deref(),
        ) {
            Ok(issued) => {
                let mut r = (
                    StatusCode::OK,
                    Json(serde_json::json!({
                        "access_token": issued.access_token,
                        "token_type": "Bearer",
                        "expires_in": issued.expires_in,
                        "scope": if issued.read_only { "read" } else { "read_write" },
                    })),
                )
                    .into_response();
                r.headers_mut()
                    .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                r.headers_mut()
                    .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
                r
            }
            Err(err) => {
                state.auth.record_auth_failure(&client_ip);
                (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({
                        "error": "invalid_grant",
                        "error_description": err.to_string(),
                    })),
                )
                    .into_response()
            }
        }
    };
    if origin.is_some() {
        apply_cors_headers(resp.headers_mut(), origin.as_deref(), req_cors_hdrs.as_deref());
    }
    resp
}

fn parse_form_urlencoded(raw: &[u8]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(text) = std::str::from_utf8(raw) else {
        return map;
    };
    for pair in text.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(percent_decode_plus(k), percent_decode_plus(v));
    }
    map
}

fn percent_decode_plus(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_encode_query_val(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

fn build_oauth_redirect_url(redirect_uri: &str, code: &str, state: Option<&str>) -> String {
    let sep = if redirect_uri.contains('?') { '&' } else { '?' };
    let mut url = format!("{}{}code={}", redirect_uri, sep, percent_encode_query_val(code));
    if let Some(st) = state.filter(|s| !s.is_empty()) {
        url.push_str("&state=");
        url.push_str(&percent_encode_query_val(st));
    }
    url
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn extract_client_ip(headers: &HeaderMap, auth: &AuthContext) -> String {
    let host = header_str(headers, header::HOST);
    if !auth.matches_active_tunnel_host(host) {
        return "local".to_string();
    }
    header_str(headers, HeaderName::from_static("cf-connecting-ip"))
        .map(|s| s.trim().to_string())
        .or_else(|| {
            header_str(headers, HeaderName::from_static("x-forwarded-for"))
                .and_then(|s| s.split(',').next())
                .map(|s| s.trim().to_string())
        })
        .or_else(|| {
            header_str(headers, HeaderName::from_static("x-real-ip"))
                .map(|s| s.trim().to_string())
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "tunnel".to_string())
}

fn header_str(headers: &HeaderMap, name: HeaderName) -> Option<&str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

fn accept_header_contains(headers: &HeaderMap, media_type: &str) -> bool {
    headers.get_all(header::ACCEPT).iter().any(|v| {
        v.to_str().ok().is_some_and(|s| {
            s.split(',').any(|item| {
                item.split(';')
                    .next()
                    .map(str::trim)
                    .is_some_and(|essence| essence.eq_ignore_ascii_case(media_type))
            })
        })
    })
}

fn has_tunnel_forward_headers(headers: &HeaderMap) -> bool {
    headers.contains_key("x-forwarded-host")
        || headers.contains_key("x-forwarded-proto")
        || headers.contains_key("forwarded")
        || headers.contains_key("cf-connecting-ip")
        || headers.contains_key("ngrok-forwarded-for")
        || headers.contains_key("x-forwarded-for")
        || headers.contains_key("tailscale-user-login")
}

fn apply_cors_headers(
    headers: &mut HeaderMap,
    origin: Option<&str>,
    requested_headers: Option<&str>,
) {
    let Some(allow_origin) = origin.and_then(|o| HeaderValue::from_str(o).ok()) else {
        return;
    };
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, allow_origin);
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, DELETE, OPTIONS"),
    );
    let allow_headers = requested_headers
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| HeaderValue::from_str(s).ok())
        .unwrap_or_else(|| {
            HeaderValue::from_static(
                "Authorization, Content-Type, Accept, Mcp-Session-Id, MCP-Protocol-Version, X-Lingo-Token, ngrok-skip-browser-warning, Last-Event-Id, Cache-Control",
            )
        });
    headers.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, allow_headers);
    headers.insert(header::ACCESS_CONTROL_EXPOSE_HEADERS, HeaderValue::from_static("Mcp-Session-Id, MCP-Protocol-Version"));
    headers.insert(header::ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("600"));
}

async fn webquota_remote_root_handler(
    State(state): State<ServerState>,
    AxumPath(key): AxumPath<String>,
    req: Request,
) -> Response {
    handle_webquota_remote(state, key, None, req).await
}

async fn webquota_remote_subpath_handler(
    State(state): State<ServerState>,
    AxumPath((key, rest)): AxumPath<(String, String)>,
    req: Request,
) -> Response {
    handle_webquota_remote(state, key, Some(rest), req).await
}

fn webquota_404() -> Response {
    (StatusCode::NOT_FOUND, "not found").into_response()
}

async fn handle_webquota_remote(
    state: ServerState,
    path_key: String,
    subpath: Option<String>,
    req: Request,
) -> Response {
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
    if req.headers().contains_key("cf-connecting-ip") || state.webquota_remote.is_cloudflare_only()
    {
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
    let enabled = state.webquota_remote.is_enabled();
    let relay_opt = state.webquota_remote.relay();
    let key_ok = state.webquota_remote.matches_key(&path_key);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log_vault::LogVault;
    use crate::security::approval::{ApprovalGate, ApprovalRequest};
    use crate::security::checkpoint::CheckpointStore;
    use crate::webquota::relay::RelayRuntime;
    use crate::webquota::usage::WebQuotaUsageStore;
    use std::sync::Mutex as StdMutex;

    fn test_mcp_service(root: &std::path::Path) -> (Arc<LingoMcpService>, Arc<AuthContext>, LogVault) {
        let gate = ApprovalGate::new_default();
        let sink: Arc<dyn Fn(&ApprovalRequest) + Send + Sync> = Arc::new(|_| {});
        let lv = LogVault::new(&root.join("logs"), 100).unwrap();
        let cp = CheckpointStore::new(&root.join("cp"), 1024 * 1024).unwrap();
        let drv = crate::platform::default_driver();
        let jobs = crate::fs_ops::jobs::JobManager::new(drv);
        let svc = Arc::new(
            LingoMcpService::new(
                root,
                false,
                crate::mcp::tools::McpToolsPolicy::default(),
                gate,
                sink,
                cp,
                jobs,
                lv.clone(),
            )
            .unwrap(),
        );
        let auth = Arc::new(AuthContext::new_for_test("master-mcp-token-xyz"));
        (svc, auth, lv)
    }

    #[tokio::test]
    async fn remote_route_404_when_disabled() {
        let tmp = tempfile::tempdir().unwrap();
        let (svc, auth, _lv) = test_mcp_service(tmp.path());
        let usage = Arc::new(WebQuotaUsageStore::load_or_init(None));
        let rt = Arc::new(
            RelayRuntime::new(
                "http://127.0.0.1:1".into(),
                "gw-secret".into(),
                "adm".into(),
                "local-k".into(),
                usage,
                None,
            )
            .unwrap(),
        );
        let remote_gate = Arc::new(WebQuotaRemoteGate::new(false, "remote-secret-123".into()));
        remote_gate.set_relay(Some(rt));

        let srv = start_mcp_http_server_with_runtimes(
            0,
            Arc::clone(&svc),
            Arc::clone(&auth),
            1,
            Arc::new(PinkyProxyRuntime::default()),
            Arc::clone(&remote_gate),
        )
        .await
        .unwrap();

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        // Disabled -> 404
        let disabled_resp = client
            .get(format!("http://{}/webquota/remote-secret-123/v1/models", srv.bound_addr))
            .send()
            .await
            .unwrap();
        assert_eq!(disabled_resp.status(), reqwest::StatusCode::NOT_FOUND);

        // Enabled but wrong key -> identical 404
        remote_gate.set_enabled(true);
        let wrong_key_resp = client
            .get(format!("http://{}/webquota/wrong-secret-key/v1/models", srv.bound_addr))
            .send()
            .await
            .unwrap();
        assert_eq!(wrong_key_resp.status(), reqwest::StatusCode::NOT_FOUND);
        assert_eq!(
            disabled_resp.status(),
            wrong_key_resp.status(),
            "disabled and wrong key must return identical 404"
        );

        // Cloudflare Cf-Connecting-Ip -> 404
        let cf_hdr_resp = client
            .get(format!("http://{}/webquota/remote-secret-123/v1/models", srv.bound_addr))
            .header("Cf-Connecting-Ip", "1.2.3.4")
            .send()
            .await
            .unwrap();
        assert_eq!(cf_hdr_resp.status(), reqwest::StatusCode::NOT_FOUND);

        // Cloudflare-only mode -> 404
        remote_gate.set_cloudflare_only(true);
        let cf_mode_resp = client
            .get(format!("http://{}/webquota/remote-secret-123/v1/models", srv.bound_addr))
            .send()
            .await
            .unwrap();
        assert_eq!(cf_mode_resp.status(), reqwest::StatusCode::NOT_FOUND);
        remote_gate.set_cloudflare_only(false);

        // Kill switch -> 404
        svc.inner().approval_gate.trigger_kill_switch();
        let ks_resp = client
            .get(format!("http://{}/webquota/remote-secret-123/v1/models", srv.bound_addr))
            .send()
            .await
            .unwrap();
        assert_eq!(ks_resp.status(), reqwest::StatusCode::NOT_FOUND);

        srv.shutdown().await;
    }

    #[tokio::test]
    async fn remote_route_forwards_with_valid_key() {
        #[derive(Clone, Default)]
        struct UpstreamSeen {
            auth: Arc<StdMutex<Option<String>>>,
        }
        let seen = UpstreamSeen::default();
        let up_app = Router::new()
            .route(
                "/v1/models",
                get(|State(s): State<UpstreamSeen>, headers: HeaderMap| async move {
                    *s.auth.lock().unwrap() = headers
                        .get(header::AUTHORIZATION)
                        .and_then(|v| v.to_str().ok())
                        .map(ToString::to_string);
                    Json(serde_json::json!({
                        "object": "list",
                        "data": [{"id": "gemini-4-neon", "object": "model"}]
                    }))
                }),
            )
            .with_state(seen.clone());
        let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = up_listener.local_addr().unwrap();
        let up_task = tokio::spawn(async move {
            let _ = axum::serve(up_listener, up_app).await;
        });

        let tmp = tempfile::tempdir().unwrap();
        let (svc, auth, lv) = test_mcp_service(tmp.path());
        let usage = Arc::new(WebQuotaUsageStore::load_or_init(None));
        let rt = Arc::new(
            RelayRuntime::new(
                format!("http://{}", up_addr),
                "gw-upstream-secret-999".into(),
                "adm".into(),
                "local-secret-unused".into(),
                usage,
                None,
            )
            .unwrap(),
        );
        let remote_gate = Arc::new(WebQuotaRemoteGate::new(true, "remote-valid-key-abc".into()));
        remote_gate.set_relay(Some(rt));

        let srv = start_mcp_http_server_with_runtimes(
            0,
            Arc::clone(&svc),
            Arc::clone(&auth),
            1,
            Arc::new(PinkyProxyRuntime::default()),
            Arc::clone(&remote_gate),
        )
        .await
        .unwrap();

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let resp = client
            .get(format!("http://{}/webquota/remote-valid-key-abc/v1/models", srv.bound_addr))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let body: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(body["data"][0]["context_length"], 1_000_000);
        assert_eq!(
            seen.auth.lock().unwrap().as_deref(),
            Some("Bearer gw-upstream-secret-999")
        );

        // Hot-swap remote key invalidates old key immediately
        remote_gate.set_key("remote-valid-key-rotated".into());
        let old_resp = client
            .get(format!("http://{}/webquota/remote-valid-key-abc/v1/models", srv.bound_addr))
            .send()
            .await
            .unwrap();
        assert_eq!(old_resp.status(), reqwest::StatusCode::NOT_FOUND);

        // Logs must never contain the raw remote key
        for line in lv.recent_logs() {
            assert!(!line.contains("remote-valid-key-abc"));
            assert!(!line.contains("remote-valid-key-rotated"));
        }

        let new_resp = client
            .get(format!("http://{}/webquota/remote-valid-key-rotated/v1/models", srv.bound_addr))
            .send()
            .await
            .unwrap();
        assert_eq!(new_resp.status(), reqwest::StatusCode::OK);

        srv.shutdown().await;
        up_task.abort();
    }
}
