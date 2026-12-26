use super::middleware::{
    apply_cors_headers, attach_allowed_cors, guard_tunnel_request, GuardedRequest,
};
use super::ServerState;
use crate::mcp::auth::CorsDecision;
use axum::{
    body::Body,
    extract::{Path as AxumPath, Request, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::any,
    Router,
};
use futures_util::StreamExt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

const PINKY_SSE_IDLE_TIMEOUT: Duration = Duration::from_secs(120);

pub(super) const ROUTES: &[&str] = &[
    "/pinky-mcp",
    "/pinky-mcp/",
    "/pinky-mcp/{token}",
    "/pinky-mcp/{token}/",
    "/pinky-mcp/{token}/{*rest}",
];

pub(super) fn router() -> Router<ServerState> {
    Router::new()
        .route(ROUTES[0], any(pinky_mcp_root_handler))
        .route(ROUTES[1], any(pinky_mcp_root_handler))
        .route(ROUTES[2], any(pinky_mcp_token_handler))
        .route(ROUTES[3], any(pinky_mcp_token_handler))
        .route(ROUTES[4], any(pinky_mcp_token_subpath_handler))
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

pub(super) fn has_pinky_subpath_traversal(raw_path: &str, decoded_subpath: Option<&str>) -> bool {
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
    forward_to_pinky(
        &state,
        &guarded,
        &upstream_url,
        port,
        &pinky_token,
        req,
        2 * 1024 * 1024,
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

pub(super) async fn forward_to_pinky(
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
                    | "x-axon-token"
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
