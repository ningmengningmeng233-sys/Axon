//! 监控引擎初始化、缓存恢复与版本化原子落盘及权威网页卡片投影。

use super::aggregate::effective_today_estimated_usd;
use super::state::{
    sanitize_console_url, LimitProviderStatus, MonitorEngine, MonitorSnapshot,
    PeriodMonitorStats, PersistedMonitorRecords, RateState, DEFAULT_USD_TO_CNY,
    PUSHED_PLANS_FILE,
};
use crate::config::{CurrencyCode, CustomApiPlanConfig, UsagePeriodKey};
use crate::monitor::daily_spend::DailySpendTracker;
use crate::monitor::limits::{default_unconfigured_limits, now_unix_ms, sort_limits_soonest_first};
use crate::monitor::pushed_store::{
    DiskPushedStoreIo, InMemoryPushedStoreIo, PushedPlanStore, PushedStoreIo,
};
use crate::monitor::tokscale::DailyClientModelRecord;
use crate::token_stats::current_local_stamp;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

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
pub(super) fn project_authoritative_pushed_cards(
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

    pub fn new_in_memory(currency: CurrencyCode) -> Self {
        Self::new(None, None, None, currency)
    }

    pub(super) fn persist_cache(&self, snap: &MonitorSnapshot) {
        let ver = self.cache_version_seq.fetch_add(1, Ordering::AcqRel) + 1;
        self.persist_cache_versioned(ver, snap);
    }

    pub(super) fn persist_cache_versioned(&self, version: u64, snap: &MonitorSnapshot) {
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
