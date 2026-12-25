use super::middleware::{
    accept_header_contains, apply_cors_headers, attach_allowed_cors, guard_tunnel_request,
    header_str,
};
use super::ServerState;
use crate::mcp::auth::CorsDecision;
use axum::{
    body::Body,
    extract::{Path as AxumPath, Request, State},
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{any, get},
    Router,
};
use bytes::Bytes;
use futures_util::StreamExt;
use rmcp::transport::streamable_http_server::{
    session::never::NeverSessionManager, StreamableHttpServerConfig, StreamableHttpService,
};
use std::sync::Arc;

const MAX_MCP_POST_BODY_BYTES: usize = 512 * 1024;

pub(super) const ROUTES: &[&str] = &["/health", "/mcp", "/mcp/", "/mcp/{token}", "/mcp/{token}/"];

pub(super) fn router() -> Router<ServerState> {
    Router::new()
        .route(ROUTES[0], get(health_handler))
        .route(ROUTES[1], any(mcp_root_handler))
        .route(ROUTES[2], any(mcp_root_handler))
        .route(ROUTES[3], any(mcp_token_handler))
        .route(ROUTES[4], any(mcp_token_handler))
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

    if guarded.method == Method::POST
        && content_length.is_some_and(|n| n > MAX_MCP_POST_BODY_BYTES as u64)
    {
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
        let data_stream = Body::new(boxed_body)
            .into_data_stream()
            .map(|chunk_res| chunk_res.map(normalize_sse_keepalive_chunk));
        Body::from_stream(data_stream)
    } else {
        Body::new(boxed_body)
    };

    Response::from_parts(parts, body)
}

pub(super) fn normalize_sse_keepalive_chunk(chunk: Bytes) -> Bytes {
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
