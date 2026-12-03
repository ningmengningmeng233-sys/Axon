use crate::mcp::auth::{AuthContext, CorsDecision};
use crate::mcp::tools::{LingoMcpService, REQUEST_READ_ONLY_SCOPE};
use crate::AppError;
use axum::{
    body::Body,
    extract::{Path as AxumPath, Request, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{any, get},
    Json, Router,
};
use bytes::Bytes;
use futures_util::StreamExt;
use rmcp::transport::streamable_http_server::{
    session::never::NeverSessionManager, StreamableHttpServerConfig, StreamableHttpService,
};
use serde::Deserialize;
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
struct OAuthAuthorizeBody {
    pin: String,
    #[serde(default)]
    client_name: Option<String>,
    #[serde(default)]
    read_only: Option<bool>,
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
        .route("/register", any(oauth_register_handler))
        .route("/authorize", any(oauth_authorize_handler))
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
            extract_client_ip(headers),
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
            CorsDecision::AllowTunnelCors | CorsDecision::Unauthorized => {
                let mut resp = StatusCode::NO_CONTENT.into_response();
                apply_cors_headers(resp.headers_mut(), origin.as_deref(), req_cors_hdrs.as_deref());
                resp
            }
            CorsDecision::AllowLocal => {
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
                "401 {} {} 未授权（请检查 AI 客户端是否仍填着旧版链接/令牌，需重新点「复制」粘贴最新地址）",
                method, redacted_path
            ),
        );
        let status = if throttled {
            StatusCode::TOO_MANY_REQUESTS
        } else {
            StatusCode::UNAUTHORIZED
        };
        let mut resp = (status, "unauthorized").into_response();
        if has_tunnel_fwd || origin.is_some() {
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
    expected_method: Method,
) -> Result<(bool, Option<String>, Option<String>), Response> {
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
        if has_tunnel_fwd || origin.is_some() {
            apply_cors_headers(resp.headers_mut(), origin.as_deref(), req_cors_hdrs.as_deref());
        }
        return Err(resp);
    }
    if *method != expected_method {
        return Err((StatusCode::METHOD_NOT_ALLOWED, "method not allowed").into_response());
    }
    Ok((has_tunnel_fwd, origin, req_cors_hdrs))
}

async fn oauth_metadata_handler(State(state): State<ServerState>, req: Request) -> Response {
    let (has_tunnel_fwd, origin, req_cors_hdrs) =
        match extract_oauth_headers(&state, req.headers(), req.method(), Method::GET) {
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
        "scopes_supported": ["read", "read_write"],
    }))
    .into_response();
    if has_tunnel_fwd || origin.is_some() {
        apply_cors_headers(resp.headers_mut(), origin.as_deref(), req_cors_hdrs.as_deref());
    }
    resp
}

async fn oauth_register_handler(State(state): State<ServerState>, req: Request) -> Response {
    let (has_tunnel_fwd, origin, req_cors_hdrs) =
        match extract_oauth_headers(&state, req.headers(), req.method(), Method::POST) {
            Ok(meta) => meta,
            Err(resp) => return resp,
        };
    if !state.auth.oauth().is_window_open() {
        return (StatusCode::FORBIDDEN, "OAuth pairing window is closed").into_response();
    }
    let mut resp = (
        StatusCode::CREATED,
        Json(serde_json::json!({
            "client_id": uuid::Uuid::new_v4().to_string(),
            "token_endpoint_auth_method": "none",
            "grant_types": ["authorization_code"],
        })),
    )
        .into_response();
    if has_tunnel_fwd || origin.is_some() {
        apply_cors_headers(resp.headers_mut(), origin.as_deref(), req_cors_hdrs.as_deref());
    }
    resp
}

async fn oauth_authorize_handler(
    State(state): State<ServerState>,
    req: Request,
) -> Response {
    let client_ip = extract_client_ip(req.headers());
    let (has_tunnel_fwd, origin, req_cors_hdrs) =
        match extract_oauth_headers(&state, req.headers(), req.method(), Method::POST) {
            Ok(meta) => meta,
            Err(resp) => return resp,
        };
    if state.auth.is_auth_rate_limited(&client_ip) {
        return (StatusCode::TOO_MANY_REQUESTS, "too many attempts").into_response();
    }
    if !state.auth.oauth().is_window_open() {
        return (StatusCode::FORBIDDEN, "OAuth pairing window is closed").into_response();
    }
    let Ok(bytes) = axum::body::to_bytes(req.into_body(), 16 * 1024).await else {
        return (StatusCode::BAD_REQUEST, "invalid request body").into_response();
    };
    let Ok(body) = serde_json::from_slice::<OAuthAuthorizeBody>(&bytes) else {
        return (StatusCode::BAD_REQUEST, "invalid JSON payload").into_response();
    };
    let client_name = body
        .client_name
        .unwrap_or_else(|| "remote-oauth-client".to_string());
    let client_name_cb = client_name.clone();
    let read_only = body.read_only.unwrap_or(true);
    let svc = Arc::clone(&state.service);
    let ws_id = svc
        .inner()
        .workspace
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .workspace_id
        .clone();
    let res = state
        .auth
        .oauth()
        .submit_authorize(&body.pin, &client_name, read_only, || async move {
            let gate = svc.inner().approval_gate.clone();
            let sink = svc
                .inner()
                .approval_sink
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            let req = crate::security::approval::ApprovalRequest {
                id: uuid::Uuid::new_v4().to_string(),
                workspace_id: ws_id,
                kind: crate::security::approval::ApprovalKind::Command(
                    crate::security::cmd_guard::RiskLevel::Yellow,
                ),
                title: format!("OAuth 2.1 配对确认: {}", client_name_cb),
                detail: format!(
                    "允许远程客户端 {} 获取 {} Token？",
                    client_name_cb,
                    if read_only { "只读" } else { "读写" }
                ),
                diff_preview: None,
                allow_session_grant: false,
                editable_command: None,
            };
            matches!(
                gate.request(req, sink.as_ref()).await,
                crate::security::approval::ApprovalDecision::ApprovedOnce
                    | crate::security::approval::ApprovalDecision::ApprovedSession { .. }
            )
        })
        .await;

    let mut resp = match res {
        Ok(issued) => (StatusCode::OK, Json(issued)).into_response(),
        Err(err) => {
            if matches!(err, crate::mcp::auth::OAuthError::InvalidPin) {
                state.auth.record_auth_failure(&client_ip);
            }
            (StatusCode::FORBIDDEN, err.to_string()).into_response()
        }
    };
    if has_tunnel_fwd || origin.is_some() {
        apply_cors_headers(resp.headers_mut(), origin.as_deref(), req_cors_hdrs.as_deref());
    }
    resp
}

fn extract_client_ip(headers: &HeaderMap) -> String {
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
        .unwrap_or_else(|| "local".to_string())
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
    let allow_origin = origin
        .and_then(|o| HeaderValue::from_str(o).ok())
        .unwrap_or_else(|| HeaderValue::from_static("*"));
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
