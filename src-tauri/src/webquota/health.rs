use crate::webquota::metrics::{now_utc_unix_ms, GatewayLoadView, Rolling5hSummary};
use crate::webquota::normalize::{
    is_retryable_sse_error, normalize_chat_request_body, DEFAULT_CONTEXT_LENGTH,
    MAX_ATTACHMENTS_PER_REQUEST, MAX_INLINE_PROMPT_BYTES,
};
use crate::webquota::route::WebQuotaMode;
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HealthCheckState {
    Ok,
    Fail,
    Disabled,
    Unverified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HealthNextAction {
    None,
    StartEngine,
    CheckProxy,
    SyncExtension,
    RepairClient,
    ReviewConflict,
    RetryLater,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebQuotaCheckItem {
    pub id: u8,
    pub state: HealthCheckState,
    pub reason_code: String,
    pub checked_at: i64,
    pub next_action: HealthNextAction,
}

#[derive(Debug, Clone)]
pub struct HealthCheckInput {
    pub instance_id: String,
    pub host_healthy: bool,
    pub kill_switched: bool,
    pub permission_epoch_valid: bool,
    pub enabled: bool,
    pub mode: WebQuotaMode,
    pub config_valid: bool,
    pub config_read_only_schema: bool,
    pub binary_present: bool,
    pub external_identity_verified: bool,
    pub instance_dirs_ok: bool,
    pub instance_lock_conflict: bool,
    pub loopback_only: bool,
    pub port_conflict: bool,
    pub gateway_ready: bool,
    pub gateway_epoch_matched: bool,
    pub relay_ready: bool,
    pub route_published: bool,
    pub actual_web_channel: Option<bool>,
    pub actual_auto_delete: Option<bool>,
    pub last_cleanup_status: String,
    pub proxy_ok: bool,
    pub accounts_ready: usize,
    pub accounts_total: usize,
    pub explicit_live_probe_ok: Option<bool>,
    pub gateway_load: GatewayLoadView,
    pub rolling_5h: Rolling5hSummary,
    pub clock_anomaly: bool,
    pub has_any_events: bool,
    pub client_drift_or_conflict: bool,
    pub client_foreign_owner: bool,
    pub remote_isolation_ok: bool,
}

fn item(
    id: u8,
    state: HealthCheckState,
    reason_code: &str,
    checked_at: i64,
    next_action: HealthNextAction,
) -> WebQuotaCheckItem {
    WebQuotaCheckItem {
        id,
        state,
        reason_code: reason_code.to_string(),
        checked_at,
        next_action,
    }
}

fn simulate_local_protocol_roundtrip() -> bool {
    let raw = serde_json::to_vec(&json!({
        "model": "gemini-4-neon",
        "messages": [
            { "role": "developer", "content": "be concise" },
            { "role": "user", "content": "hi" }
        ],
        "tools": [
            {
                "type": "function",
                "function": {
                    "name": "echo",
                    "description": "echo tool",
                    "parameters": { "type": "object", "properties": {} }
                }
            }
        ]
    }))
    .unwrap_or_default();
    let Some(normalized) =
        normalize_chat_request_body("/v1/chat/completions", &raw, MAX_INLINE_PROMPT_BYTES)
    else {
        return false;
    };
    let Ok(body) = serde_json::from_slice::<serde_json::Value>(&normalized) else {
        return false;
    };
    let role_mapped = body
        .get("messages")
        .and_then(|m| m.as_array())
        .and_then(|arr| arr.first())
        .and_then(|m0| m0.get("role"))
        .and_then(|r| r.as_str())
        == Some("system");
    let sse_empty_detected = is_retryable_sse_error(&json!({
        "type": "upstream_error",
        "message": "no content frame"
    }));
    role_mapped
        && sse_empty_detected
        && DEFAULT_CONTEXT_LENGTH == 1_000_000
        && MAX_ATTACHMENTS_PER_REQUEST == 9
}

/// Runs all 12 local-only, zero-billing, zero-write, zero-auto-start checks.
pub fn run_12_health_checks(input: &HealthCheckInput) -> Vec<WebQuotaCheckItem> {
    let ts = now_utc_unix_ms();

    // 01. 本体和工作区
    let c01 = if input.kill_switched {
        item(1, HealthCheckState::Fail, "kill_switched_active", ts, HealthNextAction::RetryLater)
    } else if !input.host_healthy || !input.permission_epoch_valid || input.instance_id.trim().is_empty() {
        item(1, HealthCheckState::Fail, "host_or_epoch_unavailable", ts, HealthNextAction::RetryLater)
    } else {
        item(1, HealthCheckState::Ok, "host_workspace_ok", ts, HealthNextAction::None)
    };

    // 02. 配置和组件
    let c02 = if !input.config_valid || input.config_read_only_schema {
        item(2, HealthCheckState::Fail, "config_invalid_or_readonly", ts, HealthNextAction::ReviewConflict)
    } else if input.mode == WebQuotaMode::Attached {
        if input.external_identity_verified {
            item(2, HealthCheckState::Ok, "external_identity_verified", ts, HealthNextAction::None)
        } else {
            item(2, HealthCheckState::Unverified, "external_identity_unverified", ts, HealthNextAction::RetryLater)
        }
    } else if !input.enabled && !input.binary_present {
        item(2, HealthCheckState::Disabled, "component_not_enabled", ts, HealthNextAction::StartEngine)
    } else if input.binary_present {
        item(2, HealthCheckState::Ok, "component_verified", ts, HealthNextAction::None)
    } else {
        item(2, HealthCheckState::Fail, "component_missing", ts, HealthNextAction::StartEngine)
    };

    // 03. 私有目录与互斥
    let c03 = if input.instance_lock_conflict {
        item(3, HealthCheckState::Fail, "instance_lock_busy", ts, HealthNextAction::RetryLater)
    } else if !input.enabled && !input.instance_dirs_ok {
        item(3, HealthCheckState::Disabled, "instance_dirs_idle", ts, HealthNextAction::StartEngine)
    } else if input.instance_dirs_ok {
        item(3, HealthCheckState::Ok, "instance_isolation_ok", ts, HealthNextAction::None)
    } else {
        item(3, HealthCheckState::Fail, "instance_dir_unavailable", ts, HealthNextAction::ReviewConflict)
    };

    // 04. 端口与边界
    let c04 = if !input.loopback_only {
        item(4, HealthCheckState::Fail, "non_loopback_blocked", ts, HealthNextAction::ReviewConflict)
    } else if input.port_conflict {
        item(4, HealthCheckState::Fail, "port_conflict_detected", ts, HealthNextAction::RetryLater)
    } else if !input.enabled && input.mode == WebQuotaMode::Unavailable {
        item(4, HealthCheckState::Disabled, "ports_idle", ts, HealthNextAction::StartEngine)
    } else {
        item(4, HealthCheckState::Ok, "loopback_ports_ok", ts, HealthNextAction::None)
    };

    // 05. Go 就绪
    let c05 = if !input.enabled {
        item(5, HealthCheckState::Disabled, "gateway_disabled", ts, HealthNextAction::StartEngine)
    } else if input.mode == WebQuotaMode::Attached {
        item(5, HealthCheckState::Ok, "external_gateway_reused", ts, HealthNextAction::None)
    } else if input.gateway_ready && input.gateway_epoch_matched {
        item(5, HealthCheckState::Ok, "gateway_ready", ts, HealthNextAction::None)
    } else {
        item(5, HealthCheckState::Fail, "gateway_not_ready", ts, HealthNextAction::StartEngine)
    };

    // 06. 转发器就绪
    let c06 = if !input.enabled {
        item(6, HealthCheckState::Disabled, "relay_disabled", ts, HealthNextAction::StartEngine)
    } else if input.relay_ready && input.route_published {
        item(6, HealthCheckState::Ok, "relay_ready", ts, HealthNextAction::None)
    } else {
        item(6, HealthCheckState::Fail, "relay_not_ready", ts, HealthNextAction::StartEngine)
    };

    // 07. 原入口与协议（无计费本地内存模拟）
    let c07 = if simulate_local_protocol_roundtrip() {
        item(7, HealthCheckState::Ok, "protocol_sim_ok", ts, HealthNextAction::None)
    } else {
        item(7, HealthCheckState::Fail, "protocol_sim_failed", ts, HealthNextAction::RepairClient)
    };

    // 08. 网页协议与附件
    let c08 = if !input.enabled {
        item(8, HealthCheckState::Disabled, "web_policy_disabled", ts, HealthNextAction::StartEngine)
    } else if input.mode == WebQuotaMode::Attached {
        item(8, HealthCheckState::Unverified, "external_policy_not_provided", ts, HealthNextAction::None)
    } else {
        match input.actual_web_channel {
            Some(true) => item(8, HealthCheckState::Ok, "web_channel_active", ts, HealthNextAction::None),
            Some(false) => item(8, HealthCheckState::Fail, "web_channel_not_effective", ts, HealthNextAction::ReviewConflict),
            None => item(8, HealthCheckState::Unverified, "web_channel_unverified", ts, HealthNextAction::RetryLater),
        }
    };

    // 09. 账号与上游（仅本机状态；联网探活需用户单独显式选择）
    let c09 = if !input.enabled {
        item(9, HealthCheckState::Disabled, "accounts_disabled", ts, HealthNextAction::StartEngine)
    } else if !input.proxy_ok {
        item(9, HealthCheckState::Fail, "proxy_unreachable", ts, HealthNextAction::CheckProxy)
    } else if input.mode == WebQuotaMode::Managed && input.accounts_ready == 0 {
        item(9, HealthCheckState::Fail, "no_ready_account", ts, HealthNextAction::SyncExtension)
    } else {
        match input.explicit_live_probe_ok {
            Some(true) => item(9, HealthCheckState::Ok, "account_upstream_verified", ts, HealthNextAction::None),
            Some(false) => item(9, HealthCheckState::Fail, "account_upstream_failed", ts, HealthNextAction::SyncExtension),
            None => item(9, HealthCheckState::Unverified, "live_probe_not_run", ts, HealthNextAction::None),
        }
    };

    // 10. 清理与网关负载
    let overloaded = input
        .gateway_load
        .inflight_limit
        .is_some_and(|lim| input.gateway_load.inflight >= lim)
        || input
            .gateway_load
            .rpm_limit
            .is_some_and(|lim| input.gateway_load.rpm >= lim)
        || input
            .gateway_load
            .rph_limit
            .is_some_and(|lim| input.gateway_load.rph >= lim);
    let c10 = if !input.enabled {
        item(10, HealthCheckState::Disabled, "cleanup_load_disabled", ts, HealthNextAction::StartEngine)
    } else if overloaded {
        item(10, HealthCheckState::Fail, "gateway_load_saturated", ts, HealthNextAction::RetryLater)
    } else if input.last_cleanup_status == "partial_failed" {
        item(10, HealthCheckState::Fail, "cleanup_partial_failed", ts, HealthNextAction::RetryLater)
    } else if input.mode == WebQuotaMode::Attached {
        item(10, HealthCheckState::Unverified, "external_cleanup_not_provided", ts, HealthNextAction::None)
    } else {
        match input.actual_auto_delete {
            Some(true) => item(10, HealthCheckState::Ok, "cleanup_and_load_ok", ts, HealthNextAction::None),
            Some(false) => item(10, HealthCheckState::Fail, "auto_delete_not_effective", ts, HealthNextAction::ReviewConflict),
            None => item(10, HealthCheckState::Unverified, "auto_delete_unverified", ts, HealthNextAction::RetryLater),
        }
    };

    // 11. 额度与统计
    let c11 = if input.clock_anomaly {
        item(11, HealthCheckState::Fail, "clock_anomaly_detected", ts, HealthNextAction::RetryLater)
    } else if !input.enabled && !input.has_any_events {
        item(11, HealthCheckState::Disabled, "metrics_idle", ts, HealthNextAction::None)
    } else if input.rolling_5h.unknown_history || input.rolling_5h.partial_data {
        item(11, HealthCheckState::Unverified, "metrics_partial_history", ts, HealthNextAction::None)
    } else {
        item(11, HealthCheckState::Ok, "metrics_consistent", ts, HealthNextAction::None)
    };

    // 12. 接入、撤回和远程隔离
    let c12 = if input.client_foreign_owner {
        item(12, HealthCheckState::Fail, "client_foreign_owner", ts, HealthNextAction::RepairClient)
    } else if input.client_drift_or_conflict {
        item(12, HealthCheckState::Fail, "client_config_drift", ts, HealthNextAction::ReviewConflict)
    } else if !input.remote_isolation_ok {
        item(12, HealthCheckState::Fail, "remote_isolation_broken", ts, HealthNextAction::ReviewConflict)
    } else {
        item(12, HealthCheckState::Ok, "client_and_remote_isolated", ts, HealthNextAction::None)
    };

    vec![c01, c02, c03, c04, c05, c06, c07, c08, c09, c10, c11, c12]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::webquota::metrics::CountdownSource;

    fn base_ok_input() -> HealthCheckInput {
        HealthCheckInput {
            instance_id: "default".into(),
            host_healthy: true,
            kill_switched: false,
            permission_epoch_valid: true,
            enabled: true,
            mode: WebQuotaMode::Managed,
            config_valid: true,
            config_read_only_schema: false,
            binary_present: true,
            external_identity_verified: false,
            instance_dirs_ok: true,
            instance_lock_conflict: false,
            loopback_only: true,
            port_conflict: false,
            gateway_ready: true,
            gateway_epoch_matched: true,
            relay_ready: true,
            route_published: true,
            actual_web_channel: Some(true),
            actual_auto_delete: Some(true),
            last_cleanup_status: "ok".into(),
            proxy_ok: true,
            accounts_ready: 1,
            accounts_total: 1,
            explicit_live_probe_ok: Some(true),
            gateway_load: GatewayLoadView {
                rph: 5,
                rph_limit: Some(1200),
                rpm: 1,
                rpm_limit: Some(60),
                inflight: 0,
                inflight_limit: Some(16),
                local_rejected_count: 0,
            },
            rolling_5h: Rolling5hSummary {
                total_units: 3,
                total_success_requests: 2,
                unit_label: "units".into(),
                unknown_history: false,
                partial_data: false,
                next_release_sec: Some(600),
                next_release_units: Some(1),
                countdown_source: CountdownSource::LocalRolling,
            },
            clock_anomaly: false,
            has_any_events: true,
            client_drift_or_conflict: false,
            client_foreign_owner: false,
            remote_isolation_ok: true,
        }
    }

    #[test]
    fn b03b_health_check_always_returns_12_items_across_all_states() {
        // 1. All OK (when explicit authorized live probe is ok)
        let ok_items = run_12_health_checks(&base_ok_input());
        assert_eq!(ok_items.len(), 12);
        for (idx, it) in ok_items.iter().enumerate() {
            assert_eq!(it.id as usize, idx + 1);
            assert_eq!(it.state, HealthCheckState::Ok, "item {} failed: {:?}", it.id, it);
        }

        // 2. Offline / default local-only (no live probe run, partial metrics) -> item 09 & 11 Unverified, 0 network
        let mut offline = base_ok_input();
        offline.explicit_live_probe_ok = None;
        offline.rolling_5h.unknown_history = true;
        offline.rolling_5h.partial_data = true;
        let offline_items = run_12_health_checks(&offline);
        assert_eq!(offline_items.len(), 12);
        assert_eq!(offline_items[8].state, HealthCheckState::Unverified);
        assert_eq!(offline_items[10].state, HealthCheckState::Unverified);

        // 3. Disabled engine -> appropriate items Disabled without auto-start
        let mut dis = base_ok_input();
        dis.enabled = false;
        dis.mode = WebQuotaMode::Unavailable;
        dis.binary_present = false;
        dis.instance_dirs_ok = false;
        dis.gateway_ready = false;
        dis.relay_ready = false;
        dis.has_any_events = false;
        let dis_items = run_12_health_checks(&dis);
        assert_eq!(dis_items.len(), 12);
        assert!(dis_items.iter().any(|i| i.state == HealthCheckState::Disabled));
        assert_eq!(dis_items[6].state, HealthCheckState::Ok); // 07 pure protocol sim still runs locally

        // 4. Failure states (no proxy, no accounts, port conflict, client drift, clock anomaly)
        let mut fail = base_ok_input();
        fail.kill_switched = true;
        fail.port_conflict = true;
        fail.proxy_ok = false;
        fail.accounts_ready = 0;
        fail.clock_anomaly = true;
        fail.client_drift_or_conflict = true;
        let fail_items = run_12_health_checks(&fail);
        assert_eq!(fail_items.len(), 12);
        assert_eq!(fail_items[0].state, HealthCheckState::Fail);
        assert_eq!(fail_items[3].state, HealthCheckState::Fail);
        assert_eq!(fail_items[8].state, HealthCheckState::Fail);
        assert_eq!(fail_items[10].state, HealthCheckState::Fail);
        assert_eq!(fail_items[11].state, HealthCheckState::Fail);
    }
}
