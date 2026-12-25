use super::middleware::{attach_allowed_cors, guard_tunnel_request};
use super::routes_pinky::forward_to_pinky;
use super::ServerState;
use axum::{
    extract::{Path as AxumPath, Request, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::any,
    Router,
};

const MAX_PINKY_UPLOAD_BYTES: usize = 100 * 1024 * 1024;

pub(super) const ROUTES: &[&str] = &[
    "/upload",
    "/upload/",
    "/upload/{*rest}",
    "/download",
    "/download/",
    "/download/{*rest}",
];

pub(super) fn router() -> Router<ServerState> {
    Router::new()
        .route(ROUTES[0], any(pinky_bad_ot_handler))
        .route(ROUTES[1], any(pinky_bad_ot_handler))
        .route(ROUTES[2], any(pinky_upload_handler))
        .route(ROUTES[3], any(pinky_bad_ot_handler))
        .route(ROUTES[4], any(pinky_bad_ot_handler))
        .route(ROUTES[5], any(pinky_download_handler))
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

async fn handle_pinky_transfer(
    state: ServerState,
    decoded_rest: String,
    is_upload: bool,
    req: Request,
) -> Response {
    let prefix = if is_upload { "/upload/" } else { "/download/" };
    let raw_tail = req.uri().path().strip_prefix(prefix).unwrap_or("");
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
