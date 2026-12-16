use crate::security::approval::{
    ApprovalGate, ApprovalKind, ApprovalRequest, PlanApprovalBinding, PlanReceiptError,
    VerifiedApprovalFacts,
};
use crate::security::cmd_guard::RiskLevel;
use crate::webquota::client_tx::{
    CommitOutcomeState, CommitResult, FusionError, FusionErrorCode, PreviewPlan, SanitizedChange,
};
use crate::webquota::instance::sanitize_instance_id;
use crate::webquota::relay::GatewayLoadSnapshot;
use crate::webquota::route::WebQuotaMode;
use crate::webquota::usage::UsageEventRecord;
use crate::webquota::WebQuotaAccountStatus;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

pub const FIVE_HOURS_MS: i64 = 18_000 * 1000;
const CLOCK_SKEW_TOLERANCE_MS: i64 = 60_000;
const PLAN_TTL_MS: i64 = 10 * 60 * 1000;
const MAX_PENDING_WQ_PLANS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceRef {
    pub instance_id: String,
    pub epoch: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CountdownSource {
    Upstream,
    LocalRolling,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rolling5hSummary {
    pub total_units: u64,
    pub total_success_requests: u64,
    pub unit_label: String,
    pub unknown_history: bool,
    pub partial_data: bool,
    pub next_release_sec: Option<u64>,
    pub next_release_units: Option<u64>,
    pub countdown_source: CountdownSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayLoadView {
    pub rph: usize,
    pub rph_limit: Option<usize>,
    pub rpm: usize,
    pub rpm_limit: Option<usize>,
    pub inflight: usize,
    pub inflight_limit: Option<usize>,
    pub local_rejected_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveConfigView {
    pub expected_web_channel: bool,
    pub actual_web_channel: Option<bool>,
    pub expected_auto_delete: bool,
    pub actual_auto_delete: Option<bool>,
    pub last_cleanup_status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityFlags {
    pub can_start_stop_engine: bool,
    pub can_toggle_account: bool,
    pub can_run_active_probe: bool,
    pub can_manage_client: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountRowState {
    Ready,
    Stopped,
    Cooldown,
    AuthRequired,
    Busy,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebQuotaAccountRow {
    pub account_alias: String,
    pub state: AccountRowState,
    pub rolling_5h_units: u64,
    pub rolling_5h_requests: u64,
    pub inflight: usize,
    pub last_error_code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebQuotaSnapshot {
    pub instance_id: String,
    pub epoch: u64,
    pub mode: WebQuotaMode,
    pub state_fresh: bool,
    pub checked_at: i64,
    pub rolling_5h: Rolling5hSummary,
    pub gateway_load: GatewayLoadView,
    pub effective_config: EffectiveConfigView,
    pub capability_flags: CapabilityFlags,
    pub accounts: Vec<WebQuotaAccountRow>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountRollingBucket {
    pub units: u64,
    pub success_requests: u64,
    pub models_units: BTreeMap<(String, String), u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComputedRollingMetrics {
    pub summary: Rolling5hSummary,
    pub by_account: BTreeMap<String, AccountRollingBucket>,
    pub clock_anomaly: bool,
}

pub fn now_utc_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Sanitizes an account label into a privacy-safe local alias (strips emails, tokens, paths).
pub fn sanitize_account_alias(raw: &str, authuser: u32) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains('@')
        || trimmed.contains(":\\")
        || trimmed.contains(":/")
        || trimmed.starts_with('/')
        || trimmed.starts_with("sk-")
        || trimmed.starts_with("AIza")
        || trimmed.to_ascii_lowercase().contains("1psid")
        || trimmed.chars().count() > 24
    {
        return format!("账号 #{}", authuser);
    }
    trimmed.to_string()
}

pub fn map_account_state(health: &str) -> (AccountRowState, Option<String>) {
    let lower = health.trim().to_ascii_lowercase();
    match lower.as_str() {
        "ok" | "healthy" | "ready" | "enabled" => (AccountRowState::Ready, None),
        "disabled" | "stopped" => (AccountRowState::Stopped, None),
        "cooldown" | "backoff" | "rate_limited" => {
            (AccountRowState::Cooldown, Some("cooldown".to_string()))
        }
        "auth_required" | "unauthorized" | "expired" | "not_logged_in" => {
            (AccountRowState::AuthRequired, Some("auth_required".to_string()))
        }
        "busy" => (AccountRowState::Busy, None),
        _ => (
            AccountRowState::Error,
            if lower.is_empty() {
                None
            } else {
                Some("account_error".to_string())
            },
        ),
    }
}

/// Strictly evaluates rolling 5-hour window (`now - 18,000s < eventTime <= now`) in UTC ms.
/// Separates confirmed quota units (`unit == "units"`), local request-only logs, true zero, and unknown history.
pub fn compute_rolling_5h(
    events: &[UsageEventRecord],
    instance_id: &str,
    now_ms: i64,
    confirmed_quota_baseline: bool,
    is_attached_external: bool,
) -> ComputedRollingMetrics {
    let mut by_account: BTreeMap<String, AccountRollingBucket> = BTreeMap::new();
    let clock_invalid = now_ms <= 0;
    let mut future_skew = false;
    for ev in events {
        if ev.instance_id == instance_id && ev.event_time_ms > now_ms + CLOCK_SKEW_TOLERANCE_MS {
            future_skew = true;
            break;
        }
    }
    let clock_anomaly = clock_invalid || future_skew;

    if clock_invalid {
        return ComputedRollingMetrics {
            summary: Rolling5hSummary {
                total_units: 0,
                total_success_requests: 0,
                unit_label: "requests".to_string(),
                unknown_history: true,
                partial_data: true,
                next_release_sec: None,
                next_release_units: None,
                countdown_source: CountdownSource::None,
            },
            by_account,
            clock_anomaly: true,
        };
    }

    let window_start_ms = now_ms.saturating_sub(FIVE_HOURS_MS);
    let mut unit_events: Vec<&UsageEventRecord> = Vec::new();
    let mut request_events: Vec<&UsageEventRecord> = Vec::new();

    for ev in events {
        if ev.instance_id != instance_id {
            continue;
        }
        // Strict boundary: now - 18,000s < eventTime <= now
        if ev.event_time_ms <= window_start_ms || ev.event_time_ms > now_ms {
            continue;
        }
        if !ev.success {
            continue;
        }
        request_events.push(ev);
        let bucket = by_account.entry(ev.account_alias.clone()).or_default();
        bucket.success_requests = bucket.success_requests.saturating_add(1);
        if ev.unit == "units" {
            unit_events.push(ev);
            bucket.units = bucket.units.saturating_add(ev.amount);
            let mkey = (ev.model_key.clone(), ev.unit.clone());
            *bucket.models_units.entry(mkey).or_insert(0) += ev.amount;
        } else {
            let mkey = (ev.model_key.clone(), ev.unit.clone());
            *bucket.models_units.entry(mkey).or_insert(0) += ev.amount;
        }
    }

    if is_attached_external {
        return ComputedRollingMetrics {
            summary: Rolling5hSummary {
                total_units: 0,
                total_success_requests: request_events.len() as u64,
                unit_label: "requests".to_string(),
                unknown_history: true,
                partial_data: true,
                next_release_sec: None,
                next_release_units: None,
                countdown_source: CountdownSource::None,
            },
            by_account,
            clock_anomaly,
        };
    }

    if !unit_events.is_empty() {
        let total_units: u64 = unit_events.iter().map(|e| e.amount).sum();
        let total_success_requests = request_events.len() as u64;

        let (countdown_source, next_release_sec, next_release_units) = if clock_anomaly {
            (CountdownSource::None, None, None)
        } else if let Some(earliest_upstream_ms) = unit_events
            .iter()
            .filter_map(|e| e.upstream_reset_at_ms)
            .filter(|&r| r > now_ms)
            .min()
        {
            let sec = ((earliest_upstream_ms - now_ms) / 1000).max(0) as u64;
            (CountdownSource::Upstream, Some(sec), None)
        } else if let Some(oldest_ts_ms) = unit_events
            .iter()
            .filter(|e| e.rolling_rule_confirmed)
            .map(|e| e.event_time_ms)
            .min()
        {
            let release_units: u64 = unit_events
                .iter()
                .filter(|e| e.rolling_rule_confirmed && e.event_time_ms == oldest_ts_ms)
                .map(|e| e.amount)
                .sum();
            let release_at = oldest_ts_ms.saturating_add(FIVE_HOURS_MS);
            let sec = (release_at - now_ms).max(0) / 1000;
            (
                CountdownSource::LocalRolling,
                Some(sec as u64),
                Some(release_units),
            )
        } else {
            (CountdownSource::None, None, None)
        };

        return ComputedRollingMetrics {
            summary: Rolling5hSummary {
                total_units,
                total_success_requests,
                unit_label: "units".to_string(),
                unknown_history: !confirmed_quota_baseline,
                partial_data: !confirmed_quota_baseline || clock_anomaly,
                next_release_sec,
                next_release_units,
                countdown_source,
            },
            by_account,
            clock_anomaly,
        };
    }

    if !request_events.is_empty() {
        return ComputedRollingMetrics {
            summary: Rolling5hSummary {
                total_units: 0,
                total_success_requests: request_events.len() as u64,
                unit_label: "requests".to_string(),
                unknown_history: true,
                partial_data: true,
                next_release_sec: None,
                next_release_units: None,
                countdown_source: CountdownSource::None,
            },
            by_account,
            clock_anomaly,
        };
    }

    // Zero events in the 5-hour window: distinguish confirmed true zero vs unknown history.
    if confirmed_quota_baseline {
        ComputedRollingMetrics {
            summary: Rolling5hSummary {
                total_units: 0,
                total_success_requests: 0,
                unit_label: "units".to_string(),
                unknown_history: false,
                partial_data: clock_anomaly,
                next_release_sec: None,
                next_release_units: None,
                countdown_source: CountdownSource::None,
            },
            by_account,
            clock_anomaly,
        }
    } else {
        ComputedRollingMetrics {
            summary: Rolling5hSummary {
                total_units: 0,
                total_success_requests: 0,
                unit_label: "requests".to_string(),
                unknown_history: true,
                partial_data: true,
                next_release_sec: None,
                next_release_units: None,
                countdown_source: CountdownSource::None,
            },
            by_account,
            clock_anomaly,
        }
    }
}

pub fn build_gateway_load_view(snap: Option<&GatewayLoadSnapshot>) -> GatewayLoadView {
    match snap {
        Some(s) => GatewayLoadView {
            rph: s.rph,
            rph_limit: Some(s.rph_limit),
            rpm: s.rpm,
            rpm_limit: Some(s.rpm_limit),
            inflight: s.inflight,
            inflight_limit: Some(s.inflight_limit),
            local_rejected_count: s.local_rejected_count,
        },
        None => GatewayLoadView {
            rph: 0,
            rph_limit: None,
            rpm: 0,
            rpm_limit: None,
            inflight: 0,
            inflight_limit: None,
            local_rejected_count: 0,
        },
    }
}

pub fn build_account_rows(
    accounts: &[WebQuotaAccountStatus],
    by_account: &BTreeMap<String, AccountRollingBucket>,
    disabled_accounts: &[String],
) -> Vec<WebQuotaAccountRow> {
    let mut rows = Vec::with_capacity(accounts.len());
    for acc in accounts {
        let alias = sanitize_account_alias(&acc.label, acc.authuser);
        let is_cfg_disabled = disabled_accounts.iter().any(|d| d == &acc.label || d == &alias);
        let (state, last_error_code) = if is_cfg_disabled {
            (AccountRowState::Stopped, None)
        } else {
            map_account_state(&acc.health)
        };
        let bucket = by_account.get(&alias).or_else(|| by_account.get(&acc.label));
        rows.push(WebQuotaAccountRow {
            account_alias: alias,
            state,
            rolling_5h_units: bucket.map(|b| b.units).unwrap_or(0),
            rolling_5h_requests: bucket.map(|b| b.success_requests).unwrap_or(0),
            inflight: 0,
            last_error_code,
        });
    }
    rows
}

/// Strictly validates caller window label == "dashboard" and URL origin matches
/// bundled `dashboard.html` (rejects `ball`, `main`, `edge-dock`, `ball-menu`, `approve`, and any remote URL).
pub fn verify_dashboard_label_and_url(
    label: &str,
    url_str: &str,
    is_dev: bool,
) -> Result<(), FusionError> {
    if label != "dashboard" {
        return Err(FusionError::new(
            FusionErrorCode::Denied,
            format!("窗口 \"{}\" 无权调用网页额度管理接口，仅限本机仪表板", label),
            false,
            "open_dashboard",
        ));
    }

    let parsed = reqwest::Url::parse(url_str.trim()).map_err(|_| {
        FusionError::new(
            FusionErrorCode::Untrusted,
            "调用来源 URL 无效，已拒绝执行网页额度操作",
            false,
            "reload_window",
        )
    })?;

    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(FusionError::new(
            FusionErrorCode::Untrusted,
            "调用来源包含非预期认证信息，已拒绝执行",
            false,
            "reload_window",
        ));
    }

    let scheme = parsed.scheme();
    let host = parsed.host_str();
    let port = parsed.port();

    let bundled_prod = (scheme == "tauri" && host == Some("localhost") && port.is_none())
        || ((scheme == "http" || scheme == "https")
            && host == Some("tauri.localhost")
            && port.is_none());
    let dev_local = is_dev && scheme == "http" && host == Some("localhost") && port == Some(1420);

    if !bundled_prod && !dev_local {
        return Err(FusionError::new(
            FusionErrorCode::Untrusted,
            format!("拒绝来自非随包本地页面 ({}) 的管理请求", scheme),
            false,
            "reload_window",
        ));
    }

    if parsed.path() != "/dashboard.html" {
        return Err(FusionError::new(
            FusionErrorCode::Untrusted,
            format!("仪表板当前页面路径 \"{}\" 与内置 dashboard.html 不匹配", parsed.path()),
            false,
            "reload_window",
        ));
    }

    Ok(())
}

pub fn verify_dashboard_command_window(window: &tauri::WebviewWindow) -> Result<(), FusionError> {
    let label = window.label();
    let url = window.url().map_err(|_| {
        FusionError::new(
            FusionErrorCode::Untrusted,
            "无法读取调用窗口来源地址，已拒绝执行",
            false,
            "reload_window",
        )
    })?;
    verify_dashboard_label_and_url(label, url.as_str(), cfg!(debug_assertions))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WqAction {
    Mount,
    Configure,
    Connect,
    Disconnect,
    Start,
    Stop,
    Enable,
    Disable,
}

impl WqAction {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Mount => "mount",
            Self::Configure => "configure",
            Self::Connect => "connect",
            Self::Disconnect => "disconnect",
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Enable => "enable",
            Self::Disable => "disable",
        }
    }

    pub fn label_zh(&self) -> &'static str {
        match self {
            Self::Mount => "挂载增强组件",
            Self::Configure => "更新运行配置",
            Self::Connect => "连接网页额度服务",
            Self::Disconnect => "断开网页额度服务",
            Self::Start => "启动网页额度引擎",
            Self::Stop => "停止网页额度引擎",
            Self::Enable => "启用所选账号",
            Self::Disable => "停用所选账号",
        }
    }
}

#[derive(Debug, Clone)]
pub struct PreparedWqPlan {
    pub plan_id: String,
    pub plan_digest: [u8; 32],
    pub instance_id: String,
    pub epoch: u64,
    pub action: WqAction,
    pub account_refs: Vec<String>,
    pub component_ref: Option<String>,
    pub preset_ref: Option<String>,
    pub expires_at_unix_ms: i64,
    pub preview: PreviewPlan,
}

pub struct WqPlanCoordinator {
    pending: Mutex<HashMap<String, PreparedWqPlan>>,
}

impl Default for WqPlanCoordinator {
    fn default() -> Self {
        Self {
            pending: Mutex::new(HashMap::new()),
        }
    }
}

fn validate_safe_ref(raw: &str, field: &str) -> Result<String, FusionError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err(FusionError::new(
            FusionErrorCode::Denied,
            format!("{} 参数长度无效", field),
            false,
            "check_input",
        ));
    }
    if trimmed.contains('@')
        || trimmed.contains("..")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.chars().any(|c| c.is_control())
    {
        return Err(FusionError::new(
            FusionErrorCode::Denied,
            format!("{} 参数包含不安全字符", field),
            false,
            "check_input",
        ));
    }
    Ok(trimmed.to_string())
}

fn map_wq_receipt_err(err: PlanReceiptError) -> FusionError {
    match err {
        PlanReceiptError::KillSwitched => FusionError::new(
            FusionErrorCode::Denied,
            "已触发紧急断开，当前计划已作废",
            false,
            "release_kill_switch",
        ),
        PlanReceiptError::MissingOrAlreadyConsumed => FusionError::new(
            FusionErrorCode::Denied,
            "缺少有效本机单次审批凭证或凭证已被核销，拒绝执行",
            false,
            "request_approval",
        ),
        PlanReceiptError::Expired | PlanReceiptError::PermissionEpochStale | PlanReceiptError::EpochMismatch => {
            FusionError::new(
                FusionErrorCode::StaleEpoch,
                "审批凭证已过期或状态代次已变化，请重新预览并确认",
                false,
                "re_preview",
            )
        }
        PlanReceiptError::PlanMismatch
        | PlanReceiptError::DigestMismatch
        | PlanReceiptError::InstanceMismatch => FusionError::new(
            FusionErrorCode::Denied,
            "审批凭证与当前计划摘要不匹配，已拒绝执行",
            false,
            "re_preview",
        ),
    }
}

impl WqPlanCoordinator {
    pub fn plan(
        &self,
        instance: &InstanceRef,
        current_mode: WebQuotaMode,
        current_epoch: u64,
        action: WqAction,
        account_refs: Vec<String>,
        component_ref: Option<String>,
        preset_ref: Option<String>,
    ) -> Result<PreviewPlan, FusionError> {
        let clean_inst = sanitize_instance_id(&instance.instance_id).map_err(|e| {
            FusionError::new(FusionErrorCode::Denied, e, false, "check_instance")
        })?;
        if instance.epoch != 0 && current_epoch != 0 && instance.epoch != current_epoch {
            return Err(FusionError::new(
                FusionErrorCode::StaleEpoch,
                "实例状态代次已变化，请先刷新快照后再生成操作计划",
                false,
                "re_preview",
            ));
        }
        let bound_epoch = if instance.epoch == 0 {
            current_epoch
        } else {
            instance.epoch
        };

        if current_mode == WebQuotaMode::Attached
            && !matches!(action, WqAction::Connect | WqAction::Disconnect)
        {
            return Err(FusionError::new(
                FusionErrorCode::Denied,
                "当前为外部只读连接模式，仅允许连接或断开，不支持启停外部账号或修改外部引擎",
                false,
                "check_mode",
            ));
        }

        let mut clean_accounts = Vec::new();
        for acc in account_refs {
            let trimmed = acc.trim();
            if trimmed.is_empty() || trimmed.len() > 64 || trimmed.contains('@') || trimmed.chars().any(|c| c.is_control()) {
                return Err(FusionError::new(
                    FusionErrorCode::Denied,
                    "账号引用格式不合法，必须使用本机匿名别名",
                    false,
                    "check_account",
                ));
            }
            clean_accounts.push(trimmed.to_string());
        }

        if matches!(action, WqAction::Enable | WqAction::Disable) && clean_accounts.is_empty() {
            return Err(FusionError::new(
                FusionErrorCode::Denied,
                "启停账号操作至少需要指定一个目标账号别名",
                false,
                "select_account",
            ));
        }

        let clean_component = match component_ref {
            Some(c) if !c.trim().is_empty() => Some(validate_safe_ref(&c, "componentRef")?),
            _ => None,
        };
        let clean_preset = match preset_ref {
            Some(p) if !p.trim().is_empty() => Some(validate_safe_ref(&p, "presetRef")?),
            _ => None,
        };

        let now_ms = now_utc_unix_ms();
        let expires_at = now_ms.saturating_add(PLAN_TTL_MS);
        let plan_id = format!("wq-plan-{}", uuid::Uuid::new_v4().simple());

        let mut hasher = Sha256::new();
        hasher.update(plan_id.as_bytes());
        hasher.update(clean_inst.as_bytes());
        hasher.update(bound_epoch.to_le_bytes());
        hasher.update(action.as_str().as_bytes());
        for a in &clean_accounts {
            hasher.update(b"\x1f");
            hasher.update(a.as_bytes());
        }
        if let Some(ref c) = clean_component {
            hasher.update(b"\x1e");
            hasher.update(c.as_bytes());
        }
        if let Some(ref p) = clean_preset {
            hasher.update(b"\x1d");
            hasher.update(p.as_bytes());
        }
        let plan_digest: [u8; 32] = hasher.finalize().into();

        let changes = if clean_accounts.is_empty() {
            vec![SanitizedChange {
                action: action.as_str().to_string(),
                target_alias: format!("实例 {}", clean_inst),
                relative_label: "runtime".to_string(),
                masked_diff: action.label_zh().to_string(),
            }]
        } else {
            clean_accounts
                .iter()
                .map(|alias| SanitizedChange {
                    action: action.as_str().to_string(),
                    target_alias: alias.clone(),
                    relative_label: format!("instance:{}", clean_inst),
                    masked_diff: format!("{}：{}", action.label_zh(), alias),
                })
                .collect()
        };

        let preview = PreviewPlan {
            plan_id: Some(plan_id.clone()),
            expires_at: Some(expires_at),
            change_count: changes.len(),
            conflict_count: 0,
            changes,
        };

        let prepared = PreparedWqPlan {
            plan_id: plan_id.clone(),
            plan_digest,
            instance_id: clean_inst,
            epoch: bound_epoch,
            action,
            account_refs: clean_accounts,
            component_ref: clean_component,
            preset_ref: clean_preset,
            expires_at_unix_ms: expires_at,
            preview: preview.clone(),
        };

        let mut guard = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        guard.retain(|_, p| p.expires_at_unix_ms > now_ms);
        while guard.len() >= MAX_PENDING_WQ_PLANS {
            if let Some(oldest_k) = guard.keys().next().cloned() {
                guard.remove(&oldest_k);
            } else {
                break;
            }
        }
        guard.insert(plan_id, prepared);
        Ok(preview)
    }

    pub fn build_approval_binding(
        &self,
        plan_id: &str,
    ) -> Result<(ApprovalRequest, PlanApprovalBinding, String), FusionError> {
        let now_ms = now_utc_unix_ms();
        let guard = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        let plan = guard.get(plan_id).ok_or_else(|| {
            FusionError::new(
                FusionErrorCode::StaleEpoch,
                "操作计划不存在或已失效，请重新生成预览",
                false,
                "re_preview",
            )
        })?;
        if now_ms > plan.expires_at_unix_ms {
            return Err(FusionError::new(
                FusionErrorCode::StaleEpoch,
                "操作计划已过期，请重新预览",
                false,
                "re_preview",
            ));
        }

        let request_id = format!("wq-tx-{}", uuid::Uuid::new_v4().simple());
        let masked_diff = plan
            .preview
            .changes
            .iter()
            .map(|c| format!("[{}] {}", c.target_alias, c.masked_diff))
            .collect::<Vec<_>>()
            .join("\n");
        let files_preview: Vec<String> = plan
            .preview
            .changes
            .iter()
            .map(|c| c.target_alias.clone())
            .collect();

        let req = ApprovalRequest {
            id: request_id.clone(),
            workspace_id: format!("webquota:{}", plan.instance_id),
            kind: ApprovalKind::FileWrite,
            title: format!("网页额度单次确认：{}", plan.action.label_zh()),
            detail: format!(
                "将在实例 {} 执行「{}」，仅在本次确认后生效，不会自动重试。",
                plan.instance_id,
                plan.action.label_zh()
            ),
            diff_preview: Some(masked_diff.clone()),
            allow_session_grant: false,
            allow_similar_prefix: None,
            editable_command: None,
            ai_reason: None,
            verified_facts: VerifiedApprovalFacts {
                action_label: "网页额度控制单次审批".to_string(),
                files_preview,
                total_files: plan.preview.change_count.max(1),
                risk_level: RiskLevel::Red,
                risk_reason: plan.action.label_zh().to_string(),
                raw_command: None,
                raw_diff: Some(masked_diff),
            },
            fingerprint: None,
        };

        let binding = PlanApprovalBinding {
            plan_id: plan.plan_id.clone(),
            plan_digest: plan.plan_digest,
            instance_id: plan.instance_id.clone(),
            epoch: plan.epoch,
            expires_at_unix_ms: plan.expires_at_unix_ms,
        };
        Ok((req, binding, request_id))
    }

    pub fn consume_and_take(
        &self,
        gate: &ApprovalGate,
        plan_id: &str,
        request_id: &str,
        current_epoch: u64,
    ) -> Result<PreparedWqPlan, FusionError> {
        let now_ms = now_utc_unix_ms();
        let (expected_digest, expected_inst, expected_epoch, expires_at) = {
            let guard = self.pending.lock().unwrap_or_else(|p| p.into_inner());
            let plan = guard.get(plan_id).ok_or_else(|| {
                FusionError::new(
                    FusionErrorCode::StaleEpoch,
                    "操作计划不存在或已失效，请重新预览",
                    false,
                    "re_preview",
                )
            })?;
            (
                plan.plan_digest,
                plan.instance_id.clone(),
                plan.epoch,
                plan.expires_at_unix_ms,
            )
        };

        if now_ms > expires_at || (expected_epoch != 0 && current_epoch != 0 && expected_epoch != current_epoch) {
            return Err(FusionError::new(
                FusionErrorCode::StaleEpoch,
                "操作计划已过期或实例状态已变更，请重新预览",
                false,
                "re_preview",
            ));
        }

        let _receipt = gate
            .consume_plan_receipt(
                request_id,
                plan_id,
                &expected_digest,
                &expected_inst,
                expected_epoch,
                now_ms,
            )
            .map_err(map_wq_receipt_err)?;

        let mut guard = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        guard.remove(plan_id).ok_or_else(|| {
            FusionError::new(
                FusionErrorCode::StaleEpoch,
                "操作计划已被消费或已失效",
                false,
                "re_preview",
            )
        })
    }

    pub fn ok_result(generation: u64) -> CommitResult {
        CommitResult {
            state: CommitOutcomeState::Applied,
            generation,
            verified: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::approval::ApprovalDecision;
    use crate::webquota::usage::WebQuotaUsageStore;
    use std::time::Duration;

    fn mk_event(
        inst: &str,
        acc: &str,
        model: &str,
        unit: &str,
        id: &str,
        ts_ms: i64,
        amount: u64,
    ) -> UsageEventRecord {
        UsageEventRecord {
            instance_id: inst.to_string(),
            account_alias: acc.to_string(),
            model_key: model.to_string(),
            unit: unit.to_string(),
            event_id: id.to_string(),
            event_time_ms: ts_ms,
            amount,
            input_tokens: 100,
            output_tokens: 50,
            success: true,
            rolling_rule_confirmed: true,
            upstream_reset_at_ms: None,
        }
    }

    #[test]
    fn b03a_rolling_5h_boundary_clock_timezone_and_dedup() {
        // Simulated UTC anchor: 2026-12-16 12:00:00 UTC
        let t_1200: i64 = 1_797_422_400_000;
        let t_0700 = t_1200 - FIVE_HOURS_MS;
        let t_0701 = t_0700 + 60_000;
        let t_1155 = t_1200 - 5 * 60_000;

        let dir = tempfile::tempdir().unwrap();
        let store = WebQuotaUsageStore::from_data_dir(Some(dir.path()));
        store.set_confirmed_quota_baseline(true).unwrap();

        // Exact 07:00 event (at 12:00 boundary), 07:01 (2 units), 11:55 (3 units)
        assert!(store
            .record_event_tx(mk_event("inst-1", "主号", "gemini-4-neon", "units", "ev-0700", t_0700, 9), true)
            .unwrap());
        assert!(store
            .record_event_tx(mk_event("inst-1", "主号", "gemini-4-neon", "units", "ev-0701", t_0701, 2), true)
            .unwrap());
        assert!(store
            .record_event_tx(mk_event("inst-1", "主号", "gemini-4-neon", "units", "ev-1155", t_1155, 3), true)
            .unwrap());

        // Duplicate eventId (retry / SSE split) must NOT double count
        assert!(!store
            .record_event_tx(mk_event("inst-1", "主号", "gemini-4-neon", "units", "ev-1155", t_1155, 3), true)
            .unwrap());

        // Same eventId on a DIFFERENT account/model/unit/instance must be isolated and accepted
        assert!(store
            .record_event_tx(mk_event("inst-1", "副号", "gemini-4-neon", "units", "ev-1155", t_1155, 4), true)
            .unwrap());
        assert!(store
            .record_event_tx(mk_event("inst-2", "主号", "gemini-4-neon", "units", "ev-1155", t_1155, 7), true)
            .unwrap());

        // Simulate power-off & restart recovery from disk
        drop(store);
        let reloaded = WebQuotaUsageStore::from_data_dir(Some(dir.path()));
        // Replay duplicate after restart -> still deduplicated!
        assert!(!reloaded
            .record_event_tx(mk_event("inst-1", "主号", "gemini-4-neon", "units", "ev-0701", t_0701, 2), true)
            .unwrap());

        let (events, confirmed) = reloaded.events_snapshot();
        assert!(confirmed);

        // At 12:00 UTC: 07:00 event is OUTSIDE window; 07:01 (2) + 11:55 (3) + 副号 (4) = 9 for inst-1
        let m_1200 = compute_rolling_5h(&events, "inst-1", t_1200, confirmed, false);
        assert_eq!(m_1200.summary.total_units, 9);
        assert_eq!(m_1200.summary.total_success_requests, 3);
        assert_eq!(m_1200.summary.countdown_source, CountdownSource::LocalRolling);
        assert_eq!(m_1200.summary.next_release_sec, Some(60));
        assert_eq!(m_1200.summary.next_release_units, Some(2));
        assert_eq!(m_1200.by_account["主号"].units, 5);
        assert_eq!(m_1200.by_account["副号"].units, 4);
        // inst-2 is strictly isolated
        let m_inst2 = compute_rolling_5h(&events, "inst-2", t_1200, confirmed, false);
        assert_eq!(m_inst2.summary.total_units, 7);

        // At 12:01 UTC: 07:01 leaves window! Only 11:55 remains (3 + 4 = 7)
        let t_1201 = t_1200 + 60_000;
        let m_1201 = compute_rolling_5h(&events, "inst-1", t_1201, confirmed, false);
        assert_eq!(m_1201.summary.total_units, 7);
        assert_eq!(m_1201.summary.total_success_requests, 2);

        // Legacy daily records compatibility preserved
        assert!(!reloaded.to_daily_records().is_empty());
    }

    #[test]
    fn b03a_missing_history_vs_true_zero_and_upstream_countdown_and_clock_skew() {
        let now_ms: i64 = 1_797_422_400_000;

        // 1. Missing history -> unknownHistory = true, partialData = true
        let unknown = compute_rolling_5h(&[], "default", now_ms, false, false);
        assert!(unknown.summary.unknown_history);
        assert!(unknown.summary.partial_data);
        assert_eq!(unknown.summary.countdown_source, CountdownSource::None);

        // 2. Confirmed baseline with 0 events in window -> TRUE ZERO
        let true_zero = compute_rolling_5h(&[], "default", now_ms, true, false);
        assert!(!true_zero.summary.unknown_history);
        assert!(!true_zero.summary.partial_data);
        assert_eq!(true_zero.summary.total_units, 0);

        // 3. Local request log only (no confirmed units) -> requests only, countdown none
        let req_only_ev = UsageEventRecord {
            instance_id: "default".into(),
            account_alias: "local".into(),
            model_key: "gemini-4-neon".into(),
            unit: "requests".into(),
            event_id: "r-1".into(),
            event_time_ms: now_ms - 60_000,
            amount: 1,
            input_tokens: 10,
            output_tokens: 20,
            success: true,
            rolling_rule_confirmed: false,
            upstream_reset_at_ms: None,
        };
        let req_only = compute_rolling_5h(&[req_only_ev], "default", now_ms, false, false);
        assert_eq!(req_only.summary.unit_label, "requests");
        assert_eq!(req_only.summary.total_success_requests, 1);
        assert!(req_only.summary.unknown_history);
        assert_eq!(req_only.summary.countdown_source, CountdownSource::None);
        assert_eq!(req_only.summary.next_release_sec, None);

        // 4. Upstream reset time takes priority over local rolling
        let mut up_ev = mk_event("default", "主号", "gemini-4-neon", "units", "u-1", now_ms - 120_000, 5);
        up_ev.upstream_reset_at_ms = Some(now_ms + 300_000);
        let up = compute_rolling_5h(&[up_ev], "default", now_ms, true, false);
        assert_eq!(up.summary.countdown_source, CountdownSource::Upstream);
        assert_eq!(up.summary.next_release_sec, Some(300));

        // 5. Clock skew (future event > 60s) withdraws countdown
        let future_ev = mk_event("default", "主号", "gemini-4-neon", "units", "f-1", now_ms + 600_000, 5);
        let past_ev = mk_event("default", "主号", "gemini-4-neon", "units", "p-1", now_ms - 60_000, 2);
        let skewed = compute_rolling_5h(&[future_ev, past_ev], "default", now_ms, true, false);
        assert!(skewed.clock_anomaly);
        assert_eq!(skewed.summary.countdown_source, CountdownSource::None);
        assert_eq!(skewed.summary.next_release_sec, None);
    }

    #[test]
    fn b03_dashboard_window_whitelist_rejects_non_dashboard_and_remote_origins() {
        assert!(verify_dashboard_label_and_url("dashboard", "tauri://localhost/dashboard.html", false).is_ok());
        assert!(verify_dashboard_label_and_url("dashboard", "https://tauri.localhost/dashboard.html", false).is_ok());
        assert!(verify_dashboard_label_and_url("dashboard", "http://localhost:1420/dashboard.html", true).is_ok());

        for bad_label in ["ball", "main", "edge-dock", "ball-menu", "approve"] {
            let err = verify_dashboard_label_and_url(
                bad_label,
                &format!("tauri://localhost/{}.html", bad_label),
                false,
            )
            .unwrap_err();
            assert_eq!(err.code, FusionErrorCode::Denied);
        }

        // Remote / HTTP / dev-in-prod / wrong-path / userinfo rejected
        for bad_url in [
            "https://evil.example/dashboard.html",
            "http://127.0.0.1:8084/dashboard.html",
            "chrome-extension://abc/dashboard.html",
            "tauri://localhost/index.html",
            "tauri://user:pass@localhost/dashboard.html",
        ] {
            let err = verify_dashboard_label_and_url("dashboard", bad_url, false).unwrap_err();
            assert_eq!(err.code, FusionErrorCode::Untrusted);
        }
    }

    #[tokio::test]
    async fn b03_wq_apply_requires_one_time_plan_approval_receipt() {
        let coord = WqPlanCoordinator::default();
        let gate = ApprovalGate::new_for_test(
            Duration::from_secs(5),
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        let preview = coord
            .plan(
                &InstanceRef {
                    instance_id: "default".into(),
                    epoch: 1,
                },
                WebQuotaMode::Managed,
                1,
                WqAction::Disable,
                vec!["账号 #0".into()],
                None,
                None,
            )
            .unwrap();
        let plan_id = preview.plan_id.unwrap();

        // Attached mode must reject account toggle
        let att_err = coord
            .plan(
                &InstanceRef {
                    instance_id: "default".into(),
                    epoch: 1,
                },
                WebQuotaMode::Attached,
                1,
                WqAction::Disable,
                vec!["账号 #0".into()],
                None,
                None,
            )
            .unwrap_err();
        assert_eq!(att_err.code, FusionErrorCode::Denied);

        // Without receipt -> rejected
        let missing_err = coord
            .consume_and_take(&gate, &plan_id, "forged-req", 1)
            .unwrap_err();
        assert_eq!(missing_err.code, FusionErrorCode::Denied);

        // Request real approval via ApprovalGate
        let (req, binding, req_id) = coord.build_approval_binding(&plan_id).unwrap();
        let gate_bg = gate.clone();
        let rid_bg = req_id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(15)).await;
            assert!(gate_bg.resolve(&rid_bg, true, false));
        });
        let dec = gate
            .request_plan_approval(req, binding, Duration::from_secs(2), &|_| {})
            .await;
        assert_eq!(dec, ApprovalDecision::ApprovedOnce);

        // First consumption succeeds
        let taken = coord.consume_and_take(&gate, &plan_id, &req_id, 1).unwrap();
        assert_eq!(taken.action, WqAction::Disable);

        // Replay rejected
        assert!(coord.consume_and_take(&gate, &plan_id, &req_id, 1).is_err());
    }
}
