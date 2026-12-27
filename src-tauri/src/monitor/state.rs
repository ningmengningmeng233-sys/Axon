//! 监控引擎核心状态模型、DTO 与控制台 URL 清洗。

use crate::config::{CurrencyCode, CustomApiPlanConfig, UsagePeriodKey};
use crate::monitor::daily_spend::{DailySpendSnapshot, DailySpendTracker};
use crate::monitor::limits::default_unconfigured_limits;
use crate::monitor::ports::ExternalUsageSource;
use crate::monitor::pushed_store::PushedPlanStore;
use crate::monitor::tokscale::{
    DailyClientModelRecord, ModelThroughputSample, WindowedModelEntry,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64};
use std::sync::{Arc, Mutex, RwLock};

pub(super) const SELF_SYNC_THROTTLE_MS: u64 = 600_000;
pub(super) const FULL_GRAPH_INTERVAL_MS: u64 = 900_000;

pub(super) const DEFAULT_USD_TO_CNY: f64 = 7.20;
pub(super) const RATE_CACHE_TTL_MS: u64 = 24 * 60 * 60 * 1000;
pub(super) const MAX_DAILY_HISTORY_DAYS: usize = 370;
const MAX_CONSOLE_URL_LEN: usize = 512;
const MAX_RAW_CONSOLE_URL_LEN: usize = 2048;
pub(super) const PUSHED_PLANS_FILE: &str = "pushed_plans.json";

pub(super) const EXCHANGE_RATE_SOURCES: &[&str] = &[
    "https://cdn.jsdelivr.net/npm/@fawazahmed0/currency-api@latest/v1/currencies/usd.json",
    "https://latest.currency-api.pages.dev/v1/currencies/usd.json",
];

pub(crate) fn deserialize_legacy_client_or_source<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = String::deserialize(deserializer)?;
    if raw.eq_ignore_ascii_case("lingoball") {
        Ok("axon".to_string())
    } else {
        Ok(raw)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelUsageItem {
    pub model: String,
    #[serde(deserialize_with = "deserialize_legacy_client_or_source")]
    pub provider: String,
    #[serde(deserialize_with = "deserialize_legacy_client_or_source")]
    pub client_id: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub reasoning_tokens: u64,
    pub total_tokens: u64,
    pub cost_usd: f64,
    pub message_count: u64,
    pub ms_per_1k_tokens: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClientUsageItem {
    #[serde(deserialize_with = "deserialize_legacy_client_or_source")]
    pub id: String,
    pub label: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub reasoning_tokens: u64,
    pub total_tokens: u64,
    pub cost_usd: f64,
    pub message_count: u64,
    pub ms_per_1k_tokens: Option<f64>,
    #[serde(deserialize_with = "deserialize_legacy_client_or_source")]
    pub source: String,
    pub models: Vec<ModelUsageItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DailyUsageBucket {
    pub date: String,
    pub weekday: u8,
    pub total_tokens: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cost_usd: f64,
    pub message_count: u64,
    pub by_client: HashMap<String, u64>,
    pub by_client_cost: HashMap<String, f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectClientShare {
    #[serde(deserialize_with = "deserialize_legacy_client_or_source")]
    pub id: String,
    pub label: String,
    pub total_tokens: u64,
    pub cost_usd: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectUsageItem {
    pub key: String,
    pub label: String,
    pub path: Option<String>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub reasoning_tokens: u64,
    pub total_tokens: u64,
    pub cost_usd: f64,
    pub message_count: u64,
    pub session_count: u64,
    pub clients: Vec<ProjectClientShare>,
    pub models: Vec<ModelUsageItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PeriodMonitorStats {
    pub period: UsagePeriodKey,
    pub total_tokens: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub reasoning_tokens: u64,
    pub cost_usd: f64,
    pub message_count: u64,
    pub cache_hit_ratio: f64,
    pub clients: Vec<ClientUsageItem>,
    pub models: Vec<ModelUsageItem>,
    #[serde(default)]
    pub projects: Vec<ProjectUsageItem>,
}

impl PeriodMonitorStats {
    pub fn empty(period: UsagePeriodKey) -> Self {
        Self {
            period,
            total_tokens: 0,
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            reasoning_tokens: 0,
            cost_usd: 0.0,
            message_count: 0,
            cache_hit_ratio: 0.0,
            clients: Vec::new(),
            models: Vec::new(),
            projects: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LimitWindowItem {
    pub label: String,
    pub used_percent: f64,
    pub remaining_percent: f64,
    pub reset_at_unix: Option<i64>,
    pub reset_text: String,
    pub balance_text: Option<String>,
    pub burn_rate_per_hour: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LimitProviderStatus {
    pub id: String,
    pub label: String,
    pub status: String,
    pub plan_label: Option<String>,
    pub windows: Vec<LimitWindowItem>,
    pub error_message: Option<String>,
    pub updated_at_ms: u64,
    pub has_credential: bool,
    pub credential_source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_reason: Option<String>,
    #[serde(default)]
    pub billing_mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_balance: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_currency: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub console_url: Option<String>,
    #[serde(skip)]
    pub cred_fingerprint: Option<String>,
}

fn is_sensitive_console_query_key(raw_key: &str) -> bool {
    let norm: String = raw_key
        .trim()
        .chars()
        .filter(|c| *c != '_' && *c != '-')
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if norm.is_empty() {
        return false;
    }
    matches!(
        norm.as_str(),
        "key"
            | "code"
            | "auth"
            | "jwt"
            | "sid"
            | "sig"
            | "signature"
            | "cookie"
            | "cookies"
            | "bearer"
            | "pwd"
            | "pass"
            | "passwd"
            | "credential"
            | "credentials"
            | "authorization"
            | "oauth"
    ) || norm.contains("token")
        || norm.contains("secret")
        || norm.contains("password")
        || norm.contains("passwd")
        || norm.contains("session")
        || norm.contains("apikey")
        || norm.contains("auth")
}

fn fragment_has_sensitive_param(fragment: &str) -> bool {
    for part in fragment.split(['&', ';', '?']) {
        if let Some((k, _)) = part.split_once('=') {
            if is_sensitive_console_query_key(k) {
                return true;
            }
        }
    }
    false
}

/// Sanitizes an optional external console URL before storing or surfacing to the UI.
/// - Only allows `https://` with non-empty host and no userinfo, or explicit loopback
///   `http://127.0.0.1[:port]/...` / `http://localhost[:port]/...`.
/// - Rejects `javascript:`, `data:`, `file:`, credentials-in-URL, control/whitespace chars.
/// - Strips sensitive query parameters (`token`, `access_token`, `api_key`, `key`, `secret`,
///   `code`, `auth`, `password`, `session`, etc.) while keeping harmless navigation params
///   such as `workspaceId`.
/// - Enforces final URL length <= 512 bytes.
pub fn sanitize_console_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_RAW_CONSOLE_URL_LEN
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let mut parsed = reqwest::Url::parse(trimmed).ok()?;
    let scheme = parsed.scheme();
    if scheme != "https" && scheme != "http" {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let host_raw = parsed.host_str()?;
    let host_lower = host_raw
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host_lower.is_empty() {
        return None;
    }
    if scheme == "http" && host_lower != "127.0.0.1" && host_lower != "localhost" {
        return None;
    }

    if parsed.query().is_some() {
        let kept: Vec<(String, String)> = parsed
            .query_pairs()
            .filter(|(k, _)| !is_sensitive_console_query_key(k))
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        if kept.is_empty() {
            parsed.set_query(None);
        } else {
            let mut pairs = parsed.query_pairs_mut();
            pairs.clear();
            for (k, v) in kept {
                pairs.append_pair(&k, &v);
            }
        }
    }

    if let Some(frag) = parsed.fragment() {
        if fragment_has_sensitive_param(frag) {
            parsed.set_fragment(None);
        }
    }

    let final_url = parsed.as_str();
    if final_url.len() > MAX_CONSOLE_URL_LEN {
        return None;
    }
    Some(final_url.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MonitorSummaryKpis {
    pub active_days: usize,
    pub current_streak: usize,
    pub longest_streak: usize,
    pub peak_day_date: Option<String>,
    pub peak_day_tokens: u64,
    pub top_client_id: Option<String>,
    pub top_client_label: Option<String>,
    pub top_model: Option<String>,
    #[serde(default, alias = "lingoball_saved_tokens")]
    pub axon_saved_tokens: u64,
    #[serde(default, alias = "lingoball_calls")]
    pub axon_calls: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalRuntimeInfo {
    pub id: String,
    pub label: String,
    pub running: bool,
    pub loaded_models: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonitorSnapshot {
    pub loading: bool,
    pub tokscale_available: bool,
    pub tokscale_version: Option<String>,
    pub currency: CurrencyCode,
    pub usd_to_cny: f64,
    pub rate_source: String,
    pub periods: HashMap<String, PeriodMonitorStats>,
    pub daily_history: Vec<DailyUsageBucket>,
    pub limits: Vec<LimitProviderStatus>,
    pub kpis: MonitorSummaryKpis,
    pub local_runtimes: Vec<LocalRuntimeInfo>,
    pub last_scan_ms: u64,
    pub last_error: Option<String>,
    #[serde(default)]
    pub daily_spend: DailySpendSnapshot,
    #[serde(default)]
    pub fast_scan_active: bool,
    #[serde(default)]
    pub scan_fallback_note: Option<String>,
}

impl MonitorSnapshot {
    pub fn empty(currency: CurrencyCode) -> Self {
        let mut periods = HashMap::new();
        for p in UsagePeriodKey::ALL_KEYS {
            periods.insert(p.as_str().to_string(), PeriodMonitorStats::empty(p));
        }
        Self {
            loading: false,
            tokscale_available: false,
            tokscale_version: None,
            currency,
            usd_to_cny: DEFAULT_USD_TO_CNY,
            rate_source: "fallback".to_string(),
            periods,
            daily_history: Vec::new(),
            limits: default_unconfigured_limits(),
            kpis: MonitorSummaryKpis::default(),
            local_runtimes: Vec::new(),
            last_scan_ms: 0,
            last_error: None,
            daily_spend: DailySpendSnapshot::default(),
            fast_scan_active: false,
            scan_fallback_note: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecordCoverageRange {
    pub min_date: Option<String>,
    pub max_date: Option<String>,
    pub full_history_covered: bool,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct PersistedMonitorRecords {
    pub(super) version: u32,
    pub(super) live_records: Vec<DailyClientModelRecord>,
    pub(super) coverage_by_source: HashMap<String, RecordCoverageRange>,
}

/// 标识一次异步额度探针刷新的代次与作用范围，用于统一提交器拦截旧刷新晚到。
#[derive(Debug, Clone)]
pub struct LimitsRefreshTicket {
    pub(super) started_gen: u64,
    pub(super) target_provider: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) struct RateState {
    pub(super) usd_to_cny: f64,
    pub(super) source: String,
    pub(super) fetched_at_ms: u64,
}

pub struct MonitorEngine {
    pub(super) snapshot: RwLock<MonitorSnapshot>,
    pub(super) last_live_records: RwLock<Vec<DailyClientModelRecord>>,
    pub(super) record_coverage: RwLock<HashMap<String, RecordCoverageRange>>,
    pub(super) last_today_samples: RwLock<Vec<ModelThroughputSample>>,
    pub(super) last_window_entries: RwLock<HashMap<String, Vec<WindowedModelEntry>>>,
    pub(super) exe_dir: Option<PathBuf>,
    pub(super) data_dir: Option<PathBuf>,
    pub(super) cache_path: Option<PathBuf>,
    pub(super) records_path: Option<PathBuf>,
    pub(super) pushed_plans_path: Option<PathBuf>,
    pub(super) refresh_lock: tokio::sync::Mutex<()>,
    pub(super) last_self_sync_ms: AtomicU64,
    pub(super) last_sources_fp: AtomicU64,
    pub(super) last_full_graph_ms: AtomicU64,
    pub(super) last_graph_day: AtomicI64,
    pub(super) cached_tokscale_version: RwLock<Option<String>>,
    pub(super) rate_state: RwLock<RateState>,
    pub(super) daily_spend: Mutex<DailySpendTracker>,
    pub(super) last_axon_today_tokens: AtomicU64,
    pub(super) first_scan_done: AtomicBool,
    pub(super) pending_force_rescan: AtomicBool,
    pub(super) webquota_usage: RwLock<Option<Arc<dyn ExternalUsageSource>>>,
    pub(super) pushed_store: Arc<PushedPlanStore>,
    pub(super) limits_commit_lock: Mutex<()>,
    pub(super) refresh_seq: AtomicU64,
    pub(super) provider_committed_gen: Mutex<HashMap<String, u64>>,
    pub(super) configured_custom_plans: RwLock<Option<Vec<CustomApiPlanConfig>>>,
    pub(super) cache_persist_lock: Mutex<u64>,
    pub(super) cache_version_seq: AtomicU64,
}
