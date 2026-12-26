use super::ServerState;
use crate::mcp::auth::{AuthContext, AuthResult, CorsDecision};
use axum::{
    extract::Request,
    http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use bytes::Bytes;
use std::collections::HashMap;

pub(super) async fn read_body_16k(req: Request) -> Result<(bool, Bytes), Response> {
    let is_json = header_str(req.headers(), header::CONTENT_TYPE)
        .unwrap_or("")
        .to_ascii_lowercase()
        .contains("application/json");
    let bytes = axum::body::to_bytes(req.into_body(), 16 * 1024)
        .await
        .map_err(|_| (StatusCode::BAD_REQUEST, "invalid request body").into_response())?;
    Ok((is_json, bytes))
}

pub(super) struct GuardedRequest {
    pub(super) method: Method,
    pub(super) redacted_path: String,
    pub(super) host: Option<String>,
    pub(super) origin: Option<String>,
    pub(super) req_cors_hdrs: Option<String>,
    pub(super) cors: CorsDecision,
    pub(super) auth_res: AuthResult,
}

pub(super) fn attach_origin_cors(
    resp: &mut Response,
    origin: Option<&str>,
    req_cors_hdrs: Option<&str>,
) {
    if origin.is_some() {
        apply_cors_headers(resp.headers_mut(), origin, req_cors_hdrs);
    }
}

pub(super) fn attach_allowed_cors(resp: &mut Response, g: &GuardedRequest) {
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

pub(super) fn guard_tunnel_request(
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
                .or_else(|| headers.get("x-axon-token").and_then(|v| v.to_str().ok()))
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
            apply_cors_headers(
                resp.headers_mut(),
                origin.as_deref(),
                req_cors_hdrs.as_deref(),
            );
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

pub(super) fn extract_oauth_headers(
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
            apply_cors_headers(
                resp.headers_mut(),
                origin.as_deref(),
                req_cors_hdrs.as_deref(),
            );
        }
        return Err(resp);
    }
    if !allowed_methods.contains(method) {
        return Err((StatusCode::METHOD_NOT_ALLOWED, "method not allowed").into_response());
    }
    Ok((host, origin, req_cors_hdrs))
}

pub(super) fn parse_form_urlencoded(raw: &[u8]) -> HashMap<String, String> {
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

pub(super) fn build_oauth_redirect_url(
    redirect_uri: &str,
    code: &str,
    state: Option<&str>,
) -> String {
    let sep = if redirect_uri.contains('?') { '&' } else { '?' };
    let mut url = format!("{}{}code={}", redirect_uri, sep, percent_encode_query_val(code));
    if let Some(st) = state.filter(|s| !s.is_empty()) {
        url.push_str("&state=");
        url.push_str(&percent_encode_query_val(st));
    }
    url
}

pub(super) fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

pub(crate) fn extract_client_ip(headers: &HeaderMap, auth: &AuthContext) -> String {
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

pub(crate) fn header_str(headers: &HeaderMap, name: HeaderName) -> Option<&str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

pub(super) fn accept_header_contains(headers: &HeaderMap, media_type: &str) -> bool {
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

pub(crate) fn has_tunnel_forward_headers(headers: &HeaderMap) -> bool {
    headers.contains_key("x-forwarded-host")
        || headers.contains_key("x-forwarded-proto")
        || headers.contains_key("forwarded")
        || headers.contains_key("cf-connecting-ip")
        || headers.contains_key("ngrok-forwarded-for")
        || headers.contains_key("x-forwarded-for")
        || headers.contains_key("tailscale-user-login")
}

pub(crate) fn apply_cors_headers(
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
                "Authorization, Content-Type, Accept, Mcp-Session-Id, MCP-Protocol-Version, X-Axon-Token, X-Lingo-Token, ngrok-skip-browser-warning, Last-Event-Id, Cache-Control",
            )
        });
    headers.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, allow_headers);
    headers.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static("Mcp-Session-Id, MCP-Protocol-Version"),
    );
    headers.insert(header::ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("600"));
}
