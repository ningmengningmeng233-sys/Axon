use crate::mcp::auth::{is_loopback_host, AuthContext, CorsDecision, OAuthError};
use crate::mcp::tools::{LingoMcpService, REQUEST_READ_ONLY_SCOPE};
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
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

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
    streamable_sse: Arc<StreamableHttpService<LingoMcpService, NeverSessionManager>>,
    streamable_json: Arc<StreamableHttpService<LingoMcpService, NeverSessionManager>>,
    service: Arc<LingoMcpService>,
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
}

#[derive(Debug, Deserialize)]
struct OAuthTokenBody {
    grant_type: String,
    code: String,
    code_verifier: String,
    client_id: String,
    redirect_uri: String,
}

pub async fn start_mcp_http_server(
    preferred_port: u16,
    service: Arc<LingoMcpService>,
    auth: Arc<AuthContext>,
    sse_keepalive_secs: u64,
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

    let config_sse = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_sse_keep_alive(keep_alive)
        .with_cancellation_token(ct.clone())
        .disable_allowed_hosts();
    let config_json = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_sse_keep_alive(keep_alive)
        .with_cancellation_token(ct.clone())
        .disable_allowed_hosts();

    let svc_for_sse = Arc::clone(&service);
    let streamable_sse = Arc::new(StreamableHttpService::new(
        move || Ok((*svc_for_sse).clone()),
        Arc::new(NeverSessionManager::default()),
        config_sse,
    ));
    let svc_for_json = Arc::clone(&service);
    let streamable_json = Arc::new(StreamableHttpService::new(
        move || Ok((*svc_for_json).clone()),
        Arc::new(NeverSessionManager::default()),
        config_json,
    ));

    let state = ServerState {
        auth,
        streamable_sse,
        streamable_json,
        service,
    };

    let app = Router::new()
        .route("/health", get(health_handler))
        .route("/mcp", any(mcp_root_handler))
        .route("/mcp/", any(mcp_root_handler))
        .route("/mcp/{token}", any(mcp_token_handler))
        .route("/mcp/{token}/", any(mcp_token_handler))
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

async fn bind_with_fallback(preferred_port: u16) -> Result<TcpListener, AppError> {
    if preferred_port == 0 {
        return TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
            .await
            .map_err(|e| AppError::Mcp(format!("bind ephemeral port failed: {}", e)));
    }
    for offset in 0..=32u16 {
        let port = preferred_port.saturating_add(offset);
        if port == 0 {
            continue;
        }
        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
        match TcpListener::bind(addr).await {
            Ok(listener) => return Ok(listener),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => continue,
            Err(e) => return Err(AppError::Mcp(format!("bind {} failed: {}", addr, e))),
        }
    }
    TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
        .await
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

async fn handle_mcp_dispatch(
    state: ServerState,
    path_token: Option<String>,
    mut req: Request,
) -> Response {
    let method = req.method().clone();
    let redacted_path = if path_token.is_some() {
        "/mcp/[REDACTED]"
    } else {
        "/mcp"
    };
    if req.headers().get_all(header::HOST).iter().count() > 1 {
        let reason = "multiple Host headers rejected";
        state.service.inner().log_vault.emit_log(
            "WARN",
            "mcp_http",
            &format!("403 {} {} blocked: {}", method, redacted_path, reason),
        );
        return (StatusCode::FORBIDDEN, reason).into_response();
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
    if method != Method::OPTIONS && state.auth.is_auth_rate_limited(&client_ip) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            "too many unauthorized requests; please retry shortly",
        )
            .into_response();
    }
    let auth_res = state
        .auth
        .verify_bearer_or_path(path_token.as_deref(), auth_hdr.as_deref());

    let cors = state.auth.check_host_and_cors(
        host.as_deref(),
        origin.as_deref(),
        has_tunnel_fwd,
        auth_res.authorized,
    );

    if method == Method::OPTIONS {
        return match cors {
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
        };
    }

    if let CorsDecision::RejectDnsRebinding(reason) = cors {
        state.service.inner().log_vault.emit_log(
            "WARN",
            "mcp_http",
            &format!("403 {} {} blocked: {}", method, redacted_path, reason),
        );
        return (StatusCode::FORBIDDEN, reason.to_string()).into_response();
    }
    if !auth_res.authorized {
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
        return resp;
    }

    // Passive bridge peer fingerprinting: observe headers + best-effort JSON-RPC body peek.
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
        let content_length = req
            .headers()
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok());

        let engine = state.service.bridge_fp();
        let should_peek =
            method == Method::POST && content_length.map_or(true, |n| n <= 512 * 1024);
        let changed = if should_peek {
            let (parts, body) = req.into_parts();
            match axum::body::to_bytes(body, 512 * 1024).await {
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
                    let changed = engine.observe_mcp_http(
                        ua.as_deref(),
                        obs_origin.as_deref(),
                        remote_ip.as_deref(),
                        mcp_proto_hdr.as_deref(),
                        wants_sse_for_fp,
                        None,
                    );
                    req = Request::from_parts(parts, Body::empty());
                    changed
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
    if method == Method::POST {
        let has_json = accept_header_contains(req.headers(), "application/json");
        if !has_json || !wants_sse {
            req.headers_mut().insert(
                header::ACCEPT,
                HeaderValue::from_static("application/json, text/event-stream"),
            );
        }
    }

    let handler = if method == Method::POST && !wants_sse {
        &state.streamable_json
    } else {
        &state.streamable_sse
    };
    let rmcp_resp = REQUEST_READ_ONLY_SCOPE
        .scope(auth_res.read_only_scope, handler.handle(req))
        .await;

    let (mut parts, boxed_body) = rmcp_resp.into_parts();
    if parts.status.is_client_error() || parts.status.is_server_error() {
        state.service.inner().log_vault.emit_log(
            "WARN",
            "mcp_http",
            &format!(
                "HTTP {} {} {}",
                parts.status.as_u16(),
                method,
                redacted_path
            ),
        );
    }
    let is_sse = parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.contains("text/event-stream"));

    if matches!(cors, CorsDecision::AllowTunnelCors) {
        apply_cors_headers(&mut parts.headers, origin.as_deref(), req_cors_hdrs.as_deref());
    } else if matches!(cors, CorsDecision::AllowLocal) && origin.is_some() {
        apply_cors_headers(&mut parts.headers, origin.as_deref(), req_cors_hdrs.as_deref());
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

        if response_type != "code" {
            return (StatusCode::BAD_REQUEST, "unsupported response_type").into_response();
        }
        let mut resp = match state.auth.oauth().begin_authorize_tx(
            client_id,
            redirect_uri,
            code_challenge,
            code_challenge_method,
            oauth_state,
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
                kind: crate::security::approval::ApprovalKind::Command(
                    crate::security::cmd_guard::RiskLevel::Yellow,
                ),
                title: format!("连接授权确认: {}", client_name_cb),
                detail: format!(
                    "允许远程软件「{}」以「{}」权限连接电脑？",
                    client_name_cb,
                    if ro { "只让 AI 看" } else { "允许 AI 改文件" }
                ),
                diff_preview: None,
                allow_session_grant: false,
                editable_command: None,
                ..Default::default()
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
            .issue_auth_code_direct(
                cid,
                ruri,
                cc,
                ccm,
                &body.pin,
                read_only,
                body.state.clone(),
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
        match state.auth.oauth().exchange_auth_code(
            &body.code,
            &body.client_id,
            &body.redirect_uri,
            &body.code_verifier,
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
    headers.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static("Mcp-Session-Id, MCP-Protocol-Version"),
    );
    headers.insert(header::ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("600"));
}
