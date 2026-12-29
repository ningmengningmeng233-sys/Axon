use crate::config::QuotaSourceMode;
use crate::security::approval::{
    ApprovalGate, ApprovalKind, ApprovalRequest, PlanApprovalBinding, PlanReceiptError,
    VerifiedApprovalFacts,
};
use crate::security::cmd_guard::RiskLevel;
use crate::security::window_origin::{verify_app_command_window, verify_app_window_origin};
use crate::webquota::client_tx::{
    ferr, ferr_d, CommitOutcomeState, CommitResult, FusionError, FusionErrorCode, PreviewPlan,
    SanitizedChange,
};
use crate::webquota::instance::sanitize_instance_id;
use crate::webquota::real_quota::{AccountRealQuota, AccountTierGroup};
use crate::webquota::relay::GatewayLoadSnapshot;
use crate::webquota::route::WebQuotaMode;
use crate::webquota::usage::UsageEventRecord;
#[cfg(feature = "fusion-b04")]
use crate::webquota::usage::WebQuotaUsageStore;
use crate::webquota::WebQuotaAccountStatus;
use serde::{Deserialize, Serialize};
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier_group: Option<AccountTierGroup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remain_5h_pct: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remain_7d_pct: Option<u8>,
    #[serde(default)]
    pub quota_stale: bool,
}

#[cfg(feature = "fusion-b04")]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HourlyTrendBucket {
    pub hour_start_ms: i64,
    pub label: String,
    pub units: u64,
    pub requests: u64,
    pub tokens: u64,
}

#[cfg(feature = "fusion-b04")]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageBreakdownRow {
    pub account_alias: String,
    pub model_key: String,
    pub unit: String,
    pub amount: u64,
    pub requests: u64,
}

#[cfg(feature = "fusion-b04")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BatchOutcomeStatus {
    Succeeded,
    Stopped,
    Busy,
    Failed,
    Unchanged,
}

#[cfg(feature = "fusion-b04")]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchAccountOutcome {
    pub account_alias: String,
    pub action: WqAction,
    pub status: BatchOutcomeStatus,
    pub reason_code: String,
    pub message: String,
}

#[cfg(feature = "fusion-b04")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpochUsageEvent {
    pub epoch: u64,
    pub event: UsageEventRecord,
}

#[cfg(feature = "fusion-b04")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EpochIngestOutcome {
    Accepted,
    Duplicate,
    DroppedStaleEpoch,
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
    #[serde(default)]
    pub quota_source: QuotaSourceMode,
    #[serde(default)]
    pub real_quotas: Vec<AccountRealQuota>,
    #[cfg(feature = "fusion-b04")]
    #[serde(default)]
    pub trend_12h: Vec<HourlyTrendBucket>,
    #[cfg(feature = "fusion-b04")]
    #[serde(default)]
    pub breakdown: Vec<UsageBreakdownRow>,
    #[cfg(feature = "fusion-b04")]
    #[serde(default)]
    pub last_batch_outcomes: Vec<BatchAccountOutcome>,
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
        "unknown" => (AccountRowState::Ready, Some("pending_probe".to_string())),
        "disabled" | "stopped" => (AccountRowState::Stopped, None),
        "cooldown" | "backoff" | "rate_limited" => {
            (AccountRowState::Cooldown, Some("cooldown".to_string()))
        }
        "dead" | "auth_required" | "unauthorized" | "expired" | "not_logged_in" => {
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

#[cfg(feature = "fusion-b04")]
pub const HOUR_MS: i64 = 3_600_000;
#[cfg(feature = "fusion-b04")]
pub const TREND_HOURS: usize = 12;

/// Computes 12 hourly buckets ending at the current UTC hour from `UsageEventJournal`.
#[cfg(feature = "fusion-b04")]
pub fn compute_12h_hourly_trend(
    events: &[UsageEventRecord],
    instance_id: &str,
    now_ms: i64,
    is_attached_external: bool,
) -> Vec<HourlyTrendBucket> {
    if now_ms <= 0 {
        return Vec::new();
    }
    let cur_hour_ms = now_ms - now_ms.rem_euclid(HOUR_MS);
    let start_hour_ms = cur_hour_ms.saturating_sub(((TREND_HOURS - 1) as i64) * HOUR_MS);
    let end_exclusive_ms = cur_hour_ms.saturating_add(HOUR_MS);

    let mut buckets: Vec<HourlyTrendBucket> = (0..TREND_HOURS)
        .map(|i| {
            let h_ms = start_hour_ms.saturating_add((i as i64) * HOUR_MS);
            let hour = h_ms.div_euclid(HOUR_MS).rem_euclid(24);
            HourlyTrendBucket {
                hour_start_ms: h_ms,
                label: format!("{:02}:00", hour),
                units: 0,
                requests: 0,
                tokens: 0,
            }
        })
        .collect();

    for ev in events {
        if ev.instance_id != instance_id || !ev.success {
            continue;
        }
        if ev.event_time_ms < start_hour_ms
            || ev.event_time_ms > now_ms
            || ev.event_time_ms >= end_exclusive_ms
        {
            continue;
        }
        let idx = ((ev.event_time_ms - start_hour_ms) / HOUR_MS) as usize;
        if let Some(b) = buckets.get_mut(idx) {
            b.requests = b.requests.saturating_add(1);
            b.tokens = b
                .tokens
                .saturating_add(ev.input_tokens.saturating_add(ev.output_tokens));
            if !is_attached_external && ev.unit == "units" {
                b.units = b.units.saturating_add(ev.amount);
            }
        }
    }
    buckets
}

/// Computes 5-hour rolling breakdown grouped by sanitized `(accountAlias, modelKey, unit)`.
#[cfg(feature = "fusion-b04")]
pub fn compute_5h_breakdown(
    events: &[UsageEventRecord],
    instance_id: &str,
    now_ms: i64,
    is_attached_external: bool,
) -> Vec<UsageBreakdownRow> {
    if now_ms <= 0 {
        return Vec::new();
    }
    let window_start_ms = now_ms.saturating_sub(FIVE_HOURS_MS);
    let mut grouped: BTreeMap<(String, String, String), (u64, u64)> = BTreeMap::new();

    for ev in events {
        if ev.instance_id != instance_id || !ev.success {
            continue;
        }
        if ev.event_time_ms <= window_start_ms || ev.event_time_ms > now_ms {
            continue;
        }
        let alias = sanitize_account_alias(&ev.account_alias, 0);
        let model = ev.model_key.trim();
        let model_key = if model.is_empty() {
            "gemini-web".to_string()
        } else {
            model.to_string()
        };
        let (unit, add_amount) = if is_attached_external {
            ("requests".to_string(), 1u64)
        } else {
            let u = ev.unit.trim();
            let u_str = if u.is_empty() { "requests" } else { u }.to_string();
            (u_str, ev.amount)
        };
        let entry = grouped.entry((alias, model_key, unit)).or_insert((0, 0));
        entry.0 = entry.0.saturating_add(add_amount);
        entry.1 = entry.1.saturating_add(1);
    }

    let mut rows: Vec<UsageBreakdownRow> = grouped
        .into_iter()
        .map(
            |((account_alias, model_key, unit), (amount, requests))| UsageBreakdownRow {
                account_alias,
                model_key,
                unit,
                amount,
                requests,
            },
        )
        .collect();
    rows.sort_by(|a, b| {
        b.amount
            .cmp(&a.amount)
            .then_with(|| b.requests.cmp(&a.requests))
            .then_with(|| a.account_alias.cmp(&b.account_alias))
            .then_with(|| a.model_key.cmp(&b.model_key))
            .then_with(|| a.unit.cmp(&b.unit))
    });
    rows
}

/// Returns true when an incoming or replayed event belongs to an older epoch (`epoch < current_epoch`).
pub fn is_stale_epoch(event_epoch: u64, current_epoch: u64) -> bool {
    current_epoch > 0 && event_epoch < current_epoch
}

/// Guards usage journal writes against delayed or replayed events from superseded epochs.
#[cfg(feature = "fusion-b04")]
pub fn ingest_epoch_guarded_event(
    store: &WebQuotaUsageStore,
    current_epoch: u64,
    scoped: EpochUsageEvent,
    also_daily_tokens: bool,
) -> Result<EpochIngestOutcome, String> {
    if is_stale_epoch(scoped.epoch, current_epoch) {
        return Ok(EpochIngestOutcome::DroppedStaleEpoch);
    }
    if store.record_event_tx(scoped.event, also_daily_tokens)? {
        Ok(EpochIngestOutcome::Accepted)
    } else {
        Ok(EpochIngestOutcome::Duplicate)
    }
}

/// Evaluates each selected account independently without auto-switching or retrying.
#[cfg(feature = "fusion-b04")]
pub async fn run_batch_account_toggles<F, Fut>(
    accounts: &[String],
    enable: bool,
    mut toggle_fn: F,
) -> Vec<BatchAccountOutcome>
where
    F: FnMut(String, bool) -> Fut,
    Fut: std::future::Future<Output = BatchAccountOutcome>,
{
    let mut outcomes = Vec::with_capacity(accounts.len());
    for acc in accounts {
        outcomes.push(toggle_fn(acc.clone(), enable).await);
    }
    outcomes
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
            last_error: if is_cfg_disabled { None } else { acc.last_error.clone() },
            tier_group: None,
            remain_5h_pct: None,
            remain_7d_pct: None,
            quota_stale: false,
        });
    }
    rows
}

/// 将本地只读缓存的脱敏 `AccountRealQuota` 按账号 ID 映射（或序号）挂载到 `WebQuotaAccountRow`，零网络 I/O。
pub fn attach_cached_real_quotas(
    rows: &mut [WebQuotaAccountRow],
    account_id_map: &HashMap<String, u64>,
    real_quotas: &[AccountRealQuota],
) {
    if rows.is_empty() || real_quotas.is_empty() {
        return;
    }
    let by_id: HashMap<i64, &AccountRealQuota> =
        real_quotas.iter().map(|q| (q.account_id, q)).collect();
    for (idx, row) in rows.iter_mut().enumerate() {
        let matched = account_id_map
            .get(&row.account_alias)
            .and_then(|&id| by_id.get(&(id as i64)).copied())
            .or_else(|| real_quotas.get(idx));
        if let Some(rq) = matched {
            row.tier_group = Some(rq.tier_group);
            row.remain_5h_pct = rq.remain_5h_pct;
            row.remain_7d_pct = rq.remain_7d_pct;
            row.quota_stale = rq.is_stale;
            if row.last_error_code.is_none() {
                row.last_error_code = rq.error_code.clone();
            }
        }
    }
}

/// Strictly validates caller window label == "dashboard" and URL origin matches
/// bundled `dashboard.html` (rejects `ball`, `main`, `edge-dock`, `ball-menu`, `approve`, and any remote URL).
pub fn verify_dashboard_label_and_url(
    label: &str,
    url_str: &str,
    is_dev: bool,
) -> Result<(), FusionError> {
    verify_app_window_origin(
        label,
        url_str,
        is_dev,
        false,
        "当前窗口无权调用网页额度管理接口，仅限本机仪表板",
        FusionErrorCode::Untrusted,
    )
}

pub fn verify_dashboard_command_window(window: &tauri::WebviewWindow) -> Result<(), FusionError> {
    verify_app_command_window(
        window,
        false,
        "当前窗口无权调用网页额度管理接口，仅限本机仪表板",
        FusionErrorCode::Untrusted,
    )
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
    #[cfg(feature = "fusion-b04")]
    last_batch_outcomes: Mutex<Vec<BatchAccountOutcome>>,
}

impl Default for WqPlanCoordinator {
    fn default() -> Self {
        Self {
            pending: Mutex::new(HashMap::new()),
            #[cfg(feature = "fusion-b04")]
            last_batch_outcomes: Mutex::new(Vec::new()),
        }
    }
}

fn validate_safe_ref(raw: &str, field: &str) -> Result<String, FusionError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err(ferr_d(FusionErrorCode::Denied, field, &"参数长度无效", false, "check_input"));
    }
    if trimmed.contains('@')
        || trimmed.contains("..")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.chars().any(|c| c.is_control())
    {
        return Err(ferr_d(FusionErrorCode::Denied, field, &"参数包含不安全字符", false, "check_input"));
    }
    Ok(trimmed.to_string())
}

fn map_wq_receipt_err(err: PlanReceiptError) -> FusionError {
    match err {
        PlanReceiptError::KillSwitched => ferr(
            FusionErrorCode::Denied,
            "已触发紧急断开，当前计划已作废",
            false,
            "release_kill_switch",
        ),
        PlanReceiptError::MissingOrAlreadyConsumed => ferr(
            FusionErrorCode::Denied,
            "缺少有效本机单次审批凭证或凭证已被核销，拒绝执行",
            false,
            "request_approval",
        ),
        PlanReceiptError::Expired | PlanReceiptError::PermissionEpochStale | PlanReceiptError::EpochMismatch => {
            ferr(
                FusionErrorCode::StaleEpoch,
                "审批凭证已过期或状态代次已变化，请重新预览并确认",
                false,
                "re_preview",
            )
        }
        PlanReceiptError::PlanMismatch
        | PlanReceiptError::DigestMismatch
        | PlanReceiptError::InstanceMismatch => ferr(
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
        let clean_inst = sanitize_instance_id(&instance.instance_id)
            .map_err(|e| ferr(FusionErrorCode::Denied, &e, false, "check_instance"))?;
        if instance.epoch != 0 && current_epoch != 0 && instance.epoch != current_epoch {
            return Err(ferr(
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
            return Err(ferr(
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
                return Err(ferr(
                    FusionErrorCode::Denied,
                    "账号引用格式不合法，必须使用本机匿名别名",
                    false,
                    "check_account",
                ));
            }
            clean_accounts.push(trimmed.to_string());
        }

        if matches!(action, WqAction::Enable | WqAction::Disable) && clean_accounts.is_empty() {
            return Err(ferr(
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

        let mut hasher = crate::crypto_util::sha256_context();
        hasher.update(plan_id.as_bytes());
        hasher.update(clean_inst.as_bytes());
        hasher.update(&bound_epoch.to_le_bytes());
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
        let d = hasher.finish();
        let mut plan_digest = [0u8; 32];
        plan_digest.copy_from_slice(d.as_ref());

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
            ferr(
                FusionErrorCode::StaleEpoch,
                "操作计划不存在或已失效，请重新生成预览",
                false,
                "re_preview",
            )
        })?;
        if now_ms > plan.expires_at_unix_ms {
            return Err(ferr(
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
                ferr(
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
            return Err(ferr(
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
        let taken = guard.remove(plan_id).ok_or_else(|| {
            ferr(
                FusionErrorCode::StaleEpoch,
                "操作计划已被消费或已失效",
                false,
                "re_preview",
            )
        })?;
        drop(guard);
        #[cfg(feature = "fusion-b04")]
        if matches!(taken.action, WqAction::Enable | WqAction::Disable) {
            self.last_batch_outcomes
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clear();
        }
        Ok(taken)
    }

    #[cfg(feature = "fusion-b04")]
    pub fn record_batch_outcome(&self, outcome: BatchAccountOutcome) {
        let mut guard = self
            .last_batch_outcomes
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(existing) = guard
            .iter_mut()
            .find(|item| item.account_alias == outcome.account_alias)
        {
            *existing = outcome;
        } else {
            guard.push(outcome);
        }
    }

    #[cfg(feature = "fusion-b04")]
    pub fn last_batch_outcomes(&self) -> Vec<BatchAccountOutcome> {
        self.last_batch_outcomes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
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

    #[cfg(feature = "fusion-b04")]
    #[test]
    fn b04_12h_trend_buckets_and_5h_breakdown_sanitize_and_group() {
        // 2026-12-16 12:30:00 UTC
        let t_now: i64 = 1_797_424_200_000;
        let t_cur_hour = t_now - t_now.rem_euclid(HOUR_MS); // 12:00 UTC
        let t_h_minus_11 = t_cur_hour - 11 * HOUR_MS; // 01:00 UTC
        let t_h_minus_12 = t_cur_hour - 12 * HOUR_MS; // 00:00 UTC (outside 12h)
        let t_in_5h = t_now - 2 * HOUR_MS; // 10:30 UTC (inside both 5h and 12h)
        let t_outside_5h = t_now - FIVE_HOURS_MS - 60_000; // 07:29 UTC (outside 5h, inside 12h)

        let mut email_ev = mk_event("inst-1", "alice@example.com", "gemini-4-neon", "units", "e-1", t_in_5h, 4);
        email_ev.input_tokens = 200;
        email_ev.output_tokens = 100;
        let mut fail_ev = mk_event("inst-1", "主号", "gemini-4-neon", "units", "e-fail", t_in_5h, 99);
        fail_ev.success = false;
        let events = vec![
            mk_event("inst-1", "主号", "gemini-4-neon", "units", "e-old12", t_h_minus_12 + 60_000, 50),
            mk_event("inst-1", "主号", "gemini-4-neon", "units", "e-h1", t_h_minus_11 + 60_000, 3),
            mk_event("inst-1", "主号", "gemini-4-neon", "units", "e-out5", t_outside_5h, 5),
            email_ev,
            mk_event("inst-1", "主号", "gemini-4-hydrogen", "requests", "e-2", t_in_5h + 10_000, 2),
            mk_event("inst-1", "主号", "gemini-4-neon", "units", "e-3", t_now - 60_000, 6),
            fail_ev,
            mk_event("inst-other", "主号", "gemini-4-neon", "units", "e-other", t_now - 60_000, 88),
        ];

        let trend = compute_12h_hourly_trend(&events, "inst-1", t_now, false);
        assert_eq!(trend.len(), 12);
        assert_eq!(trend[0].hour_start_ms, t_h_minus_11);
        assert_eq!(trend[0].units, 3);
        assert_eq!(trend[0].requests, 1);
        assert_eq!(trend[11].hour_start_ms, t_cur_hour);
        assert_eq!(trend[11].units, 6);
        let total_trend_units: u64 = trend.iter().map(|b| b.units).sum();
        assert_eq!(total_trend_units, 3 + 5 + 4 + 6);

        // Attached mode zeroes units in 12h trend and normalizes breakdown to requests
        let attached_trend = compute_12h_hourly_trend(&events, "inst-1", t_now, true);
        assert!(attached_trend.iter().all(|b| b.units == 0));
        assert_eq!(attached_trend[11].requests, 1);

        let bd = compute_5h_breakdown(&events, "inst-1", t_now, false);
        assert_eq!(bd.len(), 3);
        // Must sanitize email alias and exclude failed / >5h / other instance events
        assert!(bd.iter().all(|r| !r.account_alias.contains('@')));
        assert_eq!(bd[0].account_alias, "主号");
        assert_eq!(bd[0].model_key, "gemini-4-neon");
        assert_eq!(bd[0].unit, "units");
        assert_eq!(bd[0].amount, 6);
        assert_eq!(bd[1].account_alias, "账号 #0");
        assert_eq!(bd[1].amount, 4);
        assert_eq!(bd[2].model_key, "gemini-4-hydrogen");
        assert_eq!(bd[2].unit, "requests");
        assert_eq!(bd[2].amount, 2);

        let attached_bd = compute_5h_breakdown(&events, "inst-1", t_now, true);
        assert!(attached_bd.iter().all(|r| r.unit == "requests"));
    }

    #[cfg(feature = "fusion-b04")]
    #[test]
    fn b04_stale_epoch_events_are_isolated_from_active_journal() {
        let dir = tempfile::tempdir().unwrap();
        let store = WebQuotaUsageStore::from_data_dir(Some(dir.path()));
        let now_ms = 1_797_424_200_000;

        // Active epoch is 3; delayed events from epoch 1 and 2 must be dropped without polluting counts
        let out_old = ingest_epoch_guarded_event(
            &store,
            3,
            EpochUsageEvent {
                epoch: 2,
                event: mk_event("inst-1", "主号", "gemini-4-neon", "units", "late-2", now_ms - 5_000, 99),
            },
            false,
        )
        .unwrap();
        assert_eq!(out_old, EpochIngestOutcome::DroppedStaleEpoch);

        let out_zero = ingest_epoch_guarded_event(
            &store,
            3,
            EpochUsageEvent {
                epoch: 0,
                event: mk_event("inst-1", "主号", "gemini-4-neon", "units", "late-0", now_ms - 4_000, 50),
            },
            false,
        )
        .unwrap();
        assert_eq!(out_zero, EpochIngestOutcome::DroppedStaleEpoch);

        // Current epoch event accepted; duplicate dropped
        let out_cur = ingest_epoch_guarded_event(
            &store,
            3,
            EpochUsageEvent {
                epoch: 3,
                event: mk_event("inst-1", "主号", "gemini-4-neon", "units", "cur-3", now_ms - 3_000, 7),
            },
            false,
        )
        .unwrap();
        assert_eq!(out_cur, EpochIngestOutcome::Accepted);
        assert_eq!(
            ingest_epoch_guarded_event(
                &store,
                3,
                EpochUsageEvent {
                    epoch: 3,
                    event: mk_event("inst-1", "主号", "gemini-4-neon", "units", "cur-3", now_ms - 3_000, 7),
                },
                false,
            )
            .unwrap(),
            EpochIngestOutcome::Duplicate
        );

        let (events, _) = store.events_snapshot();
        assert_eq!(events.len(), 1);
        let rolling = compute_rolling_5h(&events, "inst-1", now_ms, true, false);
        assert_eq!(rolling.summary.total_units, 7);
    }

    #[cfg(feature = "fusion-b04")]
    #[tokio::test]
    async fn b04_batch_account_toggle_reports_partial_success_busy_failed_without_retry() {
        let accounts = vec![
            "账号 #0".to_string(),
            "账号 #1".to_string(),
            "账号 #2".to_string(),
            "账号 #3".to_string(),
        ];
        let mut calls: Vec<String> = Vec::new();
        let outcomes = run_batch_account_toggles(&accounts, false, |alias, enable| {
            calls.push(alias.clone());
            async move {
                match alias.as_str() {
                    "账号 #0" => BatchAccountOutcome {
                        account_alias: alias,
                        action: if enable { WqAction::Enable } else { WqAction::Disable },
                        status: BatchOutcomeStatus::Stopped,
                        reason_code: "ok".into(),
                        message: "已停用".into(),
                    },
                    "账号 #1" => BatchAccountOutcome {
                        account_alias: alias,
                        action: if enable { WqAction::Enable } else { WqAction::Disable },
                        status: BatchOutcomeStatus::Busy,
                        reason_code: "account_busy".into(),
                        message: "账号正忙，未执行停用".into(),
                    },
                    "账号 #2" => BatchAccountOutcome {
                        account_alias: alias,
                        action: if enable { WqAction::Enable } else { WqAction::Disable },
                        status: BatchOutcomeStatus::Failed,
                        reason_code: "gateway_error".into(),
                        message: "网关拒绝切换，未自动重试".into(),
                    },
                    _ => BatchAccountOutcome {
                        account_alias: alias,
                        action: if enable { WqAction::Enable } else { WqAction::Disable },
                        status: BatchOutcomeStatus::Unchanged,
                        reason_code: "unchanged".into(),
                        message: "已处于停用状态".into(),
                    },
                }
            }
        })
        .await;

        // Every account attempted exactly once (no auto-retry, no auto-switch)
        assert_eq!(calls, accounts);
        assert_eq!(outcomes.len(), 4);
        assert_eq!(outcomes[0].status, BatchOutcomeStatus::Stopped);
        assert_eq!(outcomes[1].status, BatchOutcomeStatus::Busy);
        assert_eq!(outcomes[2].status, BatchOutcomeStatus::Failed);
        assert_eq!(outcomes[3].status, BatchOutcomeStatus::Unchanged);
    }

    #[test]
    fn map_account_state_separates_pending_unknown_from_dead_auth_failure() {
        assert_eq!(
            map_account_state("unknown"),
            (AccountRowState::Ready, Some("pending_probe".to_string()))
        );
        assert_eq!(
            map_account_state("dead"),
            (AccountRowState::AuthRequired, Some("auth_required".to_string()))
        );
        assert_eq!(map_account_state("ok"), (AccountRowState::Ready, None));
        assert_eq!(map_account_state("disabled"), (AccountRowState::Stopped, None));
    }
}
