//! 智枢 · 网页桥（Axon Web Bridge）Native Messaging v1 宿主与独立 loopback 控制面。
//! - `should_run_as_native_host(&args)` 在 `main()` 第一行识别浏览器传入的 `argv[1]`，直入无 GUI 4 字节小端 stdio 协议。
//! - 独立 `127.0.0.1:0` 控制面令牌落盘于 `%LOCALAPPDATA%\Axon\native_ipc.json`，仅认 `X-Axon-Native` 头并拒绝任意 `Origin` 头。
//! - 控制面仅放行经白名单校验的 11 项 v1 公开操作（仪表盘/审批/中止调用/留言/套餐同步与撤销回执/非审批工作流进度与偏好选择）及按渠道启用的私有 op，硬红线审批仅允许在桌面安全弹窗中亲自批准。

use crate::config::atomic_write_bytes;
use crate::hub::HubActionResult;
use crate::mcp::owner_notes::OwnerNoteItem;
use crate::mcp::tools::workflow::{WorkflowAnswerRequest, WorkflowControlError};
use crate::monitor::{
    LimitProviderStatus, LimitWindowItem, PlanPushOutcome, PlanPushRequest, PlanRevokeAckOutcome,
    PlanRevokeAckRequest, PushPlanError,
};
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
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

pub const NATIVE_HOST_NAME: &str = "com.axon.web_bridge";
pub const DEFAULT_FIREFOX_EXTENSION_ID: &str = "web-bridge@axon.local";
pub const MAX_NATIVE_REQUEST_BYTES: usize = 1024 * 1024; // 1 MiB
pub const MAX_NATIVE_REPLY_BYTES: usize = 1024 * 1024 - 1; // < 1 MiB
const MAX_HTTP_RESPONSE_HEADER_BYTES: usize = 8 * 1024;
const MAX_HTTP_RESPONSE_BODY_BYTES: usize = MAX_NATIVE_REQUEST_BYTES;
const MAX_HTTP_CHUNKED_WIRE_OVERHEAD: usize = 64 * 1024;
const HTTP_RESPONSE_TOTAL_DEADLINE: Duration = Duration::from_secs(10);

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

pub type PrivateNativeOpFuture<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, String>> + Send + 'a>>;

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
    /// 写入网页桥扩展推送的脱敏网页套餐额度快照，返回更新时间戳（毫秒）。
    fn push_plan_quota(&self, _status: LimitProviderStatus) -> Result<u64, String> {
        Err("当前环境未启用套餐额度推送写入".to_string())
    }
    /// v2 套餐额度推送（支持 `binding_id`、`seq`、`explicit_bind` 与撤销墓碑拦截）。
    fn push_plan_quota_v2(&self, req: PlanPushRequest) -> Result<PlanPushOutcome, PushPlanError> {
        let provider_id = req.status.id.clone();
        let binding_id = req
            .binding_id
            .unwrap_or_else(|| format!("legacy-v1-{}", provider_id));
        let seq = req.seq.unwrap_or(1).max(1);
        let ts = self
            .push_plan_quota(req.status)
            .map_err(PushPlanError::InvalidRequest)?;
        Ok(PlanPushOutcome {
            binding_id,
            provider_id,
            seq,
            updated_at_ms: ts,
            evicted_provider_ids: Vec::new(),
            commit_version: 1,
        })
    }
    /// 确认网页桥扩展侧已执行停采与撤销墓碑对账回执。
    fn ack_plan_revocation(
        &self,
        _req: PlanRevokeAckRequest,
    ) -> Result<PlanRevokeAckOutcome, String> {
        Err("当前环境未启用套餐撤销回执写入".to_string())
    }
    /// 获取当前活动工作区的非审批工作流进度与待答偏好选择卡快照。
    fn workflow_get(&self) -> Result<Value, WorkflowControlError> {
        Err(WorkflowControlError::Unavailable(
            "当前环境未启用非审批工作流控制面".to_string(),
        ))
    }
    /// 提交非审批偏好选择卡答案（严格校验 UUID、version 与候选范围，绝不授予任何安全审批权限）。
    fn workflow_answer(&self, _req: WorkflowAnswerRequest) -> Result<Value, WorkflowControlError> {
        Err(WorkflowControlError::Unavailable(
            "当前环境未启用非审批工作流控制面".to_string(),
        ))
    }
    /// 取消当前工作区的待答偏好选择卡。
    fn workflow_cancel(&self, _choice_id: &str) -> Result<Value, WorkflowControlError> {
        Err(WorkflowControlError::Unavailable(
            "当前环境未启用非审批工作流控制面".to_string(),
        ))
    }
    fn handle_private_native_op(&self, _op: &str, _payload: Value) -> Result<Value, String> {
        Err("当前扩展功能未启用".to_string())
    }
    /// 异步执行私有 Native 控制面操作（默认回落到同步 `handle_private_native_op`）。
    /// 实现方覆写此方法后，Axum 控制面可直接 `.await`，严禁在 worker 上同步阻塞线程或新建 Tokio runtime。
    fn handle_private_native_op_async<'a>(
        &'a self,
        op: &'a str,
        payload: Value,
    ) -> PrivateNativeOpFuture<'a> {
        let res = self.handle_private_native_op(op, payload);
        Box::pin(async move { res })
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
/// - Firefox: `argv[1]` 为 NativeMessagingHosts 清单 `.json`（含 `com.axon.web_bridge.json` 或伴随扩展 ID `argv[2]`）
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
    if arg1.eq_ignore_ascii_case(DEFAULT_FIREFOX_EXTENSION_ID)
        || arg1.eq_ignore_ascii_case("gemini-companion@lingohub.local")
    {
        return true;
    }
    let lower = arg1.to_ascii_lowercase();
    if lower.ends_with(".json") {
        if lower.ends_with("com.axon.web_bridge.json")
            || lower.ends_with("com.lingohub.gemini_host.json")
        {
            return true;
        }
        if let Some(arg2) = args.get(2).map(|s| s.trim()) {
            if is_valid_firefox_extension_id(arg2) {
                return true;
            }
        }
        if lower.ends_with("firefox-host.json")
            && (lower.contains("axon")
                || lower.contains("lingohub")
                || lower.contains("nativemessaginghosts"))
        {
            return true;
        }
    }
    false
}

fn native_state_base_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let trimmed = local.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
    }
    dirs::data_local_dir()
        .or_else(dirs::data_dir)
        .unwrap_or_else(std::env::temp_dir)
}

fn native_state_dir() -> PathBuf {
    native_state_base_dir().join("Axon")
}

fn legacy_native_state_dir() -> PathBuf {
    native_state_base_dir().join("LingoHub")
}

pub fn default_native_ipc_path() -> PathBuf {
    native_state_dir().join("native_ipc.json")
}

fn registrations_file_path() -> PathBuf {
    native_state_dir()
        .join("native_host")
        .join("registrations.json")
}

pub(crate) fn native_error(code: &str, message: &str) -> Value {
    json!({
        "v": 1,
        "ok": false,
        "error": {
            "code": code,
            "message": message,
        }
    })
}

pub(crate) fn native_ok(data: Value) -> Value {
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
        let is_offline = map
            .get("service")
            .and_then(Value::as_object)
            .and_then(|s| s.get("state"))
            .and_then(Value::as_str)
            == Some("offline");
        if !is_offline {
            if !map.get("service").is_some_and(Value::is_object) {
                map.insert(
                    "service".to_string(),
                    json!({
                        "state": "ready",
                        "version": env!("CARGO_PKG_VERSION"),
                    }),
                );
            }
            match map.get_mut("capabilities") {
                Some(Value::Object(caps)) => {
                    caps.entry("plan_sync_v2".to_string())
                        .or_insert(Value::Bool(true));
                    caps.entry("workflow_v1".to_string())
                        .or_insert(Value::Bool(true));
                }
                _ => {
                    map.insert(
                        "capabilities".to_string(),
                        json!({
                            "plan_sync_v2": true,
                            "workflow_v1": true,
                        }),
                    );
                }
            }
            if !map.get("plan_revocations").is_some_and(Value::is_array) {
                map.insert("plan_revocations".to_string(), json!([]));
            }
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
        "connectionId": "axon-local",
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

/// 仅放行 11 项经白名单校验的 v1 公开操作及按渠道启用的私有 op。
pub fn is_allowed_v1_native_op(op: &str) -> bool {
    crate::ext::is_private_native_op(op)
        || matches!(
            op,
            "dashboard.get"
                | "approvals.list"
                | "approvals.decide"
                | "calls.stop"
                | "notes.enqueue"
                | "notes.cancel"
                | "plan_sync.push"
                | "plan_sync.ack_revoke"
                | "workflow.get"
                | "workflow.answer"
                | "workflow.cancel"
        )
}

fn sanitize_plan_push_text(raw: &str, max_chars: usize) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    cleaned.trim().chars().take(max_chars).collect()
}

fn parse_plan_sync_push_payload(
    obj: &serde_json::Map<String, Value>,
) -> Result<LimitProviderStatus, String> {
    let raw_provider_id = obj
        .get("provider_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let provider_id = raw_provider_id.to_ascii_lowercase();
    if !crate::config::is_valid_plan_provider_id(&provider_id) {
        return Err(
            "provider_id 无效：仅允许 webplan- 或 plan- 前缀（小写字母/数字/-/_，不超过 48 字符）"
                .into(),
        );
    }

    let source_host = obj
        .get("source_host")
        .and_then(Value::as_str)
        .map(|s| sanitize_plan_push_text(s, 128).to_ascii_lowercase())
        .filter(|s| !s.is_empty());

    let label = obj
        .get("label")
        .and_then(Value::as_str)
        .map(|s| sanitize_plan_push_text(s, 64))
        .filter(|s| !s.is_empty())
        .or_else(|| source_host.clone())
        .unwrap_or_else(|| provider_id.clone());

    let plan_label = obj
        .get("plan_label")
        .and_then(Value::as_str)
        .map(|s| sanitize_plan_push_text(s, 48))
        .filter(|s| !s.is_empty());

    let Some(raw_windows) = obj.get("windows").and_then(Value::as_array) else {
        return Err("缺少有效的 windows 数组".into());
    };
    if raw_windows.is_empty() || raw_windows.len() > 6 {
        return Err("windows 数量必须在 1 到 6 条之间".into());
    }

    let now_ms = crate::monitor::limits::now_unix_ms();
    let now_secs = (now_ms / 1000) as i64;
    let mut windows = Vec::with_capacity(raw_windows.len());
    for (idx, item) in raw_windows.iter().enumerate() {
        let Some(wobj) = item.as_object() else {
            return Err(format!("windows[{}] 必须为 JSON 对象", idx));
        };
        let win_label = wobj
            .get("label")
            .and_then(Value::as_str)
            .map(|s| sanitize_plan_push_text(s, 48))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("窗口 {}", idx + 1));

        let Some(raw_used) = wobj.get("used_percent").and_then(Value::as_f64) else {
            return Err(format!("windows[{}] 缺少有效的数值型 used_percent", idx));
        };
        if !raw_used.is_finite() {
            return Err(format!("windows[{}].used_percent 必须为有限数值", idx));
        }
        let used_clamped = raw_used.clamp(0.0, 100.0);
        let used_rounded = (used_clamped * 10.0).round() / 10.0;
        let rem_rounded = ((100.0 - used_clamped).clamp(0.0, 100.0) * 10.0).round() / 10.0;

        let reset_at_unix = wobj
            .get("reset_at_unix")
            .and_then(|v| v.as_i64().or_else(|| v.as_f64().filter(|f| f.is_finite()).map(|f| f as i64)))
            .and_then(|n| {
                if n <= 0 {
                    None
                } else {
                    let secs = if n > 20_000_000_000 { n / 1000 } else { n };
                    (secs <= 4_102_444_800).then_some(secs)
                }
            });

        let window_secs = wobj
            .get("window_secs")
            .and_then(|v| v.as_i64().or_else(|| v.as_f64().filter(|f| f.is_finite()).map(|f| f as i64)))
            .filter(|&s| (60..=31_622_400).contains(&s));

        let balance_text = wobj
            .get("display_value")
            .or_else(|| wobj.get("balance_text"))
            .and_then(Value::as_str)
            .map(|s| sanitize_plan_push_text(s, 64))
            .filter(|s| !s.is_empty());

        let burn_rate_per_hour = match (reset_at_unix, window_secs) {
            (Some(reset), Some(span)) if span > 0 && used_clamped > 0.0 => {
                let elapsed = now_secs - (reset - span);
                if elapsed >= 60 && !(elapsed < 300 && used_clamped < 2.0) {
                    let rate = used_clamped / (elapsed as f64 / 3600.0);
                    (rate.is_finite() && rate > 0.0).then_some((rate * 10.0).round() / 10.0)
                } else {
                    None
                }
            }
            _ => None,
        };

        windows.push(LimitWindowItem {
            label: win_label,
            used_percent: used_rounded,
            remaining_percent: rem_rounded,
            reset_at_unix,
            reset_text: crate::monitor::limits::format_reset_countdown(reset_at_unix, now_secs),
            balance_text,
            burn_rate_per_hour,
        });
    }

    let native_balance = obj
        .get("native_balance")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0 && *v <= 1_000_000_000.0);

    let native_currency = obj
        .get("native_currency")
        .and_then(Value::as_str)
        .map(|s| sanitize_plan_push_text(s, 8).to_ascii_uppercase())
        .filter(|s| matches!(s.as_str(), "USD" | "CNY"));

    let billing_mode = match obj
        .get("billing_mode")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("subscription") => "subscription".to_string(),
        Some("payg") => "payg".to_string(),
        Some("hybrid") => "hybrid".to_string(),
        Some("unlimited") => "unlimited".to_string(),
        _ => {
            if native_balance.is_some() && windows.len() == 1 && windows[0].reset_at_unix.is_none()
            {
                "payg".to_string()
            } else {
                "subscription".to_string()
            }
        }
    };

    let console_url = obj
        .get("console_url")
        .and_then(Value::as_str)
        .and_then(crate::monitor::sanitize_console_url);

    Ok(LimitProviderStatus {
        id: provider_id,
        label,
        status: "ok".to_string(),
        plan_label,
        windows,
        error_message: None,
        updated_at_ms: now_ms,
        has_credential: true,
        credential_source: "browser_push".to_string(),
        unavailable_reason: None,
        billing_mode,
        native_balance,
        native_currency,
        console_url,
        cred_fingerprint: None,
    })
}

fn parse_optional_u64_field(
    obj: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<u64>, String> {
    let Some(val) = obj.get(key) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    if let Some(n) = val.as_u64() {
        return Ok(Some(n));
    }
    if let Some(f) = val.as_f64() {
        if f.is_finite() && f >= 0.0 && f.fract() == 0.0 && f <= (u64::MAX as f64) {
            return Ok(Some(f as u64));
        }
    }
    Err(format!("{} 必须为非负整数", key))
}

fn parse_optional_string_field(
    obj: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<String>, String> {
    let Some(val) = obj.get(key) else {
        return Ok(None);
    };
    match val {
        Value::Null => Ok(None),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(trimmed.to_string()))
            }
        }
        _ => Err(format!("{} 必须为字符串", key)),
    }
}

fn parse_plan_sync_push_request(
    obj: &serde_json::Map<String, Value>,
) -> Result<PlanPushRequest, String> {
    let status = parse_plan_sync_push_payload(obj)?;
    let binding_id = parse_optional_string_field(obj, "binding_id")?;
    if let Some(ref bid) = binding_id {
        if !crate::monitor::pushed_store::is_valid_binding_id(bid) {
            return Err(
                "binding_id 格式无效：仅允许 1-64 字符的 ASCII 字母、数字、-、_".into(),
            );
        }
    }
    let seq = parse_optional_u64_field(obj, "seq")?;
    let explicit_bind = match obj.get("explicit_bind") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err("explicit_bind 必须为布尔值".into()),
    };

    let raw_origin = match parse_optional_string_field(obj, "origin")? {
        Some(o) => Some(o),
        None => parse_optional_string_field(obj, "source_origin")?,
    };
    let explicit_origin = match raw_origin {
        Some(ref raw) => Some(
            crate::monitor::pushed_store::normalize_plan_origin(Some(raw), None, None)
                .ok_or_else(|| "origin 格式无效或协议不受信任".to_string())?,
        ),
        None => None,
    };

    let source_host = obj
        .get("source_host")
        .and_then(Value::as_str)
        .and_then(crate::monitor::pushed_store::normalize_host_str);
    let origin = explicit_origin.or_else(|| {
        crate::monitor::pushed_store::normalize_plan_origin(
            None,
            status.console_url.as_deref(),
            source_host.as_deref(),
        )
    });

    Ok(PlanPushRequest {
        status,
        binding_id,
        seq,
        explicit_bind,
        origin,
        source_host,
    })
}

fn parse_plan_sync_ack_revoke_request(
    obj: &serde_json::Map<String, Value>,
) -> Result<PlanRevokeAckRequest, String> {
    let binding_id = parse_optional_string_field(obj, "binding_id")?;
    if let Some(ref bid) = binding_id {
        if !crate::monitor::pushed_store::is_valid_binding_id(bid) {
            return Err("binding_id 格式无效".into());
        }
    }
    let provider_id = parse_optional_string_field(obj, "provider_id")?
        .map(|s| s.to_ascii_lowercase());
    if let Some(ref pid) = provider_id {
        if !crate::config::is_valid_plan_provider_id(pid) {
            return Err("provider_id 格式无效".into());
        }
    }
    let origin = match parse_optional_string_field(obj, "origin")? {
        Some(raw) => Some(
            crate::monitor::pushed_store::normalize_plan_origin(Some(&raw), None, None)
                .ok_or_else(|| "origin 格式无效".to_string())?,
        ),
        None => None,
    };
    let revocation_version = parse_optional_u64_field(obj, "revocation_version")?.unwrap_or(0);
    if revocation_version == 0
        && binding_id.is_none()
        && provider_id.is_none()
        && origin.is_none()
    {
        return Err("缺少有效的 revocation_version 或绑定标识".into());
    }
    let Some(stopped) = obj.get("stopped").and_then(Value::as_bool) else {
        return Err("缺少有效的布尔型 stopped 字段".into());
    };
    let permission_state = parse_optional_string_field(obj, "permission_state")?;

    Ok(PlanRevokeAckRequest {
        binding_id,
        provider_id,
        origin,
        revocation_version,
        stopped,
        permission_state,
    })
}

fn native_push_plan_error(err: PushPlanError) -> Value {
    match err {
        PushPlanError::BindingRevoked {
            revocation_version,
            binding_id,
            provider_id,
            origin,
            message,
        } => json!({
            "v": 1,
            "ok": false,
            "error": {
                "code": "binding_revoked",
                "message": message,
                "revocation_version": revocation_version,
                "binding_id": binding_id,
                "provider_id": provider_id,
                "origin": origin,
            }
        }),
        PushPlanError::UpgradeRequired { message } => native_error("upgrade_required", &message),
        PushPlanError::StaleSequence {
            current_seq,
            incoming_seq,
            message,
        } => json!({
            "v": 1,
            "ok": false,
            "error": {
                "code": "stale_seq",
                "message": message,
                "current_seq": current_seq,
                "incoming_seq": incoming_seq,
            }
        }),
        PushPlanError::Storage(message) => native_error("storage_error", &message),
        PushPlanError::InvalidRequest(message) => native_error("invalid_request", &message),
    }
}

fn native_workflow_error(err: WorkflowControlError) -> Value {
    native_error(err.code(), &err.message())
}

fn reject_workflow_approval_bypass_fields(
    obj: &serde_json::Map<String, Value>,
) -> Result<(), WorkflowControlError> {
    const FORBIDDEN_KEYS: &[&str] = &[
        "decision",
        "approve",
        "approved",
        "allow_once",
        "allow_similar",
        "allow_all",
        "allowOptions",
        "trust_workspace",
        "trustWorkspace",
        "full_auto",
        "fullAuto",
    ];
    for key in FORBIDDEN_KEYS {
        if obj.contains_key(*key) {
            return Err(WorkflowControlError::ForbiddenField(format!(
                "非审批工作流接口严禁携带审批或提权字段 '{}'",
                key
            )));
        }
    }
    Ok(())
}

fn extract_workflow_choice_id(
    obj: &serde_json::Map<String, Value>,
) -> Result<String, WorkflowControlError> {
    let raw = obj
        .get("choiceId")
        .or_else(|| obj.get("choice_id"))
        .or_else(|| obj.get("id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            WorkflowControlError::InvalidRequest("缺少非空的 choiceId 字段".to_string())
        })?;
    crate::mcp::tools::workflow::validate_choice_uuid(raw)
}

fn parse_workflow_answer_request(
    obj: &serde_json::Map<String, Value>,
) -> Result<WorkflowAnswerRequest, WorkflowControlError> {
    reject_workflow_approval_bypass_fields(obj)?;
    let choice_id = extract_workflow_choice_id(obj)?;
    let version = parse_optional_u64_field(obj, "version")
        .map_err(WorkflowControlError::InvalidRequest)?
        .filter(|&v| v >= 1)
        .ok_or_else(|| {
            WorkflowControlError::InvalidRequest("缺少有效的正整数 version 字段".to_string())
        })?;

    let selected_raw = obj
        .get("selectedValues")
        .or_else(|| obj.get("selected_values"));
    let mut selected_values = Vec::new();
    if let Some(val) = selected_raw {
        if !val.is_null() {
            let arr = val.as_array().ok_or_else(|| {
                WorkflowControlError::InvalidRequest(
                    "selectedValues 必须为字符串数组".to_string(),
                )
            })?;
            if arr.len() > crate::mcp::tools::workflow::MAX_CHOICE_OPTIONS {
                return Err(WorkflowControlError::InvalidOption(format!(
                    "selectedValues 数量不能超过 {} 项",
                    crate::mcp::tools::workflow::MAX_CHOICE_OPTIONS
                )));
            }
            for (idx, item) in arr.iter().enumerate() {
                let s = item.as_str().ok_or_else(|| {
                    WorkflowControlError::InvalidRequest(format!(
                        "selectedValues[{}] 必须为字符串",
                        idx
                    ))
                })?;
                if s.chars().any(|c| c.is_control()) {
                    return Err(WorkflowControlError::InvalidOption(
                        "selectedValues 包含非法控制字符".to_string(),
                    ));
                }
                let trimmed = s.trim();
                if trimmed.is_empty()
                    || trimmed.chars().count() > crate::mcp::tools::workflow::MAX_OPTION_CHARS
                {
                    return Err(WorkflowControlError::InvalidOption(format!(
                        "selectedValues[{}] 必须非空且不超过 {} 个字符",
                        idx,
                        crate::mcp::tools::workflow::MAX_OPTION_CHARS
                    )));
                }
                selected_values.push(trimmed.to_string());
            }
        }
    }

    let custom_raw = obj.get("customText").or_else(|| obj.get("custom_text"));
    let custom_text = match custom_raw {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            if s.chars()
                .any(|c| c.is_control() && c != '\n' && c != '\r' && c != '\t')
            {
                return Err(WorkflowControlError::InvalidRequest(
                    "customText 包含非法控制字符".to_string(),
                ));
            }
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else if trimmed.chars().count() > crate::mcp::tools::workflow::MAX_CUSTOM_TEXT_CHARS {
                return Err(WorkflowControlError::InvalidRequest(format!(
                    "customText 长度不能超过 {} 个字符",
                    crate::mcp::tools::workflow::MAX_CUSTOM_TEXT_CHARS
                )));
            } else {
                Some(trimmed.to_string())
            }
        }
        Some(_) => {
            return Err(WorkflowControlError::InvalidRequest(
                "customText 必须为字符串".to_string(),
            ));
        }
    };

    Ok(WorkflowAnswerRequest {
        choice_id,
        version,
        selected_values,
        custom_text,
    })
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
        "plan_sync.push" => {
            let push_req = match parse_plan_sync_push_request(obj) {
                Ok(r) => r,
                Err(msg) => return native_error("invalid_request", &msg),
            };
            match backend.push_plan_quota_v2(push_req) {
                Ok(outcome) => native_ok(json!({
                    "provider_id": outcome.provider_id,
                    "updated_at_ms": outcome.updated_at_ms,
                    "binding_id": outcome.binding_id,
                    "seq": outcome.seq,
                })),
                Err(err) => native_push_plan_error(err),
            }
        }
        "plan_sync.ack_revoke" => {
            let ack_req = match parse_plan_sync_ack_revoke_request(obj) {
                Ok(r) => r,
                Err(msg) => return native_error("invalid_request", &msg),
            };
            match backend.ack_plan_revocation(ack_req) {
                Ok(out) => native_ok(json!({
                    "acknowledged": out.matched,
                    "acked": out.acked,
                    "revocation_version": out.revocation_version,
                    "stopped": out.stopped,
                    "permission_state": out.permission_state,
                })),
                Err(msg) => native_error("invalid_request", &msg),
            }
        }
        "workflow.get" => {
            if let Err(err) = reject_workflow_approval_bypass_fields(obj) {
                return native_workflow_error(err);
            }
            match backend.workflow_get() {
                Ok(data) => native_ok(data),
                Err(err) => native_workflow_error(err),
            }
        }
        "workflow.answer" => {
            let ans_req = match parse_workflow_answer_request(obj) {
                Ok(r) => r,
                Err(err) => return native_workflow_error(err),
            };
            match backend.workflow_answer(ans_req) {
                Ok(data) => native_ok(data),
                Err(err) => native_workflow_error(err),
            }
        }
        "workflow.cancel" => {
            if let Err(err) = reject_workflow_approval_bypass_fields(obj) {
                return native_workflow_error(err);
            }
            let cid = match extract_workflow_choice_id(obj) {
                Ok(id) => id,
                Err(err) => return native_workflow_error(err),
            };
            match backend.workflow_cancel(&cid) {
                Ok(data) => native_ok(data),
                Err(err) => native_workflow_error(err),
            }
        }
        other => {
            if let Some(reply) = crate::ext::dispatch_private_native_op(other, obj, req, backend) {
                return reply;
            }
            native_error("unsupported", "智枢首版安全边界暂不支持此远程操作")
        }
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

fn verify_control_plane_auth(
    headers: &HeaderMap,
    state: &ControlPlaneState,
) -> Result<(), (StatusCode, Value)> {
    if headers.contains_key(header::ORIGIN) {
        return Err((
            StatusCode::FORBIDDEN,
            native_error("forbidden_origin", "拒绝携带 Origin 头的跨域请求"),
        ));
    }
    let host_ok = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|h| is_valid_loopback_host(h, state.port));
    if !host_ok {
        return Err((
            StatusCode::FORBIDDEN,
            native_error("forbidden_host", "Host 头校验未通过"),
        ));
    }
    let provided = headers
        .get("x-axon-native")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let auth_ok = provided.len() == state.token.len()
        && bool::from(provided.as_bytes().ct_eq(state.token.as_bytes()));
    if !auth_ok {
        return Err((
            StatusCode::UNAUTHORIZED,
            native_error("unauthorized", "缺少或无效的 X-Axon-Native 凭证"),
        ));
    }
    Ok(())
}

async fn parse_control_plane_body(req: Request) -> Result<Value, (StatusCode, Value)> {
    let Ok(body_bytes) = axum::body::to_bytes(req.into_body(), MAX_NATIVE_REQUEST_BYTES).await
    else {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            native_error("bad_length", "请求体积超出 1 MiB 上限"),
        ));
    };
    serde_json::from_slice::<Value>(&body_bytes).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            native_error("invalid_json", "请求 JSON 解析失败"),
        )
    })
}

pub async fn dispatch_native_request_async(
    req: &Value,
    backend: &dyn NativeControlBackend,
) -> Value {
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
    if crate::ext::is_private_native_op(op) {
        let raw_payload = obj
            .get("payload")
            .filter(|v| v.is_object())
            .unwrap_or(req)
            .clone();
        return match backend.handle_private_native_op_async(op, raw_payload).await {
            Ok(val) => native_ok(val),
            Err(msg) => {
                if msg.contains("未启动") || msg.contains("未运行") {
                    native_error("unavailable", &msg)
                } else {
                    native_error("invalid_request", &msg)
                }
            }
        };
    }
    dispatch_native_request(req, backend)
}

async fn control_plane_handler(
    State(state): State<ControlPlaneState>,
    headers: HeaderMap,
    req: Request,
) -> impl IntoResponse {
    if let Err((status, err_body)) = verify_control_plane_auth(&headers, &state) {
        return (status, Json(err_body)).into_response();
    }
    let parsed = match parse_control_plane_body(req).await {
        Ok(v) => v,
        Err((status, err_body)) => return (status, Json(err_body)).into_response(),
    };

    let reply = dispatch_native_request_async(&parsed, state.backend.as_ref()).await;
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
        "POST /native HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nX-Axon-Native: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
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

    let deadline = Instant::now() + HTTP_RESPONSE_TOTAL_DEADLINE;
    let parsed_body = match read_http_response_body_with_limits(
        &mut stream,
        MAX_HTTP_RESPONSE_HEADER_BYTES,
        MAX_HTTP_RESPONSE_BODY_BYTES,
        deadline,
    ) {
        Ok(bytes) => bytes,
        Err(msg) => return native_error("unavailable", &msg),
    };
    serde_json::from_slice::<Value>(&parsed_body)
        .unwrap_or_else(|_| native_error("protocol", "智枢控制面响应 JSON 格式无效"))
}

fn read_chunk_strict<R: Read>(
    reader: &mut R,
    buf: &mut [u8],
    deadline: Instant,
) -> Result<usize, String> {
    loop {
        if Instant::now() > deadline {
            return Err("读取智枢控制面响应超时".to_string());
        }
        match reader.read(buf) {
            Ok(n) => return Ok(n),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) => {
                return Err(format!("读取智枢控制面响应超时: {}", e));
            }
            Err(e) => return Err(format!("读取智枢控制面响应失败: {}", e)),
        }
    }
}

fn parse_strict_content_length(raw: &str) -> Result<usize, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Err("响应 Content-Length 格式无效".to_string());
    }
    trimmed
        .parse::<usize>()
        .map_err(|_| "响应 Content-Length 数值溢出".to_string())
}

fn read_http_response_body_with_limits<R: Read>(
    reader: &mut R,
    max_header_bytes: usize,
    max_body_bytes: usize,
    deadline: Instant,
) -> Result<Vec<u8>, String> {
    let mut raw = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            if pos > max_header_bytes {
                return Err("智枢控制面响应头超出大小上限".to_string());
            }
            break pos;
        }
        if raw.len() > max_header_bytes.saturating_add(4) {
            return Err("智枢控制面响应头超出大小上限".to_string());
        }
        let n = read_chunk_strict(reader, &mut tmp, deadline)?;
        if n == 0 {
            return Err("智枢控制面响应头不完整（连接提前关闭）".to_string());
        }
        raw.extend_from_slice(&tmp[..n]);
    };

    let head_str = std::str::from_utf8(&raw[..header_end])
        .map_err(|_| "智枢控制面响应头包含非法 UTF-8 字节".to_string())?;
    let mut lines = head_str.split("\r\n");
    let status_line = lines
        .next()
        .ok_or_else(|| "智枢控制面响应缺少 HTTP 状态行".to_string())?;
    let mut status_parts = status_line.splitn(3, ' ');
    let http_ver = status_parts.next().unwrap_or("");
    let status_code = status_parts.next().unwrap_or("");
    if !matches!(http_ver, "HTTP/1.1" | "HTTP/1.0")
        || status_code.len() != 3
        || !status_code.bytes().all(|b| b.is_ascii_digit())
    {
        return Err("智枢控制面返回无效 HTTP 状态行".to_string());
    }

    let mut transfer_encodings: Vec<String> = Vec::new();
    let mut content_length: Option<usize> = None;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            return Err("智枢控制面响应头格式无效".to_string());
        };
        let key = name.trim();
        if key.is_empty() {
            return Err("智枢控制面响应头名称为空".to_string());
        }
        if key.eq_ignore_ascii_case("transfer-encoding") {
            for part in value.split(',') {
                let coding = part.trim().to_ascii_lowercase();
                if !coding.is_empty() {
                    transfer_encodings.push(coding);
                }
            }
        } else if key.eq_ignore_ascii_case("content-length") {
            for part in value.split(',') {
                let parsed = parse_strict_content_length(part)?;
                if let Some(prev) = content_length {
                    if prev != parsed {
                        return Err("智枢控制面响应包含冲突的 Content-Length 头".to_string());
                    }
                } else {
                    content_length = Some(parsed);
                }
            }
        }
    }

    // RFC 9112 §6.3: Transfer-Encoding 与 Content-Length 共存视为协议冲突
    if !transfer_encodings.is_empty() && content_length.is_some() {
        return Err("智枢控制面响应同时包含 Transfer-Encoding 与 Content-Length".to_string());
    }

    let mut body_buf = raw[header_end + 4..].to_vec();

    if !transfer_encodings.is_empty() {
        if transfer_encodings.as_slice() != ["chunked"] {
            return Err("智枢控制面响应包含不支持的 Transfer-Encoding".to_string());
        }
        let wire_cap = max_body_bytes
            .saturating_add(MAX_HTTP_CHUNKED_WIRE_OVERHEAD)
            .saturating_add(1);
        while body_buf.len() <= wire_cap {
            let n = read_chunk_strict(reader, &mut tmp, deadline)?;
            if n == 0 {
                break;
            }
            body_buf.extend_from_slice(&tmp[..n]);
        }
        if body_buf.len() > wire_cap {
            return Err("智枢控制面 chunked 响应超出传输上限".to_string());
        }
        return decode_chunked_http_body(&body_buf, max_body_bytes);
    }

    if let Some(expected_len) = content_length {
        if expected_len > max_body_bytes {
            return Err("智枢控制面响应体超出大小上限".to_string());
        }
        if body_buf.len() > expected_len {
            return Err("智枢控制面响应体超出 Content-Length 声明长度".to_string());
        }
        while body_buf.len() < expected_len {
            let need = (expected_len - body_buf.len()).min(tmp.len());
            let n = read_chunk_strict(reader, &mut tmp[..need], deadline)?;
            if n == 0 {
                return Err("智枢控制面响应体短读截断（未达到 Content-Length）".to_string());
            }
            body_buf.extend_from_slice(&tmp[..n]);
        }
        return Ok(body_buf);
    }

    // Close-delimited: 按上限 +1 字节检测超限
    let hard_cap = max_body_bytes.saturating_add(1);
    while body_buf.len() < hard_cap {
        let remain = (hard_cap - body_buf.len()).min(tmp.len());
        let n = read_chunk_strict(reader, &mut tmp[..remain], deadline)?;
        if n == 0 {
            break;
        }
        body_buf.extend_from_slice(&tmp[..n]);
    }
    if body_buf.len() > max_body_bytes {
        return Err("智枢控制面响应体超出大小上限".to_string());
    }
    Ok(body_buf)
}

fn decode_chunked_http_body(raw: &[u8], max_body_bytes: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < raw.len() {
        let Some(rel_end) = raw[pos..].windows(2).position(|w| w == b"\r\n") else {
            return Err("chunked 响应缺少块头 CRLF 终止符".to_string());
        };
        let size_line = std::str::from_utf8(&raw[pos..pos + rel_end])
            .map_err(|_| "chunked 块大小行包含非法字符".to_string())?;
        let raw_size = size_line.split(';').next().unwrap_or("");
        // RFC 9112 §7.1: chunk-size = 1*HEXDIG，仅允许分号前可选 BWS（SP/HTAB），不允许前导空白或正负号
        let hex_part = raw_size.trim_end_matches([' ', '\t']);
        if hex_part.is_empty() || !hex_part.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("chunked 块大小十六进制格式无效".to_string());
        }
        let chunk_len = usize::from_str_radix(hex_part, 16)
            .map_err(|_| "chunked 块大小数值溢出".to_string())?;
        pos += rel_end + 2;

        if chunk_len == 0 {
            // RFC 9112 §7.1: 0\r\n 后必须跟可选 trailer-section 与终结空行 \r\n
            loop {
                if pos + 2 <= raw.len() && &raw[pos..pos + 2] == b"\r\n" {
                    pos += 2;
                    if pos != raw.len() {
                        return Err("chunked 终结块后存在非法尾随数据".to_string());
                    }
                    return Ok(out);
                }
                let Some(trailer_end) = raw[pos..].windows(2).position(|w| w == b"\r\n") else {
                    return Err("chunked 终结块缺少尾部 CRLF".to_string());
                };
                if trailer_end == 0 {
                    pos += 2;
                    if pos != raw.len() {
                        return Err("chunked 终结块后存在非法尾随数据".to_string());
                    }
                    return Ok(out);
                }
                pos += trailer_end + 2;
            }
        }

        if out.len().saturating_add(chunk_len) > max_body_bytes {
            return Err("chunked 响应体超出大小上限".to_string());
        }
        let Some(data_end) = pos.checked_add(chunk_len) else {
            return Err("chunked 块偏移溢出".to_string());
        };
        let Some(frame_end) = data_end.checked_add(2) else {
            return Err("chunked 块边界偏移溢出".to_string());
        };
        if frame_end > raw.len() {
            return Err("chunked 数据块短读截断".to_string());
        }
        if &raw[data_end..frame_end] != b"\r\n" {
            return Err("chunked 数据块缺少 CRLF 边界".to_string());
        }
        out.extend_from_slice(&raw[pos..data_end]);
        pos = frame_end;
    }
    Err("chunked 响应缺少 0 终结块".to_string())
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
    if let Some(regs) = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<NativeHostRegistrations>(&bytes).ok())
    {
        return regs;
    }
    let legacy_path = legacy_native_state_dir()
        .join("native_host")
        .join("registrations.json");
    std::fs::read(&legacy_path)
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
                "description": "Axon Web Bridge Native Messaging Host",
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
                "description": "Axon Web Bridge Native Messaging Host",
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
                "description": "Axon Web Bridge Native Messaging Host",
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
                "description": "Axon Web Bridge Native Messaging Host",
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
                "Firefox 扩展 ID 格式无效，应为 name@domain（如 web-bridge@axon.local）或 {UUID}"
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
            candidates.push(dir.join("智枢-网页桥扩展"));
            candidates.push(dir.join("gemini-extension"));
            candidates.push(dir.join("智枢-Gemini网页伴侣扩展"));
            candidates.push(dir.join("resources").join("智枢-网页桥扩展"));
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
            "当前轻量版未内嵌浏览器扩展目录，请从开箱版或发布页获取「智枢-网页桥扩展.zip」解压后加载。"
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
        pushed_plans: Mutex<Vec<LimitProviderStatus>>,
    }

    impl MockBackend {
        fn new(reqs: Vec<ApprovalRequest>) -> Self {
            Self {
                pending: Mutex::new(reqs),
                resolved: Mutex::new(Vec::new()),
                notes: Mutex::new(Vec::new()),
                pushed_plans: Mutex::new(Vec::new()),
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

        fn push_plan_quota(&self, status: LimitProviderStatus) -> Result<u64, String> {
            let ts = status.updated_at_ms;
            self.pushed_plans.lock().unwrap().push(status);
            Ok(ts)
        }
    }

    #[test]
    fn should_run_as_native_host_detects_browser_args_and_excludes_normal_files() {
        assert!(!should_run_as_native_host(&["Axon.exe".into()]));
        assert!(should_run_as_native_host(&[
            "Axon.exe".into(),
            "chrome-extension://x/".into(),
        ]));
        assert!(should_run_as_native_host(&[
            "Axon.exe".into(),
            "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/".into(),
            "--parent-window=1234".into(),
        ]));
        assert!(should_run_as_native_host(&[
            "Axon.exe".into(),
            r"C:\Users\demo\AppData\Local\Axon\native_host\firefox-host.json".into(),
            "web-bridge@axon.local".into(),
        ]));
        assert!(should_run_as_native_host(&[
            "Axon".into(),
            "/Library/Application Support/Mozilla/NativeMessagingHosts/com.axon.web_bridge.json"
                .into(),
        ]));

        assert!(!should_run_as_native_host(&[
            "Axon.exe".into(),
            r"C:\project\package.json".into(),
        ]));
        assert!(!should_run_as_native_host(&[
            "Axon.exe".into(),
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

        assert!(is_valid_firefox_extension_id("web-bridge@axon.local"));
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

        // Missing X-Axon-Native -> 401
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
            .header("X-Axon-Native", &ipc.token)
            .header("Origin", "https://gemini.google.com")
            .json(&json!({"v": 1, "op": "dashboard.get"}))
            .send()
            .await
            .unwrap();
        assert_eq!(with_origin.status(), reqwest::StatusCode::FORBIDDEN);

        // Valid X-Axon-Native and no Origin -> 200
        let ok = client
            .post(&url)
            .header("X-Axon-Native", &ipc.token)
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

    #[test]
    fn plan_sync_push_accepts_valid_webplan_and_ignores_extra_sensitive_fields() {
        assert!(is_allowed_v1_native_op("plan_sync.push"));

        let backend = MockBackend::new(Vec::new());
        let long_label = format!("OpenDesign {}", "X".repeat(120));
        let long_win_label = format!("7天窗口\r\n{}", "Y".repeat(90));
        let reply = dispatch_native_request(
            &json!({
                "v": 1,
                "op": "plan_sync.push",
                "provider_id": "webplan-opendesign",
                "label": long_label,
                "source_host": "open-design.ai",
                "plan_label": "Plus",
                "billing_mode": "subscription",
                "windows": [
                    {
                        "label": long_win_label,
                        "used_percent": 65.4,
                        "reset_at_unix": 1_800_000_000_i64,
                        "window_secs": 604_800_i64,
                        "display_value": "69,200 / 200,000"
                    },
                    {
                        "label": "API 钱包",
                        "used_percent": 0.0,
                        "display_value": "$6.75"
                    }
                ],
                "native_balance": 6.75,
                "native_currency": "USD",
                "cookie": "session=TOP_SECRET_COOKIE_VALUE",
                "authorization": "Bearer sk-should-never-store",
                "token": "tok-leak-test",
                "headers": { "Cookie": "sid=999" }
            }),
            &backend,
        );
        assert_eq!(reply["v"], 1);
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["data"]["provider_id"], "webplan-opendesign");
        assert!(reply["data"]["updated_at_ms"].as_u64().unwrap_or(0) > 0);

        let stored = backend.pushed_plans.lock().unwrap();
        assert_eq!(stored.len(), 1);
        let st = &stored[0];
        assert_eq!(st.id, "webplan-opendesign");
        assert_eq!(st.status, "ok");
        assert_eq!(st.credential_source, "browser_push");
        assert!(st.has_credential);
        assert_eq!(st.plan_label.as_deref(), Some("Plus"));
        assert_eq!(st.billing_mode, "subscription");
        assert_eq!(st.native_balance, Some(6.75));
        assert_eq!(st.native_currency.as_deref(), Some("USD"));
        assert!(st.label.chars().count() <= 64);
        assert_eq!(st.windows.len(), 2);
        assert!(st.windows[0].label.chars().count() <= 48);
        assert!(!st.windows[0].label.contains('\n'));
        assert_eq!(st.windows[0].used_percent, 65.4);
        assert_eq!(st.windows[0].remaining_percent, 34.6);
        assert_eq!(st.windows[0].balance_text.as_deref(), Some("69,200 / 200,000"));

        // Verify no extra sensitive fields leaked into stored LimitProviderStatus
        let dumped = serde_json::to_string(st).unwrap();
        assert!(!dumped.contains("TOP_SECRET_COOKIE_VALUE"));
        assert!(!dumped.contains("sk-should-never-store"));
        assert!(!dumped.contains("tok-leak-test"));
        assert!(!dumped.contains("sid=999"));
    }

    #[test]
    fn plan_sync_push_rejects_builtin_ids_and_clamps_out_of_range_percent() {
        let backend = MockBackend::new(Vec::new());

        // Built-in or malformed IDs must be rejected
        for bad_id in ["claude", "codex", "dsh-prov-1", "plan-", "webplan-", "webplan-a/b"] {
            let res = dispatch_native_request(
                &json!({
                    "v": 1,
                    "op": "plan_sync.push",
                    "provider_id": bad_id,
                    "label": "Hijack",
                    "windows": [{ "label": "5h", "used_percent": 10.0 }]
                }),
                &backend,
            );
            assert_eq!(res["ok"], false, "expected rejection for {}", bad_id);
            assert_eq!(res["error"]["code"], "invalid_request");
        }

        // Empty windows or >6 windows must be rejected
        let empty_w = dispatch_native_request(
            &json!({
                "v": 1,
                "op": "plan_sync.push",
                "provider_id": "webplan-demo",
                "windows": []
            }),
            &backend,
        );
        assert_eq!(empty_w["ok"], false);
        assert_eq!(empty_w["error"]["code"], "invalid_request");

        let too_many_w = dispatch_native_request(
            &json!({
                "v": 1,
                "op": "plan_sync.push",
                "provider_id": "webplan-demo",
                "windows": [
                    { "label": "w1", "used_percent": 10.0 },
                    { "label": "w2", "used_percent": 20.0 },
                    { "label": "w3", "used_percent": 30.0 },
                    { "label": "w4", "used_percent": 40.0 },
                    { "label": "w5", "used_percent": 50.0 },
                    { "label": "w6", "used_percent": 60.0 },
                    { "label": "w7", "used_percent": 70.0 }
                ]
            }),
            &backend,
        );
        assert_eq!(too_many_w["ok"], false);
        assert_eq!(too_many_w["error"]["code"], "invalid_request");

        // Out-of-bounds used_percent must be clamped to 0.0..=100.0
        let clamped = dispatch_native_request(
            &json!({
                "v": 1,
                "op": "plan_sync.push",
                "provider_id": "webplan-clamp",
                "label": "Clamp Test",
                "windows": [
                    { "label": "Over", "used_percent": 185.7 },
                    { "label": "Under", "used_percent": -42.5 }
                ]
            }),
            &backend,
        );
        assert_eq!(clamped["ok"], true);
        let stored = backend.pushed_plans.lock().unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].windows[0].used_percent, 100.0);
        assert_eq!(stored[0].windows[0].remaining_percent, 0.0);
        assert_eq!(stored[0].windows[1].used_percent, 0.0);
        assert_eq!(stored[0].windows[1].remaining_percent, 100.0);
    }

    #[test]
    fn plan_sync_push_sanitizes_console_url_and_strips_sensitive_query() {
        let backend = MockBackend::new(Vec::new());

        let ok_reply = dispatch_native_request(
            &json!({
                "v": 1,
                "op": "plan_sync.push",
                "provider_id": "webplan-od-url",
                "label": "OpenDesign",
                "console_url": "https://open-design.ai/cloud/dashboard?workspaceId=abc&token=secret",
                "windows": [{ "label": "7天窗口", "used_percent": 30.0 }]
            }),
            &backend,
        );
        assert_eq!(ok_reply["ok"], true);

        let xss_reply = dispatch_native_request(
            &json!({
                "v": 1,
                "op": "plan_sync.push",
                "provider_id": "webplan-xss-url",
                "label": "XSS Test",
                "console_url": "javascript:alert(1)",
                "windows": [{ "label": "5h", "used_percent": 10.0 }]
            }),
            &backend,
        );
        assert_eq!(xss_reply["ok"], true);

        let local_reply = dispatch_native_request(
            &json!({
                "v": 1,
                "op": "plan_sync.push",
                "provider_id": "plan-local-relay",
                "label": "Local Relay",
                "console_url": "http://127.0.0.1:3000/panel?api_key=leak&tab=usage",
                "windows": [{ "label": "余额", "used_percent": 20.0 }]
            }),
            &backend,
        );
        assert_eq!(local_reply["ok"], true);

        let stored = backend.pushed_plans.lock().unwrap();
        assert_eq!(stored.len(), 3);
        assert_eq!(
            stored[0].console_url.as_deref(),
            Some("https://open-design.ai/cloud/dashboard?workspaceId=abc")
        );
        assert_eq!(stored[1].console_url, None);
        assert_eq!(
            stored[2].console_url.as_deref(),
            Some("http://127.0.0.1:3000/panel?tab=usage")
        );
    }

    #[test]
    fn r3_bidirectional_revocation_capability_rebind_seq_and_legacy_rejection_end_to_end() {
        struct StoreBackedNativeBackend {
            engine: crate::monitor::MonitorEngine,
        }

        impl NativeControlBackend for StoreBackedNativeBackend {
            fn dashboard_data(&self) -> Value {
                json!({
                    "service": { "state": "ready" },
                    "capabilities": { "plan_sync_v2": true },
                    "plan_revocations": self.engine.list_pending_plan_revocations(),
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
                _client_tag: Option<&str>,
                text: String,
                mode: &str,
                from: &str,
            ) -> Value {
                json!({ "id": "n1", "text": text, "mode": mode, "from": from })
            }
            fn cancel_note(&self, _id: &str) -> bool {
                false
            }
            fn push_plan_quota_v2(
                &self,
                req: PlanPushRequest,
            ) -> Result<PlanPushOutcome, PushPlanError> {
                self.engine.push_plan_quota_with_meta(req).map(|(o, _)| o)
            }
            fn ack_plan_revocation(
                &self,
                req: PlanRevokeAckRequest,
            ) -> Result<PlanRevokeAckOutcome, String> {
                self.engine.ack_plan_revocation(req)
            }
        }

        // Verify all 11 public v1 ops remain allowed
        for op in [
            "dashboard.get",
            "approvals.list",
            "approvals.decide",
            "calls.stop",
            "notes.enqueue",
            "notes.cancel",
            "plan_sync.push",
            "plan_sync.ack_revoke",
            "workflow.get",
            "workflow.answer",
            "workflow.cancel",
        ] {
            assert!(is_allowed_v1_native_op(op), "expected allowed op: {}", op);
        }

        let backend = StoreBackedNativeBackend {
            engine: crate::monitor::MonitorEngine::new_in_memory(crate::config::CurrencyCode::CNY),
        };

        // 1. dashboard.get exposes capabilities.plan_sync_v2 = true and empty plan_revocations
        let dash0 = dispatch_native_request(&json!({"v": 1, "op": "dashboard.get"}), &backend);
        assert_eq!(dash0["ok"], true);
        assert_eq!(dash0["data"]["capabilities"]["plan_sync_v2"], true);
        assert_eq!(dash0["data"]["plan_revocations"], json!([]));

        // 2. Ordinary push with uncreated binding_id (explicit_bind = false) cannot create authorization
        let unauth_push = dispatch_native_request(
            &json!({
                "v": 1,
                "op": "plan_sync.push",
                "provider_id": "webplan-od",
                "label": "OpenDesign",
                "source_host": "open-design.ai",
                "console_url": "https://open-design.ai/cloud/dashboard",
                "binding_id": "bind_never_created",
                "seq": 1,
                "explicit_bind": false,
                "windows": [{ "label": "7d", "used_percent": 20.0 }]
            }),
            &backend,
        );
        assert_eq!(unauth_push["ok"], false);

        // 3. Explicit bind issues desktop binding_id `b1`, accepts monotonic seq, rejects stale seq
        let bind1 = dispatch_native_request(
            &json!({
                "v": 1,
                "op": "plan_sync.push",
                "provider_id": "webplan-od",
                "label": "OpenDesign",
                "source_host": "open-design.ai",
                "console_url": "https://open-design.ai/cloud/dashboard",
                "seq": 2,
                "explicit_bind": true,
                "windows": [{ "label": "7d", "used_percent": 25.0 }]
            }),
            &backend,
        );
        assert_eq!(bind1["ok"], true);
        let b1 = bind1["data"]["binding_id"]
            .as_str()
            .expect("binding_id issued")
            .to_string();
        assert!(!b1.is_empty());
        assert_eq!(bind1["data"]["seq"], 2);

        let stale_seq = dispatch_native_request(
            &json!({
                "v": 1,
                "op": "plan_sync.push",
                "provider_id": "webplan-od",
                "label": "OpenDesign",
                "source_host": "open-design.ai",
                "binding_id": b1,
                "seq": 1,
                "windows": [{ "label": "7d", "used_percent": 10.0 }]
            }),
            &backend,
        );
        assert_eq!(stale_seq["ok"], false);
        assert_eq!(stale_seq["error"]["code"], "stale_seq");

        // 4. Legacy push without binding_id cannot overwrite an active v2 binding
        let v1_conflict = dispatch_native_request(
            &json!({
                "v": 1,
                "op": "plan_sync.push",
                "provider_id": "webplan-od",
                "label": "OpenDesign Old",
                "source_host": "open-design.ai",
                "windows": [{ "label": "7d", "used_percent": 50.0 }]
            }),
            &backend,
        );
        assert_eq!(v1_conflict["ok"], false);
        assert_eq!(v1_conflict["error"]["code"], "upgrade_required");

        // 5. Desktop deletes webplan-od -> dashboard.get publishes revocation notice (revocation_version = 1)
        backend
            .engine
            .revoke_pushed_plan_binding("webplan-od", Some(&b1), None)
            .expect("desktop revoke");

        let dash1 = dispatch_native_request(&json!({"v": 1, "op": "dashboard.get"}), &backend);
        let revs = dash1["data"]["plan_revocations"].as_array().unwrap();
        assert_eq!(revs.len(), 1);
        assert_eq!(revs[0]["binding_id"], b1);
        assert_eq!(revs[0]["provider_id"], "webplan-od");
        assert_eq!(revs[0]["origin"], "https://open-design.ai");
        assert_eq!(revs[0]["revocation_version"], 1);

        // 6. Both v2 ordinary push (`binding_id = b1`) AND legacy push (no `binding_id`) are rejected with `binding_revoked`!
        let push_revoked_v2 = dispatch_native_request(
            &json!({
                "v": 1,
                "op": "plan_sync.push",
                "provider_id": "webplan-od",
                "label": "OpenDesign",
                "source_host": "open-design.ai",
                "binding_id": b1,
                "seq": 3,
                "windows": [{ "label": "7d", "used_percent": 30.0 }]
            }),
            &backend,
        );
        assert_eq!(push_revoked_v2["ok"], false);
        assert_eq!(push_revoked_v2["error"]["code"], "binding_revoked");
        assert_eq!(push_revoked_v2["error"]["revocation_version"], 1);
        assert_eq!(push_revoked_v2["error"]["binding_id"], b1);

        let push_revoked_legacy = dispatch_native_request(
            &json!({
                "v": 1,
                "op": "plan_sync.push",
                "provider_id": "webplan-od",
                "label": "OpenDesign",
                "source_host": "open-design.ai",
                "windows": [{ "label": "7d", "used_percent": 30.0 }]
            }),
            &backend,
        );
        assert_eq!(push_revoked_legacy["ok"], false);
        assert_eq!(push_revoked_legacy["error"]["code"], "binding_revoked");
        assert_eq!(push_revoked_legacy["error"]["revocation_version"], 1);
        assert!(push_revoked_legacy["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("升级"));

        // 7. ack_revoke with stopped=false keeps notice pending; stopped=true clears pending list while tombstone still blocks b1!
        let ack_partial = dispatch_native_request(
            &json!({
                "v": 1,
                "op": "plan_sync.ack_revoke",
                "binding_id": b1,
                "provider_id": "webplan-od",
                "origin": "https://open-design.ai",
                "revocation_version": 1,
                "stopped": false,
                "permission_state": "retained"
            }),
            &backend,
        );
        assert_eq!(ack_partial["ok"], true);
        assert_eq!(ack_partial["data"]["acked"], false);
        assert_eq!(backend.engine.list_pending_plan_revocations().len(), 1);

        let ack_done = dispatch_native_request(
            &json!({
                "v": 1,
                "op": "plan_sync.ack_revoke",
                "binding_id": b1,
                "provider_id": "webplan-od",
                "origin": "https://open-design.ai",
                "revocation_version": 1,
                "stopped": true,
                "permission_state": "removed"
            }),
            &backend,
        );
        assert_eq!(ack_done["ok"], true);
        assert_eq!(ack_done["data"]["acknowledged"], true);
        assert_eq!(ack_done["data"]["acked"], true);
        assert!(backend.engine.list_pending_plan_revocations().is_empty());

        // 8. Explicit rebind (`explicit_bind: true`) mints a brand-new `b2 != b1`, and late ack for `b1` never harms `b2`!
        let bind2 = dispatch_native_request(
            &json!({
                "v": 1,
                "op": "plan_sync.push",
                "provider_id": "webplan-od",
                "label": "OpenDesign Rebound",
                "source_host": "open-design.ai",
                "console_url": "https://open-design.ai/cloud/dashboard",
                "binding_id": b1,
                "seq": 1,
                "explicit_bind": true,
                "windows": [{ "label": "7d", "used_percent": 12.0 }]
            }),
            &backend,
        );
        assert_eq!(bind2["ok"], true);
        let b2 = bind2["data"]["binding_id"].as_str().unwrap().to_string();
        assert_ne!(b2, b1);

        let late_ack = dispatch_native_request(
            &json!({
                "v": 1,
                "op": "plan_sync.ack_revoke",
                "binding_id": b1,
                "revocation_version": 1,
                "stopped": true,
                "permission_state": "removed"
            }),
            &backend,
        );
        assert_eq!(late_ack["ok"], true);

        let update_b2 = dispatch_native_request(
            &json!({
                "v": 1,
                "op": "plan_sync.push",
                "provider_id": "webplan-od",
                "label": "OpenDesign Rebound",
                "source_host": "open-design.ai",
                "binding_id": b2,
                "seq": 2,
                "windows": [{ "label": "7d", "used_percent": 15.0 }]
            }),
            &backend,
        );
        assert_eq!(update_b2["ok"], true);
    }

    #[test]
    fn rfc9112_chunked_decodes_multi_chunk_extensions_and_trailers() {
        let raw_http = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Content-Type: application/json\r\n",
            "Transfer-Encoding: chunked\r\n",
            "\r\n",
            "7;ext=1\r\n{\"v\":1,\r\n",
            "A\r\n\"ok\":true}\r\n",
            "0\r\n",
            "X-Trailer: done\r\n",
            "\r\n"
        );
        let mut cursor = Cursor::new(raw_http.as_bytes());
        let body = read_http_response_body_with_limits(
            &mut cursor,
            MAX_HTTP_RESPONSE_HEADER_BYTES,
            1024,
            Instant::now() + Duration::from_secs(5),
        )
        .expect("valid chunked response with trailer should succeed");
        let parsed: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(parsed["v"], 1);
        assert_eq!(parsed["ok"], true);
    }

    #[test]
    fn rfc9112_rejects_short_read_missing_zero_chunk_and_complete_json_with_truncated_transport() {
        let deadline = Instant::now() + Duration::from_secs(5);

        // 1. Short read inside chunk payload
        let short_chunk = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n10\r\n{\"ok\":true}";
        assert!(read_http_response_body_with_limits(
            &mut Cursor::new(&short_chunk[..]),
            MAX_HTTP_RESPONSE_HEADER_BYTES,
            1024,
            deadline
        )
        .is_err());

        // 2. Complete valid JSON in chunk 1, but missing 0\r\n\r\n terminating chunk!
        let complete_json_no_zero =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n11\r\n{\"v\":1,\"ok\":true}\r\n";
        assert!(
            read_http_response_body_with_limits(
                &mut Cursor::new(&complete_json_no_zero[..]),
                MAX_HTTP_RESPONSE_HEADER_BYTES,
                1024,
                deadline
            )
            .is_err(),
            "valid JSON without terminating 0 chunk must be rejected as transport error"
        );

        // 3. Zero chunk present, but missing final trailing \r\n
        let missing_final_crlf =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n11\r\n{\"v\":1,\"ok\":true}\r\n0\r\n";
        assert!(read_http_response_body_with_limits(
            &mut Cursor::new(&missing_final_crlf[..]),
            MAX_HTTP_RESPONSE_HEADER_BYTES,
            1024,
            deadline
        )
        .is_err());

        // 4. Content-Length short read
        let cl_short = b"HTTP/1.1 200 OK\r\nContent-Length: 20\r\n\r\n{\"v\":1,\"ok\":true}";
        assert!(read_http_response_body_with_limits(
            &mut Cursor::new(&cl_short[..]),
            MAX_HTTP_RESPONSE_HEADER_BYTES,
            1024,
            deadline
        )
        .is_err());
    }

    #[test]
    fn rfc9112_rejects_oversized_body_by_one_byte_and_header_conflicts() {
        let deadline = Instant::now() + Duration::from_secs(5);
        let limit = 16usize;

        // 1. Close-delimited body exceeding limit by +1 byte
        let over_close = format!("HTTP/1.1 200 OK\r\n\r\n{}", "a".repeat(limit + 1));
        assert!(read_http_response_body_with_limits(
            &mut Cursor::new(over_close.as_bytes()),
            MAX_HTTP_RESPONSE_HEADER_BYTES,
            limit,
            deadline
        )
        .is_err());

        // 2. Chunked decoded body exceeding limit by +1 byte
        let over_chunk = format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{}\r\n0\r\n\r\n",
            limit + 1,
            "b".repeat(limit + 1)
        );
        assert!(read_http_response_body_with_limits(
            &mut Cursor::new(over_chunk.as_bytes()),
            MAX_HTTP_RESPONSE_HEADER_BYTES,
            limit,
            deadline
        )
        .is_err());

        // 3. Transfer-Encoding + Content-Length conflict (RFC 9112 §6.3)
        let conflict = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Length: 17\r\n\r\n11\r\n{\"v\":1,\"ok\":true}\r\n0\r\n\r\n";
        assert!(read_http_response_body_with_limits(
            &mut Cursor::new(&conflict[..]),
            MAX_HTTP_RESPONSE_HEADER_BYTES,
            1024,
            deadline
        )
        .is_err());
    }

    #[test]
    fn rfc9112_propagates_stream_io_and_timeout_errors_strictly() {
        struct FailAfterHeadReader {
            head: Cursor<&'static [u8]>,
            err_kind: std::io::ErrorKind,
        }
        impl Read for FailAfterHeadReader {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = self.head.read(buf)?;
                if n > 0 {
                    return Ok(n);
                }
                Err(std::io::Error::new(self.err_kind, "simulated stream error"))
            }
        }

        let mut timeout_reader = FailAfterHeadReader {
            head: Cursor::new(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n11\r\n{\"v\":1,\"ok\":true}\r\n"),
            err_kind: std::io::ErrorKind::TimedOut,
        };
        let err = read_http_response_body_with_limits(
            &mut timeout_reader,
            MAX_HTTP_RESPONSE_HEADER_BYTES,
            1024,
            Instant::now() + Duration::from_secs(5),
        )
        .expect_err("timeout error must not be swallowed");
        assert!(err.contains("超时"), "unexpected error message: {}", err);

        let mut reset_reader = FailAfterHeadReader {
            head: Cursor::new(b"HTTP/1.1 200 OK\r\n\r\n{\"v\":1,\"ok\":true}"),
            err_kind: std::io::ErrorKind::ConnectionReset,
        };
        let err2 = read_http_response_body_with_limits(
            &mut reset_reader,
            MAX_HTTP_RESPONSE_HEADER_BYTES,
            1024,
            Instant::now() + Duration::from_secs(5),
        )
        .expect_err("connection reset error must not be swallowed even after valid JSON");
        assert!(err2.contains("失败"), "unexpected error message: {}", err2);
    }

    #[cfg(feature = "private-ext")]
    #[tokio::test(flavor = "current_thread")]
    async fn control_plane_async_private_op_does_not_block_dashboard_or_approvals() {
        struct SlowAsyncPrivateBackend {
            started: Arc<tokio::sync::Notify>,
            release: Arc<tokio::sync::Notify>,
        }
        impl NativeControlBackend for SlowAsyncPrivateBackend {
            fn dashboard_data(&self) -> Value {
                json!({ "service": { "state": "ready" }, "pendingCount": 0 })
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
            fn handle_private_native_op_async<'a>(
                &'a self,
                op: &'a str,
                _payload: Value,
            ) -> PrivateNativeOpFuture<'a> {
                let started = Arc::clone(&self.started);
                let release = Arc::clone(&self.release);
                let op_name = op.to_string();
                Box::pin(async move {
                    assert_eq!(op_name, "webquota.sync_session");
                    started.notify_one();
                    release.notified().await;
                    Ok(json!({ "ok": true, "action": "updated" }))
                })
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let ipc_path = dir.path().join("native_ipc.json");
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let backend = Arc::new(SlowAsyncPrivateBackend {
            started: Arc::clone(&started),
            release: Arc::clone(&release),
        });
        let handle = start_native_control_plane_at(ipc_path.clone(), backend)
            .await
            .unwrap();

        let ipc: NativeIpcInfo =
            serde_json::from_slice(&std::fs::read(&ipc_path).unwrap()).unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let url = format!("http://127.0.0.1:{}/native", ipc.port);

        let sync_client = client.clone();
        let sync_url = url.clone();
        let sync_token = ipc.token.clone();
        let sync_task = tokio::spawn(async move {
            sync_client
                .post(&sync_url)
                .header("X-Axon-Native", &sync_token)
                .json(&json!({
                    "v": 1,
                    "op": "webquota.sync_session",
                    "authuser": 0,
                    "label": "acc0",
                    "cookies": [
                        {"name": "__Secure-1PSID", "value": "v", "domain": ".google.com", "path": "/"}
                    ]
                }))
                .send()
                .await
                .unwrap()
                .json::<Value>()
                .await
                .unwrap()
        });

        // Wait until the slow async private op is actively suspended inside Axum
        tokio::time::timeout(Duration::from_secs(2), started.notified())
            .await
            .expect("webquota.sync_session should start promptly");

        // On a current_thread runtime, both dashboard.get and approvals.list MUST respond immediately
        let dash = tokio::time::timeout(
            Duration::from_millis(500),
            client
                .post(&url)
                .header("X-Axon-Native", &ipc.token)
                .json(&json!({"v": 1, "op": "dashboard.get"}))
                .send(),
        )
        .await
        .expect("dashboard.get must not be blocked by in-flight webquota.sync_session")
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
        assert_eq!(dash["ok"], true);

        let approvals = tokio::time::timeout(
            Duration::from_millis(500),
            client
                .post(&url)
                .header("X-Axon-Native", &ipc.token)
                .json(&json!({"v": 1, "op": "approvals.list"}))
                .send(),
        )
        .await
        .expect("approvals.list must not be blocked by in-flight webquota.sync_session")
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
        assert_eq!(approvals["ok"], true);

        // Release the suspended private op and confirm it finishes cleanly
        release.notify_one();
        let sync_resp = tokio::time::timeout(Duration::from_secs(2), sync_task)
            .await
            .expect("sync task should finish after release")
            .unwrap();
        assert_eq!(sync_resp["ok"], true);
        assert_eq!(sync_resp["data"]["action"], "updated");

        handle.shutdown().await;
    }

    #[test]
    fn workflow_native_ops_validate_uuid_version_options_and_reject_approval_bypass_fields() {
        use crate::mcp::tools::workflow::{AskUserChoiceArgs, WorkflowActiveContext, WorkflowStore};
        use crate::security::path_guard::PathGuard;

        struct WorkflowTestBackend {
            store: WorkflowStore,
            ctx: WorkflowActiveContext,
        }

        impl NativeControlBackend for WorkflowTestBackend {
            fn dashboard_data(&self) -> Value {
                json!({ "service": { "state": "ready" } })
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
                text: String,
                mode: &str,
                from: &str,
            ) -> Value {
                json!({ "id": "n1", "text": text, "mode": mode, "from": from })
            }
            fn cancel_note(&self, _id: &str) -> bool {
                false
            }
            fn workflow_get(&self) -> Result<Value, WorkflowControlError> {
                Ok(self.store.snapshot_for_control_plane(&self.ctx))
            }
            fn workflow_answer(
                &self,
                req: WorkflowAnswerRequest,
            ) -> Result<Value, WorkflowControlError> {
                self.store.answer_from_control_plane(req, &self.ctx)
            }
            fn workflow_cancel(&self, choice_id: &str) -> Result<Value, WorkflowControlError> {
                self.store.cancel_from_control_plane(choice_id, &self.ctx)
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let guard = Arc::new(PathGuard::new(dir.path()).unwrap());
        let backend = WorkflowTestBackend {
            store: WorkflowStore::new(),
            ctx: WorkflowActiveContext {
                workspace_id: "ws-nh-1".into(),
                workspace_gen: 1,
                path_guard: guard,
                is_trusted: false,
                is_full_auto: false,
                read_only: false,
                kill_switched: false,
            },
        };

        assert!(is_allowed_v1_native_op("workflow.get"));
        assert!(is_allowed_v1_native_op("workflow.answer"));
        assert!(is_allowed_v1_native_op("workflow.cancel"));

        // Dashboard capability advertises workflow_v1
        let dash = dispatch_native_request(&json!({"v": 1, "op": "dashboard.get"}), &backend);
        assert_eq!(dash["data"]["capabilities"]["workflow_v1"], true);

        let (created, _, _) = backend
            .store
            .create_or_get_choice(
                "gemini",
                &backend.ctx,
                &AskUserChoiceArgs {
                    action: None,
                    operation_id: Some("op-nh-choice-1".into()),
                    choice_id: None,
                    title: Some("布局选择".into()),
                    question: Some("请选择卡片密度".into()),
                    options: Some(vec!["紧凑".into(), "标准".into()]),
                    multi_select: Some(false),
                    allow_custom: Some(true),
                    wait_secs: None,
                },
            )
            .unwrap();
        let cid = created["choiceId"].as_str().unwrap().to_string();

        // Invalid non-UUID choiceId rejected on workflow.answer and workflow.cancel
        let bad_uuid = dispatch_native_request(
            &json!({
                "v": 1,
                "op": "workflow.answer",
                "choiceId": "not-a-uuid",
                "version": 1,
                "selectedValues": ["紧凑"]
            }),
            &backend,
        );
        assert_eq!(bad_uuid["ok"], false);
        assert_eq!(bad_uuid["error"]["code"], "invalid_request");

        // Missing or zero version rejected
        let bad_ver = dispatch_native_request(
            &json!({
                "v": 1,
                "op": "workflow.answer",
                "choiceId": cid,
                "version": 0,
                "selectedValues": ["紧凑"]
            }),
            &backend,
        );
        assert_eq!(bad_ver["ok"], false);
        assert_eq!(bad_ver["error"]["code"], "invalid_request");

        // Forbidden approval-bypass fields rejected across workflow ops
        for forbidden_key in ["decision", "approve", "allow_all", "trust_workspace", "full_auto"] {
            let mut body = serde_json::Map::new();
            body.insert("v".into(), json!(1));
            body.insert("op".into(), json!("workflow.get"));
            body.insert(forbidden_key.into(), json!(true));
            let rej = dispatch_native_request(&Value::Object(body), &backend);
            assert_eq!(rej["ok"], false);
            assert_eq!(rej["error"]["code"], "forbidden_field");
        }

        // Cancel a second card cleanly and verify idempotent cancel replay
        let (created2, _, _) = backend
            .store
            .create_or_get_choice(
                "gemini",
                &backend.ctx,
                &AskUserChoiceArgs {
                    action: None,
                    operation_id: Some("op-nh-choice-2".into()),
                    choice_id: None,
                    title: None,
                    question: Some("要取消的偏好卡".into()),
                    options: Some(vec!["A".into(), "B".into()]),
                    multi_select: None,
                    allow_custom: None,
                    wait_secs: None,
                },
            )
            .unwrap();
        let cid2 = created2["choiceId"].as_str().unwrap().to_string();

        let can1 = dispatch_native_request(
            &json!({"v": 1, "op": "workflow.cancel", "choiceId": cid2}),
            &backend,
        );
        assert_eq!(can1["ok"], true);
        assert_eq!(can1["data"]["status"], "cancelled");
        assert_eq!(can1["data"]["idempotentReplay"], false);

        let can2 = dispatch_native_request(
            &json!({"v": 1, "op": "workflow.cancel", "choiceId": cid2}),
            &backend,
        );
        assert_eq!(can2["ok"], true);
        assert_eq!(can2["data"]["idempotentReplay"], true);
    }
}
