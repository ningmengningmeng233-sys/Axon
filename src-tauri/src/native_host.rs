//! Gemini 网页版与桌面伴侣扩展 Native Messaging v1 宿主与独立 loopback 控制面。
//! - `should_run_as_native_host(&args)` 在 `main()` 第一行识别浏览器传入的 `argv[1]`，直入无 GUI 4 字节小端 stdio 协议。
//! - 独立 `127.0.0.1:0` 控制面令牌落盘于 `%LOCALAPPDATA%\LingoHub\native_ipc.json`，仅认 `X-Lingo-Native` 头并拒绝任意 `Origin` 头。
//! - 首版安全收口仅放行 6 项核心 op，硬红线审批仅允许在桌面安全弹窗中亲自批准。

use crate::config::atomic_write_bytes;
use crate::hub::HubActionResult;
use crate::mcp::owner_notes::OwnerNoteItem;
use crate::security::approval::{ApprovalKind, ApprovalRequest};
use crate::security::cmd_guard::RiskLevel;
use crate::AppError;
use axum::{
    extract::{Request, State},
    http::{header, HeaderMap, StatusCode},
    response::IntoResponse,
    routing::post,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

pub const NATIVE_HOST_NAME: &str = "com.lingohub.gemini_host";
pub const DEFAULT_FIREFOX_EXTENSION_ID: &str = "gemini-companion@lingohub.local";
pub const MAX_NATIVE_REQUEST_BYTES: usize = 1024 * 1024; // 1 MiB
pub const MAX_NATIVE_REPLY_BYTES: usize = 1024 * 1024 - 1; // < 1 MiB

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GeminiBridgeStatus {
    pub has_token: bool,
    pub token_masked: Option<String>,
    pub gemini_mcp_url: Option<String>,
    pub native_host_registered_chromium: bool,
    pub native_host_registered_firefox: bool,
    pub registered_chromium_ids: Vec<String>,
    pub registered_firefox_ids: Vec<String>,
    pub control_port: Option<u16>,
    pub extension_dir: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct NativeIpcInfo {
    port: u16,
    token: String,
    pid: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct NativeHostRegistrations {
    #[serde(default)]
    chromium_ids: Vec<String>,
    #[serde(default)]
    firefox_ids: Vec<String>,
}

pub trait NativeControlBackend: Send + Sync + 'static {
    fn dashboard_data(&self) -> Value;
    fn list_pending_approvals(&self) -> Vec<ApprovalRequest>;
    fn is_hard_redline_request(&self, req: &ApprovalRequest) -> bool;
    /// 网页端单次决议（不可永久放宽工作区策略）。返回 `false` 表示该审批已不存在或已被桌面端先处理（幂等）。
    fn resolve_approval_decision(&self, id: &str, approved: bool) -> bool;
    fn stop_call(&self, id: &str) -> Result<bool, String>;
    fn enqueue_note(&self, client_tag: Option<&str>, text: String, mode: &str, from: &str)
        -> Value;
    fn cancel_note(&self, id: &str) -> bool;
    #[cfg(feature = "private-ext")]
    fn sync_webquota_session(
        &self,
        _payload: crate::webquota::session::WebQuotaSessionPayload,
    ) -> Result<Value, String> {
        Err("网页额度引擎未启动，请在智枢里打开网页额度".to_string())
    }
}

pub struct NativeControlHandle {
    port: u16,
    ipc_path: PathBuf,
    ct: CancellationToken,
    task: Option<JoinHandle<()>>,
}

impl NativeControlHandle {
    pub fn port(&self) -> u16 {
        self.port
    }

    pub async fn shutdown(mut self) {
        self.ct.cancel();
        let _ = std::fs::remove_file(&self.ipc_path);
        if let Some(task) = self.task.take() {
            let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
        }
    }
}

impl Drop for NativeControlHandle {
    fn drop(&mut self) {
        self.ct.cancel();
        let _ = std::fs::remove_file(&self.ipc_path);
    }
}

pub fn is_valid_chromium_extension_id(id: &str) -> bool {
    let trimmed = id.trim();
    trimmed.len() == 32 && trimmed.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

pub fn is_valid_firefox_extension_id(id: &str) -> bool {
    let trimmed = id.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
        || trimmed.contains('/')
        || trimmed.contains('\\')
    {
        return false;
    }
    if trimmed.starts_with('{') && trimmed.ends_with('}') && trimmed.len() == 38 {
        let inner = &trimmed[1..37];
        let parts: Vec<&str> = inner.split('-').collect();
        return parts.len() == 5
            && parts[0].len() == 8
            && parts[1].len() == 4
            && parts[2].len() == 4
            && parts[3].len() == 4
            && parts[4].len() == 12
            && parts
                .iter()
                .all(|p| p.bytes().all(|b| b.is_ascii_hexdigit()));
    }
    let Some((local, domain)) = trimmed.split_once('@') else {
        return false;
    };
    if local.is_empty()
        || domain.is_empty()
        || domain.contains('@')
        || !local
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return false;
    }
    let labels: Vec<&str> = domain.split('.').collect();
    labels.len() >= 2
        && labels.iter().all(|lbl| {
            !lbl.is_empty()
                && !lbl.starts_with('-')
                && !lbl.ends_with('-')
                && lbl
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

/// 在 `main()` 第一行检测浏览器 Native Messaging 拉起参数，绝不触碰 WebView2 或单实例锁。
/// - Chromium/Edge/Brave: `argv[1]` 为 `chrome-extension://<id>/`
/// - Firefox: `argv[1]` 为 NativeMessagingHosts 清单 `.json`（含 `com.lingohub.gemini_host.json` 或伴随扩展 ID `argv[2]`）
pub fn should_run_as_native_host(args: &[String]) -> bool {
    let Some(arg1) = args.get(1).map(|s| s.trim()).filter(|s| !s.is_empty()) else {
        return false;
    };
    if arg1.chars().any(|c| c.is_control()) {
        return false;
    }
    if let Some(rest) = arg1.strip_prefix("chrome-extension://") {
        let host_part = rest.split('/').next().unwrap_or("");
        return !host_part.is_empty()
            && !host_part.chars().any(|c| c.is_whitespace())
            && arg1.ends_with('/');
    }
    if arg1.eq_ignore_ascii_case(DEFAULT_FIREFOX_EXTENSION_ID) {
        return true;
    }
    let lower = arg1.to_ascii_lowercase();
    if lower.ends_with(".json") {
        if lower.ends_with("com.lingohub.gemini_host.json") {
            return true;
        }
        if let Some(arg2) = args.get(2).map(|s| s.trim()) {
            if is_valid_firefox_extension_id(arg2) {
                return true;
            }
        }
        if lower.ends_with("firefox-host.json")
            && (lower.contains("lingohub") || lower.contains("nativemessaginghosts"))
        {
            return true;
        }
    }
    false
}

fn native_state_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let trimmed = local.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed).join("LingoHub");
            }
        }
    }
    dirs::data_local_dir()
        .or_else(dirs::data_dir)
        .unwrap_or_else(std::env::temp_dir)
        .join("LingoHub")
}

pub fn default_native_ipc_path() -> PathBuf {
    native_state_dir().join("native_ipc.json")
}

fn registrations_file_path() -> PathBuf {
    native_state_dir()
        .join("native_host")
        .join("registrations.json")
}

fn native_error(code: &str, message: &str) -> Value {
    json!({
        "v": 1,
        "ok": false,
        "error": {
            "code": code,
            "message": message,
        }
    })
}

fn native_ok(data: Value) -> Value {
    json!({
        "v": 1,
        "ok": true,
        "data": data,
    })
}

fn is_request_hard_redline(req: &ApprovalRequest, backend: &dyn NativeControlBackend) -> bool {
    if backend.is_hard_redline_request(req) {
        return true;
    }
    matches!(
        req.kind,
        ApprovalKind::OAuthPairing
            | ApprovalKind::WindowScreenshot
            | ApprovalKind::ScriptWrite
            | ApprovalKind::Command(RiskLevel::Red)
            | ApprovalKind::PhoneSensitive(_)
    ) || req.verified_facts.risk_level == RiskLevel::Red
}

fn approval_action_key(kind: &ApprovalKind) -> &'static str {
    match kind {
        ApprovalKind::FileWrite => "write_file",
        ApprovalKind::ScriptWrite => "script_write",
        ApprovalKind::BinaryWrite { .. } => "binary_write",
        ApprovalKind::Delete => "delete_path",
        ApprovalKind::Move => "move_path",
        ApprovalKind::Command(_) => "run_command",
        ApprovalKind::PhoneSensitive(_) => "phone_sensitive",
        ApprovalKind::OAuthPairing => "oauth_pairing",
        ApprovalKind::WindowScreenshot => "window_screenshot",
    }
}

pub fn unix_ms_to_iso8601(ms: u64) -> String {
    let total_secs = (ms / 1000) as i64;
    let millis = (ms % 1000) as u32;
    let days = total_secs.div_euclid(86_400);
    let rem = total_secs.rem_euclid(86_400);
    let (year, month, day) = crate::token_stats::civil_from_days(days);
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        year, month, day, hour, minute, second, millis
    )
}

pub fn normalize_owner_note_value(note: Value) -> Value {
    let Value::Object(mut map) = note else {
        return note;
    };
    let has_status = map
        .get("status")
        .and_then(Value::as_str)
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    if !has_status {
        map.insert("status".to_string(), Value::String("queued".to_string()));
    }
    let existing_iso = map
        .get("createdAt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let iso = match existing_iso {
        Some(s) => s,
        None => {
            let ms_opt = map
                .get("createdAt")
                .and_then(Value::as_u64)
                .or_else(|| map.get("created_at_ms").and_then(Value::as_u64));
            let ms = ms_opt.unwrap_or_else(|| {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0)
            });
            unix_ms_to_iso8601(ms)
        }
    };
    map.insert("createdAt".to_string(), Value::String(iso));
    Value::Object(map)
}

pub fn owner_note_item_to_json(item: &OwnerNoteItem) -> Value {
    normalize_owner_note_value(json!({
        "id": item.id,
        "client_tag": item.client_tag,
        "text": item.text,
        "mode": item.mode,
        "from": item.from,
        "created_at_ms": item.created_at_ms,
    }))
}

pub fn normalize_dashboard_data(mut data: Value) -> Value {
    if let Value::Object(ref mut map) = data {
        if let Some(Value::Array(notes)) = map.get_mut("ownerNotes") {
            let normalized: Vec<Value> =
                notes.drain(..).map(normalize_owner_note_value).collect();
            *notes = normalized;
        }
    }
    data
}

pub fn build_approval_item_json(
    req: &ApprovalRequest,
    backend: &dyn NativeControlBackend,
) -> Value {
    let hard_redline = is_request_hard_redline(req, backend);
    let risk = if hard_redline { "high" } else { "normal" };
    // 网页端严格禁止放宽本机策略（approvals.decide 仅执行单次放行），
    // 故不下发 allow_similar / allow_all 选项，避免误导用户以为已永久放行。
    let allow_options: Vec<Value> = Vec::new();

    let targets: Vec<String> = if !req.verified_facts.files_preview.is_empty() {
        req.verified_facts.files_preview.clone()
    } else if !req.detail.trim().is_empty() {
        vec![req.detail.clone()]
    } else {
        Vec::new()
    };

    json!({
        "id": req.id,
        "connectionId": "lingohub-local",
        "source": "智枢本机",
        "action": approval_action_key(&req.kind),
        "actionLabel": if req.verified_facts.action_label.trim().is_empty() {
            req.title.clone()
        } else {
            req.verified_facts.action_label.clone()
        },
        "risk": risk,
        "projectId": req.workspace_id,
        "targets": targets,
        "diff": req.diff_preview,
        "impact": req.verified_facts.risk_reason,
        "command": req.verified_facts.raw_command,
        "allowOptions": allow_options,
        "status": "pending",
    })
}

pub fn is_allowed_v1_native_op(op: &str) -> bool {
    #[cfg(feature = "private-ext")]
    if op == "webquota.sync_session" {
        return true;
    }
    matches!(
        op,
        "dashboard.get"
            | "approvals.list"
            | "approvals.decide"
            | "calls.stop"
            | "notes.enqueue"
            | "notes.cancel"
    )
}

pub fn dispatch_native_request(req: &Value, backend: &dyn NativeControlBackend) -> Value {
    let Some(obj) = req.as_object() else {
        return native_error("invalid_request", "请求必须为 JSON 对象");
    };
    if obj.get("v").and_then(Value::as_i64) != Some(1) {
        return native_error("version", "仅支持 Native Messaging v1 协议");
    }
    let Some(op) = obj.get("op").and_then(Value::as_str) else {
        return native_error("invalid_request", "缺少有效的 op 字段");
    };
    if !is_allowed_v1_native_op(op) {
        return native_error("unsupported", "智枢首版安全边界暂不支持此远程操作");
    }

    match op {
        "dashboard.get" => native_ok(normalize_dashboard_data(backend.dashboard_data())),
        "approvals.list" => {
            let items: Vec<Value> = backend
                .list_pending_approvals()
                .iter()
                .map(|r| build_approval_item_json(r, backend))
                .collect();
            native_ok(json!({
                "items": items,
                "nextCursor": Value::Null,
            }))
        }
        "approvals.decide" => {
            let Some(id) = obj.get("id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                return native_error("invalid_request", "缺少审批 id");
            };
            let Some(decision) = obj.get("decision").and_then(Value::as_str).map(str::trim) else {
                return native_error("invalid_request", "缺少审批 decision");
            };
            let approved = match decision {
                "allow_once" | "allow_similar" | "allow_all" => true,
                "deny" | "cancel" => false,
                _ => return native_error("invalid_request", "不支持的审批决议类型"),
            };

            let pending_list = backend.list_pending_approvals();
            let Some(target) = pending_list.iter().find(|r| r.id == id) else {
                return native_error("already_decided", "该审批请求已处理或已过期");
            };

            if approved && is_request_hard_redline(target, backend) {
                return native_error(
                    "redline_blocked",
                    "高危硬红线操作（截屏/配对/脚本/高危命令）仅可在桌面安全弹窗中亲自确认",
                );
            }

            if !backend.resolve_approval_decision(id, approved) {
                return native_error("already_decided", "该审批请求已由桌面端处理");
            }
            native_ok(json!({
                "id": id,
                "status": if approved { "approved" } else { "denied" },
            }))
        }
        "calls.stop" => {
            let Some(id) = obj.get("id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                return native_error("invalid_request", "缺少调用 id");
            };
            match backend.stop_call(id) {
                Ok(stopped) => native_ok(json!({
                    "id": id,
                    "stopped": stopped,
                    "status": if stopped { "interrupted" } else { "already_finished" },
                })),
                Err(msg) => native_error("not_found", &msg),
            }
        }
        "notes.enqueue" => {
            let Some(text) = obj
                .get("text")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return native_error("invalid_request", "插话留言内容不能为空");
            };
            let mode = obj.get("mode").and_then(Value::as_str).unwrap_or("note");
            let from = obj.get("from").and_then(Value::as_str).unwrap_or("owner");
            let note = normalize_owner_note_value(backend.enqueue_note(
                Some("gemini"),
                text.to_string(),
                mode,
                from,
            ));
            native_ok(json!({ "note": note }))
        }
        "notes.cancel" => {
            let Some(id) = obj.get("id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                return native_error("invalid_request", "缺少留言 id");
            };
            let cancelled = backend.cancel_note(id);
            native_ok(json!({
                "id": id,
                "status": if cancelled { "cancelled" } else { "not_found" },
                "note": if cancelled {
                    json!({ "id": id, "status": "cancelled" })
                } else {
                    Value::Null
                },
            }))
        }
        #[cfg(feature = "private-ext")]
        "webquota.sync_session" => {
            let raw_payload = obj
                .get("payload")
                .filter(|v| v.is_object())
                .unwrap_or(req);
            let Ok(parsed) =
                serde_json::from_value::<crate::webquota::session::WebQuotaSessionPayload>(
                    raw_payload.clone(),
                )
            else {
                return native_error("invalid_request", "无效的网页额度会话同步数据");
            };
            let clean = match crate::webquota::session::sanitize_session_payload(parsed) {
                Ok(p) => p,
                Err(msg) => return native_error("invalid_request", &msg),
            };
            match backend.sync_webquota_session(clean) {
                Ok(val) => native_ok(val),
                Err(msg) => {
                    if msg.contains("未启动") || msg.contains("未运行") {
                        native_error("unavailable", &msg)
                    } else {
                        native_error("invalid_request", &msg)
                    }
                }
            }
        }
        _ => native_error("unsupported", "智枢首版安全边界暂不支持此远程操作"),
    }
}

#[derive(Clone)]
struct ControlPlaneState {
    port: u16,
    token: String,
    backend: Arc<dyn NativeControlBackend>,
}

fn is_valid_loopback_host(host: &str, expected_port: u16) -> bool {
    let trimmed = host.trim().to_ascii_lowercase();
    trimmed == format!("127.0.0.1:{}", expected_port)
        || trimmed == format!("localhost:{}", expected_port)
}

async fn control_plane_handler(
    State(state): State<ControlPlaneState>,
    headers: HeaderMap,
    req: Request,
) -> impl IntoResponse {
    if headers.contains_key(header::ORIGIN) {
        return (
            StatusCode::FORBIDDEN,
            Json(native_error("forbidden_origin", "拒绝携带 Origin 头的跨域请求")),
        )
            .into_response();
    }
    let host_ok = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|h| is_valid_loopback_host(h, state.port));
    if !host_ok {
        return (
            StatusCode::FORBIDDEN,
            Json(native_error("forbidden_host", "Host 头校验未通过")),
        )
            .into_response();
    }
    let provided = headers
        .get("x-lingo-native")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let auth_ok = provided.len() == state.token.len()
        && bool::from(provided.as_bytes().ct_eq(state.token.as_bytes()));
    if !auth_ok {
        return (
            StatusCode::UNAUTHORIZED,
            Json(native_error("unauthorized", "缺少或无效的 X-Lingo-Native 凭证")),
        )
            .into_response();
    }

    let Ok(body_bytes) = axum::body::to_bytes(req.into_body(), MAX_NATIVE_REQUEST_BYTES).await
    else {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(native_error("bad_length", "请求体积超出 1 MiB 上限")),
        )
            .into_response();
    };
    let Ok(parsed) = serde_json::from_slice::<Value>(&body_bytes) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(native_error("invalid_json", "请求 JSON 解析失败")),
        )
            .into_response();
    };

    let reply = dispatch_native_request(&parsed, state.backend.as_ref());
    (StatusCode::OK, Json(reply)).into_response()
}

pub async fn start_native_control_plane(
    backend: Arc<dyn NativeControlBackend>,
) -> Result<NativeControlHandle, AppError> {
    start_native_control_plane_at(default_native_ipc_path(), backend).await
}

pub async fn start_native_control_plane_at(
    ipc_path: PathBuf,
    backend: Arc<dyn NativeControlBackend>,
) -> Result<NativeControlHandle, AppError> {
    let listener = TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
        .await
        .map_err(|e| AppError::Io(format!("启动 Native 控制面失败: {}", e)))?;
    let port = listener
        .local_addr()
        .map_err(|e| AppError::Io(e.to_string()))?
        .port();

    let mut tok_bytes = [0u8; 32];
    crate::crypto_util::random_bytes(&mut tok_bytes);
    let token = crate::crypto_util::hex_encode(&tok_bytes);

    let ipc_info = NativeIpcInfo {
        port,
        token: token.clone(),
        pid: std::process::id(),
    };
    let json_bytes = serde_json::to_vec(&ipc_info)?;
    atomic_write_bytes(&ipc_path, &json_bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&ipc_path, std::fs::Permissions::from_mode(0o600));
    }

    let state = ControlPlaneState {
        port,
        token,
        backend,
    };
    let app = Router::new()
        .route("/native", post(control_plane_handler))
        .with_state(state);

    let ct = CancellationToken::new();
    let ct_bg = ct.clone();
    let task = tokio::spawn(async move {
        let server = axum::serve(listener, app).with_graceful_shutdown(async move {
            ct_bg.cancelled().await;
        });
        let _ = server.await;
    });

    Ok(NativeControlHandle {
        port,
        ipc_path,
        ct,
        task: Some(task),
    })
}

fn forward_request_to_control_plane_at(ipc_path: &Path, req: &Value) -> Value {
    let op = req.get("op").and_then(Value::as_str).unwrap_or("");
    if req.get("v").and_then(Value::as_i64) != Some(1) {
        return native_error("version", "仅支持 Native Messaging v1 协议");
    }
    if !is_allowed_v1_native_op(op) {
        return native_error("unsupported", "智枢首版安全边界暂不支持此远程操作");
    }

    let offline_dashboard = || {
        native_ok(json!({
            "service": { "state": "offline" },
            "enforcement": "active",
            "capabilities": {},
            "projects": [],
            "connections": [],
            "policies": [],
            "plugins": [],
            "pendingCount": 0,
            "activeCalls": [],
            "lastToolCall": Value::Null,
            "ownerNotes": [],
        }))
    };

    let Ok(raw_ipc) = std::fs::read(ipc_path) else {
        return if op == "dashboard.get" {
            offline_dashboard()
        } else {
            native_error("unavailable", "智枢主程序当前未运行，请先打开智枢")
        };
    };
    let Ok(ipc) = serde_json::from_slice::<NativeIpcInfo>(&raw_ipc) else {
        return if op == "dashboard.get" {
            offline_dashboard()
        } else {
            native_error("unavailable", "本机控制通道信息不可用，请重启智枢")
        };
    };

    let body = serde_json::to_vec(req).unwrap_or_else(|_| b"{}".to_vec());
    let addr = SocketAddr::from(([127, 0, 0, 1], ipc.port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(800)) else {
        return if op == "dashboard.get" {
            offline_dashboard()
        } else {
            native_error("unavailable", "智枢主程序当前未运行，请先打开智枢")
        };
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

    let http_req = format!(
        "POST /native HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nX-Lingo-Native: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        ipc.port,
        ipc.token,
        body.len()
    );
    if stream.write_all(http_req.as_bytes()).is_err()
        || stream.write_all(&body).is_err()
        || stream.flush().is_err()
    {
        return native_error("unavailable", "与智枢本机控制面通信失败");
    }

    let mut resp_bytes = Vec::new();
    let _ = stream.take(MAX_NATIVE_REQUEST_BYTES as u64 + 8192).read_to_end(&mut resp_bytes);
    let Some(split) = resp_bytes.windows(4).position(|w| w == b"\r\n\r\n") else {
        return native_error("unavailable", "智枢控制面返回无效响应");
    };
    let head = String::from_utf8_lossy(&resp_bytes[..split]);
    let body_slice = &resp_bytes[split + 4..];
    let parsed_body = if head.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        decode_chunked_http_body(body_slice)
    } else {
        body_slice.to_vec()
    };
    serde_json::from_slice::<Value>(&parsed_body)
        .unwrap_or_else(|_| native_error("protocol", "智枢控制面响应 JSON 格式无效"))
}

fn decode_chunked_http_body(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < raw.len() {
        let Some(rel_end) = raw[pos..].windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let size_str = String::from_utf8_lossy(&raw[pos..pos + rel_end]);
        let hex_part = size_str.split(';').next().unwrap_or("").trim();
        let Ok(chunk_len) = usize::from_str_radix(hex_part, 16) else {
            break;
        };
        pos += rel_end + 2;
        if chunk_len == 0 || pos + chunk_len > raw.len() {
            break;
        }
        out.extend_from_slice(&raw[pos..pos + chunk_len]);
        pos += chunk_len + 2;
    }
    out
}

fn write_native_frame<W: Write>(writer: &mut W, reply: &Value) -> std::io::Result<()> {
    let mut payload = serde_json::to_vec(reply)
        .unwrap_or_else(|_| br#"{"v":1,"ok":false,"error":{"code":"internal","message":"serialize error"}}"#.to_vec());
    if payload.len() > MAX_NATIVE_REPLY_BYTES {
        payload = serde_json::to_vec(&native_error("too_large", "响应体超过 1 MiB 限制"))
            .unwrap_or_default();
    }
    let len = payload.len() as u32;
    writer.write_all(&len.to_le_bytes())?;
    writer.write_all(&payload)?;
    writer.flush()
}

pub fn serve_stdio_streams<R: Read, W: Write, F>(
    reader: &mut R,
    writer: &mut W,
    mut handler: F,
) -> i32
where
    F: FnMut(&Value) -> Value,
{
    loop {
        let mut hdr = [0u8; 4];
        match reader.read_exact(&mut hdr) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return 0,
            Err(_) => return 1,
        }
        let len = u32::from_le_bytes(hdr) as usize;
        if len == 0 || len > MAX_NATIVE_REQUEST_BYTES {
            let _ = write_native_frame(
                writer,
                &native_error("bad_length", "消息长度必须在 1 字节至 1 MiB 之间"),
            );
            return 1;
        }
        let mut msg = vec![0u8; len];
        if reader.read_exact(&mut msg).is_err() {
            return 1;
        }
        let parsed: Value = match serde_json::from_slice(&msg) {
            Ok(v) => v,
            Err(_) => {
                if write_native_frame(writer, &native_error("invalid_json", "请求 JSON 格式错误"))
                    .is_err()
                {
                    return 1;
                }
                continue;
            }
        };
        let reply = handler(&parsed);
        if write_native_frame(writer, &reply).is_err() {
            return 1;
        }
    }
}

#[cfg(windows)]
fn set_stdio_binary_mode() {
    extern "C" {
        fn _setmode(fd: i32, mode: i32) -> i32;
    }
    const O_BINARY: i32 = 0x8000;
    unsafe {
        let _ = _setmode(0, O_BINARY);
        let _ = _setmode(1, O_BINARY);
    }
}

pub fn run_stdio() -> i32 {
    #[cfg(windows)]
    set_stdio_binary_mode();

    let ipc_path = default_native_ipc_path();
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();
    serve_stdio_streams(&mut reader, &mut writer, |req| {
        forward_request_to_control_plane_at(&ipc_path, req)
    })
}

fn load_registrations() -> NativeHostRegistrations {
    let path = registrations_file_path();
    std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save_registrations(regs: &NativeHostRegistrations) -> Result<(), AppError> {
    let path = registrations_file_path();
    let bytes = serde_json::to_vec(regs)?;
    atomic_write_bytes(&path, &bytes)
}

fn current_exe_safe_string() -> Result<String, AppError> {
    let exe = std::env::current_exe()
        .map_err(|e| AppError::Platform(format!("无法获取当前程序路径: {}", e)))?;
    let s = exe.to_string_lossy().to_string();
    if s.contains('\n') || s.contains('\r') || s.contains('\0') {
        return Err(AppError::Security("程序路径包含非法换行符".into()));
    }
    Ok(s)
}

#[cfg(windows)]
const WINDOWS_CHROMIUM_VENDORS: [&str; 4] = [
    r"Google\Chrome",
    r"Microsoft\Edge",
    r"BraveSoftware\Brave-Browser",
    "Chromium",
];

#[cfg(windows)]
fn write_hkcu_native_host_reg(vendor: &str, manifest_path: &Path) -> Result<(), AppError> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegCreateKeyExW(
            hkey: *mut c_void,
            lp_sub_key: *const u16,
            reserved: u32,
            lp_class: *const u16,
            dw_options: u32,
            sam_desired: u32,
            lp_security_attributes: *const c_void,
            phk_result: *mut *mut c_void,
            lpdw_disposition: *mut u32,
        ) -> i32;
        fn RegSetValueExW(
            hkey: *mut c_void,
            lp_value_name: *const u16,
            reserved: u32,
            dw_type: u32,
            lp_data: *const u8,
            cb_data: u32,
        ) -> i32;
        fn RegCloseKey(hkey: *mut c_void) -> i32;
    }

    const HKEY_CURRENT_USER: usize = 0x8000_0001;
    const KEY_SET_VALUE: u32 = 0x0002;
    const KEY_WOW64_32KEY: u32 = 0x0200;
    const REG_SZ: u32 = 1;

    let subkey = format!(r"Software\{}\NativeMessagingHosts\{}", vendor, NATIVE_HOST_NAME);
    let mut subkey_u16: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
    let val_u16: Vec<u16> = manifest_path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        let mut hkey: *mut c_void = std::ptr::null_mut();
        let rc = RegCreateKeyExW(
            HKEY_CURRENT_USER as *mut c_void,
            subkey_u16.as_mut_ptr(),
            0,
            std::ptr::null(),
            0,
            KEY_SET_VALUE | KEY_WOW64_32KEY,
            std::ptr::null(),
            &mut hkey,
            std::ptr::null_mut(),
        );
        if rc != 0 {
            return Err(AppError::Platform(format!(
                "写入注册表 {} 失败 (code={})",
                subkey, rc
            )));
        }
        let cb_data = (val_u16.len() * std::mem::size_of::<u16>()) as u32;
        let rc_set = RegSetValueExW(
            hkey,
            std::ptr::null(),
            0,
            REG_SZ,
            val_u16.as_ptr().cast(),
            cb_data,
        );
        let _ = RegCloseKey(hkey);
        if rc_set != 0 {
            return Err(AppError::Platform(format!(
                "设置注册表默认值 {} 失败 (code={})",
                subkey, rc_set
            )));
        }
    }
    Ok(())
}

fn write_manifests_and_registry(
    chromium_ids: &[String],
    firefox_ids: &[String],
    exe_path: &str,
) -> Result<(), AppError> {
    #[cfg(windows)]
    {
        let host_dir = native_state_dir().join("native_host");
        if !chromium_ids.is_empty() {
            let origins: Vec<String> = chromium_ids
                .iter()
                .map(|id| format!("chrome-extension://{}/", id))
                .collect();
            let manifest = json!({
                "name": NATIVE_HOST_NAME,
                "description": "LingoHub Gemini Companion Native Messaging Host",
                "path": exe_path,
                "type": "stdio",
                "allowed_origins": origins,
            });
            let manifest_path = host_dir.join("chromium-host.json");
            atomic_write_bytes(&manifest_path, &serde_json::to_vec(&manifest)?)?;
            for vendor in WINDOWS_CHROMIUM_VENDORS {
                write_hkcu_native_host_reg(vendor, &manifest_path)?;
            }
        }
        if !firefox_ids.is_empty() {
            let manifest = json!({
                "name": NATIVE_HOST_NAME,
                "description": "LingoHub Gemini Companion Native Messaging Host",
                "path": exe_path,
                "type": "stdio",
                "allowed_extensions": firefox_ids,
            });
            let manifest_path = host_dir.join("firefox-host.json");
            atomic_write_bytes(&manifest_path, &serde_json::to_vec(&manifest)?)?;
            write_hkcu_native_host_reg("Mozilla", &manifest_path)?;
        }
        Ok(())
    }

    #[cfg(not(windows))]
    {
        let home = dirs::home_dir()
            .ok_or_else(|| AppError::Platform("无法确定用户主目录".into()))?;
        #[cfg(target_os = "macos")]
        let (firefox_dir, chromium_dirs) = {
            let app_sup = home.join("Library/Application Support");
            (
                app_sup.join("Mozilla/NativeMessagingHosts"),
                vec![
                    app_sup.join("Google/Chrome/NativeMessagingHosts"),
                    app_sup.join("Microsoft Edge/NativeMessagingHosts"),
                    app_sup.join("BraveSoftware/Brave-Browser/NativeMessagingHosts"),
                    app_sup.join("Chromium/NativeMessagingHosts"),
                ],
            )
        };
        #[cfg(not(target_os = "macos"))]
        let (firefox_dir, chromium_dirs) = {
            let cfg_home = std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".config"));
            (
                home.join(".mozilla/native-messaging-hosts"),
                vec![
                    cfg_home.join("google-chrome/NativeMessagingHosts"),
                    cfg_home.join("chromium/NativeMessagingHosts"),
                    cfg_home.join("microsoft-edge/NativeMessagingHosts"),
                    cfg_home.join("BraveSoftware/Brave-Browser/NativeMessagingHosts"),
                ],
            )
        };

        if !chromium_ids.is_empty() {
            let origins: Vec<String> = chromium_ids
                .iter()
                .map(|id| format!("chrome-extension://{}/", id))
                .collect();
            let manifest = json!({
                "name": NATIVE_HOST_NAME,
                "description": "LingoHub Gemini Companion Native Messaging Host",
                "path": exe_path,
                "type": "stdio",
                "allowed_origins": origins,
            });
            let bytes = serde_json::to_vec(&manifest)?;
            for dir in chromium_dirs {
                atomic_write_bytes(&dir.join(format!("{}.json", NATIVE_HOST_NAME)), &bytes)?;
            }
        }
        if !firefox_ids.is_empty() {
            let manifest = json!({
                "name": NATIVE_HOST_NAME,
                "description": "LingoHub Gemini Companion Native Messaging Host",
                "path": exe_path,
                "type": "stdio",
                "allowed_extensions": firefox_ids,
            });
            let bytes = serde_json::to_vec(&manifest)?;
            atomic_write_bytes(
                &firefox_dir.join(format!("{}.json", NATIVE_HOST_NAME)),
                &bytes,
            )?;
        }
        Ok(())
    }
}

pub fn register_gemini_extension_host(
    browser: &str,
    extension_id: &str,
) -> Result<HubActionResult, AppError> {
    let browser_norm = browser.trim().to_ascii_lowercase();
    let id_trim = extension_id.trim();
    let mut regs = load_registrations();

    let is_firefox = match browser_norm.as_str() {
        "firefox" | "mozilla" => true,
        "chromium" | "chrome" | "edge" | "brave" => false,
        _ => {
            return Err(AppError::Config(
                "浏览器类型仅支持 chromium 或 firefox".into(),
            ))
        }
    };

    if is_firefox {
        let target_id = if id_trim.is_empty() {
            DEFAULT_FIREFOX_EXTENSION_ID
        } else {
            id_trim
        };
        if !is_valid_firefox_extension_id(target_id) {
            return Err(AppError::Config(
                "Firefox 扩展 ID 格式无效，应为 name@domain（如 gemini-companion@lingohub.local）或 {UUID}"
                    .into(),
            ));
        }
        let mut set: BTreeSet<String> = regs.firefox_ids.into_iter().collect();
        set.insert(target_id.to_string());
        regs.firefox_ids = set.into_iter().collect();
    } else {
        if !is_valid_chromium_extension_id(id_trim) {
            return Err(AppError::Config(
                "Chromium/Edge/Brave 扩展 ID 必须为 32 位小写字母（a-p）".into(),
            ));
        }
        let mut set: BTreeSet<String> = regs.chromium_ids.into_iter().collect();
        set.insert(id_trim.to_string());
        regs.chromium_ids = set.into_iter().collect();
    }

    let exe_path = current_exe_safe_string()?;
    write_manifests_and_registry(&regs.chromium_ids, &regs.firefox_ids, &exe_path)?;
    save_registrations(&regs)?;

    Ok(HubActionResult {
        ok: true,
        message: if is_firefox {
            "[OK] 已完成 Firefox 本机通信宿主注册，请刷新 Gemini 网页即可生效！".to_string()
        } else {
            "[OK] 已完成 Chrome / Edge / Brave 本机通信宿主注册，请刷新 Gemini 网页即可生效！".to_string()
        },
        url: None,
        detail: Some(exe_path),
    })
}

/// 启动时自动校验并修复已注册浏览器的 Native Messaging 清单与注册表路径（兼容便携版移动目录）。
pub fn heal_native_host_manifests() -> Result<(), AppError> {
    let regs = load_registrations();
    if regs.chromium_ids.is_empty() && regs.firefox_ids.is_empty() {
        return Ok(());
    }
    let exe_path = current_exe_safe_string()?;
    write_manifests_and_registry(&regs.chromium_ids, &regs.firefox_ids, &exe_path)
}

pub fn locate_gemini_extension_dir() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("gemini-extension"));
            candidates.push(dir.join("智枢-Gemini网页伴侣扩展"));
            candidates.push(dir.join("resources").join("gemini-extension"));
            if let Some(p1) = dir.parent() {
                candidates.push(p1.join("gemini-extension"));
                if let Some(p2) = p1.parent() {
                    candidates.push(p2.join("gemini-extension"));
                }
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("gemini-extension"));
    }
    for c in candidates {
        if c.join("dist").join("chromium").join("manifest.json").is_file() {
            return Some(c.join("dist"));
        }
        if c.join("chromium").join("manifest.json").is_file() || c.join("manifest.json").is_file() {
            return Some(c);
        }
    }
    None
}

pub fn get_gemini_bridge_status(
    has_token: bool,
    token_masked: Option<String>,
    gemini_mcp_url: Option<String>,
    control_port: Option<u16>,
) -> GeminiBridgeStatus {
    let regs = load_registrations();
    GeminiBridgeStatus {
        has_token,
        token_masked,
        gemini_mcp_url,
        native_host_registered_chromium: !regs.chromium_ids.is_empty(),
        native_host_registered_firefox: !regs.firefox_ids.is_empty(),
        registered_chromium_ids: regs.chromium_ids,
        registered_firefox_ids: regs.firefox_ids,
        control_port,
        extension_dir: locate_gemini_extension_dir().map(|p| p.display().to_string()),
    }
}

pub fn open_gemini_extension_folder() -> Result<(), AppError> {
    let dir = locate_gemini_extension_dir().ok_or_else(|| {
        AppError::Config(
            "当前轻量版未内嵌浏览器扩展目录，请从开箱版或发布页获取「智枢-Gemini网页伴侣扩展.zip」解压后加载。"
                .into(),
        )
    })?;
    #[cfg(windows)]
    {
        std::process::Command::new("explorer.exe")
            .arg(&dir)
            .spawn()
            .map_err(|e| AppError::Io(format!("打开扩展目录失败: {}", e)))?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/bin/open")
            .arg(&dir)
            .spawn()
            .map_err(|e| AppError::Io(format!("打开扩展目录失败: {}", e)))?;
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(&dir)
            .spawn()
            .map_err(|e| AppError::Io(format!("打开扩展目录失败: {}", e)))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::approval::VerifiedApprovalFacts;
    use std::io::Cursor;
    use std::sync::Mutex;

    struct MockBackend {
        pending: Mutex<Vec<ApprovalRequest>>,
        resolved: Mutex<Vec<(String, bool)>>,
        notes: Mutex<Vec<(String, String)>>,
    }

    impl MockBackend {
        fn new(reqs: Vec<ApprovalRequest>) -> Self {
            Self {
                pending: Mutex::new(reqs),
                resolved: Mutex::new(Vec::new()),
                notes: Mutex::new(Vec::new()),
            }
        }
    }

    impl NativeControlBackend for MockBackend {
        fn dashboard_data(&self) -> Value {
            json!({
                "service": { "state": "ready" },
                "pendingCount": self.pending.lock().unwrap().len(),
            })
        }

        fn list_pending_approvals(&self) -> Vec<ApprovalRequest> {
            self.pending.lock().unwrap().clone()
        }

        fn is_hard_redline_request(&self, req: &ApprovalRequest) -> bool {
            matches!(
                req.kind,
                ApprovalKind::OAuthPairing
                    | ApprovalKind::WindowScreenshot
                    | ApprovalKind::ScriptWrite
                    | ApprovalKind::Command(RiskLevel::Red)
                    | ApprovalKind::PhoneSensitive(_)
            )
        }

        fn resolve_approval_decision(&self, id: &str, approved: bool) -> bool {
            let mut g = self.pending.lock().unwrap();
            let before = g.len();
            g.retain(|r| r.id != id);
            if g.len() < before {
                self.resolved.lock().unwrap().push((id.to_string(), approved));
                true
            } else {
                false
            }
        }

        fn stop_call(&self, id: &str) -> Result<bool, String> {
            Ok(id == "job_running")
        }

        fn enqueue_note(
            &self,
            client_tag: Option<&str>,
            text: String,
            mode: &str,
            from: &str,
        ) -> Value {
            self.notes
                .lock()
                .unwrap()
                .push((client_tag.unwrap_or("default").to_string(), text.clone()));
            json!({
                "id": "note_1",
                "client_tag": client_tag.unwrap_or("default"),
                "text": text,
                "mode": mode,
                "from": from,
            })
        }

        fn cancel_note(&self, id: &str) -> bool {
            id == "note_1"
        }
    }

    #[test]
    fn should_run_as_native_host_detects_browser_args_and_excludes_normal_files() {
        assert!(!should_run_as_native_host(&["LingoHub.exe".into()]));
        assert!(should_run_as_native_host(&[
            "LingoHub.exe".into(),
            "chrome-extension://x/".into(),
        ]));
        assert!(should_run_as_native_host(&[
            "LingoHub.exe".into(),
            "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/".into(),
            "--parent-window=1234".into(),
        ]));
        assert!(should_run_as_native_host(&[
            "LingoHub.exe".into(),
            r"C:\Users\demo\AppData\Local\LingoHub\native_host\firefox-host.json".into(),
            "gemini-companion@lingohub.local".into(),
        ]));
        assert!(should_run_as_native_host(&[
            "LingoHub".into(),
            "/Library/Application Support/Mozilla/NativeMessagingHosts/com.lingohub.gemini_host.json"
                .into(),
        ]));

        assert!(!should_run_as_native_host(&[
            "LingoHub.exe".into(),
            r"C:\project\package.json".into(),
        ]));
        assert!(!should_run_as_native_host(&[
            "LingoHub.exe".into(),
            "--autostart".into(),
        ]));
    }

    #[test]
    fn extension_id_validators_enforce_chromium_and_firefox_rules() {
        assert!(is_valid_chromium_extension_id(&"a".repeat(32)));
        assert!(is_valid_chromium_extension_id("abcdefghijklmnopponmlkjihgfedcba"));
        assert!(!is_valid_chromium_extension_id("abc"));
        assert!(!is_valid_chromium_extension_id(&"q".repeat(32)));
        assert!(!is_valid_chromium_extension_id(&"A".repeat(32)));

        assert!(is_valid_firefox_extension_id("gemini-companion@lingohub.local"));
        assert!(is_valid_firefox_extension_id("{12345678-1234-1234-1234-1234567890ab}"));
        assert!(!is_valid_firefox_extension_id("not-an-id"));
        assert!(!is_valid_firefox_extension_id("bad id@example.com"));
        assert!(!is_valid_firefox_extension_id("bad@localhost"));
    }

    #[test]
    fn stdio_frame_protocol_handles_valid_oversized_and_invalid_json() {
        let req_bytes = br#"{"v":1,"op":"dashboard.get"}"#;
        let mut input = Vec::new();
        input.extend_from_slice(&(req_bytes.len() as u32).to_le_bytes());
        input.extend_from_slice(req_bytes);

        let mut reader = Cursor::new(input);
        let mut output = Vec::new();
        let backend = MockBackend::new(Vec::new());
        let code = serve_stdio_streams(&mut reader, &mut output, |req| {
            dispatch_native_request(req, &backend)
        });
        assert_eq!(code, 0);
        let reply_len = u32::from_le_bytes(output[..4].try_into().unwrap()) as usize;
        let reply: Value = serde_json::from_slice(&output[4..4 + reply_len]).unwrap();
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["data"]["service"]["state"], "ready");

        // Reject > 1 MiB frame
        let mut big_hdr = Vec::new();
        big_hdr.extend_from_slice(&((MAX_NATIVE_REQUEST_BYTES as u32) + 1).to_le_bytes());
        let mut big_reader = Cursor::new(big_hdr);
        let mut big_out = Vec::new();
        let code_big = serve_stdio_streams(&mut big_reader, &mut big_out, |_| json!({}));
        assert_eq!(code_big, 1);
        let err_len = u32::from_le_bytes(big_out[..4].try_into().unwrap()) as usize;
        let err_val: Value = serde_json::from_slice(&big_out[4..4 + err_len]).unwrap();
        assert_eq!(err_val["error"]["code"], "bad_length");

        // Invalid JSON returns error and keeps reading
        let bad_json = b"{not-json";
        let mut mixed = Vec::new();
        mixed.extend_from_slice(&(bad_json.len() as u32).to_le_bytes());
        mixed.extend_from_slice(bad_json);
        let mut mixed_reader = Cursor::new(mixed);
        let mut mixed_out = Vec::new();
        let code_mixed = serve_stdio_streams(&mut mixed_reader, &mut mixed_out, |_| json!({}));
        assert_eq!(code_mixed, 0);
        let inv_len = u32::from_le_bytes(mixed_out[..4].try_into().unwrap()) as usize;
        let inv_val: Value = serde_json::from_slice(&mixed_out[4..4 + inv_len]).unwrap();
        assert_eq!(inv_val["error"]["code"], "invalid_json");
    }

    #[test]
    fn v1_whitelist_blocks_unsupported_ops_redlines_and_resolves_idempotently() {
        let red_req = ApprovalRequest {
            id: "apr_shot".into(),
            workspace_id: "ws-1".into(),
            kind: ApprovalKind::WindowScreenshot,
            title: "截屏".into(),
            ..Default::default()
        };
        let oauth_req = ApprovalRequest {
            id: "apr_oauth".into(),
            workspace_id: "ws-1".into(),
            kind: ApprovalKind::OAuthPairing,
            title: "OAuth".into(),
            ..Default::default()
        };
        let normal_req = ApprovalRequest {
            id: "apr_cmd".into(),
            workspace_id: "ws-1".into(),
            kind: ApprovalKind::Command(RiskLevel::Yellow),
            title: "运行测试".into(),
            allow_similar_prefix: Some("npm test".into()),
            verified_facts: VerifiedApprovalFacts {
                raw_command: Some("npm test".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        let backend = MockBackend::new(vec![red_req, oauth_req, normal_req]);

        // Unsupported op rejected
        let unsup = dispatch_native_request(
            &json!({"v": 1, "op": "policy.save", "projectId": "p", "policy": {}}),
            &backend,
        );
        assert_eq!(unsup["ok"], false);
        assert_eq!(unsup["error"]["code"], "unsupported");

        // Redline approvals cannot be approved from web
        for rid in ["apr_shot", "apr_oauth"] {
            let res = dispatch_native_request(
                &json!({"v": 1, "op": "approvals.decide", "id": rid, "decision": "allow_once"}),
                &backend,
            );
            assert_eq!(res["ok"], false);
            assert_eq!(res["error"]["code"], "redline_blocked");
        }

        // Normal approval succeeds once, then second decide returns already_decided
        let ok1 = dispatch_native_request(
            &json!({"v": 1, "op": "approvals.decide", "id": "apr_cmd", "decision": "allow_all"}),
            &backend,
        );
        assert_eq!(ok1["ok"], true);
        assert_eq!(ok1["data"]["status"], "approved");

        let dup = dispatch_native_request(
            &json!({"v": 1, "op": "approvals.decide", "id": "apr_cmd", "decision": "allow_once"}),
            &backend,
        );
        assert_eq!(dup["ok"], false);
        assert_eq!(dup["error"]["code"], "already_decided");
    }

    #[tokio::test]
    async fn control_plane_enforces_token_and_rejects_origin_header() {
        let dir = tempfile::tempdir().unwrap();
        let ipc_path = dir.path().join("native_ipc.json");
        let backend = Arc::new(MockBackend::new(Vec::new()));
        let handle = start_native_control_plane_at(ipc_path.clone(), backend)
            .await
            .unwrap();

        let ipc: NativeIpcInfo =
            serde_json::from_slice(&std::fs::read(&ipc_path).unwrap()).unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let url = format!("http://127.0.0.1:{}/native", ipc.port);

        // Missing X-Lingo-Native -> 401
        let unauth = client
            .post(&url)
            .json(&json!({"v": 1, "op": "dashboard.get"}))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

        // With Origin header -> 403 even if token is valid
        let with_origin = client
            .post(&url)
            .header("X-Lingo-Native", &ipc.token)
            .header("Origin", "https://gemini.google.com")
            .json(&json!({"v": 1, "op": "dashboard.get"}))
            .send()
            .await
            .unwrap();
        assert_eq!(with_origin.status(), reqwest::StatusCode::FORBIDDEN);

        // Valid X-Lingo-Native and no Origin -> 200
        let ok = client
            .post(&url)
            .header("X-Lingo-Native", &ipc.token)
            .json(&json!({"v": 1, "op": "dashboard.get"}))
            .send()
            .await
            .unwrap();
        assert_eq!(ok.status(), reqwest::StatusCode::OK);
        let body: Value = ok.json().await.unwrap();
        assert_eq!(body["ok"], true);
        assert_eq!(body["data"]["service"]["state"], "ready");

        handle.shutdown().await;
        assert!(!ipc_path.exists());
    }

    #[test]
    fn notes_cancel_returns_note_object_on_success_and_null_when_missing() {
        let backend = MockBackend::new(Vec::new());

        let ok = dispatch_native_request(
            &json!({"v": 1, "op": "notes.cancel", "id": "note_1"}),
            &backend,
        );
        assert_eq!(ok["ok"], true);
        assert_eq!(ok["data"]["id"], "note_1");
        assert_eq!(ok["data"]["status"], "cancelled");
        assert_eq!(
            ok["data"]["note"],
            json!({ "id": "note_1", "status": "cancelled" })
        );

        let missing = dispatch_native_request(
            &json!({"v": 1, "op": "notes.cancel", "id": "note_missing"}),
            &backend,
        );
        assert_eq!(missing["ok"], true);
        assert_eq!(missing["data"]["id"], "note_missing");
        assert_eq!(missing["data"]["status"], "not_found");
        assert_eq!(missing["data"]["note"], Value::Null);
    }

    #[test]
    fn owner_notes_in_dashboard_and_enqueue_include_queued_status_and_iso8601_created_at() {
        struct RawItemBackend;
        impl NativeControlBackend for RawItemBackend {
            fn dashboard_data(&self) -> Value {
                json!({
                    "service": { "state": "ready" },
                    "ownerNotes": [
                        {
                            "id": "note_raw_1",
                            "client_tag": "gemini",
                            "text": "请先检查边界条件",
                            "mode": "steer",
                            "from": "owner",
                            "created_at_ms": 1_700_000_000_123_u64
                        },
                        {
                            "id": "note_num_ts",
                            "client_tag": "gemini",
                            "text": "数值时间戳也应转成 ISO",
                            "mode": "note",
                            "from": "owner",
                            "createdAt": 1_700_000_000_000_u64
                        },
                        {
                            "id": "note_done",
                            "client_tag": "gemini",
                            "text": "已送达记录",
                            "mode": "note",
                            "from": "owner",
                            "status": "delivered",
                            "createdAt": "2026-12-08T10:00:00.000Z"
                        }
                    ]
                })
            }
            fn list_pending_approvals(&self) -> Vec<ApprovalRequest> {
                Vec::new()
            }
            fn is_hard_redline_request(&self, _req: &ApprovalRequest) -> bool {
                false
            }
            fn resolve_approval_decision(&self, _id: &str, _approved: bool) -> bool {
                false
            }
            fn stop_call(&self, _id: &str) -> Result<bool, String> {
                Ok(false)
            }
            fn enqueue_note(
                &self,
                client_tag: Option<&str>,
                text: String,
                mode: &str,
                from: &str,
            ) -> Value {
                json!({
                    "id": "note_enq_1",
                    "client_tag": client_tag.unwrap_or("default"),
                    "text": text,
                    "mode": mode,
                    "from": from,
                    "created_at_ms": 1_700_000_000_123_u64
                })
            }
            fn cancel_note(&self, _id: &str) -> bool {
                false
            }
        }

        let backend = RawItemBackend;
        let dash = dispatch_native_request(&json!({"v": 1, "op": "dashboard.get"}), &backend);
        assert_eq!(dash["ok"], true);
        let notes = dash["data"]["ownerNotes"].as_array().unwrap();
        assert_eq!(notes.len(), 3);
        assert_eq!(notes[0]["status"], "queued");
        assert_eq!(notes[0]["createdAt"], "2023-11-14T22:13:20.123Z");
        assert_eq!(notes[1]["status"], "queued");
        assert_eq!(notes[1]["createdAt"], "2023-11-14T22:13:20.000Z");
        assert_eq!(notes[2]["status"], "delivered");
        assert_eq!(notes[2]["createdAt"], "2026-12-08T10:00:00.000Z");

        let enq = dispatch_native_request(
            &json!({"v": 1, "op": "notes.enqueue", "text": "补充一条指令", "mode": "note"}),
            &backend,
        );
        assert_eq!(enq["ok"], true);
        assert_eq!(enq["data"]["note"]["status"], "queued");
        assert_eq!(enq["data"]["note"]["createdAt"], "2023-11-14T22:13:20.123Z");
    }

    #[test]
    fn build_approval_item_json_omits_misleading_allow_similar_options_on_web() {
        let normal_req = ApprovalRequest {
            id: "apr_cmd".into(),
            workspace_id: "ws-1".into(),
            kind: ApprovalKind::Command(RiskLevel::Yellow),
            title: "运行测试".into(),
            allow_similar_prefix: Some("npm test".into()),
            verified_facts: VerifiedApprovalFacts {
                raw_command: Some("npm test".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        let backend = MockBackend::new(vec![normal_req.clone()]);
        let item = build_approval_item_json(&normal_req, &backend);
        let opts = item["allowOptions"].as_array().unwrap();
        assert!(
            opts.is_empty(),
            "网页端仅执行单次放行，allowOptions 应为空以避免误导用户已永久放行: {:?}",
            opts
        );
    }

    #[test]
    fn owner_note_item_to_json_and_iso8601_formatter_cover_epoch_and_fallback() {
        assert_eq!(unix_ms_to_iso8601(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            unix_ms_to_iso8601(1_700_000_000_123),
            "2023-11-14T22:13:20.123Z"
        );

        let item = OwnerNoteItem {
            id: "note_abc123".into(),
            client_tag: "gemini".into(),
            text: "请只读检查".into(),
            mode: "note".into(),
            from: "owner".into(),
            created_at_ms: 1_700_000_000_123,
        };
        let normalized = owner_note_item_to_json(&item);
        assert_eq!(normalized["id"], "note_abc123");
        assert_eq!(normalized["status"], "queued");
        assert_eq!(normalized["createdAt"], "2023-11-14T22:13:20.123Z");
        assert_eq!(normalized["created_at_ms"], 1_700_000_000_123_u64);

        let backend = MockBackend::new(Vec::new());
        let enq = dispatch_native_request(
            &json!({"v": 1, "op": "notes.enqueue", "text": "无时间戳兜底测试"}),
            &backend,
        );
        assert_eq!(enq["ok"], true);
        assert_eq!(enq["data"]["note"]["status"], "queued");
        let created_at = enq["data"]["note"]["createdAt"].as_str().unwrap();
        assert!(created_at.ends_with('Z') && created_at.contains('T'));
    }

    #[cfg(feature = "private-ext")]
    #[test]
    fn sync_op_is_whitelisted_and_dispatched() {
        use crate::webquota::session::WebQuotaSessionPayload;

        assert!(is_allowed_v1_native_op("webquota.sync_session"));

        struct SyncMockBackend {
            received: Mutex<Option<WebQuotaSessionPayload>>,
        }
        impl NativeControlBackend for SyncMockBackend {
            fn dashboard_data(&self) -> Value {
                json!({})
            }
            fn list_pending_approvals(&self) -> Vec<ApprovalRequest> {
                Vec::new()
            }
            fn is_hard_redline_request(&self, _req: &ApprovalRequest) -> bool {
                false
            }
            fn resolve_approval_decision(&self, _id: &str, _approved: bool) -> bool {
                false
            }
            fn stop_call(&self, _id: &str) -> Result<bool, String> {
                Ok(false)
            }
            fn enqueue_note(
                &self,
                _client_tag: Option<&str>,
                _text: String,
                _mode: &str,
                _from: &str,
            ) -> Value {
                json!({})
            }
            fn cancel_note(&self, _id: &str) -> bool {
                false
            }
            fn sync_webquota_session(
                &self,
                payload: WebQuotaSessionPayload,
            ) -> Result<Value, String> {
                *self.received.lock().unwrap() = Some(payload);
                Ok(json!({ "ok": true, "action": "updated" }))
            }
        }

        let backend = SyncMockBackend {
            received: Mutex::new(None),
        };
        let req = json!({
            "v": 1,
            "op": "webquota.sync_session",
            "authuser": 1,
            "label": "acc1",
            "cookies": [
                {"name": "__Secure-1PSID", "value": "psid_secret", "domain": ".google.com", "path": "/"},
                {"name": "bad", "value": "x", "domain": "evil.example", "path": "/"}
            ]
        });
        let resp = dispatch_native_request(&req, &backend);
        assert_eq!(resp["ok"], true);
        assert_eq!(resp["data"]["ok"], true);
        assert_eq!(resp["data"]["action"], "updated");

        let captured = backend
            .received
            .lock()
            .unwrap()
            .clone()
            .expect("backend should receive sanitized payload");
        assert_eq!(captured.authuser, 1);
        assert_eq!(captured.label, "acc1");
        assert_eq!(captured.cookies.len(), 1);
        assert_eq!(captured.cookies[0].name, "__Secure-1PSID");

        // Missing primary session cookie -> invalid_request error
        let missing_req = json!({
            "v": 1,
            "op": "webquota.sync_session",
            "authuser": 0,
            "label": "acc0",
            "cookies": [{"name": "SID", "value": "v", "domain": ".google.com", "path": "/"}]
        });
        let err_resp = dispatch_native_request(&missing_req, &backend);
        assert_eq!(err_resp["ok"], false);
        assert_eq!(err_resp["error"]["code"], "invalid_request");
    }
}
