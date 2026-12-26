#[cfg(all(windows, feature = "fusion-p1"))]
pub mod cage;
#[cfg(all(test, windows, feature = "fusion-p1"))]
mod cage_tests;
#[cfg(all(windows, feature = "fusion-p1"))]
pub mod cage_trust;
pub mod daily_spend;
pub mod export;
pub mod limits;
pub mod ports;
pub mod pushed_store;
pub mod task_watchdog;
pub mod tokscale;
pub use axon_core::zcode_discovery;

use crate::config::{AppConfig, CurrencyCode, CustomApiPlanConfig, UsagePeriodKey};
pub use crate::monitor::daily_spend::{
    DailySpendChannelRecord, DailySpendDisk, DailySpendSnapshot, DailySpendTracker,
};
pub use crate::monitor::pushed_store::{
    DiskPushedStoreIo, FnPushedStoreIo, InMemoryPushedStoreIo, PlanPushOutcome, PlanPushRequest,
    PlanRevocationNotice, PlanRevocationRecord, PlanRevokeAckOutcome, PlanRevokeAckRequest,
    PlanRevokeOutcome, PushedPlanBinding, PushedPlanStore, PushedStoreIo, PushedStoreLoadState,
    PushPlanError, RawStoreRead, MAX_PUSHED_PLANS,
};
use crate::monitor::limits::{default_unconfigured_limits, now_unix_ms, sort_limits_soonest_first};
use crate::monitor::ports::ExternalUsageSource;
use crate::monitor::tokscale::{
    client_display_label, ensure_tokscale_binary,
    is_tokscale_timeout_error, normalize_project_identity, parse_tokscale_graph_json,
    parse_tokscale_windowed_models_json, query_tokscale_version,
    run_hidden_command_stdout_with_proxy, run_pre_scan_self_syncs, DailyClientModelRecord,
    ModelThroughputSample, WindowedModelEntry,
};
use crate::token_stats::{civil_from_days, current_local_stamp, days_from_civil, TokenStatsSnapshot};
use serde::{Deserialize, Serialize};
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, UNIX_EPOCH};

const SELF_SYNC_THROTTLE_MS: u64 = 600_000;
const FULL_GRAPH_INTERVAL_MS: u64 = 900_000;

const DEFAULT_USD_TO_CNY: f64 = 7.20;
const RATE_CACHE_TTL_MS: u64 = 24 * 60 * 60 * 1000;
const MAX_DAILY_HISTORY_DAYS: usize = 370;
const MAX_CONSOLE_URL_LEN: usize = 512;
const MAX_RAW_CONSOLE_URL_LEN: usize = 2048;
const PUSHED_PLANS_FILE: &str = "pushed_plans.json";

const EXCHANGE_RATE_SOURCES: &[&str] = &[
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
struct PersistedMonitorRecords {
    version: u32,
    live_records: Vec<DailyClientModelRecord>,
    coverage_by_source: HashMap<String, RecordCoverageRange>,
}

/// 标识一次异步额度探针刷新的代次与作用范围，用于统一提交器拦截旧刷新晚到。
#[derive(Debug, Clone)]
pub struct LimitsRefreshTicket {
    started_gen: u64,
    target_provider: Option<String>,
}

fn build_browser_push_waiting_placeholder(plan: &CustomApiPlanConfig) -> LimitProviderStatus {
    let label = if plan.label.trim().is_empty() {
        plan.id.as_str()
    } else {
        plan.label.as_str()
    };
    LimitProviderStatus {
        id: plan.id.clone(),
        label: label.to_string(),
        status: "unavailable".to_string(),
        plan_label: None,
        windows: Vec::new(),
        error_message: None,
        updated_at_ms: now_unix_ms(),
        has_credential: false,
        credential_source: "browser_push".to_string(),
        unavailable_reason: Some(
            "等待网页桥扩展同步额度（打开控制台后点击扩展「同步当前页」或「自动同步此站」）"
                .to_string(),
        ),
        billing_mode: "unknown".to_string(),
        native_balance: None,
        native_currency: None,
        console_url: crate::monitor::limits::custom_plans::derive_console_url_from_endpoint(
            &plan.endpoint_url,
        ),
        cred_fingerprint: None,
    }
}

/// 纯投影函数：剥离任何陈旧 `browser_push` 条目，仅按权威 `pushed_active` 与最新 `configured_plans` 重建网页卡与等待占位。
/// 绝不覆写任何非 `browser_push` 直连/内置/DSH 探针结果。
fn project_authoritative_pushed_cards(
    non_push_limits: Vec<LimitProviderStatus>,
    pushed_active: Vec<LimitProviderStatus>,
    configured_plans: Option<&[CustomApiPlanConfig]>,
    fallback_unconfigured_placeholders: Vec<LimitProviderStatus>,
    tombstoned_ids: &HashSet<String>,
) -> Vec<LimitProviderStatus> {
    let mut out = non_push_limits;
    let occupied_non_push_ids: HashSet<String> = out.iter().map(|l| l.id.clone()).collect();
    let mut pushed_map: HashMap<String, LimitProviderStatus> = pushed_active
        .into_iter()
        .filter(|p| {
            crate::config::is_valid_plan_provider_id(&p.id) && !occupied_non_push_ids.contains(&p.id)
        })
        .map(|p| (p.id.clone(), p))
        .collect();

    if let Some(plans) = configured_plans {
        let mut seen_bp_ids = HashSet::new();
        for plan in plans {
            if !plan.enabled
                || !crate::config::is_valid_plan_provider_id(&plan.id)
                || !plan.mode.eq_ignore_ascii_case("browser_push")
                || occupied_non_push_ids.contains(&plan.id)
                || !seen_bp_ids.insert(plan.id.clone())
            {
                continue;
            }
            if let Some(mut active) = pushed_map.remove(&plan.id) {
                if active.label.trim().is_empty() && !plan.label.trim().is_empty() {
                    active.label = plan.label.clone();
                }
                if active.console_url.is_none() {
                    active.console_url =
                        crate::monitor::limits::custom_plans::derive_console_url_from_endpoint(
                            &plan.endpoint_url,
                        );
                }
                out.push(active);
            } else {
                out.push(build_browser_push_waiting_placeholder(plan));
            }
        }
    } else {
        for mut ph in fallback_unconfigured_placeholders {
            if !crate::config::is_valid_plan_provider_id(&ph.id)
                || occupied_non_push_ids.contains(&ph.id)
            {
                continue;
            }
            if let Some(mut active) = pushed_map.remove(&ph.id) {
                if active.console_url.is_none() {
                    active.console_url = ph.console_url.take();
                }
                out.push(active);
            } else if !tombstoned_ids.contains(&ph.id) {
                out.push(ph);
            }
        }
    }

    let mut remaining: Vec<LimitProviderStatus> = pushed_map.into_values().collect();
    remaining.sort_by(|a, b| a.id.cmp(&b.id));
    out.extend(remaining);
    out
}

fn records_cache_path_for(cache_path: &Path) -> PathBuf {
    let file_name = cache_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("monitor_cache.json");
    match cache_path.parent() {
        Some(parent) => parent.join(format!("{}.records.json", file_name)),
        None => PathBuf::from(format!("{}.records.json", file_name)),
    }
}

#[derive(Debug, Clone)]
struct RateState {
    usd_to_cny: f64,
    source: String,
    fetched_at_ms: u64,
}

pub struct MonitorEngine {
    snapshot: RwLock<MonitorSnapshot>,
    last_live_records: RwLock<Vec<DailyClientModelRecord>>,
    record_coverage: RwLock<HashMap<String, RecordCoverageRange>>,
    last_today_samples: RwLock<Vec<ModelThroughputSample>>,
    last_window_entries: RwLock<HashMap<String, Vec<WindowedModelEntry>>>,
    exe_dir: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    cache_path: Option<PathBuf>,
    records_path: Option<PathBuf>,
    pushed_plans_path: Option<PathBuf>,
    refresh_lock: tokio::sync::Mutex<()>,
    last_self_sync_ms: AtomicU64,
    last_sources_fp: AtomicU64,
    last_full_graph_ms: AtomicU64,
    last_graph_day: AtomicI64,
    cached_tokscale_version: RwLock<Option<String>>,
    rate_state: RwLock<RateState>,
    daily_spend: Mutex<DailySpendTracker>,
    last_axon_today_tokens: AtomicU64,
    first_scan_done: AtomicBool,
    pending_force_rescan: AtomicBool,
    webquota_usage: RwLock<Option<Arc<dyn ExternalUsageSource>>>,
    pushed_store: Arc<PushedPlanStore>,
    limits_commit_lock: Mutex<()>,
    refresh_seq: AtomicU64,
    provider_committed_gen: Mutex<HashMap<String, u64>>,
    configured_custom_plans: RwLock<Option<Vec<CustomApiPlanConfig>>>,
    cache_persist_lock: Mutex<u64>,
    cache_version_seq: AtomicU64,
}

impl MonitorEngine {
    pub fn new(
        exe_dir: Option<PathBuf>,
        data_dir: Option<PathBuf>,
        cache_path: Option<PathBuf>,
        currency: CurrencyCode,
    ) -> Self {
        let pushed_plans_path = data_dir.as_ref().map(|d| d.join(PUSHED_PLANS_FILE));
        let store_io: Arc<dyn PushedStoreIo> = match pushed_plans_path {
            Some(ref path) => Arc::new(DiskPushedStoreIo::new(path.clone())),
            None => Arc::new(InMemoryPushedStoreIo),
        };
        Self::new_with_pushed_store_io(exe_dir, data_dir, cache_path, currency, store_io)
    }

    pub fn new_with_pushed_store_io(
        exe_dir: Option<PathBuf>,
        data_dir: Option<PathBuf>,
        cache_path: Option<PathBuf>,
        currency: CurrencyCode,
        store_io: Arc<dyn PushedStoreIo>,
    ) -> Self {
        let mut initial_snap = cache_path
            .as_ref()
            .filter(|p| p.is_file())
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|raw| serde_json::from_slice::<MonitorSnapshot>(raw.as_bytes()).ok())
            .unwrap_or_else(|| MonitorSnapshot::empty(currency));
        initial_snap.loading = false;
        initial_snap.currency = currency;
        for p in UsagePeriodKey::ALL_KEYS {
            initial_snap
                .periods
                .entry(p.as_str().to_string())
                .or_insert_with(|| PeriodMonitorStats::empty(p));
        }
        if initial_snap.limits.is_empty() {
            initial_snap.limits = default_unconfigured_limits();
        }
        let initial_rate = RateState {
            usd_to_cny: if initial_snap.usd_to_cny.is_finite() && initial_snap.usd_to_cny > 0.1 {
                initial_snap.usd_to_cny
            } else {
                DEFAULT_USD_TO_CNY
            },
            source: if initial_snap.rate_source == "live" {
                "cached".to_string()
            } else {
                initial_snap.rate_source.clone()
            },
            fetched_at_ms: 0,
        };
        if initial_snap.kpis.top_client_id.as_deref() == Some("lingoball") {
            initial_snap.kpis.top_client_id = Some("axon".to_string());
        }
        for day in &mut initial_snap.daily_history {
            if let Some(tok) = day.by_client.remove("lingoball") {
                *day.by_client.entry("axon".to_string()).or_insert(0) += tok;
            }
            if let Some(cost) = day.by_client_cost.remove("lingoball") {
                *day.by_client_cost.entry("axon".to_string()).or_insert(0.0) += cost;
            }
        }
        let today_date = current_local_stamp().date;
        let daily_spend_path = data_dir.as_ref().map(|d| d.join("daily_spend.json"));
        let tracker = DailySpendTracker::load_or_init(daily_spend_path, &today_date);
        let initial_axon_tokens = initial_snap
            .periods
            .get("today")
            .and_then(|p| p.clients.iter().find(|c| c.id == "axon"))
            .map(|c| c.total_tokens)
            .unwrap_or(0);

        let records_path = cache_path.as_ref().map(|p| records_cache_path_for(p));
        let persisted_records = records_path
            .as_ref()
            .filter(|p| p.is_file())
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|raw| serde_json::from_slice::<PersistedMonitorRecords>(raw.as_bytes()).ok())
            .unwrap_or_default();
        let initial_live_records: Vec<DailyClientModelRecord> = persisted_records
            .live_records
            .into_iter()
            .filter(|r| r.client_id != "axon" && r.client_id != "lingoball" && r.client_id != "webquota")
            .collect();

        for lim in &mut initial_snap.limits {
            lim.console_url = lim.console_url.take().and_then(|u| sanitize_console_url(&u));
        }

        let pushed_plans_path = if store_io.is_persistent() {
            data_dir.as_ref().map(|d| d.join(PUSHED_PLANS_FILE))
        } else {
            None
        };
        let pushed_store = Arc::new(PushedPlanStore::with_io(store_io));

        // 严禁从 monitor_cache.json 隐式回退迁移或复活 browser_push 授权：
        // 统一移除展示缓存中的 browser_push 旧条目，仅按 pushed_store 权威活动绑定投影。
        initial_snap
            .limits
            .retain(|lim| lim.credential_source != "browser_push");
        initial_snap.limits = project_authoritative_pushed_cards(
            std::mem::take(&mut initial_snap.limits),
            pushed_store.list_active_limits(),
            None,
            Vec::new(),
            &HashSet::new(),
        );
        sort_limits_soonest_first(&mut initial_snap.limits, initial_rate.usd_to_cny);

        if let Some(store_warn) = pushed_store.store_warning() {
            initial_snap.last_error = Some(store_warn);
        }

        let today_cost_usd = effective_today_estimated_usd(&initial_snap.periods, initial_axon_tokens);
        initial_snap.daily_spend =
            tracker.snapshot_for_date(&today_date, today_cost_usd, initial_rate.usd_to_cny);

        Self {
            snapshot: RwLock::new(initial_snap),
            last_live_records: RwLock::new(initial_live_records),
            record_coverage: RwLock::new(persisted_records.coverage_by_source),
            last_today_samples: RwLock::new(Vec::new()),
            last_window_entries: RwLock::new(HashMap::new()),
            exe_dir,
            data_dir,
            cache_path,
            records_path,
            pushed_plans_path,
            refresh_lock: tokio::sync::Mutex::new(()),
            last_self_sync_ms: AtomicU64::new(0),
            last_sources_fp: AtomicU64::new(0),
            last_full_graph_ms: AtomicU64::new(0),
            last_graph_day: AtomicI64::new(-1),
            cached_tokscale_version: RwLock::new(None),
            rate_state: RwLock::new(initial_rate),
            daily_spend: Mutex::new(tracker),
            last_axon_today_tokens: AtomicU64::new(initial_axon_tokens),
            first_scan_done: AtomicBool::new(false),
            pending_force_rescan: AtomicBool::new(false),
            webquota_usage: RwLock::new(None),
            pushed_store,
            limits_commit_lock: Mutex::new(()),
            refresh_seq: AtomicU64::new(0),
            provider_committed_gen: Mutex::new(HashMap::new()),
            configured_custom_plans: RwLock::new(None),
            cache_persist_lock: Mutex::new(0),
            cache_version_seq: AtomicU64::new(0),
        }
    }

    pub fn set_webquota_usage<S: ExternalUsageSource + 'static>(&self, store: Arc<S>) {
        *self
            .webquota_usage
            .write()
            .unwrap_or_else(|p| p.into_inner()) = Some(store);
    }

    fn webquota_daily_records(&self) -> Vec<DailyClientModelRecord> {
        self.webquota_usage
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .map(|s| s.to_daily_records())
            .unwrap_or_default()
    }

    pub fn new_in_memory(currency: CurrencyCode) -> Self {
        Self::new(None, None, None, currency)
    }

    pub fn get_snapshot(&self) -> MonitorSnapshot {
        self.snapshot
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn set_currency(&self, currency: CurrencyCode) -> MonitorSnapshot {
        let snap = {
            let mut g = self.snapshot.write().unwrap_or_else(|p| p.into_inner());
            g.currency = currency;
            g.clone()
        };
        self.persist_cache(&snap);
        snap
    }

    pub fn sync_axon_today_tokens(&self, today_tokens: u64) {
        self.last_axon_today_tokens
            .store(today_tokens, Ordering::Relaxed);
    }

    pub fn reset_scan_cache_state(&self) {
        self.last_sources_fp.store(0, Ordering::Relaxed);
        self.last_full_graph_ms.store(0, Ordering::Relaxed);
        self.last_graph_day.store(-1, Ordering::Relaxed);
        self.last_self_sync_ms.store(0, Ordering::Relaxed);
    }

    pub fn pushed_plans_path(&self) -> Option<&Path> {
        self.pushed_plans_path.as_deref()
    }

    pub fn pushed_store(&self) -> &Arc<PushedPlanStore> {
        &self.pushed_store
    }

    pub fn pushed_store_load_state(&self) -> PushedStoreLoadState {
        self.pushed_store.load_state()
    }

    pub fn pushed_store_warning(&self) -> Option<String> {
        self.pushed_store.store_warning()
    }

    pub fn sync_configured_custom_plans(&self, plans: &[CustomApiPlanConfig]) {
        *self
            .configured_custom_plans
            .write()
            .unwrap_or_else(|p| p.into_inner()) = Some(plans.to_vec());
    }

    /// 开始一轮异步额度探针刷新，分配单调递增代次票据以拦截旧刷新晚到。
    pub fn begin_limits_refresh(&self, target_provider: Option<&str>) -> LimitsRefreshTicket {
        let started_gen = self.refresh_seq.fetch_add(1, Ordering::AcqRel) + 1;
        let target_provider = target_provider
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());
        LimitsRefreshTicket {
            started_gen,
            target_provider,
        }
    }

    /// 使指定渠道在途旧刷新票据立即失效（在凭据变更、自定义套餐保存或删除时调用）。
    pub fn invalidate_provider_generation(&self, provider_id: &str) {
        let norm = provider_id.trim().to_ascii_lowercase();
        if norm.is_empty() {
            return;
        }
        let next_gen = self.refresh_seq.fetch_add(1, Ordering::AcqRel) + 1;
        self.provider_committed_gen
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(norm, next_gen);
    }

    fn tombstoned_provider_ids(&self) -> HashSet<String> {
        self.pushed_store
            .list_all_revocations()
            .into_iter()
            .filter(|r| !r.superseded)
            .map(|r| r.provider_id)
            .collect()
    }

    fn publish_projected_non_push_limits_locked(
        &self,
        non_push_limits: Vec<LimitProviderStatus>,
        configured_plans: Option<&[CustomApiPlanConfig]>,
        fallback_placeholders: Vec<LimitProviderStatus>,
    ) -> MonitorSnapshot {
        let active_bindings = self.pushed_store.list_active_bindings();
        let binding_fp_by_id: HashMap<String, String> = active_bindings
            .iter()
            .map(|b| (b.status.id.clone(), format!("binding:{}", b.binding_id)))
            .collect();
        let active_limits: Vec<LimitProviderStatus> = active_bindings
            .into_iter()
            .map(|mut b| {
                b.status.cred_fingerprint = None;
                b.status
            })
            .collect();
        let tombstoned = self.tombstoned_provider_ids();
        let mut final_limits = project_authoritative_pushed_cards(
            non_push_limits,
            active_limits,
            configured_plans,
            fallback_placeholders,
            &tombstoned,
        );
        let today_date = current_local_stamp().date;
        let now_ms = now_unix_ms();
        let axon_today_tokens = self.last_axon_today_tokens.load(Ordering::Relaxed);
        let cache_ver = self.cache_version_seq.fetch_add(1, Ordering::AcqRel) + 1;

        let snap = {
            let mut g = self.snapshot.write().unwrap_or_else(|p| p.into_inner());
            let fx = g.usd_to_cny;
            sort_limits_soonest_first(&mut final_limits, fx);
            let spend_limits: Vec<LimitProviderStatus> = final_limits
                .iter()
                .map(|lim| {
                    let mut c = lim.clone();
                    if c.credential_source == "browser_push" && c.cred_fingerprint.is_none() {
                        if let Some(fp) = binding_fp_by_id.get(&c.id) {
                            c.cred_fingerprint = Some(fp.clone());
                        }
                    }
                    c
                })
                .collect();
            let today_cost_usd = effective_today_estimated_usd(&g.periods, axon_today_tokens);
            let ds = {
                let mut tr = self.daily_spend.lock().unwrap_or_else(|p| p.into_inner());
                tr.ingest_limits_for_date(&spend_limits, &today_date, now_ms);
                tr.snapshot_for_date(&today_date, today_cost_usd, fx)
            };
            g.limits = final_limits;
            g.daily_spend = ds;
            if g.last_error.is_none() {
                g.last_error = self.pushed_store.store_warning();
            }
            g.clone()
        };

        let mut disk_snap = snap.clone();
        disk_snap.loading = false;
        self.persist_cache_versioned(cache_ver, &disk_snap);
        snap
    }

    fn refresh_snapshot_pushed_slice_locked(&self) -> MonitorSnapshot {
        let current_non_push: Vec<LimitProviderStatus> = self
            .snapshot
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .limits
            .iter()
            .filter(|l| l.credential_source != "browser_push")
            .cloned()
            .collect();
        let cfg_plans = self
            .configured_custom_plans
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        self.publish_projected_non_push_limits_locked(
            current_non_push,
            cfg_plans.as_deref(),
            Vec::new(),
        )
    }

    /// R3 权威推送入口：先经 `pushed_store` 完成校验与原子落盘，成功后才更新内存快照与日消费。
    pub fn push_plan_quota_with_meta(
        &self,
        req: PlanPushRequest,
    ) -> Result<(PlanPushOutcome, MonitorSnapshot), PushPlanError> {
        let _commit_guard = self
            .limits_commit_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let outcome = self.pushed_store.apply_push(req)?;
        let snap = self.refresh_snapshot_pushed_slice_locked();
        Ok((outcome, snap))
    }

    pub fn upsert_pushed_plan_limit(
        &self,
        status: LimitProviderStatus,
    ) -> Result<MonitorSnapshot, String> {
        let origin = pushed_store::normalize_plan_origin(
            None,
            status.console_url.as_deref(),
            None,
        );
        self.push_plan_quota_with_meta(PlanPushRequest {
            status,
            binding_id: None,
            seq: None,
            explicit_bind: false,
            origin,
            source_host: None,
        })
        .map(|(_, snap)| snap)
        .map_err(|e| e.message().to_string())
    }

    /// 桌面端停止同步并移除网页卡：原子落盘撤销墓碑，写盘失败绝不修改内存快照。
    pub fn revoke_pushed_plan_binding(
        &self,
        provider_id: &str,
        expected_binding_id: Option<&str>,
        fallback_origin: Option<&str>,
    ) -> Result<(PlanRevokeOutcome, MonitorSnapshot), crate::AppError> {
        let _commit_guard = self
            .limits_commit_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let outcome = self.pushed_store.revoke_binding(
            provider_id,
            expected_binding_id,
            fallback_origin,
        )?;
        let snap = self.refresh_snapshot_pushed_slice_locked();
        Ok((outcome, snap))
    }

    pub fn remove_pushed_plan_limit(
        &self,
        provider_id: &str,
    ) -> Result<Option<LimitProviderStatus>, String> {
        let (outcome, _) = self
            .revoke_pushed_plan_binding(provider_id, None, None)
            .map_err(|e| e.to_string())?;
        Ok(outcome.removed_binding.map(|b| b.status))
    }

    pub fn ack_plan_revocation(
        &self,
        req: PlanRevokeAckRequest,
    ) -> Result<PlanRevokeAckOutcome, String> {
        let _commit_guard = self
            .limits_commit_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        self.pushed_store
            .ack_revocation(req)
            .map_err(|e| e.to_string())
    }

    pub fn list_pending_plan_revocations(&self) -> Vec<PlanRevocationNotice> {
        self.pushed_store.list_pending_revocation_notices()
    }

    pub fn list_pushed_plan_limits(&self) -> Vec<LimitProviderStatus> {
        self.pushed_store.list_active_limits()
    }

    /// 四条异步额度刷新路径共用的代次感知统一提交器（R1）。
    /// - 仅提交当前代次仍有效的非 `browser_push` 探针结果（拦截 A 先发后到覆盖 B 后发先到及已删直连套餐）；
    /// - 无条件丢弃传入结果中陈旧的 `browser_push` 条目，按最新权威 `pushed_store` 与 `latest_custom_plans` 重建网页卡与未同步占位。
    pub fn commit_limits_refresh(
        &self,
        ticket: &LimitsRefreshTicket,
        incoming_limits: Vec<LimitProviderStatus>,
        latest_custom_plans: &[CustomApiPlanConfig],
    ) -> MonitorSnapshot {
        let _commit_guard = self
            .limits_commit_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());

        *self
            .configured_custom_plans
            .write()
            .unwrap_or_else(|p| p.into_inner()) = Some(latest_custom_plans.to_vec());

        let active_direct_custom_ids: HashSet<String> = latest_custom_plans
            .iter()
            .filter(|p| {
                p.enabled
                    && crate::config::is_valid_plan_provider_id(&p.id)
                    && !p.mode.eq_ignore_ascii_case("browser_push")
            })
            .map(|p| p.id.clone())
            .collect();

        let prev_non_push_map: HashMap<String, LimitProviderStatus> = self
            .snapshot
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .limits
            .iter()
            .filter(|l| l.credential_source != "browser_push")
            .map(|l| (l.id.clone(), l.clone()))
            .collect();

        let mut non_push_out: Vec<LimitProviderStatus> = Vec::new();
        let mut seen_ids: HashSet<String> = HashSet::new();

        {
            let mut gen_map = self
                .provider_committed_gen
                .lock()
                .unwrap_or_else(|p| p.into_inner());

            for lim in incoming_limits {
                if lim.credential_source == "browser_push" {
                    continue;
                }
                if crate::config::is_valid_plan_provider_id(&lim.id)
                    && !active_direct_custom_ids.contains(&lim.id)
                {
                    continue;
                }
                let probed_by_ticket = match ticket.target_provider.as_deref() {
                    Some(t) => lim.id.eq_ignore_ascii_case(t),
                    None => true,
                };
                let committed_gen = gen_map.get(&lim.id).copied().unwrap_or(0);
                if ticket.started_gen < committed_gen {
                    if let Some(newer_prev) = prev_non_push_map.get(&lim.id) {
                        if seen_ids.insert(newer_prev.id.clone()) {
                            non_push_out.push(newer_prev.clone());
                        }
                    }
                } else {
                    if probed_by_ticket {
                        gen_map.insert(lim.id.clone(), ticket.started_gen);
                    }
                    if seen_ids.insert(lim.id.clone()) {
                        non_push_out.push(lim);
                    }
                }
            }

            // 保留在本轮旧刷新启动之后新增并已提交的较新探针条目（防止旧全量刷新漏掉在途新增的直连套餐）
            for (id, prev_lim) in &prev_non_push_map {
                if seen_ids.contains(id) {
                    continue;
                }
                if crate::config::is_valid_plan_provider_id(id)
                    && !active_direct_custom_ids.contains(id)
                {
                    continue;
                }
                let committed_gen = gen_map.get(id).copied().unwrap_or(0);
                if committed_gen > ticket.started_gen {
                    seen_ids.insert(id.clone());
                    non_push_out.push(prev_lim.clone());
                }
            }
        }

        self.publish_projected_non_push_limits_locked(
            non_push_out,
            Some(latest_custom_plans),
            Vec::new(),
        )
    }

    pub fn update_limits(&self, limits: Vec<LimitProviderStatus>) -> MonitorSnapshot {
        let _commit_guard = self
            .limits_commit_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());

        let cfg_plans = self
            .configured_custom_plans
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();

        let active_direct_custom_ids: Option<HashSet<String>> = cfg_plans.as_ref().map(|plans| {
            plans
                .iter()
                .filter(|p| {
                    p.enabled
                        && crate::config::is_valid_plan_provider_id(&p.id)
                        && !p.mode.eq_ignore_ascii_case("browser_push")
                })
                .map(|p| p.id.clone())
                .collect()
        });

        let mut non_push_limits = Vec::with_capacity(limits.len());
        let mut fallback_placeholders = Vec::new();
        for lim in limits {
            if lim.credential_source == "browser_push" {
                if cfg_plans.is_none() && lim.status == "unavailable" {
                    fallback_placeholders.push(lim);
                }
                continue;
            }
            if let Some(ref allowed_direct) = active_direct_custom_ids {
                if crate::config::is_valid_plan_provider_id(&lim.id)
                    && !allowed_direct.contains(&lim.id)
                {
                    continue;
                }
            }
            non_push_limits.push(lim);
        }

        self.publish_projected_non_push_limits_locked(
            non_push_limits,
            cfg_plans.as_deref(),
            fallback_placeholders,
        )
    }

    pub fn rebuild_from_cached_sources(
        &self,
        cfg: &AppConfig,
        axon_stats: &TokenStatsSnapshot,
    ) -> MonitorSnapshot {
        let stamp = current_local_stamp();
        let axon_today_tokens = axon_stats.today.total_tokens;
        self.sync_axon_today_tokens(axon_today_tokens);
        self.sync_configured_custom_plans(&cfg.monitor.custom_api_plans);

        let webquota_records = self.webquota_daily_records();
        let first_scan_done = self.first_scan_done.load(Ordering::Acquire);
        if !first_scan_done && webquota_records.is_empty() {
            let snap = {
                let mut g = self.snapshot.write().unwrap_or_else(|p| p.into_inner());
                g.currency = cfg.monitor.currency;
                let today_cost_usd = effective_today_estimated_usd(&g.periods, axon_today_tokens);
                let fx = g.usd_to_cny;
                let ds = {
                    let mut tr = self.daily_spend.lock().unwrap_or_else(|p| p.into_inner());
                    tr.rollover_if_needed(&stamp.date);
                    tr.snapshot_for_date(&stamp.date, today_cost_usd, fx)
                };
                g.daily_spend = ds;
                g.clone()
            };
            return snap;
        }

        let mut live = self
            .last_live_records
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        live.extend(webquota_records);
        let today_samples = self
            .last_today_samples
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();

        let (mut periods, mut daily_history, kpis) = aggregate_monitor_data(
            &live,
            &[],
            &today_samples,
            axon_stats,
            &cfg.monitor.enabled_clients,
            stamp.epoch_days,
        );
        let windows = self
            .last_window_entries
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let filter_set: HashSet<String> = cfg
            .monitor
            .enabled_clients
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        for pkey in UsagePeriodKey::ALL_KEYS {
            if let Some(entries) = windows.get(pkey.as_str()) {
                let projects = aggregate_projects_for_entries(entries, &filter_set);
                if let Some(stats) = periods.get_mut(pkey.as_str()) {
                    stats.projects = projects;
                }
            }
        }
        apply_cost_adjustments(&mut periods, &mut daily_history, cfg.monitor.relay_price_percent);

        let snap = {
            let mut g = self.snapshot.write().unwrap_or_else(|p| p.into_inner());
            g.currency = cfg.monitor.currency;
            g.periods = periods;
            g.daily_history = daily_history;
            g.kpis = kpis;
            let today_cost_usd = effective_today_estimated_usd(&g.periods, axon_today_tokens);
            let fx = g.usd_to_cny;
            let ds = {
                let mut tr = self.daily_spend.lock().unwrap_or_else(|p| p.into_inner());
                tr.rollover_if_needed(&stamp.date);
                tr.snapshot_for_date(&stamp.date, today_cost_usd, fx)
            };
            g.daily_spend = ds;
            g.clone()
        };
        if first_scan_done {
            self.persist_cache(&snap);
        }
        snap
    }

    pub async fn refresh_usage(
        &self,
        force: bool,
        cfg: &AppConfig,
        axon_stats: &TokenStatsSnapshot,
    ) -> MonitorSnapshot {
        let axon_today_tokens = axon_stats.today.total_tokens;
        self.sync_axon_today_tokens(axon_today_tokens);
        if force {
            self.pending_force_rescan.store(true, Ordering::Release);
        }
        let _scan_guard = if force {
            self.refresh_lock.lock().await
        } else {
            match self.refresh_lock.try_lock() {
                Ok(g) => g,
                Err(_) => return self.get_snapshot(),
            }
        };
        let effective_force = force | self.pending_force_rescan.swap(false, Ordering::AcqRel);

        struct LoadingResetGuard<'a>(&'a RwLock<MonitorSnapshot>);
        impl<'a> Drop for LoadingResetGuard<'a> {
            fn drop(&mut self) {
                let mut g = self.0.write().unwrap_or_else(|p| p.into_inner());
                g.loading = false;
            }
        }
        let _loading_guard = LoadingResetGuard(&self.snapshot);

        {
            let mut g = self.snapshot.write().unwrap_or_else(|p| p.into_inner());
            g.loading = true;
            g.currency = cfg.monitor.currency;
        }

        let proxy_mode = cfg.proxy_mode.clone();
        let proxy_url = tokio::task::spawn_blocking(move || {
            crate::tunnel::net_diag::resolve_proxy_url(&proxy_mode)
        })
        .await
        .ok()
        .flatten();

        let bin_res = ensure_tokscale_binary(
            self.exe_dir.as_deref(),
            self.data_dir.as_deref(),
            proxy_url.as_deref(),
        )
        .await;
        let (bin_opt, bootstrap_err) = match bin_res {
            Ok(p) => (Some(p), None),
            Err(e) => (None, Some(e)),
        };
        let tokscale_available = bin_opt.is_some();

        let now_before_sync = now_unix_ms();
        let stamp_for_cmd = current_local_stamp();
        let has_live_cache = !self
            .last_live_records
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .is_empty();
        let prev_graph_ms = self.last_full_graph_ms.load(Ordering::Relaxed);
        let prev_graph_day = self.last_graph_day.load(Ordering::Relaxed);
        let day_changed = prev_graph_day != stamp_for_cmd.epoch_days;
        let graph_due = effective_force
            || !has_live_cache
            || day_changed
            || now_before_sync.saturating_sub(prev_graph_ms) >= FULL_GRAPH_INTERVAL_MS;

        // Lightweight metadata-only sentinel (<10ms, 0 MB content reads):
        // If no local AI session directory changed since our last scan and a full refresh
        // isn't due, skip spawning tokscale.exe completely (0% CPU, 0 MB/s disk I/O).
        let current_sources_fp = tokio::task::spawn_blocking(compute_local_sources_fingerprint)
            .await
            .unwrap_or(0);
        let prev_sources_fp = self.last_sources_fp.load(Ordering::Relaxed);
        if !effective_force
            && !graph_due
            && has_live_cache
            && current_sources_fp != 0
            && current_sources_fp == prev_sources_fp
        {
            let (runtimes, rate_res) = tokio::join!(
                scan_local_runtimes(),
                self.fetch_exchange_rate_if_stale(proxy_url.as_deref()),
            );
            let (usd_to_cny, rate_source) = rate_res;
            let now_ms = now_unix_ms();
            {
                let mut g = self.snapshot.write().unwrap_or_else(|p| p.into_inner());
                g.usd_to_cny = usd_to_cny;
                g.rate_source = rate_source;
                g.local_runtimes = runtimes;
                g.last_error = None;
                g.fast_scan_active = cfg.monitor.fast_scan_recent_only;
                if cfg.monitor.fast_scan_recent_only {
                    g.scan_fallback_note = None;
                }
                g.last_scan_ms = now_ms;
                g.loading = false;
            }
            self.first_scan_done.store(true, Ordering::Release);
            return self.rebuild_from_cached_sources(cfg, axon_stats);
        }

        let last_sync = self.last_self_sync_ms.load(Ordering::Relaxed);
        let should_self_sync = effective_force
            || last_sync == 0
            || now_before_sync.saturating_sub(last_sync) >= SELF_SYNC_THROTTLE_MS;
        let fast_scan_configured = cfg.monitor.fast_scan_recent_only;
        let recent_since_iso = epoch_days_to_iso(stamp_for_cmd.epoch_days - 29);

        let (tokscale_res, runtimes, rate_res) = tokio::join!(
            async {
                struct TokscaleRunOutcome {
                    version: Option<String>,
                    records: Vec<DailyClientModelRecord>,
                    samples: Vec<ModelThroughputSample>,
                    window_map: HashMap<String, Vec<WindowedModelEntry>>,
                    err_msg: Option<String>,
                    ran_graph: bool,
                    fast_scan_active: bool,
                    timeout_fallback_triggered: bool,
                    fallback_ok: bool,
                    cache_clear_failed_count: usize,
                }

                let Some(ref bin) = bin_opt else {
                    return TokscaleRunOutcome {
                        version: None,
                        records: Vec::new(),
                        samples: Vec::new(),
                        window_map: HashMap::new(),
                        err_msg: bootstrap_err.clone(),
                        ran_graph: false,
                        fast_scan_active: fast_scan_configured,
                        timeout_fallback_triggered: false,
                        fallback_ok: false,
                        cache_clear_failed_count: 0,
                    };
                };
                if should_self_sync && current_sources_fp != 0 {
                    self.last_self_sync_ms
                        .store(now_before_sync, Ordering::Relaxed);
                    run_pre_scan_self_syncs(bin, proxy_url.as_deref()).await;
                }
                let ver = {
                    let cached = self
                        .cached_tokscale_version
                        .read()
                        .unwrap_or_else(|p| p.into_inner())
                        .clone();
                    if cached.is_some() {
                        cached
                    } else {
                        let queried = query_tokscale_version(bin).await;
                        if queried.is_some() {
                            *self
                                .cached_tokscale_version
                                .write()
                                .unwrap_or_else(|p| p.into_inner()) = queried.clone();
                        }
                        queried
                    }
                };

                const TOKSCALE_ONLINE_TIMEOUT: Duration = Duration::from_secs(8);
                const TOKSCALE_OFFLINE_TIMEOUT: Duration = Duration::from_secs(180);
                const TOKSCALE_FAST_TIMEOUT: Duration = Duration::from_secs(150);

                let graph_fast_owned = build_tokscale_graph_args(true, Some(&recent_since_iso));
                let graph_fast_refs: Vec<&str> = graph_fast_owned.iter().map(String::as_str).collect();
                let win_fast_owned =
                    build_tokscale_window_args(true, stamp_for_cmd.epoch_days, true);
                let win_fast_refs: Vec<&str> = win_fast_owned.iter().map(String::as_str).collect();

                let mut fast_scan_active = fast_scan_configured;
                let mut timeout_fallback_triggered = false;
                let mut fallback_ok = false;
                let mut cache_clear_failed_count: usize = 0;
                let ran_graph = graph_due;

                let (mut graph_out, mut windows_out) = if fast_scan_configured {
                    let g_out = if ran_graph {
                        run_hidden_command_stdout_with_proxy(
                            bin,
                            &graph_fast_refs,
                            TOKSCALE_FAST_TIMEOUT,
                            None,
                        )
                        .await
                    } else {
                        Ok(String::new())
                    };
                    let w_out = run_hidden_command_stdout_with_proxy(
                        bin,
                        &win_fast_refs,
                        TOKSCALE_FAST_TIMEOUT,
                        None,
                    )
                    .await;
                    (g_out, w_out)
                } else {
                    let graph_online_owned = build_tokscale_graph_args(false, None);
                    let graph_offline_owned = build_tokscale_graph_args(true, None);
                    let graph_online_refs: Vec<&str> =
                        graph_online_owned.iter().map(String::as_str).collect();
                    let graph_offline_refs: Vec<&str> =
                        graph_offline_owned.iter().map(String::as_str).collect();

                    let win_online_owned =
                        build_tokscale_window_args(false, stamp_for_cmd.epoch_days, false);
                    let win_offline_owned =
                        build_tokscale_window_args(true, stamp_for_cmd.epoch_days, false);
                    let win_online_refs: Vec<&str> =
                        win_online_owned.iter().map(String::as_str).collect();
                    let win_offline_refs: Vec<&str> =
                        win_offline_owned.iter().map(String::as_str).collect();

                    // Run full 370-day graph scan only when due (startup / force / day rollover / every 15m).
                    // Bound initial online pricing fetch to 8s and fall back immediately to --offline on timeout/error.
                    let has_local_sources = current_sources_fp != 0;
                    let mut online_failed = false;
                    let g_out = if ran_graph {
                        if should_try_tokscale_online(has_local_sources, online_failed) {
                            match run_hidden_command_stdout_with_proxy(
                                bin,
                                &graph_online_refs,
                                TOKSCALE_ONLINE_TIMEOUT,
                                proxy_url.as_deref(),
                            )
                            .await
                            {
                                Ok(s) => Ok(s),
                                Err(_) => {
                                    online_failed = true;
                                    run_hidden_command_stdout_with_proxy(
                                        bin,
                                        &graph_offline_refs,
                                        TOKSCALE_OFFLINE_TIMEOUT,
                                        None,
                                    )
                                    .await
                                }
                            }
                        } else {
                            run_hidden_command_stdout_with_proxy(
                                bin,
                                &graph_offline_refs,
                                TOKSCALE_OFFLINE_TIMEOUT,
                                None,
                            )
                            .await
                        }
                    } else {
                        Ok(String::new())
                    };
                    let w_out = if should_try_tokscale_online(has_local_sources, online_failed) {
                        match run_hidden_command_stdout_with_proxy(
                            bin,
                            &win_online_refs,
                            TOKSCALE_ONLINE_TIMEOUT,
                            proxy_url.as_deref(),
                        )
                        .await
                        {
                            Ok(s) => Ok(s),
                            Err(_) => {
                                run_hidden_command_stdout_with_proxy(
                                    bin,
                                    &win_offline_refs,
                                    TOKSCALE_OFFLINE_TIMEOUT,
                                    None,
                                )
                                .await
                            }
                        }
                    } else {
                        run_hidden_command_stdout_with_proxy(
                            bin,
                            &win_offline_refs,
                            TOKSCALE_OFFLINE_TIMEOUT,
                            None,
                        )
                        .await
                    };
                    (g_out, w_out)
                };

                // Silent self-healing on full-scan timeout: keep existing warm cache intact and
                // immediately retry a fast recent-30-day --offline scan instead of wiping cache or surfacing an error.
                let graph_timed_out = graph_out
                    .as_ref()
                    .err()
                    .is_some_and(|e| is_tokscale_timeout_error(e));
                let win_timed_out = windows_out
                    .as_ref()
                    .err()
                    .is_some_and(|e| is_tokscale_timeout_error(e));
                if !fast_scan_configured && (graph_timed_out || win_timed_out) {
                    timeout_fallback_triggered = true;
                    cache_clear_failed_count = 0;
                    fast_scan_active = true;
                    if ran_graph && graph_timed_out {
                        graph_out = run_hidden_command_stdout_with_proxy(
                            bin,
                            &graph_fast_refs,
                            TOKSCALE_FAST_TIMEOUT,
                            None,
                        )
                        .await;
                    }
                    if win_timed_out {
                        windows_out = run_hidden_command_stdout_with_proxy(
                            bin,
                            &win_fast_refs,
                            TOKSCALE_FAST_TIMEOUT,
                            None,
                        )
                        .await;
                    }
                    fallback_ok = (!ran_graph || graph_out.is_ok()) && windows_out.is_ok();
                }

                let mut err_msg: Option<String> = None;
                let records = if ran_graph {
                    match graph_out {
                        Ok(s) => match parse_tokscale_graph_json(&s) {
                            Ok(r) => r,
                            Err(e) => {
                                err_msg = Some(e);
                                Vec::new()
                            }
                        },
                        Err(e) => {
                            err_msg = Some(if is_tokscale_timeout_error(&e) {
                                format!("local_scan_timeout: {}", e)
                            } else {
                                e
                            });
                            Vec::new()
                        }
                    }
                } else {
                    Vec::new()
                };
                let window_map = match parse_windows_output_strict(windows_out) {
                    Ok(map) => map,
                    Err(e) => {
                        if err_msg.is_none() {
                            err_msg = Some(if is_tokscale_timeout_error(&e) {
                                format!("local_scan_timeout: {}", e)
                            } else {
                                e
                            });
                        }
                        HashMap::new()
                    }
                };
                let samples: Vec<ModelThroughputSample> = window_map
                    .get("today")
                    .filter(|v| !v.is_empty())
                    .or_else(|| window_map.get("last7d"))
                    .map(|entries| entries.iter().map(WindowedModelEntry::to_throughput_sample).collect())
                    .unwrap_or_default();
                TokscaleRunOutcome {
                    version: ver,
                    records,
                    samples,
                    window_map,
                    err_msg,
                    ran_graph,
                    fast_scan_active,
                    timeout_fallback_triggered,
                    fallback_ok,
                    cache_clear_failed_count,
                }
            },
            scan_local_runtimes(),
            self.fetch_exchange_rate_if_stale(proxy_url.as_deref()),
        );

        let tokscale_version = tokscale_res.version;
        let raw_live_records = tokscale_res.records;
        let today_samples = tokscale_res.samples;
        let window_entries = tokscale_res.window_map;
        let scan_err = tokscale_res.err_msg;
        let ran_graph = tokscale_res.ran_graph;
        let fast_scan_active = tokscale_res.fast_scan_active;
        let timeout_fallback_triggered = tokscale_res.timeout_fallback_triggered;
        let fallback_ok = tokscale_res.fallback_ok;
        let cache_clear_failed_count = tokscale_res.cache_clear_failed_count;

        let today_iso = epoch_days_to_iso(stamp_for_cmd.epoch_days);
        let scan_ok = scan_err.is_none();
        let prev_live_before = self
            .last_live_records
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let had_older_records_before = prev_live_before
            .iter()
            .any(|r| r.date.as_str() < recent_since_iso.as_str());
        let had_older_snap_before = self
            .snapshot
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .daily_history
            .iter()
            .any(|b| b.date.as_str() < recent_since_iso.as_str() && b.total_tokens > 0);

        let live_records = if ran_graph && fast_scan_active && !raw_live_records.is_empty() {
            let prev_for_merge = if prev_live_before.is_empty() && had_older_snap_before {
                let snap_hist = self
                    .snapshot
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .daily_history
                    .clone();
                synthesize_legacy_history_records_before(
                    &snap_hist,
                    &recent_since_iso,
                    cfg.monitor.relay_price_percent,
                )
            } else {
                prev_live_before.clone()
            };
            merge_recent_records_with_history(
                &prev_for_merge,
                &raw_live_records,
                &recent_since_iso,
            )
        } else {
            raw_live_records.clone()
        };
        if ran_graph && scan_ok {
            *self
                .last_live_records
                .write()
                .unwrap_or_else(|p| p.into_inner()) = live_records.clone();
            self.last_full_graph_ms.store(now_unix_ms(), Ordering::Relaxed);
            self.last_graph_day.store(stamp_for_cmd.epoch_days, Ordering::Relaxed);
        } else if !live_records.is_empty() {
            *self
                .last_live_records
                .write()
                .unwrap_or_else(|p| p.into_inner()) = live_records.clone();
            if ran_graph {
                self.last_full_graph_ms.store(now_unix_ms(), Ordering::Relaxed);
                self.last_graph_day.store(stamp_for_cmd.epoch_days, Ordering::Relaxed);
            }
        } else if !ran_graph {
            if let Some(today_win) = window_entries.get("today") {
                // Splice freshly scanned today rows into cached historical records without re-running `graph`
                let mut merged: Vec<DailyClientModelRecord> = self
                    .last_live_records
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .iter()
                    .filter(|r| r.date != today_iso)
                    .cloned()
                    .collect();
                merged.extend(synthesize_today_records_from_window(&today_iso, today_win));
                *self
                    .last_live_records
                    .write()
                    .unwrap_or_else(|p| p.into_inner()) = merged;
            }
        }
        if current_sources_fp != 0 && scan_ok {
            self.last_sources_fp.store(current_sources_fp, Ordering::Relaxed);
        }
        if scan_ok || !today_samples.is_empty() {
            *self
                .last_today_samples
                .write()
                .unwrap_or_else(|p| p.into_inner()) = today_samples.clone();
        }
        if scan_ok || !window_entries.is_empty() {
            *self
                .last_window_entries
                .write()
                .unwrap_or_else(|p| p.into_inner()) = window_entries.clone();
        }

        let has_fresh_scan_data =
            (ran_graph && scan_ok) || !raw_live_records.is_empty() || (!ran_graph && scan_ok);
        let mut effective_live = if (ran_graph && scan_ok) || !live_records.is_empty() {
            live_records
        } else {
            self.last_live_records
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .clone()
        };
        let tokscale_live_empty = effective_live.is_empty();
        let has_older_history_now = effective_live
            .iter()
            .any(|r| r.date.as_str() < recent_since_iso.as_str());

        if has_fresh_scan_data {
            let mut cov = self
                .record_coverage
                .write()
                .unwrap_or_else(|p| p.into_inner());
            let prev_full = cov
                .get("tokscale")
                .map(|c| c.full_history_covered)
                .unwrap_or(false);
            let min_date = effective_live.iter().map(|r| r.date.clone()).min();
            let max_date = effective_live.iter().map(|r| r.date.clone()).max();
            cov.insert(
                "tokscale".to_string(),
                RecordCoverageRange {
                    min_date,
                    max_date,
                    full_history_covered: (ran_graph && !fast_scan_active && scan_ok)
                        || (prev_full && has_older_history_now)
                        || has_older_history_now,
                    updated_at_ms: now_unix_ms(),
                },
            );
        }

        let scan_fallback_note = if timeout_fallback_triggered {
            let clear_warn = if cache_clear_failed_count > 0 {
                format!("；{} 项缓存清理失败", cache_clear_failed_count)
            } else {
                String::new()
            };
            Some(if fallback_ok {
                if (had_older_records_before || had_older_snap_before) && has_older_history_now {
                    format!(
                        "全量扫描超时，已自动清理异常缓存并切换近 30 天极速扫描（历史数据已保留{}）",
                        clear_warn
                    )
                } else if !had_older_records_before && !had_older_snap_before {
                    format!(
                        "全量扫描超时，已自动清理异常缓存并切换近 30 天极速扫描{}",
                        clear_warn
                    )
                } else {
                    format!(
                        "全量扫描超时，已自动清理异常缓存并切换近 30 天极速扫描（未验证旧历史覆盖范围{}）",
                        clear_warn
                    )
                }
            } else {
                format!(
                    "本地日志量较大导致扫描超时，已保留本地缓存；可点击一键清理缓存或开启「极速扫描（近 30 天）」{}",
                    clear_warn
                )
            })
        } else {
            None
        };

        effective_live.extend(self.webquota_daily_records());
        let effective_samples = if scan_ok || !today_samples.is_empty() {
            today_samples
        } else {
            self.last_today_samples
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .clone()
        };
        let effective_windows = if scan_ok || !window_entries.is_empty() {
            window_entries
        } else {
            self.last_window_entries
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .clone()
        };

        let stamp = current_local_stamp();
        let (mut periods, mut daily_history, kpis) = aggregate_monitor_data(
            &effective_live,
            &[],
            &effective_samples,
            axon_stats,
            &cfg.monitor.enabled_clients,
            stamp.epoch_days,
        );
        let filter_set: HashSet<String> = cfg
            .monitor
            .enabled_clients
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        for pkey in UsagePeriodKey::ALL_KEYS {
            if let Some(entries) = effective_windows.get(pkey.as_str()) {
                let projects = aggregate_projects_for_entries(entries, &filter_set);
                if let Some(stats) = periods.get_mut(pkey.as_str()) {
                    stats.projects = projects;
                }
            }
        }
        apply_cost_adjustments(&mut periods, &mut daily_history, cfg.monitor.relay_price_percent);

        let (usd_to_cny, rate_source) = rate_res;
        let now_ms = now_unix_ms();

        let (snap, preserved_cache, scan_ok) = {
            let mut g = self.snapshot.write().unwrap_or_else(|p| p.into_inner());
            let preserve_cache = should_preserve_cached_snapshot(
                &g,
                tokscale_live_empty || !has_fresh_scan_data,
                scan_err.is_some(),
            );
            g.loading = false;
            g.tokscale_available = tokscale_available;
            if tokscale_version.is_some() {
                g.tokscale_version = tokscale_version;
            }
            g.currency = cfg.monitor.currency;
            g.usd_to_cny = usd_to_cny;
            g.rate_source = rate_source;
            if !preserve_cache {
                g.periods = periods;
                g.daily_history = daily_history;
                g.kpis = kpis;
            }
            g.local_runtimes = runtimes;
            g.last_scan_ms = now_ms;
            let scan_ok = scan_err.is_none();
            g.last_error = scan_err.or_else(|| self.pushed_store.store_warning());
            g.fast_scan_active = fast_scan_active;
            g.scan_fallback_note = scan_fallback_note;
            let today_cost_usd = effective_today_estimated_usd(&g.periods, axon_today_tokens);
            let ds = {
                let mut tr = self.daily_spend.lock().unwrap_or_else(|p| p.into_inner());
                tr.rollover_if_needed(&stamp.date);
                tr.snapshot_for_date(&stamp.date, today_cost_usd, usd_to_cny)
            };
            g.daily_spend = ds;
            (g.clone(), preserve_cache, scan_ok)
        };
        if scan_ok || !tokscale_live_empty {
            self.first_scan_done.store(true, Ordering::Release);
        }

        if !preserved_cache {
            self.persist_cache(&snap);
        }
        snap
    }

    async fn fetch_exchange_rate_if_stale(&self, proxy_url: Option<&str>) -> (f64, String) {
        let now = now_unix_ms();
        {
            let cur = self.rate_state.read().unwrap_or_else(|p| p.into_inner());
            if cur.fetched_at_ms > 0 && now.saturating_sub(cur.fetched_at_ms) < RATE_CACHE_TTL_MS {
                return (cur.usd_to_cny, cur.source.clone());
            }
        }

        let mut clients: Vec<reqwest::Client> = Vec::new();
        if let Some(p) = proxy_url.filter(|s| !s.trim().is_empty()) {
            if let Ok(px) = reqwest::Proxy::all(p) {
                if let Ok(c) = reqwest::Client::builder()
                    .connect_timeout(Duration::from_secs(3))
                    .timeout(Duration::from_secs(5))
                    .proxy(px)
                    .build()
                {
                    clients.push(c);
                }
            }
        }
        clients.push(
            reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(3))
                .timeout(Duration::from_secs(5))
                .no_proxy()
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
        );

        for client in &clients {
            for url in EXCHANGE_RATE_SOURCES {
                if let Ok(resp) = client.get(*url).send().await {
                    if resp.status().is_success() {
                        if let Ok(json) = crate::crypto_util::read_json_value(resp).await {
                            if let Some(cny) = json
                                .pointer("/usd/cny")
                                .and_then(|v| v.as_f64())
                                .filter(|v| v.is_finite() && *v > 1.0 && *v < 30.0)
                            {
                                let rounded = (cny * 10000.0).round() / 10000.0;
                                let mut w =
                                    self.rate_state.write().unwrap_or_else(|p| p.into_inner());
                                w.usd_to_cny = rounded;
                                w.source = "live".to_string();
                                w.fetched_at_ms = now;
                                return (rounded, "live".to_string());
                            }
                        }
                    }
                }
            }
        }

        let cur = self.rate_state.read().unwrap_or_else(|p| p.into_inner());
        let fallback_src = if cur.fetched_at_ms > 0 || cur.source == "cached" {
            "cached".to_string()
        } else {
            "fallback".to_string()
        };
        (cur.usd_to_cny, fallback_src)
    }

    fn persist_cache(&self, snap: &MonitorSnapshot) {
        let ver = self.cache_version_seq.fetch_add(1, Ordering::AcqRel) + 1;
        self.persist_cache_versioned(ver, snap);
    }

    fn persist_cache_versioned(&self, version: u64, snap: &MonitorSnapshot) {
        let mut latest_guard = self
            .cache_persist_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if version < *latest_guard {
            return;
        }
        *latest_guard = version;

        if let Some(ref p) = self.cache_path {
            if let Ok(bytes) = serde_json::to_vec(snap) {
                let _ = crate::config::atomic_write_bytes(p, &bytes);
            }
        }
        if let Some(ref rp) = self.records_path {
            let live_records = self
                .last_live_records
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            if self.first_scan_done.load(Ordering::Acquire) || !live_records.is_empty() {
                let coverage_by_source = self
                    .record_coverage
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone();
                let disk = PersistedMonitorRecords {
                    version: 1,
                    live_records,
                    coverage_by_source,
                };
                if let Ok(bytes) = serde_json::to_vec(&disk) {
                    let _ = crate::config::atomic_write_bytes(rp, &bytes);
                }
            }
        }
    }
}

/// Metadata-only sentinel across local AI client session directories (<10ms, 0 MB file content reads).
/// Uses pure directory/file metadata (`len` + `mtime`) so idle machines skip `tokscale.exe` completely.
fn compute_local_sources_fingerprint() -> u64 {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(home) = dirs::home_dir() {
        roots.push(home.join(".gemini").join("antigravity").join("conversations"));
        roots.push(home.join(".gemini").join("antigravity").join("conversations_archive"));
        roots.push(home.join(".claude").join("projects"));
        roots.push(home.join(".codex").join("sessions"));
        roots.push(home.join(".zcode"));
        roots.push(home.join(".dsh").join("sessions"));
        roots.push(home.join(".dsh").join("storages").join("session_projcache"));
        roots.push(home.join(".commandcode"));
        roots.push(home.join(".muse"));
        roots.push(home.join(".muse-code"));
        roots.push(home.join(".qoder"));
        roots.push(home.join(".config").join("opencode"));
        roots.push(home.join(".local").join("share").join("opencode"));
    }
    if let Some(cfg) = dirs::config_dir() {
        roots.push(cfg.join("CherryStudio"));
        roots.push(cfg.join("ZCode"));
        roots.push(cfg.join("tokscale").join("antigravity-cache"));
        roots.push(cfg.join("Cursor"));
    }
    if let Some(local) = dirs::data_local_dir() {
        roots.push(local.join("CherryStudio"));
        roots.push(local.join("ZCode"));
        roots.push(local.join("Claude"));
    }

    let mut hasher = DefaultHasher::new();
    let mut budget: usize = 12_000;
    let mut visited_any = false;
    for root in roots {
        if !root.is_dir() || budget == 0 {
            continue;
        }
        visited_any = true;
        hash_dir_metadata_shallow(&root, 4, &mut budget, &mut hasher);
    }
    if !visited_any {
        0
    } else {
        hasher.finish().max(1)
    }
}

fn hash_dir_metadata_shallow(dir: &Path, depth: u8, budget: &mut usize, hasher: &mut DefaultHasher) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut count: u64 = 0;
    let mut total_bytes: u64 = 0;
    let mut max_mtime_secs: u64 = 0;
    let mut subdirs: Vec<PathBuf> = Vec::new();
    for entry in rd.flatten() {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        let Ok(meta) = entry.metadata() else { continue };
        count += 1;
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if mtime > max_mtime_secs {
            max_mtime_secs = mtime;
        }
        if meta.is_file() {
            total_bytes = total_bytes.saturating_add(meta.len());
        } else if meta.is_dir() && depth > 1 {
            subdirs.push(entry.path());
        }
    }
    dir.to_string_lossy().hash(hasher);
    count.hash(hasher);
    total_bytes.hash(hasher);
    max_mtime_secs.hash(hasher);
    for sub in subdirs {
        if *budget == 0 {
            break;
        }
        hash_dir_metadata_shallow(&sub, depth - 1, budget, hasher);
    }
}

fn synthesize_today_records_from_window(
    today_iso: &str,
    entries: &[WindowedModelEntry],
) -> Vec<DailyClientModelRecord> {
    let mut grouped: HashMap<(String, String, String), DailyClientModelRecord> = HashMap::new();
    for e in entries {
        let key = (e.client_id.clone(), e.model.clone(), e.provider.clone());
        let acc = grouped.entry(key).or_insert_with(|| DailyClientModelRecord {
            date: today_iso.to_string(),
            client_id: e.client_id.clone(),
            model: e.model.clone(),
            provider: e.provider.clone(),
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            total_tokens: 0,
            cost_usd: 0.0,
            message_count: 0,
            source: "tokscale".to_string(),
        });
        acc.input_tokens = acc.input_tokens.saturating_add(e.input_tokens);
        acc.output_tokens = acc.output_tokens.saturating_add(e.output_tokens);
        acc.cache_read_tokens = acc.cache_read_tokens.saturating_add(e.cache_read_tokens);
        acc.cache_write_tokens = acc.cache_write_tokens.saturating_add(e.cache_write_tokens);
        acc.reasoning_tokens = acc.reasoning_tokens.saturating_add(e.reasoning_tokens);
        acc.total_tokens = acc.total_tokens.saturating_add(e.total_tokens);
        acc.cost_usd += e.cost_usd;
        acc.message_count = acc.message_count.saturating_add(e.message_count);
    }
    grouped.into_values().collect()
}

pub async fn scan_local_runtimes() -> Vec<LocalRuntimeInfo> {
    let cli = reqwest::Client::builder()
        .connect_timeout(Duration::from_millis(600))
        .timeout(Duration::from_millis(1200))
        .no_proxy()
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    let ollama_fut = async {
        let mut running = false;
        let mut models: Vec<String> = Vec::new();
        if let Ok(resp) = cli.get("http://127.0.0.1:11434/api/ps").send().await {
            if resp.status().is_success() {
                running = true;
                if let Ok(body) = crate::crypto_util::read_json_value(resp).await {
                    if let Some(arr) = body.get("models").and_then(|v| v.as_array()) {
                        for m in arr {
                            if let Some(name) = m.get("name").and_then(|v| v.as_str()) {
                                if !models.contains(&name.to_string()) {
                                    models.push(name.to_string());
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Ok(resp) = cli.get("http://127.0.0.1:11434/api/tags").send().await {
            if resp.status().is_success() {
                running = true;
                if models.is_empty() {
                    if let Ok(body) = crate::crypto_util::read_json_value(resp).await {
                        if let Some(arr) = body.get("models").and_then(|v| v.as_array()) {
                            for m in arr.iter().take(12) {
                                if let Some(name) = m.get("name").and_then(|v| v.as_str()) {
                                    models.push(name.to_string());
                                }
                            }
                        }
                    }
                }
            }
        }
        LocalRuntimeInfo {
            id: "ollama".to_string(),
            label: "Ollama".to_string(),
            running,
            loaded_models: models,
        }
    };

    let lmstudio_fut = async {
        let mut running = false;
        let mut models: Vec<String> = Vec::new();
        if let Ok(resp) = cli.get("http://127.0.0.1:1234/v1/models").send().await {
            if resp.status().is_success() {
                running = true;
                if let Ok(body) = crate::crypto_util::read_json_value(resp).await {
                    if let Some(arr) = body.get("data").and_then(|v| v.as_array()) {
                        for m in arr.iter().take(12) {
                            if let Some(id) = m.get("id").and_then(|v| v.as_str()) {
                                models.push(id.to_string());
                            }
                        }
                    }
                }
            }
        }
        LocalRuntimeInfo {
            id: "lmstudio".to_string(),
            label: "LM Studio".to_string(),
            running,
            loaded_models: models,
        }
    };

    let (ollama, lmstudio) = tokio::join!(ollama_fut, lmstudio_fut);
    vec![ollama, lmstudio]
}

pub fn parse_date_to_epoch_days(date: &str) -> Option<i64> {
    if date.len() < 10 {
        return None;
    }
    let y: i64 = date.get(0..4)?.parse().ok()?;
    let m: u32 = date.get(5..7)?.parse().ok()?;
    let d: u32 = date.get(8..10)?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

pub fn epoch_days_to_iso(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{:04}-{:02}-{:02}", y, m, d)
}

pub fn aggregate_projects_for_entries(
    entries: &[WindowedModelEntry],
    filter_set: &HashSet<String>,
) -> Vec<ProjectUsageItem> {
    struct ProjAcc {
        label: String,
        path: Option<String>,
        input: u64,
        output: u64,
        cache_read: u64,
        cache_write: u64,
        reasoning: u64,
        total: u64,
        cost: f64,
        messages: u64,
        sessions: HashSet<String>,
        clients: HashMap<String, (u64, f64)>,
        models: HashMap<(String, String), ModelUsageItem>,
    }

    let mut by_project: HashMap<String, ProjAcc> = HashMap::new();
    for entry in entries {
        if !filter_set.is_empty() && !filter_set.contains(&entry.client_id) {
            continue;
        }
        let Some((key, label, path)) = normalize_project_identity(
            entry.workspace_key.as_deref(),
            entry.workspace_label.as_deref(),
        ) else {
            continue;
        };

        let acc = by_project.entry(key).or_insert_with(|| ProjAcc {
            label: label.clone(),
            path: path.clone(),
            input: 0,
            output: 0,
            cache_read: 0,
            cache_write: 0,
            reasoning: 0,
            total: 0,
            cost: 0.0,
            messages: 0,
            sessions: HashSet::new(),
            clients: HashMap::new(),
            models: HashMap::new(),
        });
        if acc.path.is_none() && path.is_some() {
            acc.path = path;
        }
        if label.len() < acc.label.len() && !label.is_empty() {
            acc.label = label;
        }
        acc.input = acc.input.saturating_add(entry.input_tokens);
        acc.output = acc.output.saturating_add(entry.output_tokens);
        acc.cache_read = acc.cache_read.saturating_add(entry.cache_read_tokens);
        acc.cache_write = acc.cache_write.saturating_add(entry.cache_write_tokens);
        acc.reasoning = acc.reasoning.saturating_add(entry.reasoning_tokens);
        acc.total = acc.total.saturating_add(entry.total_tokens);
        acc.cost += entry.cost_usd;
        acc.messages = acc.messages.saturating_add(entry.message_count);
        if let Some(ref sid) = entry.session_id {
            acc.sessions.insert(sid.clone());
        }

        let c_slot = acc
            .clients
            .entry(entry.client_id.clone())
            .or_insert((0, 0.0));
        c_slot.0 = c_slot.0.saturating_add(entry.total_tokens);
        c_slot.1 += entry.cost_usd;

        let m_slot = acc
            .models
            .entry((entry.client_id.clone(), entry.model.clone()))
            .or_insert_with(|| ModelUsageItem {
                model: entry.model.clone(),
                provider: entry.provider.clone(),
                client_id: entry.client_id.clone(),
                input_tokens: 0,
                output_tokens: 0,
                cache_read_tokens: 0,
                reasoning_tokens: 0,
                total_tokens: 0,
                cost_usd: 0.0,
                message_count: 0,
                ms_per_1k_tokens: entry.ms_per_1k_tokens,
            });
        m_slot.input_tokens = m_slot.input_tokens.saturating_add(entry.input_tokens);
        m_slot.output_tokens = m_slot.output_tokens.saturating_add(entry.output_tokens);
        m_slot.cache_read_tokens = m_slot.cache_read_tokens.saturating_add(entry.cache_read_tokens);
        m_slot.reasoning_tokens = m_slot.reasoning_tokens.saturating_add(entry.reasoning_tokens);
        m_slot.total_tokens = m_slot.total_tokens.saturating_add(entry.total_tokens);
        m_slot.cost_usd += entry.cost_usd;
        m_slot.message_count = m_slot.message_count.saturating_add(entry.message_count);
        if m_slot.ms_per_1k_tokens.is_none() {
            m_slot.ms_per_1k_tokens = entry.ms_per_1k_tokens;
        }
    }

    let mut projects: Vec<ProjectUsageItem> = by_project
        .into_iter()
        .map(|(key, acc)| {
            let mut clients: Vec<ProjectClientShare> = acc
                .clients
                .into_iter()
                .map(|(id, (tok, cost))| ProjectClientShare {
                    label: monitor_client_label(&id),
                    id,
                    total_tokens: tok,
                    cost_usd: cost,
                })
                .collect();
            clients.sort_by(|a, b| {
                b.total_tokens
                    .cmp(&a.total_tokens)
                    .then_with(|| a.id.cmp(&b.id))
            });

            let mut models: Vec<ModelUsageItem> = acc.models.into_values().collect();
            models.sort_by(|a, b| {
                b.total_tokens
                    .cmp(&a.total_tokens)
                    .then_with(|| a.model.cmp(&b.model))
            });

            ProjectUsageItem {
                key,
                label: acc.label,
                path: acc.path,
                input_tokens: acc.input,
                output_tokens: acc.output,
                cache_read_tokens: acc.cache_read,
                cache_write_tokens: acc.cache_write,
                reasoning_tokens: acc.reasoning,
                total_tokens: acc.total,
                cost_usd: acc.cost,
                message_count: acc.messages,
                session_count: acc.sessions.len() as u64,
                clients,
                models,
            }
        })
        .collect();
    projects.sort_by(|a, b| {
        b.total_tokens
            .cmp(&a.total_tokens)
            .then_with(|| a.label.cmp(&b.label))
    });
    projects
}

/// Merges live scanned records with imported historical records without double-counting:
/// for identical `(date, client_id, model)` tuples, keeps the record with higher total_tokens
/// (preferring live `tokscale` records when equal).
pub fn merge_daily_records(
    live: &[DailyClientModelRecord],
    imported: &[DailyClientModelRecord],
) -> Vec<DailyClientModelRecord> {
    let mut map: HashMap<(String, String, String), DailyClientModelRecord> = HashMap::new();
    for rec in imported {
        let key = (rec.date.clone(), rec.client_id.clone(), rec.model.clone());
        map.entry(key)
            .and_modify(|cur| {
                if rec.total_tokens > cur.total_tokens {
                    *cur = rec.clone();
                }
            })
            .or_insert_with(|| rec.clone());
    }
    for rec in live {
        let key = (rec.date.clone(), rec.client_id.clone(), rec.model.clone());
        map.entry(key)
            .and_modify(|cur| {
                if rec.total_tokens >= cur.total_tokens || cur.source == "imported" {
                    *cur = rec.clone();
                }
            })
            .or_insert_with(|| rec.clone());
    }
    let mut out: Vec<DailyClientModelRecord> = map.into_values().collect();
    out.sort_by(|a, b| {
        a.date
            .cmp(&b.date)
            .then_with(|| a.client_id.cmp(&b.client_id))
            .then_with(|| a.model.cmp(&b.model))
    });
    out
}

pub fn period_start_epoch_day(period: UsagePeriodKey, today_epoch: i64) -> Option<i64> {
    match period {
        UsagePeriodKey::Today => Some(today_epoch),
        UsagePeriodKey::Week => {
            // ISO week starts on Monday. weekday: 0=Sun..6=Sat -> days since Mon: (w + 6) % 7
            let weekday = (today_epoch + 4).rem_euclid(7);
            let days_since_mon = (weekday + 6) % 7;
            Some(today_epoch - days_since_mon)
        }
        UsagePeriodKey::Last7d => Some(today_epoch - 6),
        UsagePeriodKey::Month => {
            let (y, m, _d) = civil_from_days(today_epoch);
            Some(days_from_civil(y, m, 1))
        }
        UsagePeriodKey::Last30d => Some(today_epoch - 29),
        UsagePeriodKey::All => None,
    }
}

fn fallback_model_price_usd(model: &str, input: u64, output: u64, cache_read: u64) -> f64 {
    let m = model.to_ascii_lowercase();
    let (in_per_m, out_per_m, cr_per_m) = if m.contains("opus") {
        (15.0, 75.0, 1.5)
    } else if m.contains("sonnet") {
        (3.0, 15.0, 0.3)
    } else if m.contains("haiku") {
        (0.8, 4.0, 0.08)
    } else if m.contains("gpt-5") || m.contains("gpt-4o") || m.contains("o3") || m.contains("o4") {
        if m.contains("mini") || m.contains("nano") {
            (0.15, 0.6, 0.075)
        } else {
            (2.5, 10.0, 1.25)
        }
    } else if m.contains("deepseek") {
        (0.28, 0.42, 0.028)
    } else if m.contains("gemini") {
        if m.contains("flash") || m.contains("lite") {
            (0.15, 0.6, 0.0375)
        } else {
            (1.25, 10.0, 0.31)
        }
    } else {
        (1.0, 3.0, 0.1)
    };
    (input as f64 / 1_000_000.0) * in_per_m
        + (output as f64 / 1_000_000.0) * out_per_m
        + (cache_read as f64 / 1_000_000.0) * cr_per_m
}

fn effective_today_estimated_usd(
    periods: &HashMap<String, PeriodMonitorStats>,
    axon_today_tokens: u64,
) -> f64 {
    let period_cost_usd = periods
        .get("today")
        .map(|p| p.cost_usd)
        .unwrap_or(0.0);
    if period_cost_usd > 0.0 {
        return period_cost_usd;
    }
    let ax_tokens = if axon_today_tokens > 0 {
        axon_today_tokens
    } else {
        periods
            .get("today")
            .and_then(|p| p.clients.iter().find(|c| c.id == "axon"))
            .map(|c| c.total_tokens)
            .unwrap_or(0)
    };
    if ax_tokens > 0 {
        fallback_model_price_usd("default", ax_tokens, 0, 0)
    } else {
        0.0
    }
}

fn parse_windows_output_strict(
    windows_out: Result<String, String>,
) -> Result<HashMap<String, Vec<WindowedModelEntry>>, String> {
    let raw = windows_out?;
    parse_tokscale_windowed_models_json(&raw)
}

fn monitor_client_label(id: &str) -> String {
    if id == "webquota" {
        "网页额度".to_string()
    } else {
        client_display_label(id)
    }
}

fn is_free_local_engine(client_id: &str, provider: &str) -> bool {
    let cid = client_id.trim().to_ascii_lowercase();
    let prov = provider.trim().to_ascii_lowercase();
    matches!(cid.as_str(), "ollama" | "lmstudio" | "local" | "webquota")
        || matches!(prov.as_str(), "ollama" | "lmstudio" | "local")
}

fn apply_cost_adjustments(
    periods: &mut HashMap<String, PeriodMonitorStats>,
    daily_history: &mut [DailyUsageBucket],
    relay_percent: u32,
) {
    let mult = (relay_percent.clamp(5, 500) as f64) / 100.0;
    for stats in periods.values_mut() {
        let mut recomputed_total = 0.0f64;
        for c in &mut stats.clients {
            if c.id == "axon" {
                continue;
            }
            if is_free_local_engine(&c.id, "") {
                for m in &mut c.models {
                    m.cost_usd = 0.0;
                }
                c.cost_usd = 0.0;
                continue;
            }
            let mut client_cost = 0.0f64;
            for m in &mut c.models {
                if is_free_local_engine(&m.client_id, &m.provider) {
                    m.cost_usd = 0.0;
                    continue;
                }
                let raw = if m.cost_usd > 0.0 {
                    m.cost_usd
                } else {
                    fallback_model_price_usd(&m.model, m.input_tokens, m.output_tokens, m.cache_read_tokens)
                };
                m.cost_usd = raw * mult;
                client_cost += m.cost_usd;
            }
            c.cost_usd = if c.models.is_empty() { c.cost_usd * mult } else { client_cost };
            recomputed_total += c.cost_usd;
        }
        for m in &mut stats.models {
            if m.client_id == "axon" {
                continue;
            }
            if is_free_local_engine(&m.client_id, &m.provider) {
                m.cost_usd = 0.0;
                continue;
            }
            let raw = if m.cost_usd > 0.0 {
                m.cost_usd
            } else {
                fallback_model_price_usd(&m.model, m.input_tokens, m.output_tokens, m.cache_read_tokens)
            };
            m.cost_usd = raw * mult;
        }
        for proj in &mut stats.projects {
            let mut proj_cost = 0.0f64;
            let mut client_costs: HashMap<String, f64> = HashMap::new();
            for m in &mut proj.models {
                if m.client_id == "axon" {
                    continue;
                }
                if is_free_local_engine(&m.client_id, &m.provider) {
                    m.cost_usd = 0.0;
                    continue;
                }
                let raw = if m.cost_usd > 0.0 {
                    m.cost_usd
                } else {
                    fallback_model_price_usd(&m.model, m.input_tokens, m.output_tokens, m.cache_read_tokens)
                };
                m.cost_usd = raw * mult;
                proj_cost += m.cost_usd;
                *client_costs.entry(m.client_id.clone()).or_insert(0.0) += m.cost_usd;
            }
            for pc in &mut proj.clients {
                if pc.id == "axon" {
                    continue;
                }
                if is_free_local_engine(&pc.id, "") {
                    pc.cost_usd = 0.0;
                } else if let Some(&c_cost) = client_costs.get(&pc.id) {
                    pc.cost_usd = c_cost;
                } else {
                    pc.cost_usd *= mult;
                }
            }
            proj.cost_usd = if proj.models.is_empty() {
                proj.cost_usd * mult
            } else {
                proj_cost
            };
        }
        stats.cost_usd = if stats.clients.is_empty() {
            stats.cost_usd * mult
        } else {
            recomputed_total
        };
    }
    for day in daily_history.iter_mut() {
        let mut removed_free = 0.0f64;
        for (cid, v) in day.by_client_cost.iter_mut() {
            if is_free_local_engine(cid, "") {
                removed_free += *v;
                *v = 0.0;
            } else if relay_percent != 100 {
                *v *= mult;
            }
        }
        if removed_free > 0.0 {
            day.cost_usd = (day.cost_usd - removed_free).max(0.0);
        }
        if relay_percent != 100 {
            day.cost_usd *= mult;
        }
    }
}

pub fn aggregate_monitor_data(
    live: &[DailyClientModelRecord],
    imported: &[DailyClientModelRecord],
    today_samples: &[ModelThroughputSample],
    axon_stats: &TokenStatsSnapshot,
    enabled_clients: &[String],
    today_epoch: i64,
) -> (
    HashMap<String, PeriodMonitorStats>,
    Vec<DailyUsageBucket>,
    MonitorSummaryKpis,
) {
    let mut merged = merge_daily_records(live, imported);

    // Overlay Axon's own MCP bridge daily heatmap into merged records
    for day in &axon_stats.heatmap {
        if day.tokens == 0 && day.calls == 0 {
            continue;
        }
        merged.push(DailyClientModelRecord {
            date: day.date.clone(),
            client_id: "axon".to_string(),
            model: "mcp-bridge".to_string(),
            provider: "axon".to_string(),
            input_tokens: day.tokens,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            total_tokens: day.tokens,
            cost_usd: 0.0,
            message_count: day.calls,
            source: "axon".to_string(),
        });
    }

    let filter_set: HashSet<String> = enabled_clients
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();

    let filtered: Vec<&DailyClientModelRecord> = merged
        .iter()
        .filter(|r| filter_set.is_empty() || filter_set.contains(&r.client_id))
        .collect();

    // Throughput lookup from today's `models --json` scan
    let mut speed_by_client_model: HashMap<(String, String), f64> = HashMap::new();
    let mut speed_by_client: HashMap<String, Vec<f64>> = HashMap::new();
    for s in today_samples {
        if let Some(ms) = s.ms_per_1k_tokens {
            speed_by_client_model.insert((s.client_id.clone(), s.model.clone()), ms);
            speed_by_client
                .entry(s.client_id.clone())
                .or_default()
                .push(ms);
        }
    }

    // Build daily history (up to 370 days ascending)
    let min_hist_day = today_epoch - (MAX_DAILY_HISTORY_DAYS as i64 - 1);
    let mut daily_map: BTreeMap<i64, DailyUsageBucket> = BTreeMap::new();
    for rec in &filtered {
        let Some(day_num) = parse_date_to_epoch_days(&rec.date) else {
            continue;
        };
        if day_num < min_hist_day || day_num > today_epoch + 1 {
            continue;
        }
        let weekday = (day_num + 4).rem_euclid(7) as u8;
        let bucket = daily_map.entry(day_num).or_insert_with(|| DailyUsageBucket {
            date: rec.date.clone(),
            weekday,
            total_tokens: 0,
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            cost_usd: 0.0,
            message_count: 0,
            by_client: HashMap::new(),
            by_client_cost: HashMap::new(),
        });
        bucket.total_tokens = bucket.total_tokens.saturating_add(rec.total_tokens);
        bucket.input_tokens = bucket.input_tokens.saturating_add(rec.input_tokens);
        bucket.output_tokens = bucket.output_tokens.saturating_add(rec.output_tokens);
        bucket.cache_read_tokens = bucket.cache_read_tokens.saturating_add(rec.cache_read_tokens);
        bucket.cost_usd += rec.cost_usd;
        bucket.message_count = bucket.message_count.saturating_add(rec.message_count);
        *bucket.by_client.entry(rec.client_id.clone()).or_insert(0) += rec.total_tokens;
        *bucket
            .by_client_cost
            .entry(rec.client_id.clone())
            .or_insert(0.0) += rec.cost_usd;
    }
    let daily_history: Vec<DailyUsageBucket> = daily_map.values().cloned().collect();

    // Build all 6 period aggregations
    let mut periods: HashMap<String, PeriodMonitorStats> = HashMap::new();
    for pkey in UsagePeriodKey::ALL_KEYS {
        let min_day = period_start_epoch_day(pkey, today_epoch);
        let stats = build_period_stats(
            pkey,
            &filtered,
            min_day,
            today_epoch,
            &speed_by_client_model,
            &speed_by_client,
        );
        periods.insert(pkey.as_str().to_string(), stats);
    }

    // Build KPIs from daily_history + all-time stats + axon_stats
    let kpis = compute_kpis(&daily_history, periods.get("all"), axon_stats, today_epoch);

    (periods, daily_history, kpis)
}

fn build_period_stats(
    period: UsagePeriodKey,
    records: &[&DailyClientModelRecord],
    min_day: Option<i64>,
    max_day: i64,
    speed_by_client_model: &HashMap<(String, String), f64>,
    speed_by_client: &HashMap<String, Vec<f64>>,
) -> PeriodMonitorStats {
    let mut total_tokens = 0u64;
    let mut input_tokens = 0u64;
    let mut output_tokens = 0u64;
    let mut cache_read_tokens = 0u64;
    let mut cache_write_tokens = 0u64;
    let mut reasoning_tokens = 0u64;
    let mut cost_usd = 0.0f64;
    let mut message_count = 0u64;

    struct ClientAcc {
        input: u64,
        output: u64,
        cache_read: u64,
        cache_write: u64,
        reasoning: u64,
        total: u64,
        cost: f64,
        messages: u64,
        source: String,
        models: HashMap<String, ModelUsageItem>,
    }

    let mut by_client: HashMap<String, ClientAcc> = HashMap::new();
    let mut by_model_global: HashMap<(String, String), ModelUsageItem> = HashMap::new();

    for rec in records {
        if let Some(min_d) = min_day {
            let Some(day_num) = parse_date_to_epoch_days(&rec.date) else {
                continue;
            };
            if day_num < min_d || day_num > max_day + 1 {
                continue;
            }
        }

        total_tokens = total_tokens.saturating_add(rec.total_tokens);
        input_tokens = input_tokens.saturating_add(rec.input_tokens);
        output_tokens = output_tokens.saturating_add(rec.output_tokens);
        cache_read_tokens = cache_read_tokens.saturating_add(rec.cache_read_tokens);
        cache_write_tokens = cache_write_tokens.saturating_add(rec.cache_write_tokens);
        reasoning_tokens = reasoning_tokens.saturating_add(rec.reasoning_tokens);
        cost_usd += rec.cost_usd;
        message_count = message_count.saturating_add(rec.message_count);

        let c_acc = by_client
            .entry(rec.client_id.clone())
            .or_insert_with(|| ClientAcc {
                input: 0,
                output: 0,
                cache_read: 0,
                cache_write: 0,
                reasoning: 0,
                total: 0,
                cost: 0.0,
                messages: 0,
                source: rec.source.clone(),
                models: HashMap::new(),
            });
        c_acc.input = c_acc.input.saturating_add(rec.input_tokens);
        c_acc.output = c_acc.output.saturating_add(rec.output_tokens);
        c_acc.cache_read = c_acc.cache_read.saturating_add(rec.cache_read_tokens);
        c_acc.cache_write = c_acc.cache_write.saturating_add(rec.cache_write_tokens);
        c_acc.reasoning = c_acc.reasoning.saturating_add(rec.reasoning_tokens);
        c_acc.total = c_acc.total.saturating_add(rec.total_tokens);
        c_acc.cost += rec.cost_usd;
        c_acc.messages = c_acc.messages.saturating_add(rec.message_count);
        if rec.source == "tokscale" {
            c_acc.source = "tokscale".to_string();
        }

        let speed_cm = speed_by_client_model
            .get(&(rec.client_id.clone(), rec.model.clone()))
            .copied();

        let cm = c_acc
            .models
            .entry(rec.model.clone())
            .or_insert_with(|| ModelUsageItem {
                model: rec.model.clone(),
                provider: rec.provider.clone(),
                client_id: rec.client_id.clone(),
                input_tokens: 0,
                output_tokens: 0,
                cache_read_tokens: 0,
                reasoning_tokens: 0,
                total_tokens: 0,
                cost_usd: 0.0,
                message_count: 0,
                ms_per_1k_tokens: speed_cm,
            });
        cm.input_tokens = cm.input_tokens.saturating_add(rec.input_tokens);
        cm.output_tokens = cm.output_tokens.saturating_add(rec.output_tokens);
        cm.cache_read_tokens = cm.cache_read_tokens.saturating_add(rec.cache_read_tokens);
        cm.reasoning_tokens = cm.reasoning_tokens.saturating_add(rec.reasoning_tokens);
        cm.total_tokens = cm.total_tokens.saturating_add(rec.total_tokens);
        cm.cost_usd += rec.cost_usd;
        cm.message_count = cm.message_count.saturating_add(rec.message_count);

        let gm = by_model_global
            .entry((rec.client_id.clone(), rec.model.clone()))
            .or_insert_with(|| ModelUsageItem {
                model: rec.model.clone(),
                provider: rec.provider.clone(),
                client_id: rec.client_id.clone(),
                input_tokens: 0,
                output_tokens: 0,
                cache_read_tokens: 0,
                reasoning_tokens: 0,
                total_tokens: 0,
                cost_usd: 0.0,
                message_count: 0,
                ms_per_1k_tokens: speed_cm,
            });
        gm.input_tokens = gm.input_tokens.saturating_add(rec.input_tokens);
        gm.output_tokens = gm.output_tokens.saturating_add(rec.output_tokens);
        gm.cache_read_tokens = gm.cache_read_tokens.saturating_add(rec.cache_read_tokens);
        gm.reasoning_tokens = gm.reasoning_tokens.saturating_add(rec.reasoning_tokens);
        gm.total_tokens = gm.total_tokens.saturating_add(rec.total_tokens);
        gm.cost_usd += rec.cost_usd;
        gm.message_count = gm.message_count.saturating_add(rec.message_count);
    }

    let mut clients: Vec<ClientUsageItem> = by_client
        .into_iter()
        .map(|(id, acc)| {
            let mut models: Vec<ModelUsageItem> = acc.models.into_values().collect();
            models.sort_by(|a, b| b.total_tokens.cmp(&a.total_tokens));
            let avg_speed = speed_by_client.get(&id).and_then(|vals| {
                if vals.is_empty() {
                    None
                } else {
                    Some(vals.iter().sum::<f64>() / vals.len() as f64)
                }
            });
            ClientUsageItem {
                label: monitor_client_label(&id),
                id,
                input_tokens: acc.input,
                output_tokens: acc.output,
                cache_read_tokens: acc.cache_read,
                cache_write_tokens: acc.cache_write,
                reasoning_tokens: acc.reasoning,
                total_tokens: acc.total,
                cost_usd: acc.cost,
                message_count: acc.messages,
                ms_per_1k_tokens: avg_speed,
                source: acc.source,
                models,
            }
        })
        .collect();
    clients.sort_by(|a, b| {
        b.total_tokens
            .cmp(&a.total_tokens)
            .then_with(|| a.id.cmp(&b.id))
    });

    let mut models: Vec<ModelUsageItem> = by_model_global.into_values().collect();
    models.sort_by(|a, b| {
        b.total_tokens
            .cmp(&a.total_tokens)
            .then_with(|| a.model.cmp(&b.model))
    });

    let cache_denom = input_tokens
        .saturating_add(cache_read_tokens)
        .saturating_add(cache_write_tokens);
    let cache_hit_ratio = if cache_denom > 0 {
        (cache_read_tokens as f64 / cache_denom as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };

    PeriodMonitorStats {
        period,
        total_tokens,
        input_tokens,
        output_tokens,
        cache_read_tokens,
        reasoning_tokens,
        cost_usd,
        message_count,
        cache_hit_ratio,
        clients,
        models,
        projects: Vec::new(),
    }
}

fn compute_kpis(
    daily: &[DailyUsageBucket],
    all_stats: Option<&PeriodMonitorStats>,
    axon_stats: &TokenStatsSnapshot,
    today_epoch: i64,
) -> MonitorSummaryKpis {
    let mut active_epoch_days: Vec<i64> = Vec::new();
    let mut peak_day_date: Option<String> = None;
    let mut peak_day_tokens = 0u64;

    for bucket in daily {
        if bucket.total_tokens == 0 && bucket.message_count == 0 {
            continue;
        }
        if let Some(d) = parse_date_to_epoch_days(&bucket.date) {
            active_epoch_days.push(d);
        }
        if bucket.total_tokens > peak_day_tokens {
            peak_day_tokens = bucket.total_tokens;
            peak_day_date = Some(bucket.date.clone());
        }
    }

    active_epoch_days.sort_unstable();
    active_epoch_days.dedup();
    let active_days = active_epoch_days.len();

    let mut longest_streak = 0usize;
    let mut run = 0usize;
    let mut prev: Option<i64> = None;
    for &d in &active_epoch_days {
        if prev.is_some_and(|p| d == p + 1) {
            run += 1;
        } else {
            run = 1;
        }
        if run > longest_streak {
            longest_streak = run;
        }
        prev = Some(d);
    }

    let active_set: HashSet<i64> = active_epoch_days.iter().copied().collect();
    let mut current_streak = 0usize;
    let mut cursor = if active_set.contains(&today_epoch) {
        today_epoch
    } else if active_set.contains(&(today_epoch - 1)) {
        today_epoch - 1
    } else {
        i64::MIN
    };
    if cursor != i64::MIN {
        while active_set.contains(&cursor) {
            current_streak += 1;
            cursor -= 1;
        }
    }

    let top_client = all_stats.and_then(|s| s.clients.first());
    let top_model = all_stats.and_then(|s| s.models.first()).map(|m| m.model.clone());

    MonitorSummaryKpis {
        active_days,
        current_streak,
        longest_streak,
        peak_day_date,
        peak_day_tokens,
        top_client_id: top_client.map(|c| c.id.clone()),
        top_client_label: top_client.map(|c| c.label.clone()),
        top_model,
        axon_saved_tokens: axon_stats.total.saved_tokens,
        axon_calls: axon_stats.total.call_count,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::tokscale::parse_tokscale_models_json;
    use crate::token_stats::{local_stamp_from_parts, TokenDelta, TokenStatsEngine};

    #[test]
    fn aggregates_periods_merges_imported_history_and_computes_streaks() {
        let today = days_from_civil(2026, 11, 28); // Saturday
        let live = vec![
            DailyClientModelRecord {
                date: "2026-11-28".into(),
                client_id: "claude".into(),
                model: "claude-opus-5-5".into(),
                provider: "anthropic".into(),
                input_tokens: 1000,
                output_tokens: 500,
                cache_read_tokens: 3000,
                cache_write_tokens: 0,
                reasoning_tokens: 0,
                total_tokens: 4500,
                cost_usd: 0.35,
                message_count: 3,
                source: "tokscale".into(),
            },
            DailyClientModelRecord {
                date: "2026-11-27".into(),
                client_id: "codex".into(),
                model: "gpt-5".into(),
                provider: "openai".into(),
                input_tokens: 2000,
                output_tokens: 1000,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                reasoning_tokens: 400,
                total_tokens: 3400,
                cost_usd: 0.25,
                message_count: 5,
                source: "tokscale".into(),
            },
        ];
        let imported = vec![
            // Duplicate date/client/model with lower tokens should NOT double-count
            DailyClientModelRecord {
                date: "2026-11-28".into(),
                client_id: "claude".into(),
                model: "claude-opus-5-5".into(),
                provider: "anthropic".into(),
                input_tokens: 500,
                output_tokens: 200,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                reasoning_tokens: 0,
                total_tokens: 700,
                cost_usd: 0.05,
                message_count: 1,
                source: "imported".into(),
            },
            // Older historical day beyond 30d window
            DailyClientModelRecord {
                date: "2026-10-10".into(),
                client_id: "antigravity".into(),
                model: "gemini-4-neon".into(),
                provider: "google".into(),
                input_tokens: 5000,
                output_tokens: 1000,
                cache_read_tokens: 4000,
                cache_write_tokens: 0,
                reasoning_tokens: 0,
                total_tokens: 10000,
                cost_usd: 1.50,
                message_count: 10,
                source: "imported".into(),
            },
        ];

        let ts_engine = TokenStatsEngine::new_in_memory();
        let stamp = local_stamp_from_parts(2026, 11, 28, 12, 0, 1_795_000_000_000);
        ts_engine.record_tool_call_at(
            "read_file",
            TokenDelta {
                read_context: 500,
                cmd_output: 0,
                tool_args: 50,
                saved_tokens: 200,
            },
            stamp.clone(),
        );
        let lb_snap = ts_engine.snapshot_at(&stamp);

        let (periods, daily, kpis) =
            aggregate_monitor_data(&live, &imported, &[], &lb_snap, &[], today);

        let p_today = periods.get("today").unwrap();
        assert_eq!(p_today.total_tokens, 4500 + 550);
        assert_eq!(p_today.clients.len(), 2); // claude + axon

        let p_last7 = periods.get("last7d").unwrap();
        assert_eq!(p_last7.total_tokens, 4500 + 3400 + 550);

        let p_all = periods.get("all").unwrap();
        assert_eq!(p_all.total_tokens, 4500 + 3400 + 10000 + 550);
        assert_eq!(daily.len(), 3);
        assert_eq!(kpis.active_days, 3);
        assert_eq!(kpis.current_streak, 2);
        assert_eq!(kpis.longest_streak, 2);
        assert_eq!(kpis.peak_day_date.as_deref(), Some("2026-10-10"));
        assert_eq!(kpis.peak_day_tokens, 10000);
        assert_eq!(kpis.axon_saved_tokens, 200);
        assert_eq!(kpis.axon_calls, 1);
    }

    #[test]
    fn parses_tokscale_graph_and_models_json() {
        let graph_json = r#"{
            "contributions": [
                {
                    "date": "2026-11-28",
                    "clients": [
                        {
                            "client": "antigravity-extension",
                            "modelId": "gemini-4-neon",
                            "tokens": { "input": 100, "output": 50, "cacheRead": 200, "cacheWrite": 0, "reasoning": 10 },
                            "cost": 0.12,
                            "messages": 2
                        }
                    ]
                }
            ]
        }"#;
        let rows = parse_tokscale_graph_json(graph_json).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].client_id, "antigravity");
        assert_eq!(rows[0].total_tokens, 350);
        assert_eq!(rows[0].provider, "google");

        let models_json = r#"{
            "entries": [
                {
                    "client": "codex",
                    "model": "gpt-5",
                    "provider": "openai",
                    "input": 100,
                    "output": 40,
                    "cacheRead": 20,
                    "cacheWrite": 0,
                    "reasoning": 10,
                    "messageCount": 1,
                    "cost": 0.05,
                    "performance": { "msPer1KTokens": 75.5 }
                }
            ]
        }"#;
        let samples = parse_tokscale_models_json(models_json).unwrap();
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].total_tokens, 170); // codex has disjoint reasoning
        assert_eq!(samples[0].ms_per_1k_tokens, Some(75.5));
    }

    #[test]
    fn aggregates_windowed_project_usage_cleanly() {
        let windowed_json = r#"{
            "schemaVersion": 1,
            "windows": {
                "today": {
                    "entries": [
                        {
                            "client": "antigravity-extension",
                            "workspaceKey": "D:/demo/workspace",
                            "workspaceLabel": "D:/demo/workspace",
                            "sessionId": "sess-1",
                            "model": "gemini-4-neon",
                            "provider": "google",
                            "input": 1000,
                            "output": 200,
                            "cacheRead": 8000,
                            "cacheWrite": 0,
                            "reasoning": 50,
                            "messageCount": 4,
                            "cost": 1.25
                        },
                        {
                            "client": "zcode",
                            "workspaceKey": "D:/demo/workspace",
                            "workspaceLabel": "workspace",
                            "sessionId": "sess-2",
                            "model": "glm-5",
                            "provider": "zhipu",
                            "input": 500,
                            "output": 300,
                            "cacheRead": 0,
                            "cacheWrite": 0,
                            "reasoning": 100,
                            "messageCount": 2,
                            "cost": 0.25
                        }
                    ]
                }
            }
        }"#;
        let map = parse_tokscale_windowed_models_json(windowed_json).unwrap();
        let entries = map.get("today").unwrap();
        let projects = aggregate_projects_for_entries(entries, &HashSet::new());
        assert_eq!(projects.len(), 1);
        assert_eq!(projects[0].label, "workspace");
        assert_eq!(projects[0].session_count, 2);
        assert_eq!(projects[0].clients.len(), 2);
        assert_eq!(projects[0].clients[0].id, "antigravity");
        assert_eq!(projects[0].total_tokens, 9200 + 900);
    }

    #[test]
    fn preserves_cached_snapshot_on_timeout_when_live_records_empty() {
        let mut snap = MonitorSnapshot::empty(CurrencyCode::USD);
        assert!(!should_preserve_cached_snapshot(&snap, true, true));

        snap.daily_history.push(DailyUsageBucket {
            date: "2026-11-29".into(),
            weekday: 6,
            total_tokens: 1_500_000,
            input_tokens: 1_000_000,
            output_tokens: 500_000,
            cache_read_tokens: 0,
            cost_usd: 1.25,
            message_count: 10,
            by_client: HashMap::new(),
            by_client_cost: HashMap::new(),
        });
        assert!(should_preserve_cached_snapshot(&snap, true, true));
        assert!(!should_preserve_cached_snapshot(&snap, false, true));
        assert!(!should_preserve_cached_snapshot(&snap, true, false));
    }

    #[test]
    fn tokscale_online_strategy_skips_online_when_empty_or_prior_failed() {
        assert!(!should_try_tokscale_online(false, false));
        assert!(!should_try_tokscale_online(false, true));
        assert!(!should_try_tokscale_online(true, true));
        assert!(should_try_tokscale_online(true, false));
    }

    #[test]
    fn update_limits_during_loading_never_persists_loading_true_to_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let cache_path = tmp.path().join("monitor_cache.json");
        let engine = MonitorEngine::new(
            None,
            Some(tmp.path().to_path_buf()),
            Some(cache_path.clone()),
            CurrencyCode::CNY,
        );
        {
            let mut g = engine.snapshot.write().unwrap();
            g.loading = true;
        }
        let mem_snap = engine.update_limits(default_unconfigured_limits());
        assert!(mem_snap.loading);

        let disk_raw = fs::read_to_string(&cache_path).unwrap();
        let disk_snap: MonitorSnapshot = serde_json::from_str(&disk_raw).unwrap();
        assert!(!disk_snap.loading);
    }

    #[test]
    fn axon_today_tokens_yields_estimated_cny_when_tokscale_cost_is_zero() {
        let engine = MonitorEngine::new_in_memory(CurrencyCode::CNY);
        engine.sync_axon_today_tokens(165_000);
        let snap = engine.update_limits(default_unconfigured_limits());
        assert_eq!(snap.daily_spend.actual_cny, 0.0);
        assert!(!snap.daily_spend.has_actual);
        assert!(snap.daily_spend.has_estimated);
        assert!((snap.daily_spend.estimated_usd - 0.165).abs() < 1e-6);
        assert!(snap.daily_spend.estimated_cny > 0.0);

        // When external tokscale cost_usd > 0 exists, do not override or double-count
        let mut periods = HashMap::new();
        let mut p_today = PeriodMonitorStats::empty(UsagePeriodKey::Today);
        p_today.cost_usd = 1.25;
        periods.insert("today".to_string(), p_today);
        assert!((effective_today_estimated_usd(&periods, 165_000) - 1.25).abs() < 1e-6);
    }

    #[test]
    fn cold_start_rebuild_preserves_cache_and_skips_disk_persist_until_first_scan_done() {
        let tmp = tempfile::tempdir().unwrap();
        let cache_path = tmp.path().join("monitor_cache.json");

        let mut cached = MonitorSnapshot::empty(CurrencyCode::USD);
        cached.daily_history.push(DailyUsageBucket {
            date: "2026-12-01".into(),
            weekday: 2,
            total_tokens: 12_000,
            input_tokens: 8_000,
            output_tokens: 4_000,
            cache_read_tokens: 0,
            cost_usd: 1.80,
            message_count: 5,
            by_client: HashMap::new(),
            by_client_cost: HashMap::new(),
        });
        if let Some(p_all) = cached.periods.get_mut("all") {
            p_all.total_tokens = 12_000;
            p_all.cost_usd = 1.80;
        }
        cached.kpis.active_days = 1;
        let initial_bytes = serde_json::to_vec(&cached).unwrap();
        fs::write(&cache_path, &initial_bytes).unwrap();

        let engine = MonitorEngine::new(
            None,
            Some(tmp.path().to_path_buf()),
            Some(cache_path.clone()),
            CurrencyCode::USD,
        );
        assert!(!engine.first_scan_done.load(Ordering::Acquire));
        assert!(!engine.pending_force_rescan.load(Ordering::Acquire));

        let mut cfg = AppConfig::default();
        cfg.monitor.currency = CurrencyCode::CNY;
        let lb_snap = TokenStatsEngine::new_in_memory().snapshot();

        let snap = engine.rebuild_from_cached_sources(&cfg, &lb_snap);
        assert_eq!(snap.currency, CurrencyCode::CNY);
        assert_eq!(snap.daily_history.len(), 1);
        assert_eq!(snap.periods.get("all").unwrap().total_tokens, 12_000);
        assert_eq!(snap.kpis.active_days, 1);
        // Disk cache must NOT be overwritten while first_scan_done == false
        assert_eq!(fs::read(&cache_path).unwrap(), initial_bytes);

        // Once first_scan_done is true, rebuild_from_cached_sources reflects empty live sources and persists
        engine.first_scan_done.store(true, Ordering::Release);
        let snap_after = engine.rebuild_from_cached_sources(&cfg, &lb_snap);
        assert_eq!(snap_after.periods.get("all").unwrap().total_tokens, 0);
        assert_ne!(fs::read(&cache_path).unwrap(), initial_bytes);
    }

    #[test]
    fn apply_cost_adjustments_scales_projects_and_skips_free_local_models() {
        let mut periods = HashMap::new();
        let mut p_today = PeriodMonitorStats::empty(UsagePeriodKey::Today);
        p_today.clients = vec![
            ClientUsageItem {
                id: "claude".into(),
                label: "Claude Code".into(),
                input_tokens: 1_000_000,
                output_tokens: 0,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                reasoning_tokens: 0,
                total_tokens: 1_000_000,
                cost_usd: 0.0,
                message_count: 1,
                ms_per_1k_tokens: None,
                source: "tokscale".into(),
                models: vec![ModelUsageItem {
                    model: "claude-sonnet-4-5".into(),
                    provider: "anthropic".into(),
                    client_id: "claude".into(),
                    input_tokens: 1_000_000,
                    output_tokens: 0,
                    cache_read_tokens: 0,
                    reasoning_tokens: 0,
                    total_tokens: 1_000_000,
                    cost_usd: 0.0,
                    message_count: 1,
                    ms_per_1k_tokens: None,
                }],
            },
            ClientUsageItem {
                id: "ollama".into(),
                label: "Ollama".into(),
                input_tokens: 1_000_000,
                output_tokens: 500_000,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                reasoning_tokens: 0,
                total_tokens: 1_500_000,
                cost_usd: 0.0,
                message_count: 2,
                ms_per_1k_tokens: None,
                source: "tokscale".into(),
                models: vec![ModelUsageItem {
                    model: "qwen3-8b".into(),
                    provider: "local".into(),
                    client_id: "ollama".into(),
                    input_tokens: 1_000_000,
                    output_tokens: 500_000,
                    cache_read_tokens: 0,
                    reasoning_tokens: 0,
                    total_tokens: 1_500_000,
                    cost_usd: 0.0,
                    message_count: 2,
                    ms_per_1k_tokens: None,
                }],
            },
        ];
        p_today.models = vec![
            p_today.clients[0].models[0].clone(),
            p_today.clients[1].models[0].clone(),
        ];
        p_today.projects = vec![ProjectUsageItem {
            key: "proj-1".into(),
            label: "proj-1".into(),
            path: None,
            input_tokens: 2_000_000,
            output_tokens: 500_000,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            total_tokens: 2_500_000,
            cost_usd: 0.0,
            message_count: 3,
            session_count: 1,
            clients: vec![
                ProjectClientShare {
                    id: "claude".into(),
                    label: "Claude Code".into(),
                    total_tokens: 1_000_000,
                    cost_usd: 0.0,
                },
                ProjectClientShare {
                    id: "ollama".into(),
                    label: "Ollama".into(),
                    total_tokens: 1_500_000,
                    cost_usd: 0.0,
                },
            ],
            models: vec![
                p_today.clients[0].models[0].clone(),
                p_today.clients[1].models[0].clone(),
            ],
        }];
        periods.insert("today".to_string(), p_today);

        let mut daily = Vec::new();
        apply_cost_adjustments(&mut periods, &mut daily, 150);

        let stats = periods.get("today").unwrap();
        // Sonnet input is $3.0/1M -> * 1.5 = $4.5
        assert!((stats.cost_usd - 4.5).abs() < 1e-6);
        assert_eq!(stats.clients[1].cost_usd, 0.0);
        assert_eq!(stats.models[1].cost_usd, 0.0);
        assert!((stats.projects[0].cost_usd - 4.5).abs() < 1e-6);
        assert!((stats.projects[0].clients[0].cost_usd - 4.5).abs() < 1e-6);
        assert_eq!(stats.projects[0].clients[1].cost_usd, 0.0);
        assert_eq!(stats.projects[0].models[1].cost_usd, 0.0);
    }

    #[test]
    fn parse_windows_json_error_is_preserved_not_swallowed() {
        let res = parse_windows_output_strict(Ok("not-valid-json".to_string()));
        assert!(res.is_err());
    }

    fn compile_mock_tokscale(dir: &Path, today_iso: &str) -> PathBuf {
        let bin_name = if cfg!(windows) {
            "tokscale.exe"
        } else {
            "tokscale"
        };
        let bin_path = dir.join(bin_name);
        let src_path = dir.join("mock_tokscale.rs");
        let src = format!(
            r###"
use std::env;
use std::fs;
use std::process;

fn main() {{
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version") {{
        println!("tokscale 0.1.0-mock");
        return;
    }}
    if args.iter().any(|a| a == "sync") {{
        return;
    }}
    let exe = env::current_exe().unwrap();
    let mode_path = exe.parent().unwrap().join("mock_mode.txt");
    let mode = fs::read_to_string(&mode_path).unwrap_or_default();
    let mode = mode.trim();
    if mode == "error" {{
        eprintln!("simulated tokscale scan failure");
        process::exit(1);
    }}
    if args.iter().any(|a| a == "graph") {{
        if mode == "empty" {{
            println!("{{}}", r#"{{"contributions":[]}}"#);
        }} else {{
            println!(
                "{{}}",
                r#"{{"contributions":[{{"date":"{today}","clients":[{{"client":"claude","modelId":"claude-sonnet-4-5","tokens":{{"input":600000,"output":400000,"cacheRead":0,"cacheWrite":0,"reasoning":0}},"cost":2.5,"messages":3}}]}}]}}"#
            );
        }}
        return;
    }}
    if args.iter().any(|a| a == "--window") {{
        if mode == "empty" {{
            println!("{{}}", r#"{{"windows":{{"today":[],"all":[]}}}}"#);
        }} else {{
            println!(
                "{{}}",
                r#"{{"schemaVersion":1,"windows":{{"today":{{"entries":[{{"client":"claude","workspaceKey":"D:/proj/demo","workspaceLabel":"demo","sessionId":"s1","model":"claude-sonnet-4-5","provider":"anthropic","input":600000,"output":400000,"cacheRead":0,"cacheWrite":0,"reasoning":0,"messageCount":3,"cost":2.5}}]}},"all":{{"entries":[{{"client":"claude","workspaceKey":"D:/proj/demo","workspaceLabel":"demo","sessionId":"s1","model":"claude-sonnet-4-5","provider":"anthropic","input":600000,"output":400000,"cacheRead":0,"cacheWrite":0,"reasoning":0,"messageCount":3,"cost":2.5}}]}}}}}}"#
            );
        }}
        return;
    }}
}}
"###,
            today = today_iso
        );
        fs::write(&src_path, src).unwrap();
        let rustc = option_env!("RUSTC").unwrap_or("rustc");
        let mut cmd = std::process::Command::new(rustc);
        cmd.arg(&src_path).arg("-o").arg(&bin_path);
        if let Ok(linker) = std::env::var("CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER") {
            if !linker.trim().is_empty() {
                cmd.arg("-C").arg(format!("linker={}", linker.trim()));
            }
        }
        let status = cmd.status().expect("invoke rustc for mock tokscale");
        assert!(status.success(), "rustc failed compiling mock tokscale");
        bin_path
    }

    #[tokio::test]
    async fn refresh_usage_clears_cached_totals_when_subsequent_scan_returns_valid_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let today_iso = epoch_days_to_iso(current_local_stamp().epoch_days);
        let _bin = compile_mock_tokscale(tmp.path(), &today_iso);
        let mode_path = tmp.path().join("mock_mode.txt");
        let cache_path = tmp.path().join("monitor_cache.json");

        fs::write(&mode_path, "populated").unwrap();

        let engine = MonitorEngine::new(
            Some(tmp.path().to_path_buf()),
            Some(tmp.path().to_path_buf()),
            Some(cache_path.clone()),
            CurrencyCode::USD,
        );
        {
            let mut rs = engine.rate_state.write().unwrap();
            rs.fetched_at_ms = now_unix_ms();
        }
        let mut cfg = AppConfig::default();
        cfg.proxy_mode = crate::config::ProxyMode::Direct;
        let lb_snap = TokenStatsEngine::new_in_memory().snapshot();

        let snap1 = engine.refresh_usage(true, &cfg, &lb_snap).await;
        assert!(engine.first_scan_done.load(Ordering::Acquire));
        assert!(snap1.last_error.is_none());
        let all1 = snap1.periods.get("all").unwrap();
        assert_eq!(all1.total_tokens, 1_000_000);
        assert!(!all1.projects.is_empty());

        // Second scan: all clients cleared, tokscale exits 0 with valid empty JSON
        fs::write(&mode_path, "empty").unwrap();
        let snap2 = engine.refresh_usage(true, &cfg, &lb_snap).await;
        assert!(snap2.last_error.is_none());
        let all2 = snap2.periods.get("all").unwrap();
        assert_eq!(all2.total_tokens, 0);
        assert!(all2.projects.is_empty());
        assert!(snap2.daily_history.is_empty());

        let rebuilt = engine.rebuild_from_cached_sources(&cfg, &lb_snap);
        assert_eq!(rebuilt.periods.get("all").unwrap().total_tokens, 0);
        let disk_snap: MonitorSnapshot =
            serde_json::from_str(&fs::read_to_string(&cache_path).unwrap()).unwrap();
        assert_eq!(disk_snap.periods.get("all").unwrap().total_tokens, 0);
    }

    #[tokio::test]
    async fn refresh_usage_preserves_cached_totals_when_subsequent_scan_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let today_iso = epoch_days_to_iso(current_local_stamp().epoch_days);
        let _bin = compile_mock_tokscale(tmp.path(), &today_iso);
        let mode_path = tmp.path().join("mock_mode.txt");
        let cache_path = tmp.path().join("monitor_cache.json");

        fs::write(&mode_path, "populated").unwrap();

        let engine = MonitorEngine::new(
            Some(tmp.path().to_path_buf()),
            Some(tmp.path().to_path_buf()),
            Some(cache_path.clone()),
            CurrencyCode::USD,
        );
        {
            let mut rs = engine.rate_state.write().unwrap();
            rs.fetched_at_ms = now_unix_ms();
        }
        let mut cfg = AppConfig::default();
        cfg.proxy_mode = crate::config::ProxyMode::Direct;
        let lb_snap = TokenStatsEngine::new_in_memory().snapshot();

        let snap1 = engine.refresh_usage(true, &cfg, &lb_snap).await;
        assert!(engine.first_scan_done.load(Ordering::Acquire));
        assert!(snap1.last_error.is_none());
        assert_eq!(snap1.periods.get("all").unwrap().total_tokens, 1_000_000);

        // Second scan: tokscale fails -> scan_err.is_some(), must preserve prior cached usage
        fs::write(&mode_path, "error").unwrap();
        let snap2 = engine.refresh_usage(true, &cfg, &lb_snap).await;
        assert!(snap2.last_error.is_some());
        let all2 = snap2.periods.get("all").unwrap();
        assert_eq!(all2.total_tokens, 1_000_000);
        assert!(!all2.projects.is_empty());
        assert!(!snap2.daily_history.is_empty());
    }

    #[test]
    fn fast_scan_args_attach_since_and_offline_and_preserve_history() {
        let today = days_from_civil(2026, 12, 14);
        let since_iso = epoch_days_to_iso(today - 29);

        let graph_args = build_tokscale_graph_args(true, Some(&since_iso));
        assert!(graph_args.contains(&"--since".to_string()));
        assert!(graph_args.contains(&since_iso));
        assert!(graph_args.contains(&"--offline".to_string()));

        let win_args = build_tokscale_window_args(true, today, true);
        assert!(
            !win_args.contains(&"--since".to_string()),
            "tokscale forbids --since together with --window"
        );
        assert!(win_args.contains(&"--offline".to_string()));
        assert!(win_args.contains(&format!("all:{}:", since_iso)));

        let old_rec = DailyClientModelRecord {
            date: "2026-10-01".into(),
            client_id: "claude".into(),
            model: "claude-sonnet-4-5".into(),
            provider: "anthropic".into(),
            input_tokens: 100,
            output_tokens: 50,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            total_tokens: 150,
            cost_usd: 0.01,
            message_count: 1,
            source: "tokscale".into(),
        };
        let recent_old = DailyClientModelRecord {
            date: "2026-12-10".into(),
            total_tokens: 200,
            ..old_rec.clone()
        };
        let recent_new = DailyClientModelRecord {
            date: "2026-12-10".into(),
            total_tokens: 500,
            ..old_rec.clone()
        };
        let merged = merge_recent_records_with_history(
            &[old_rec.clone(), recent_old],
            &[recent_new],
            &since_iso,
        );
        assert_eq!(merged.len(), 2);
        assert!(merged.iter().any(|r| r.date == "2026-10-01" && r.total_tokens == 150));
        assert!(merged.iter().any(|r| r.date == "2026-12-10" && r.total_tokens == 500));
    }

    #[test]
    fn monitor_snapshot_deserializes_legacy_json_without_fast_scan_fields() {
        let legacy = serde_json::json!({
            "loading": false,
            "tokscale_available": true,
            "tokscale_version": "0.1.0",
            "currency": "CNY",
            "usd_to_cny": 7.2,
            "rate_source": "cached",
            "periods": {},
            "daily_history": [],
            "limits": [],
            "kpis": {
                "active_days": 0,
                "current_streak": 0,
                "longest_streak": 0,
                "peak_day_date": null,
                "peak_day_tokens": 0,
                "top_client_id": null,
                "top_client_label": null,
                "top_model": null,
                "lingoball_saved_tokens": 120,
                "lingoball_calls": 5
            },
            "local_runtimes": [],
            "last_scan_ms": 0,
            "last_error": null
        });
        let snap: MonitorSnapshot = serde_json::from_value(legacy).unwrap();
        assert!(!snap.fast_scan_active);
        assert!(snap.scan_fallback_note.is_none());
        assert_eq!(snap.kpis.axon_saved_tokens, 120);
        assert_eq!(snap.kpis.axon_calls, 5);
    }

    #[test]
    fn monitor_merges_webquota_records() {
        struct StubExternalUsage(Vec<DailyClientModelRecord>);
        impl ExternalUsageSource for StubExternalUsage {
            fn to_daily_records(&self) -> Vec<DailyClientModelRecord> {
                self.0.clone()
            }
        }

        let engine = MonitorEngine::new_in_memory(CurrencyCode::CNY);
        let today_date = current_local_stamp().date;
        let store = Arc::new(StubExternalUsage(vec![DailyClientModelRecord {
            date: today_date,
            client_id: "webquota".to_string(),
            model: "gemini-4-neon".to_string(),
            provider: "google".to_string(),
            input_tokens: 1200,
            output_tokens: 300,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            total_tokens: 1500,
            cost_usd: 0.0,
            message_count: 1,
            source: "axon".to_string(),
        }]));
        engine.set_webquota_usage(Arc::clone(&store));

        let cfg = AppConfig::default();
        let lb_snap = TokenStatsEngine::new_in_memory().snapshot();
        // Even before first_scan_done == true, webquota records must render
        let snap = engine.rebuild_from_cached_sources(&cfg, &lb_snap);
        let today = snap.periods.get("today").expect("today period");
        let wq = today
            .clients
            .iter()
            .find(|c| c.id == "webquota")
            .expect("webquota client must appear in periods.today");
        assert_eq!(wq.label, "网页额度");
        assert_eq!(wq.total_tokens, 1500);
        assert_eq!(wq.cost_usd, 0.0);
        assert_eq!(wq.source, "axon");
    }

    fn compile_mock_tokscale_history(dir: &Path) -> PathBuf {
        let bin_name = if cfg!(windows) {
            "tokscale.exe"
        } else {
            "tokscale"
        };
        let bin_path = dir.join(bin_name);
        let src_path = dir.join("mock_tokscale_hist.rs");
        let src = r###"
use std::env;
use std::fs;
use std::process;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version") {
        println!("tokscale 0.1.0-mock");
        return;
    }
    if args.iter().any(|a| a == "sync") {
        return;
    }
    let exe = env::current_exe().unwrap();
    let base = exe.parent().unwrap();
    let mode = fs::read_to_string(base.join("mock_mode.txt"))
        .unwrap_or_default()
        .trim()
        .to_string();
    let has_since = args.iter().any(|a| a == "--since");
    let has_bounded_all = args
        .iter()
        .any(|a| a.starts_with("all:") && a != "all::");
    let has_window = args.iter().any(|a| a == "--window");
    if has_since && has_window {
        eprintln!("error: the argument '--since <SINCE>' cannot be used with '--window <NAME:SINCE:UNTIL>'");
        process::exit(2);
    }

    if mode == "timeout_full_ok_30d" && !has_since && !has_bounded_all {
        eprintln!("tokscale timed out after 120s");
        process::exit(1);
    }

    if args.iter().any(|a| a == "graph") {
        let file = if has_since {
            "mock_recent_graph.json"
        } else {
            "mock_full_graph.json"
        };
        let body = fs::read_to_string(base.join(file)).unwrap();
        println!("{}", body);
        return;
    }

    if args.iter().any(|a| a == "--window") {
        let body = fs::read_to_string(base.join("mock_windows.json")).unwrap();
        println!("{}", body);
        return;
    }
}
"###;
        fs::write(&src_path, src).unwrap();
        let rustc = option_env!("RUSTC").unwrap_or("rustc");
        let mut cmd = std::process::Command::new(rustc);
        cmd.arg(&src_path).arg("-o").arg(&bin_path);
        if let Ok(linker) = std::env::var("CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER") {
            if !linker.trim().is_empty() {
                cmd.arg("-C").arg(format!("linker={}", linker.trim()));
            }
        }
        let status = cmd.status().expect("invoke rustc for mock tokscale hist");
        assert!(status.success(), "rustc failed compiling mock tokscale hist");
        bin_path
    }

    #[tokio::test]
    async fn cold_start_timeout_fallback_preserves_90d_history_across_restarts() {
        let tmp = tempfile::tempdir().unwrap();
        let today_epoch = current_local_stamp().epoch_days;
        let today_iso = epoch_days_to_iso(today_epoch);
        let yesterday_iso = epoch_days_to_iso(today_epoch - 1);
        let _bin = compile_mock_tokscale_history(tmp.path());
        let cache_path = tmp.path().join("monitor_cache.json");

        let mut full_contribs = Vec::new();
        let mut recent_contribs = Vec::new();
        for offset in (0..90i64).rev() {
            let day_iso = epoch_days_to_iso(today_epoch - offset);
            let idx = (89 - offset) as u64;
            let input = 1_000 + idx * 100;
            let output = 500 + idx * 50;
            let cost = 0.10 + (idx as f64) * 0.01;
            let item = serde_json::json!({
                "date": day_iso,
                "clients": [{
                    "client": "claude",
                    "modelId": "claude-sonnet-4-5",
                    "tokens": {
                        "input": input,
                        "output": output,
                        "cacheRead": 0,
                        "cacheWrite": 0,
                        "reasoning": 0
                    },
                    "cost": cost,
                    "messages": 2
                }]
            });
            full_contribs.push(item.clone());
            if offset <= 29 {
                recent_contribs.push(item);
            }
        }

        fs::write(
            tmp.path().join("mock_full_graph.json"),
            serde_json::to_vec(&serde_json::json!({ "contributions": full_contribs })).unwrap(),
        )
        .unwrap();
        fs::write(
            tmp.path().join("mock_recent_graph.json"),
            serde_json::to_vec(&serde_json::json!({ "contributions": recent_contribs })).unwrap(),
        )
        .unwrap();
        let today_input = 1_000 + 89 * 100;
        let today_output = 500 + 89 * 50;
        let today_cost = 0.10 + 89.0 * 0.01;
        fs::write(
            tmp.path().join("mock_windows.json"),
            serde_json::to_vec(&serde_json::json!({
                "schemaVersion": 1,
                "windows": {
                    "today": { "entries": [{
                        "client": "claude",
                        "workspaceKey": "D:/proj/demo",
                        "workspaceLabel": "demo",
                        "sessionId": "s1",
                        "model": "claude-sonnet-4-5",
                        "provider": "anthropic",
                        "input": today_input,
                        "output": today_output,
                        "cacheRead": 0,
                        "cacheWrite": 0,
                        "reasoning": 0,
                        "messageCount": 2,
                        "cost": today_cost
                    }]},
                    "all": { "entries": [] }
                }
            }))
            .unwrap(),
        )
        .unwrap();
        fs::write(tmp.path().join("mock_mode.txt"), "full").unwrap();

        let mut cfg = AppConfig::default();
        cfg.proxy_mode = crate::config::ProxyMode::Direct;
        cfg.monitor.relay_price_percent = 150;
        let lb_snap = TokenStatsEngine::new_in_memory().snapshot();

        // 1. Cold start 1: full 90-day scan succeeds and persists snapshot + raw records
        let engine1 = MonitorEngine::new(
            Some(tmp.path().to_path_buf()),
            Some(tmp.path().to_path_buf()),
            Some(cache_path.clone()),
            CurrencyCode::USD,
        );
        {
            let mut rs = engine1.rate_state.write().unwrap();
            rs.fetched_at_ms = now_unix_ms();
        }
        let snap1 = engine1.refresh_usage(true, &cfg, &lb_snap).await;
        assert!(snap1.last_error.is_none());
        assert_eq!(snap1.daily_history.len(), 90);
        let first1 = snap1.daily_history.first().unwrap().clone();
        let last1 = snap1.daily_history.last().unwrap().clone();
        let yest1 = snap1
            .daily_history
            .iter()
            .find(|d| d.date == yesterday_iso)
            .unwrap()
            .clone();
        let all1 = snap1.periods.get("all").unwrap().clone();
        let today1 = snap1.periods.get("today").unwrap().clone();
        assert_eq!(last1.date, today_iso);

        // 2. Restart -> full scan times out -> 30-day fallback returns non-empty
        fs::write(tmp.path().join("mock_mode.txt"), "timeout_full_ok_30d").unwrap();
        let engine2 = MonitorEngine::new(
            Some(tmp.path().to_path_buf()),
            Some(tmp.path().to_path_buf()),
            Some(cache_path.clone()),
            CurrencyCode::USD,
        );
        {
            let mut rs = engine2.rate_state.write().unwrap();
            rs.fetched_at_ms = now_unix_ms();
        }
        let snap2 = engine2.refresh_usage(true, &cfg, &lb_snap).await;
        assert!(snap2.last_error.is_none());
        assert!(snap2.fast_scan_active);
        assert!(
            snap2
                .scan_fallback_note
                .as_deref()
                .is_some_and(|n| n.contains("历史数据已保留")),
            "expected preserved-history note, got {:?}",
            snap2.scan_fallback_note
        );
        let assert_bucket_eq = |actual: &DailyUsageBucket, expected: &DailyUsageBucket| {
            assert_eq!(actual.date, expected.date);
            assert_eq!(actual.weekday, expected.weekday);
            assert_eq!(actual.total_tokens, expected.total_tokens);
            assert_eq!(actual.input_tokens, expected.input_tokens);
            assert_eq!(actual.output_tokens, expected.output_tokens);
            assert_eq!(actual.cache_read_tokens, expected.cache_read_tokens);
            assert_eq!(actual.message_count, expected.message_count);
            assert_eq!(actual.by_client, expected.by_client);
            assert!(
                (actual.cost_usd - expected.cost_usd).abs() < 1e-9,
                "cost_usd mismatch for {}: {} vs {}",
                actual.date,
                actual.cost_usd,
                expected.cost_usd
            );
            assert_eq!(actual.by_client_cost.len(), expected.by_client_cost.len());
            for (k, exp_v) in &expected.by_client_cost {
                let act_v = actual
                    .by_client_cost
                    .get(k)
                    .copied()
                    .expect("missing client cost key");
                assert!(
                    (act_v - exp_v).abs() < 1e-9,
                    "by_client_cost[{}] mismatch for {}: {} vs {}",
                    k,
                    actual.date,
                    act_v,
                    exp_v
                );
            }
        };

        assert_eq!(snap2.daily_history.len(), 90);
        assert_bucket_eq(snap2.daily_history.first().unwrap(), &first1);
        assert_bucket_eq(snap2.daily_history.last().unwrap(), &last1);
        assert_bucket_eq(
            snap2.daily_history.iter().find(|d| d.date == yesterday_iso).unwrap(),
            &yest1,
        );
        let all2 = snap2.periods.get("all").unwrap();
        let today2 = snap2.periods.get("today").unwrap();
        assert_eq!(all2.total_tokens, all1.total_tokens);
        assert!((all2.cost_usd - all1.cost_usd).abs() < 1e-6);
        assert_eq!(today2.total_tokens, today1.total_tokens);
        assert!((today2.cost_usd - today1.cost_usd).abs() < 1e-6);

        // 3. Restart again -> cold snapshot and rebuild_from_cached_sources remain 100% consistent
        let engine3 = MonitorEngine::new(
            Some(tmp.path().to_path_buf()),
            Some(tmp.path().to_path_buf()),
            Some(cache_path.clone()),
            CurrencyCode::USD,
        );
        let snap3_disk = engine3.get_snapshot();
        assert_eq!(snap3_disk.daily_history.len(), 90);
        assert_bucket_eq(snap3_disk.daily_history.first().unwrap(), &first1);
        assert_bucket_eq(snap3_disk.daily_history.last().unwrap(), &last1);
        assert_bucket_eq(
            snap3_disk
                .daily_history
                .iter()
                .find(|d| d.date == yesterday_iso)
                .unwrap(),
            &yest1,
        );
        assert_eq!(
            snap3_disk.periods.get("all").unwrap().total_tokens,
            all1.total_tokens
        );
        assert!(
            (snap3_disk.periods.get("all").unwrap().cost_usd - all1.cost_usd).abs() < 1e-6
        );
        assert_eq!(
            snap3_disk.periods.get("today").unwrap().total_tokens,
            today1.total_tokens
        );

        let snap3_rebuilt = engine3.rebuild_from_cached_sources(&cfg, &lb_snap);
        assert_eq!(snap3_rebuilt.daily_history.len(), 90);
        assert_bucket_eq(snap3_rebuilt.daily_history.first().unwrap(), &first1);
        assert_bucket_eq(snap3_rebuilt.daily_history.last().unwrap(), &last1);
        assert_bucket_eq(
            snap3_rebuilt
                .daily_history
                .iter()
                .find(|d| d.date == yesterday_iso)
                .unwrap(),
            &yest1,
        );
        assert_eq!(
            snap3_rebuilt.periods.get("all").unwrap().total_tokens,
            all1.total_tokens
        );
        assert!(
            (snap3_rebuilt.periods.get("all").unwrap().cost_usd - all1.cost_usd).abs() < 1e-6
        );
        assert_eq!(
            snap3_rebuilt.periods.get("today").unwrap().total_tokens,
            today1.total_tokens
        );
    }

    #[test]
    fn merge_recent_records_replaces_only_covered_source_and_dates() {
        let base_rec = DailyClientModelRecord {
            date: "2026-10-01".into(),
            client_id: "claude".into(),
            model: "claude-sonnet-4-5".into(),
            provider: "anthropic".into(),
            input_tokens: 100,
            output_tokens: 50,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            total_tokens: 150,
            cost_usd: 0.01,
            message_count: 1,
            source: "tokscale".into(),
        };
        let other_source_recent = DailyClientModelRecord {
            date: "2026-12-10".into(),
            source: "imported".into(),
            total_tokens: 300,
            ..base_rec.clone()
        };
        let tokscale_recent_old = DailyClientModelRecord {
            date: "2026-12-10".into(),
            total_tokens: 200,
            ..base_rec.clone()
        };
        let tokscale_recent_new = DailyClientModelRecord {
            date: "2026-12-10".into(),
            total_tokens: 500,
            ..base_rec.clone()
        };

        let merged = merge_recent_records_with_history(
            &[base_rec.clone(), other_source_recent, tokscale_recent_old],
            &[tokscale_recent_new],
            "2026-11-15",
        );
        assert_eq!(merged.len(), 3);
        assert!(merged
            .iter()
            .any(|r| r.date == "2026-10-01" && r.source == "tokscale" && r.total_tokens == 150));
        assert!(merged
            .iter()
            .any(|r| r.date == "2026-12-10" && r.source == "imported" && r.total_tokens == 300));
        assert!(merged
            .iter()
            .any(|r| r.date == "2026-12-10" && r.source == "tokscale" && r.total_tokens == 500));
    }
}

pub(crate) fn build_tokscale_graph_args(offline: bool, since: Option<&str>) -> Vec<String> {
    let mut args = vec!["graph".to_string()];
    if let Some(s) = since.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--since".to_string());
        args.push(s.to_string());
    }
    if offline {
        args.push("--offline".to_string());
    }
    args.push("--no-spinner".to_string());
    args
}

pub(crate) fn build_tokscale_window_args(
    offline: bool,
    today_epoch: i64,
    recent_only: bool,
) -> Vec<String> {
    let mut args = vec!["--json".to_string()];
    let recent_floor = today_epoch - 29;
    // Note: tokscale CLI strictly rejects combining --since with --window.
    // Recent-only scans bound every --window range directly to recent_floor below.
    if offline {
        args.push("--offline".to_string());
    }
    for pkey in UsagePeriodKey::ALL_KEYS {
        let start_opt = period_start_epoch_day(pkey, today_epoch);
        let effective_start = if recent_only {
            Some(start_opt.map(|d| d.max(recent_floor)).unwrap_or(recent_floor))
        } else {
            start_opt
        };
        let spec = match effective_start {
            Some(start) => format!("{}:{}:", pkey.as_str(), epoch_days_to_iso(start)),
            None => format!("{}::", pkey.as_str()),
        };
        args.push("--window".to_string());
        args.push(spec);
    }
    for tail in [
        "--group-by",
        "client,workspace,session,model",
        "--merge-worktrees",
        "--no-spinner",
    ] {
        args.push(tail.to_string());
    }
    args
}

fn synthesize_legacy_history_records_before(
    daily_history: &[DailyUsageBucket],
    cutoff_iso: &str,
    relay_price_percent: u32,
) -> Vec<DailyClientModelRecord> {
    let mult = (relay_price_percent.clamp(5, 500) as f64) / 100.0;
    let mut out = Vec::new();
    for bucket in daily_history {
        if bucket.date.as_str() >= cutoff_iso || bucket.total_tokens == 0 {
            continue;
        }
        if bucket.by_client.is_empty() {
            out.push(DailyClientModelRecord {
                date: bucket.date.clone(),
                client_id: "unknown".to_string(),
                model: "cached-history".to_string(),
                provider: "other".to_string(),
                input_tokens: bucket.input_tokens,
                output_tokens: bucket.output_tokens,
                cache_read_tokens: bucket.cache_read_tokens,
                cache_write_tokens: 0,
                reasoning_tokens: 0,
                total_tokens: bucket.total_tokens,
                cost_usd: if mult > 0.0 {
                    bucket.cost_usd / mult
                } else {
                    bucket.cost_usd
                },
                message_count: bucket.message_count,
                source: "tokscale".to_string(),
            });
            continue;
        }
        let non_internal_sum: u64 = bucket
            .by_client
            .iter()
            .filter(|(cid, _)| cid.as_str() != "axon" && cid.as_str() != "lingoball" && cid.as_str() != "webquota")
            .map(|(_, v)| *v)
            .sum();
        for (cid, &tokens) in &bucket.by_client {
            if cid == "axon" || cid == "lingoball" || cid == "webquota" || tokens == 0 {
                continue;
            }
            let share = if non_internal_sum > 0 {
                tokens as f64 / non_internal_sum as f64
            } else {
                0.0
            };
            let adjusted_cost = bucket.by_client_cost.get(cid).copied().unwrap_or(0.0);
            let unadjusted_cost = if is_free_local_engine(cid, "") {
                0.0
            } else if mult > 0.0 {
                adjusted_cost / mult
            } else {
                adjusted_cost
            };
            out.push(DailyClientModelRecord {
                date: bucket.date.clone(),
                client_id: cid.clone(),
                model: "cached-history".to_string(),
                provider: tokscale::infer_provider_from_model("cached-history", cid),
                input_tokens: ((bucket.input_tokens as f64) * share).round() as u64,
                output_tokens: ((bucket.output_tokens as f64) * share).round() as u64,
                cache_read_tokens: ((bucket.cache_read_tokens as f64) * share).round() as u64,
                cache_write_tokens: 0,
                reasoning_tokens: 0,
                total_tokens: tokens,
                cost_usd: unadjusted_cost,
                message_count: ((bucket.message_count as f64) * share).round() as u64,
                source: "tokscale".to_string(),
            });
        }
    }
    out
}

pub(crate) fn merge_recent_records_with_history(
    prev_history: &[DailyClientModelRecord],
    recent_records: &[DailyClientModelRecord],
    recent_since_iso: &str,
) -> Vec<DailyClientModelRecord> {
    if recent_records.is_empty() {
        return prev_history.to_vec();
    }
    let covered_sources: HashSet<&str> = recent_records
        .iter()
        .map(|r| r.source.as_str())
        .collect();
    let covered_source_dates: HashSet<(&str, &str)> = recent_records
        .iter()
        .map(|r| (r.source.as_str(), r.date.as_str()))
        .collect();

    let mut merged: Vec<DailyClientModelRecord> = prev_history
        .iter()
        .filter(|r| {
            if !covered_sources.contains(r.source.as_str()) {
                return true;
            }
            r.date.as_str() < recent_since_iso
                && !covered_source_dates.contains(&(r.source.as_str(), r.date.as_str()))
        })
        .cloned()
        .collect();
    merged.extend(recent_records.iter().cloned());
    merged
}

pub(crate) fn should_try_tokscale_online(
    has_local_sources: bool,
    prior_online_failed: bool,
) -> bool {
    has_local_sources && !prior_online_failed
}

pub(crate) fn should_preserve_cached_snapshot(
    existing: &MonitorSnapshot,
    effective_live_empty: bool,
    has_scan_error: bool,
) -> bool {
    if !effective_live_empty || !has_scan_error {
        return false;
    }
    let has_daily = existing.daily_history.iter().any(|d| d.total_tokens > 0);
    let has_external_models = existing
        .periods
        .get("all")
        .map(|p| {
            p.models
                .iter()
                .any(|m| m.client_id != "axon" && m.client_id != "lingoball" && m.total_tokens > 0)
        })
        .unwrap_or(false);
    has_daily || has_external_models
}

#[cfg(test)]
mod pushed_plan_tests {
    use super::*;

    fn sample_pushed(id: &str, label: &str, bal: f64) -> LimitProviderStatus {
        LimitProviderStatus {
            id: id.into(),
            label: label.into(),
            status: "ok".into(),
            plan_label: Some("Plus".into()),
            windows: vec![LimitWindowItem {
                label: "7天窗口".into(),
                used_percent: 40.0,
                remaining_percent: 60.0,
                reset_at_unix: None,
                reset_text: String::new(),
                balance_text: Some(format!("${:.2}", bal)),
                burn_rate_per_hour: None,
            }],
            error_message: None,
            updated_at_ms: 1_700_000_000_000,
            has_credential: true,
            credential_source: "browser_push".into(),
            unavailable_reason: None,
            billing_mode: "subscription".into(),
            native_balance: Some(bal),
            native_currency: Some("USD".into()),
            console_url: Some("https://open-design.ai/cloud/dashboard".into()),
            cred_fingerprint: None,
        }
    }

    #[test]
    fn sanitize_console_url_enforces_scheme_host_query_and_length() {
        let cases: &[(&str, Option<&str>)] = &[
            ("", None),
            ("   ", None),
            ("javascript:alert(1)", None),
            ("JAVASCRIPT:alert(1)", None),
            ("data:text/html,<script>alert(1)</script>", None),
            ("file:///C:/Windows/System32/cmd.exe", None),
            ("ftp://example.com/dashboard", None),
            ("http://example.com/dashboard", None),
            ("http://192.168.1.1/admin", None),
            ("https://user:pass@example.com/dashboard", None),
            ("https://user@example.com/dashboard", None),
            ("https://example.com/path with space", None),
            ("https://example.com/path\r\nInject: 1", None),
            (
                "https://open-design.ai/cloud/dashboard?workspaceId=abc&token=secret",
                Some("https://open-design.ai/cloud/dashboard?workspaceId=abc"),
            ),
            (
                "https://open-design.ai/cloud/dashboard?access_token=a&api_key=b&key=c&secret=d&code=e&auth=f&password=g&session=h&tab=billing&workspaceId=ws1",
                Some("https://open-design.ai/cloud/dashboard?tab=billing&workspaceId=ws1"),
            ),
            (
                "https://relay.example.com/panel?API-KEY=bad&auth_token=bad2",
                Some("https://relay.example.com/panel"),
            ),
            (
                "https://relay.example.com/#/billing",
                Some("https://relay.example.com/#/billing"),
            ),
            (
                "https://relay.example.com/callback#access_token=leak123&token_type=bearer",
                Some("https://relay.example.com/callback"),
            ),
            (
                "http://127.0.0.1:3000/panel?session_id=abc&view=quota",
                Some("http://127.0.0.1:3000/panel?view=quota"),
            ),
            (
                "http://localhost:8080/dashboard",
                Some("http://localhost:8080/dashboard"),
            ),
            (
                "  https://platform.deepseek.com/usage  ",
                Some("https://platform.deepseek.com/usage"),
            ),
        ];

        for (input, expected) in cases {
            assert_eq!(
                sanitize_console_url(input).as_deref(),
                *expected,
                "unexpected sanitize_console_url result for {:?}",
                input
            );
        }

        // Exact length boundary (<= 512 accepted, > 512 rejected)
        let prefix = "https://example.com/";
        let ok_512 = format!("{}{}", prefix, "a".repeat(512 - prefix.len()));
        assert_eq!(ok_512.len(), 512);
        assert_eq!(sanitize_console_url(&ok_512).as_deref(), Some(ok_512.as_str()));

        let too_long_513 = format!("{}{}", prefix, "a".repeat(513 - prefix.len()));
        assert_eq!(too_long_513.len(), 513);
        assert_eq!(sanitize_console_url(&too_long_513), None);
    }

    #[test]
    fn pushed_plans_atomic_persist_reload_and_remove_roundtrip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let data_dir = dir.path().to_path_buf();
        let persisted_path = data_dir.join(PUSHED_PLANS_FILE);

        // 1. In-memory engine never writes pushed_plans.json
        let mem = MonitorEngine::new_in_memory(CurrencyCode::CNY);
        assert!(mem.pushed_plans_path.is_none());
        let mut dirty = sample_pushed("webplan-mem", "Mem Site", 3.0);
        dirty.console_url = Some("javascript:alert(1)".into());
        let mem_snap = mem.upsert_pushed_plan_limit(dirty).expect("mem upsert");
        let mem_item = mem_snap
            .limits
            .iter()
            .find(|l| l.id == "webplan-mem")
            .expect("mem item");
        assert_eq!(mem_item.console_url, None);
        assert!(!persisted_path.exists());

        // 2. Disk-backed engine atomically writes sanitized pushed_plans.json
        {
            let engine1 = MonitorEngine::new(None, Some(data_dir.clone()), None, CurrencyCode::CNY);
            let mut od = sample_pushed("webplan-od", "OpenDesign", 12.5);
            od.console_url = Some(
                "https://open-design.ai/cloud/dashboard?workspaceId=ws99&token=TOP_SECRET_TOK"
                    .into(),
            );
            od.cred_fingerprint = Some("should-never-persist".into());
            let snap = engine1.upsert_pushed_plan_limit(od).expect("upsert od");
            let item = snap
                .limits
                .iter()
                .find(|l| l.id == "webplan-od")
                .expect("od in snap");
            assert_eq!(
                item.console_url.as_deref(),
                Some("https://open-design.ai/cloud/dashboard?workspaceId=ws99")
            );
            assert!(item.cred_fingerprint.is_none());

            let mut bad_url_plan = sample_pushed("plan-relay", "Relay", 5.0);
            bad_url_plan.console_url = Some("javascript:alert(1)".into());
            engine1
                .upsert_pushed_plan_limit(bad_url_plan)
                .expect("upsert relay");
        }

        assert!(persisted_path.is_file(), "pushed_plans.json must be created");
        let raw_disk = fs::read_to_string(&persisted_path).expect("read pushed_plans.json");
        assert!(!raw_disk.contains("TOP_SECRET_TOK"));
        assert!(!raw_disk.contains("should-never-persist"));
        assert!(!raw_disk.contains("javascript:"));
        assert!(raw_disk.contains("workspaceId=ws99"));

        // 3. Restarting MonitorEngine::new restores persisted plans into initial snapshot & map
        {
            let engine2 = MonitorEngine::new(None, Some(data_dir.clone()), None, CurrencyCode::CNY);
            let list = engine2.list_pushed_plan_limits();
            assert_eq!(list.len(), 2);
            let snap2 = engine2.get_snapshot();
            let od = snap2
                .limits
                .iter()
                .find(|l| l.id == "webplan-od")
                .expect("od restored into initial limits");
            assert_eq!(od.native_balance, Some(12.5));
            assert_eq!(
                od.console_url.as_deref(),
                Some("https://open-design.ai/cloud/dashboard?workspaceId=ws99")
            );
            let relay = snap2
                .limits
                .iter()
                .find(|l| l.id == "plan-relay")
                .expect("relay restored");
            assert_eq!(relay.console_url, None);

            // 4. Removing webplan-od updates disk immediately
            let removed = engine2
                .remove_pushed_plan_limit("webplan-od")
                .expect("remove ok");
            assert!(removed.is_some());
            assert!(engine2
                .get_snapshot()
                .limits
                .iter()
                .all(|l| l.id != "webplan-od"));
        }

        // 5. Restarting again confirms removed plan stays gone (never resurrected)
        let engine3 = MonitorEngine::new(None, Some(data_dir.clone()), None, CurrencyCode::CNY);
        let list3 = engine3.list_pushed_plan_limits();
        assert_eq!(list3.len(), 1);
        assert_eq!(list3[0].id, "plan-relay");
        assert!(engine3
            .get_snapshot()
            .limits
            .iter()
            .all(|l| l.id != "webplan-od"));
    }

    #[test]
    fn pushed_plan_limits_enforces_prefix_and_survives_update_limits() {
        let engine = MonitorEngine::new_in_memory(CurrencyCode::CNY);

        // Reject built-in or malformed IDs
        assert!(engine
            .upsert_pushed_plan_limit(sample_pushed("claude", "Bad", 1.0))
            .is_err());
        assert!(engine
            .upsert_pushed_plan_limit(sample_pushed("dsh-prov-1", "Bad", 1.0))
            .is_err());
        assert!(engine
            .upsert_pushed_plan_limit(sample_pushed("plan-", "Empty", 1.0))
            .is_err());
        assert!(engine
            .upsert_pushed_plan_limit(sample_pushed("webplan-bad/id", "Slash", 1.0))
            .is_err());
        assert!(engine.remove_pushed_plan_limit("claude").is_err());

        // Accept webplan- and plan-
        let snap1 = engine
            .upsert_pushed_plan_limit(sample_pushed("webplan-opendesign", "OpenDesign", 6.75))
            .expect("upsert webplan");
        assert!(snap1.limits.iter().any(|l| l.id == "webplan-opendesign"));

        let snap2 = engine
            .upsert_pushed_plan_limit(sample_pushed("plan-ark", "Ark", 20.0))
            .expect("upsert plan");
        assert_eq!(engine.list_pushed_plan_limits().len(), 2);
        assert!(snap2.limits.iter().any(|l| l.id == "plan-ark"));

        // update_limits preserves pushed plans even when caller doesn't include them
        let after_update = engine.update_limits(default_unconfigured_limits());
        assert!(after_update.limits.iter().any(|l| l.id == "webplan-opendesign"));
        assert!(after_update.limits.iter().any(|l| l.id == "plan-ark"));

        // Remove cleans both store and snapshot
        let removed = engine
            .remove_pushed_plan_limit("webplan-opendesign")
            .expect("remove ok");
        assert!(removed.is_some());
        assert_eq!(engine.list_pushed_plan_limits().len(), 1);
        assert!(engine
            .get_snapshot()
            .limits
            .iter()
            .all(|l| l.id != "webplan-opendesign"));

        // Pushed plan must NOT overwrite an active non-browser_push custom_plan probe in update_limits
        let mut custom_probe = sample_pushed("plan-ark", "Ark API Probe", 88.0);
        custom_probe.credential_source = "custom_plan".into();
        custom_probe.updated_at_ms = 1_600_000_000_000; // older than pushed
        let after_probe = engine.update_limits(vec![custom_probe]);
        let ark = after_probe
            .limits
            .iter()
            .find(|l| l.id == "plan-ark")
            .expect("ark present");
        assert_eq!(ark.credential_source, "custom_plan");
        assert_eq!(ark.native_balance, Some(88.0));

        // Evicting oldest pushed plan at 32-item cap also removes it from snapshot.limits (no ghost card)
        let evict_engine = MonitorEngine::new_in_memory(CurrencyCode::CNY);
        for i in 0..33u64 {
            let mut p = sample_pushed(&format!("webplan-site-{}", i), &format!("Site {}", i), 10.0);
            p.updated_at_ms = 1_700_000_000_000 + i;
            evict_engine.upsert_pushed_plan_limit(p).expect("upsert");
        }
        assert_eq!(evict_engine.list_pushed_plan_limits().len(), 32);
        assert!(evict_engine
            .get_snapshot()
            .limits
            .iter()
            .all(|l| l.id != "webplan-site-0"));
        assert!(evict_engine
            .get_snapshot()
            .limits
            .iter()
            .any(|l| l.id == "webplan-site-32"));
    }

    #[test]
    fn r1_refresh_commit_barrier_rejects_late_stale_probes_deleted_cards_and_isolates_rebind_spend() {
        use std::sync::Barrier;

        let dir = tempfile::tempdir().expect("tempdir");
        let data_dir = dir.path().to_path_buf();
        let cache_path = data_dir.join("monitor_cache.json");
        let engine = Arc::new(MonitorEngine::new(
            None,
            Some(data_dir.clone()),
            Some(cache_path.clone()),
            CurrencyCode::CNY,
        ));

        // Initial configured plans: 1 direct custom plan + 1 waiting browser_push placeholder
        let mut active_plans = vec![
            CustomApiPlanConfig {
                id: "plan-direct-a".into(),
                label: "Direct A".into(),
                mode: "auto".into(),
                endpoint_url: "https://api.example.com/v1/quota".into(),
                enabled: true,
                ..Default::default()
            },
            CustomApiPlanConfig {
                id: "webplan-wait".into(),
                label: "Waiting Web".into(),
                mode: "browser_push".into(),
                endpoint_url: "https://wait.example.com/console".into(),
                enabled: true,
                ..Default::default()
            },
        ];
        engine.sync_configured_custom_plans(&active_plans);

        // Bind webplan-live explicitly (b1, payg balance $100 -> spend $0)
        let mut p_b1 = sample_pushed("webplan-live", "Live Web", 100.0);
        p_b1.billing_mode = "payg".into();
        let (b1_out, _) = engine
            .push_plan_quota_with_meta(PlanPushRequest {
                status: p_b1.clone(),
                binding_id: None,
                seq: Some(1),
                explicit_bind: true,
                origin: Some("https://live.example.com".into()),
                source_host: Some("live.example.com".into()),
            })
            .expect("bind b1");

        // 1. Refresh A starts first (ticket_a), Refresh B starts second (ticket_b)
        let ticket_a = engine.begin_limits_refresh(None);
        let ticket_b = engine.begin_limits_refresh(None);

        // Refresh B finishes first with newer deepseek=$40 & plan-direct-a=$70
        let mut ds_new = sample_pushed("deepseek", "DeepSeek", 40.0);
        ds_new.credential_source = "manual".into();
        ds_new.billing_mode = "payg".into();
        let mut dir_new = sample_pushed("plan-direct-a", "Direct A", 70.0);
        dir_new.credential_source = "custom_plan".into();
        dir_new.billing_mode = "payg".into();

        let snap_b = engine.commit_limits_refresh(
            &ticket_b,
            vec![ds_new, dir_new],
            &active_plans,
        );
        assert!(snap_b.limits.iter().any(|l| l.id == "webplan-wait" && l.status == "unavailable"));
        assert!(snap_b.limits.iter().any(|l| l.id == "webplan-live" && l.native_balance == Some(100.0)));

        // Meanwhile, before Refresh A arrives:
        // - User deletes `webplan-live` AND rebinds `webplan-live` to a different account `b2` ($30)
        // - User deletes `plan-direct-a` and `webplan-wait` from config!
        engine
            .revoke_pushed_plan_binding("webplan-live", Some(&b1_out.binding_id), None)
            .expect("revoke b1");
        let mut p_b2 = sample_pushed("webplan-live", "Live Web Account 2", 30.0);
        p_b2.billing_mode = "payg".into();
        let (b2_out, snap_rebound) = engine
            .push_plan_quota_with_meta(PlanPushRequest {
                status: p_b2,
                binding_id: None,
                seq: Some(1),
                explicit_bind: true,
                origin: Some("https://live.example.com".into()),
                source_host: Some("live.example.com".into()),
            })
            .expect("rebind b2");
        assert_ne!(b1_out.binding_id, b2_out.binding_id);
        // Switching binding_id resets DailySpend baseline instead of counting $100 -> $30 ($70) as spend!
        assert_eq!(snap_rebound.daily_spend.actual_usd, 0.0);

        engine.invalidate_provider_generation("plan-direct-a");
        active_plans.clear();

        // Now Refresh A finishes LATE carrying stale deepseek=$999, deleted plan-direct-a=$999,
        // deleted webplan-wait placeholder, and stale b1 webplan-live=$100!
        let mut ds_stale = sample_pushed("deepseek", "DeepSeek", 999.0);
        ds_stale.credential_source = "manual".into();
        ds_stale.billing_mode = "payg".into();
        let mut dir_stale = sample_pushed("plan-direct-a", "Direct A", 999.0);
        dir_stale.credential_source = "custom_plan".into();
        let mut wait_stale = sample_pushed("webplan-wait", "Waiting Web", 0.0);
        wait_stale.status = "unavailable".into();

        let snap_after_late_a = engine.commit_limits_refresh(
            &ticket_a,
            vec![ds_stale, dir_stale, wait_stale, p_b1],
            &active_plans,
        );

        // B's newer deepseek ($40) stands; deleted plan-direct-a & webplan-wait are GONE; rebound b2 ($30) stands!
        let ds_final = snap_after_late_a
            .limits
            .iter()
            .find(|l| l.id == "deepseek")
            .expect("deepseek present");
        assert_eq!(ds_final.native_balance, Some(40.0));
        assert!(snap_after_late_a.limits.iter().all(|l| l.id != "plan-direct-a"));
        assert!(snap_after_late_a.limits.iter().all(|l| l.id != "webplan-wait"));
        let live_final = snap_after_late_a
            .limits
            .iter()
            .find(|l| l.id == "webplan-live")
            .expect("rebound webplan-live present");
        assert_eq!(live_final.native_balance, Some(30.0));
        assert_eq!(snap_after_late_a.daily_spend.actual_usd, 0.0);

        // Delete webplan-live completely, then run parallel barrier threads racing late refreshes against revocations
        let ticket_race = engine.begin_limits_refresh(None);
        let barrier = Arc::new(Barrier::new(2));
        let eng_del = Arc::clone(&engine);
        let bar_del = Arc::clone(&barrier);
        let t_del = std::thread::spawn(move || {
            bar_del.wait();
            eng_del
                .revoke_pushed_plan_binding("webplan-live", None, None)
                .expect("concurrent revoke");
        });
        let eng_ref = Arc::clone(&engine);
        let bar_ref = Arc::clone(&barrier);
        let ticket_race_bg = ticket_race.clone();
        let t_ref = std::thread::spawn(move || {
            bar_ref.wait();
            let stale_web = sample_pushed("webplan-live", "Ghost", 88.0);
            eng_ref.commit_limits_refresh(&ticket_race_bg, vec![stale_web], &[]);
        });
        t_del.join().unwrap();
        t_ref.join().unwrap();
        // Run one post-barrier commit to ensure even after revoke completes, late stale refresh never revives it
        let final_snap = engine.commit_limits_refresh(
            &ticket_race,
            vec![sample_pushed("webplan-live", "Ghost", 88.0)],
            &[],
        );
        assert!(final_snap.limits.iter().all(|l| l.id != "webplan-live"));

        // Cached snapshot on disk and fresh engine reload must also have zero ghost webplan-live!
        let reloaded = MonitorEngine::new(
            None,
            Some(data_dir),
            Some(cache_path),
            CurrencyCode::CNY,
        );
        assert!(reloaded
            .get_snapshot()
            .limits
            .iter()
            .all(|l| l.id != "webplan-live"));
    }

    #[test]
    fn r2_startup_never_resurrects_browser_push_from_cache_and_write_failure_keeps_snapshot_atomic() {
        use std::sync::atomic::Ordering;

        let dir = tempfile::tempdir().expect("tempdir");
        let cache_path = dir.path().join("monitor_cache.json");

        // Prepare a monitor_cache.json containing a stale browser_push card
        let mut cached_snap = MonitorSnapshot::empty(CurrencyCode::CNY);
        cached_snap
            .limits
            .push(sample_pushed("webplan-cached-ghost", "Cached Ghost", 42.0));
        fs::write(&cache_path, serde_json::to_vec(&cached_snap).unwrap()).unwrap();

        // Across NotCreated, ValidEmpty, Corrupted, and UnknownFutureVersion:
        // MonitorEngine::new must NEVER resurrect `webplan-cached-ghost` from monitor_cache.json!
        for (idx, pushed_bytes_opt) in [
            None,
            Some(&br#"{"version":2,"items":[],"revocations":[]}"#[..]),
            Some(&b"{corrupted_json"[..]),
            Some(&br#"{"version":7,"items":[]}"#[..]),
        ]
        .into_iter()
        .enumerate()
        {
            let sub_dir = dir.path().join(format!("case_{}", idx));
            fs::create_dir_all(&sub_dir).unwrap();
            let pushed_file = sub_dir.join(PUSHED_PLANS_FILE);
            if let Some(raw) = pushed_bytes_opt {
                fs::write(&pushed_file, raw).unwrap();
            }
            let eng = MonitorEngine::new(
                None,
                Some(sub_dir),
                Some(cache_path.clone()),
                CurrencyCode::CNY,
            );
            assert!(
                eng.get_snapshot()
                    .limits
                    .iter()
                    .all(|l| l.id != "webplan-cached-ghost"),
                "case {} resurrected browser_push card from monitor_cache.json!",
                idx
            );
            assert!(eng.list_pushed_plan_limits().is_empty());
            if idx >= 2 {
                assert!(
                    eng.get_snapshot().last_error.is_some(),
                    "case {} expected corruption/future-version warning in snapshot.last_error",
                    idx
                );
                assert_eq!(
                    fs::read(&pushed_file).unwrap(),
                    pushed_bytes_opt.unwrap(),
                    "case {} must preserve original pushed_plans.json untouched",
                    idx
                );
            }
        }

        // Write failure injection on MonitorEngine: failing disk write leaves commit_version & snapshot untouched
        let fail_flag = Arc::new(AtomicBool::new(false));
        let mem_disk: Arc<Mutex<Option<Vec<u8>>>> = Arc::new(Mutex::new(None));
        let r_disk = Arc::clone(&mem_disk);
        let w_disk = Arc::clone(&mem_disk);
        let w_fail = Arc::clone(&fail_flag);

        let eng_io = MonitorEngine::new_with_pushed_store_io(
            None,
            None,
            None,
            CurrencyCode::CNY,
            Arc::new(FnPushedStoreIo::new(
                move || match r_disk.lock().unwrap().clone() {
                    Some(b) => Ok(RawStoreRead::Bytes(b)),
                    None => Ok(RawStoreRead::NotFound),
                },
                move |b| {
                    if w_fail.load(Ordering::SeqCst) {
                        return Err(crate::AppError::Io("simulated disk write failure".into()));
                    }
                    *w_disk.lock().unwrap() = Some(b.to_vec());
                    Ok(())
                },
            )),
        );

        eng_io
            .push_plan_quota_with_meta(PlanPushRequest {
                status: sample_pushed("webplan-keep", "Keep", 25.0),
                binding_id: None,
                seq: Some(1),
                explicit_bind: true,
                origin: Some("https://keep.example.com".into()),
                source_host: Some("keep.example.com".into()),
            })
            .expect("initial push ok");
        assert_eq!(eng_io.pushed_store().commit_version(), 1);

        fail_flag.store(true, Ordering::SeqCst);
        assert!(eng_io
            .push_plan_quota_with_meta(PlanPushRequest {
                status: sample_pushed("webplan-fail", "Fail", 99.0),
                binding_id: None,
                seq: Some(1),
                explicit_bind: true,
                origin: Some("https://fail.example.com".into()),
                source_host: Some("fail.example.com".into()),
            })
            .is_err());
        assert_eq!(eng_io.pushed_store().commit_version(), 1);
        assert!(eng_io
            .get_snapshot()
            .limits
            .iter()
            .all(|l| l.id != "webplan-fail"));

        assert!(eng_io
            .revoke_pushed_plan_binding("webplan-keep", None, None)
            .is_err());
        assert_eq!(eng_io.pushed_store().commit_version(), 1);
        assert!(eng_io
            .get_snapshot()
            .limits
            .iter()
            .any(|l| l.id == "webplan-keep"));
    }

    #[test]
    fn r4_evicting_33rd_pushed_card_preserves_same_id_direct_probe_and_revocation_tombstones() {
        let engine = MonitorEngine::new_in_memory(CurrencyCode::CNY);
        engine.sync_configured_custom_plans(&[CustomApiPlanConfig {
            id: "plan-dual-0".into(),
            label: "Direct Probe Dual 0".into(),
            mode: "auto".into(),
            endpoint_url: "https://api.example.com/v1/quota".into(),
            enabled: true,
            ..Default::default()
        }]);

        // Seed a tombstone so we verify 32+1 eviction never drops tombstones
        engine
            .push_plan_quota_with_meta(PlanPushRequest {
                status: sample_pushed("webplan-revoked-keep", "Revoked", 5.0),
                binding_id: None,
                seq: Some(1),
                explicit_bind: true,
                origin: Some("https://revoked.example.com".into()),
                source_host: Some("revoked.example.com".into()),
            })
            .unwrap();
        engine
            .revoke_pushed_plan_binding("webplan-revoked-keep", None, None)
            .unwrap();

        // Seed oldest pushed card with same ID `plan-dual-0` as the direct custom probe
        let mut oldest_web = sample_pushed("plan-dual-0", "Web Dual 0", 1.0);
        oldest_web.updated_at_ms = 1_700_000_000_000;
        engine
            .push_plan_quota_with_meta(PlanPushRequest {
                status: oldest_web,
                binding_id: None,
                seq: Some(1),
                explicit_bind: true,
                origin: Some("https://dual0.example.com".into()),
                source_host: Some("dual0.example.com".into()),
            })
            .unwrap();

        // Commit direct probe result for `plan-dual-0` ($88.0, credential_source = "custom_plan")
        let mut direct_card = sample_pushed("plan-dual-0", "Direct Probe Dual 0", 88.0);
        direct_card.credential_source = "custom_plan".into();
        engine.update_limits(vec![direct_card]);

        // Push 32 newer web cards to evict `plan-dual-0` from pushed_store
        for i in 1..=32u64 {
            let mut p = sample_pushed(
                &format!("webplan-evict-{}", i),
                &format!("Evict {}", i),
                10.0,
            );
            p.updated_at_ms = 1_700_000_000_000 + i;
            engine
                .push_plan_quota_with_meta(PlanPushRequest {
                    status: p,
                    binding_id: None,
                    seq: Some(1),
                    explicit_bind: true,
                    origin: Some(format!("https://evict-{}.example.com", i)),
                    source_host: Some(format!("evict-{}.example.com", i)),
                })
                .unwrap();
        }

        // `plan-dual-0` was evicted from pushed_store, BUT the direct `custom_plan` card ($88) MUST still be in snapshot.limits!
        assert!(!engine.pushed_store().has_active_provider("plan-dual-0"));
        let snap = engine.get_snapshot();
        let kept_direct = snap
            .limits
            .iter()
            .find(|l| l.id == "plan-dual-0")
            .expect("direct custom_plan card must survive web eviction");
        assert_eq!(kept_direct.credential_source, "custom_plan");
        assert_eq!(kept_direct.native_balance, Some(88.0));
        assert_eq!(engine.list_pending_plan_revocations().len(), 1);
    }
}
