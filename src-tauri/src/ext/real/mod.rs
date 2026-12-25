//! `private-ext` 真实私有能力实现（由 `crate::ext` 单一门面导出）。

pub(super) mod cmd_env_shield;
pub(super) mod cmd_webquota;
mod engines;
pub mod env_shield;
mod ipc;
#[cfg(feature = "personal-gateways")]
mod services;
#[cfg(not(feature = "personal-gateways"))]
mod services_stub;

pub(crate) use engines::{collect_private_engines, upgrade_private_engine};
pub(crate) use ipc::dispatch_ipc;
#[cfg(feature = "personal-gateways")]
pub(crate) use services::{
    beginner_private_service_presets, default_private_hub_services,
    detect_private_service_executable, is_private_hub_action, private_remote_tool_aliases,
    private_service_process_hints, private_service_short_name, try_handle_private_ball_action,
    try_run_private_hub_service_action,
};
#[cfg(not(feature = "personal-gateways"))]
pub(crate) use services_stub::{
    beginner_private_service_presets, default_private_hub_services,
    detect_private_service_executable, is_private_hub_action, private_remote_tool_aliases,
    private_service_process_hints, private_service_short_name, try_handle_private_ball_action,
    try_run_private_hub_service_action,
};

pub(crate) fn validate_adb_serial_token(raw: &str) -> Result<String, crate::AppError> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 80 || s.starts_with('-') {
        return Err(crate::AppError::Config("手机序列号格式无效".into()));
    }
    if !s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '-' | '_'))
    {
        return Err(crate::AppError::Security("手机序列号包含非法字符".into()));
    }
    Ok(s.to_string())
}

use crate::config::TunnelKind;
use crate::native_host::{native_error, native_ok, NativeControlBackend};
use crate::state::AppRuntimeState;
use crate::tunnel::TunnelState;
use serde_json::{Map, Value};
use std::sync::Arc;
use tauri::{AppHandle, Emitter};
use tokio::sync::watch;

pub(crate) fn setup_private_hooks(app: &AppHandle, state: &Arc<AppRuntimeState>) {
    let app_handle_for_shield = app.clone();
    state.env_shield.watchdog().set_trip_hook(move |ch, reason| {
        let _ = app_handle_for_shield.emit(
            "env-shield-tripped",
            serde_json::json!({ "channel_id": ch, "reason": reason }),
        );
    });
}

pub(crate) fn spawn_private_autostart(
    state: Arc<AppRuntimeState>,
    stop_rx: watch::Receiver<bool>,
) {
    tauri::async_runtime::spawn(async move {
        if *stop_rx.borrow() {
            return;
        }
        let (wq_cfg, cf_only) = {
            let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
            (
                cfg.webquota.clone(),
                cfg.tunnel_kind == TunnelKind::Cloudflare && !cfg.cf_named_tunnel,
            )
        };
        if !wq_cfg.enabled {
            return;
        }
        let (wq_secrets, changed) = {
            let mut sec = state.secrets.lock().unwrap_or_else(|p| p.into_inner());
            let changed = crate::config::ensure_webquota_secrets(&mut sec);
            (crate::webquota::WebQuotaSecrets::from_bundle(&sec), changed)
        };
        if changed {
            let _ = state.persist_secrets();
        }
        if *stop_rx.borrow() {
            return;
        }
        state.webquota_remote.set_cloudflare_only(cf_only);
        let tunnel_url = state
            .tunnel_manager
            .state()
            .public_url()
            .map(str::to_string);
        let _ = state
            .webquota
            .enable(&wq_cfg, &wq_secrets, tunnel_url.as_deref())
            .await;
    });
}

pub(crate) async fn shutdown_private_pre_tunnel(state: &Arc<AppRuntimeState>) {
    state.env_shield.watchdog().stop().await;
}

pub(crate) async fn shutdown_private_post_mcp(state: &Arc<AppRuntimeState>) {
    state.webquota.shutdown().await;
}

pub(crate) fn set_webquota_cloudflare_only(state: &AppRuntimeState, cf_only: bool) {
    state.webquota_remote.set_cloudflare_only(cf_only);
}

pub(crate) fn on_tunnel_lifecycle_update(state: &AppRuntimeState, ts: &TunnelState) {
    let cf_only = ts.public_url().is_some_and(|u| {
        let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
        u.contains("trycloudflare.com")
            || (cfg.tunnel_kind == TunnelKind::Cloudflare && !cfg.cf_named_tunnel)
    });
    state.webquota_remote.set_cloudflare_only(cf_only);
}

#[inline]
pub(crate) fn matches_private_commandcode_title(title: &str) -> bool {
    #[cfg(feature = "personal-gateways")]
    {
        title.contains("cmdc")
    }
    #[cfg(not(feature = "personal-gateways"))]
    {
        let _ = title;
        false
    }
}

#[inline]
pub(crate) fn is_private_native_op(op: &str) -> bool {
    op == "webquota.sync_session"
}

pub(crate) fn dispatch_private_native_op(
    op: &str,
    obj: &Map<String, Value>,
    req: &Value,
    backend: &dyn NativeControlBackend,
) -> Option<Value> {
    if op != "webquota.sync_session" {
        return None;
    }
    let raw_payload = obj.get("payload").filter(|v| v.is_object()).unwrap_or(req);
    let Ok(parsed) = serde_json::from_value::<crate::webquota::session::WebQuotaSessionPayload>(
        raw_payload.clone(),
    ) else {
        return Some(native_error("invalid_request", "无效的网页额度会话同步数据"));
    };
    let clean = match crate::webquota::session::sanitize_session_payload(parsed) {
        Ok(p) => p,
        Err(msg) => return Some(native_error("invalid_request", &msg)),
    };
    let Ok(clean_val) = serde_json::to_value(&clean) else {
        return Some(native_error("invalid_request", "无法序列化网页额度会话数据"));
    };
    let resp = match backend.handle_private_native_op(op, clean_val) {
        Ok(val) => native_ok(val),
        Err(msg) => {
            if msg.contains("未启动") || msg.contains("未运行") {
                native_error("unavailable", &msg)
            } else {
                native_error("invalid_request", &msg)
            }
        }
    };
    Some(resp)
}

pub(crate) fn handle_private_native_op(
    state: &Arc<AppRuntimeState>,
    op: &str,
    raw_payload: Value,
) -> Result<Value, String> {
    if op != "webquota.sync_session" {
        return Err("智枢首版安全边界暂不支持此远程操作".to_string());
    }
    let payload = serde_json::from_value::<crate::webquota::session::WebQuotaSessionPayload>(
        raw_payload,
    )
    .map_err(|_| "无效的网页额度会话同步数据".to_string())?;

    let payload = if state.env_shield.is_enabled() {
        let observed_tier: crate::env_shield::slots::ShieldTierGroup = state
            .webquota
            .observed_tier_for_label(&payload.label)
            .into();
        state
            .env_shield
            .verify_gemini_web_session_sync(payload, observed_tier)?
    } else {
        crate::webquota::session::sanitize_session_payload(payload)?
    };

    let disabled = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .webquota
        .disabled_accounts
        .clone();
    let admin_token = state
        .secrets
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .webquota_admin_token
        .clone()
        .unwrap_or_default();
    let webquota = Arc::clone(&state.webquota);
    let handle = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("创建同步运行时失败: {}", e))?;
        rt.block_on(webquota.sync_session(payload, &disabled, &admin_token))
    });
    handle
        .join()
        .map_err(|_| "网页额度会话同步线程异常退出".to_string())?
}

#[cfg(test)]
mod tests {
    use crate::native_host::{
        dispatch_native_request, is_allowed_v1_native_op, NativeControlBackend,
    };
    use crate::security::approval::ApprovalRequest;
    use crate::webquota::session::WebQuotaSessionPayload;
    use serde_json::{json, Value};
    use std::sync::Mutex;

    #[test]
    fn sync_op_is_whitelisted_and_dispatched() {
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
            fn handle_private_native_op(
                &self,
                op: &str,
                payload: Value,
            ) -> Result<Value, String> {
                assert_eq!(op, "webquota.sync_session");
                let parsed: WebQuotaSessionPayload = serde_json::from_value(payload).unwrap();
                *self.received.lock().unwrap() = Some(parsed);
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
