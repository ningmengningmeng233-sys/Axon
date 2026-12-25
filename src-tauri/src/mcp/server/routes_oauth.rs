use super::middleware::{
    attach_origin_cors, build_oauth_redirect_url, escape_html, extract_client_ip,
    extract_oauth_headers, parse_form_urlencoded, read_body_16k,
};
use super::ServerState;
use crate::mcp::auth::{is_loopback_host, OAuthError};
use crate::security::approval::{
    ApprovalDecision, ApprovalKind, ApprovalRequest, VerifiedApprovalFacts,
};
use crate::security::cmd_guard::RiskLevel;
use axum::{
    extract::{Request, State},
    http::{header, HeaderValue, Method, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::any,
    Json, Router,
};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Arc;

pub(super) const ROUTES: &[&str] = &[
    "/.well-known/oauth-protected-resource",
    "/.well-known/oauth-authorization-server",
    "/register",
    "/authorize",
    "/token",
];

pub(super) fn router() -> Router<ServerState> {
    Router::new()
        .route(ROUTES[0], any(oauth_metadata_handler))
        .route(ROUTES[1], any(oauth_auth_server_metadata_handler))
        .route(ROUTES[2], any(oauth_register_handler))
        .route(ROUTES[3], any(oauth_authorize_handler))
        .route(ROUTES[4], any(oauth_token_handler))
}

#[derive(Debug, Deserialize)]
struct OAuthRegisterBody {
    client_name: Option<String>,
    #[serde(default)]
    redirect_uris: Vec<String>,
    grant_types: Option<Vec<String>>,
    response_types: Option<Vec<String>>,
    token_endpoint_auth_method: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OAuthAuthorizeBody {
    pin: String,
    tx_id: Option<String>,
    client_id: Option<String>,
    redirect_uri: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
    state: Option<String>,
    read_only: Option<bool>,
    resource: Option<String>,
}

impl OAuthAuthorizeBody {
    fn from_form(form: &HashMap<String, String>) -> Option<Self> {
        let opt = |k: &str| form.get(k).cloned().filter(|s| !s.is_empty());
        Some(Self {
            pin: form.get("pin").cloned()?,
            tx_id: opt("tx_id"),
            client_id: opt("client_id"),
            redirect_uri: opt("redirect_uri"),
            code_challenge: opt("code_challenge"),
            code_challenge_method: opt("code_challenge_method"),
            state: opt("state"),
            read_only: form.get("read_only").map(|v| v != "false" && v != "0"),
            resource: opt("resource"),
        })
    }
}

#[derive(Debug, Deserialize)]
struct OAuthTokenBody {
    grant_type: String,
    code: String,
    code_verifier: String,
    client_id: String,
    redirect_uri: String,
    resource: Option<String>,
}

impl OAuthTokenBody {
    fn from_form(form: &HashMap<String, String>) -> Self {
        let get = |k: &str| form.get(k).cloned().unwrap_or_default();
        Self {
            grant_type: get("grant_type"),
            code: get("code"),
            code_verifier: get("code_verifier"),
            client_id: get("client_id"),
            redirect_uri: get("redirect_uri"),
            resource: form.get("resource").cloned().filter(|s| !s.is_empty()),
        }
    }
}

fn require_open_window(
    state: &ServerState,
    req: &Request,
    allowed: &[Method],
    closed_msg: &'static str,
) -> Result<(Option<String>, Option<String>, Option<String>), Response> {
    let meta = extract_oauth_headers(state, req.headers(), req.method(), allowed)?;
    if !state.auth.oauth().is_window_open() {
        return Err((StatusCode::FORBIDDEN, closed_msg).into_response());
    }
    Ok(meta)
}

fn json_err(code: &str, desc: impl Into<String>) -> Response {
    let desc = desc.into();
    (
        StatusCode::BAD_REQUEST,
        Json(serde_json::json!({ "error": code, "error_description": desc })),
    )
        .into_response()
}

async fn oauth_metadata_handler(State(state): State<ServerState>, req: Request) -> Response {
    let closed = "OAuth pairing window is closed; open it from LingoHub desktop panel";
    let (_host, origin, cors_hdrs) = match require_open_window(&state, &req, &[Method::GET], closed)
    {
        Ok(meta) => meta,
        Err(resp) => return resp,
    };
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
    attach_origin_cors(&mut resp, origin.as_deref(), cors_hdrs.as_deref());
    resp
}

async fn oauth_auth_server_metadata_handler(
    State(state): State<ServerState>,
    req: Request,
) -> Response {
    let closed = "OAuth pairing window is closed; open it from LingoHub desktop panel";
    let (host, origin, cors_hdrs) = match require_open_window(&state, &req, &[Method::GET], closed)
    {
        Ok(meta) => meta,
        Err(resp) => return resp,
    };
    let base = host
        .as_deref()
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .map(|h| format!("{}://{}", if is_loopback_host(h) { "http" } else { "https" }, h))
        .unwrap_or_default();
    let ep = |p: &str| if base.is_empty() { p.to_string() } else { format!("{}{}", base, p) };
    let mut resp = Json(serde_json::json!({
        "issuer": if base.is_empty() { "/" } else { base.as_str() },
        "registration_endpoint": ep("/register"),
        "authorization_endpoint": ep("/authorize"),
        "token_endpoint": ep("/token"),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none"],
        "scopes_supported": ["read", "read_write"],
    }))
    .into_response();
    attach_origin_cors(&mut resp, origin.as_deref(), cors_hdrs.as_deref());
    resp
}

async fn oauth_register_handler(State(state): State<ServerState>, req: Request) -> Response {
    let closed = "OAuth pairing window is closed";
    let (_host, origin, cors_hdrs) = match require_open_window(&state, &req, &[Method::POST], closed)
    {
        Ok(meta) => meta,
        Err(resp) => return resp,
    };
    let (_, bytes) = match read_body_16k(req).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let Ok(body) = serde_json::from_slice::<OAuthRegisterBody>(&bytes) else {
        return json_err("invalid_client_metadata", "invalid JSON payload");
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
        Err(err) => json_err("invalid_client_metadata", err.to_string()),
    };
    attach_origin_cors(&mut resp, origin.as_deref(), cors_hdrs.as_deref());
    resp
}

fn oauth_authorize_get(
    state: &ServerState,
    query: &str,
    origin: Option<&str>,
    cors_hdrs: Option<&str>,
) -> Response {
    let params = parse_form_urlencoded(query.as_bytes());
    let get_str = |k: &str| params.get(k).map(String::as_str).unwrap_or("");
    if get_str("response_type") != "code" {
        return (StatusCode::BAD_REQUEST, "unsupported response_type").into_response();
    }
    let oauth_state = params.get("state").cloned().filter(|s| !s.is_empty());
    let mut resp = match state.auth.oauth().begin_authorize_tx_with_resource(
        get_str("client_id"),
        get_str("redirect_uri"),
        get_str("code_challenge"),
        get_str("code_challenge_method"),
        oauth_state,
        params.get("resource").map(String::as_str),
    ) {
        Ok((tx_id, client_name)) => {
            let html = format!(
                "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\">\
                 <title>智枢授权配对</title></head><body style=\"font-family:sans-serif;max-width:420px;margin:40px auto;padding:16px;\">\
                 <h2>允许「{name}」连接智枢</h2>\
                 <p>请输入智枢桌面端显示的 6 位配对码，并在电脑弹窗中确认。</p>\
                 <form method=\"POST\" action=\"/authorize\">\
                 <input type=\"hidden\" name=\"tx_id\" value=\"{tx}\" />\
                 <p><label>6 位配对码：<input name=\"pin\" maxlength=\"6\" required autocomplete=\"off\" /></label></p>\
                 <p><label><input type=\"radio\" name=\"read_only\" value=\"true\" checked /> 仅允许查看文件（只让 AI 看）</label><br/>\
                 <label><input type=\"radio\" name=\"read_only\" value=\"false\" /> 允许修改文件与执行命令（需按规则审批）</label></p>\
                 <button type=\"submit\">确认授权</button></form></body></html>",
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
    attach_origin_cors(&mut resp, origin, cors_hdrs);
    resp
}

async fn confirm_oauth_pairing(
    svc: Arc<crate::mcp::tools::LingoMcpService>,
    ws_id: String,
    client_name: String,
    read_only: bool,
) -> bool {
    let gate = svc.inner().approval_gate.clone();
    let sink = svc
        .inner()
        .approval_sink
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    let req = ApprovalRequest {
        id: uuid::Uuid::new_v4().to_string(),
        workspace_id: ws_id,
        kind: ApprovalKind::OAuthPairing,
        title: format!("连接授权确认: {}", client_name),
        detail: format!(
            "允许远程软件「{}」以「{}」权限连接电脑？",
            client_name,
            if read_only { "只让 AI 看" } else { "允许 AI 改文件" }
        ),
        diff_preview: None,
        allow_session_grant: false,
        allow_similar_prefix: None,
        editable_command: None,
        ai_reason: None,
        verified_facts: VerifiedApprovalFacts {
            action_label: "远程客户端 OAuth 配对授权".to_string(),
            files_preview: Vec::new(),
            total_files: 0,
            risk_level: RiskLevel::Red,
            risk_reason: "授权后该远程客户端将持有访问此电脑的独立凭证，仅限本人主动配对时确认。".to_string(),
            raw_command: None,
            raw_diff: None,
        },
        fingerprint: None,
    };
    matches!(
        gate.request(req, sink.as_ref()).await,
        ApprovalDecision::ApprovedOnce | ApprovalDecision::ApprovedSession { .. }
    )
}

async fn oauth_authorize_handler(State(state): State<ServerState>, req: Request) -> Response {
    let client_ip = extract_client_ip(req.headers(), &state.auth);
    let (_host, origin, cors_hdrs) = match extract_oauth_headers(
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
        return oauth_authorize_get(&state, query, origin.as_deref(), cors_hdrs.as_deref());
    }

    let (is_json_req, bytes) = match read_body_16k(req).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let body = if is_json_req {
        let Ok(parsed) = serde_json::from_slice::<OAuthAuthorizeBody>(&bytes) else {
            return (StatusCode::BAD_REQUEST, "invalid JSON payload").into_response();
        };
        parsed
    } else {
        let Some(parsed) = OAuthAuthorizeBody::from_form(&parse_form_urlencoded(&bytes)) else {
            return (StatusCode::BAD_REQUEST, "missing pin").into_response();
        };
        parsed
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
    let confirm_fn = move |name: String, ro: bool| {
        confirm_oauth_pairing(Arc::clone(&svc), ws_id.clone(), name, ro)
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
            let target = build_oauth_redirect_url(&redirect_uri, &code, oauth_state.as_deref());
            if is_json_req {
                (
                    StatusCode::OK,
                    Json(serde_json::json!({
                        "code": code,
                        "redirect_uri": target,
                        "state": oauth_state,
                    })),
                )
                    .into_response()
            } else {
                let mut r = StatusCode::FOUND.into_response();
                if let Ok(loc) = HeaderValue::from_str(&target) {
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
    attach_origin_cors(&mut resp, origin.as_deref(), cors_hdrs.as_deref());
    resp
}

async fn oauth_token_handler(State(state): State<ServerState>, req: Request) -> Response {
    let client_ip = extract_client_ip(req.headers(), &state.auth);
    let (_host, origin, cors_hdrs) =
        match extract_oauth_headers(&state, req.headers(), req.method(), &[Method::POST]) {
            Ok(meta) => meta,
            Err(resp) => return resp,
        };
    if state.auth.is_auth_rate_limited(&client_ip) {
        return (StatusCode::TOO_MANY_REQUESTS, "too many attempts").into_response();
    }
    let (is_json_req, bytes) = match read_body_16k(req).await {
        Ok(v) => v,
        Err(resp) => return resp,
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
        OAuthTokenBody::from_form(&parse_form_urlencoded(&bytes))
    };

    let mut resp = if body.grant_type != "authorization_code" {
        state.auth.record_auth_failure(&client_ip);
        json_err("unsupported_grant_type", "only authorization_code is supported")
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
                json_err("invalid_grant", err.to_string())
            }
        }
    };
    attach_origin_cors(&mut resp, origin.as_deref(), cors_hdrs.as_deref());
    resp
}
