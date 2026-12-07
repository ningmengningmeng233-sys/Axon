pub mod daily_spend;
pub mod export;
pub mod limits;
pub mod task_watchdog;
pub mod tokscale;
pub mod zcode_discovery;

use crate::config::{AppConfig, CurrencyCode, UsagePeriodKey};
pub use crate::monitor::daily_spend::{
    DailySpendChannelRecord, DailySpendDisk, DailySpendSnapshot, DailySpendTracker,
};
use crate::monitor::limits::{default_unconfigured_limits, now_unix_ms, sort_limits_soonest_first};
use crate::monitor::tokscale::{
    client_display_label, ensure_tokscale_binary, normalize_project_identity,
    parse_tokscale_graph_json, parse_tokscale_windowed_models_json, query_tokscale_version,
    run_hidden_command_stdout_with_proxy, run_pre_scan_self_syncs, DailyClientModelRecord,
    ModelThroughputSample, WindowedModelEntry,
};
use crate::token_stats::{civil_from_days, current_local_stamp, days_from_civil, TokenStatsSnapshot};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::{Duration, UNIX_EPOCH};

const SELF_SYNC_THROTTLE_MS: u64 = 600_000;
const FULL_GRAPH_INTERVAL_MS: u64 = 900_000;

const DEFAULT_USD_TO_CNY: f64 = 7.20;
const RATE_CACHE_TTL_MS: u64 = 24 * 60 * 60 * 1000;
const MAX_DAILY_HISTORY_DAYS: usize = 370;

const EXCHANGE_RATE_SOURCES: &[&str] = &[
    "https://cdn.jsdelivr.net/npm/@fawazahmed0/currency-api@latest/v1/currencies/usd.json",
    "https://latest.currency-api.pages.dev/v1/currencies/usd.json",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelUsageItem {
    pub model: String,
    pub provider: String,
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
    pub lingoball_saved_tokens: u64,
    pub lingoball_calls: u64,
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
        }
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
    last_today_samples: RwLock<Vec<ModelThroughputSample>>,
    last_window_entries: RwLock<HashMap<String, Vec<WindowedModelEntry>>>,
    exe_dir: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    cache_path: Option<PathBuf>,
    refresh_lock: tokio::sync::Mutex<()>,
    last_self_sync_ms: AtomicU64,
    last_sources_fp: AtomicU64,
    last_full_graph_ms: AtomicU64,
    last_graph_day: AtomicI64,
    cached_tokscale_version: RwLock<Option<String>>,
    rate_state: RwLock<RateState>,
    daily_spend: Mutex<DailySpendTracker>,
    last_lingoball_today_tokens: AtomicU64,
}

impl MonitorEngine {
    pub fn new(
        exe_dir: Option<PathBuf>,
        data_dir: Option<PathBuf>,
        cache_path: Option<PathBuf>,
        currency: CurrencyCode,
    ) -> Self {
        let mut initial_snap = cache_path
            .as_ref()
            .filter(|p| p.is_file())
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|raw| serde_json::from_str::<MonitorSnapshot>(&raw).ok())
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
        let today_date = current_local_stamp().date;
        let daily_spend_path = data_dir.as_ref().map(|d| d.join("daily_spend.json"));
        let tracker = DailySpendTracker::load_or_init(daily_spend_path, &today_date);
        let initial_lb_tokens = initial_snap
            .periods
            .get("today")
            .and_then(|p| p.clients.iter().find(|c| c.id == "lingoball"))
            .map(|c| c.total_tokens)
            .unwrap_or(0);
        let today_cost_usd = effective_today_estimated_usd(&initial_snap.periods, initial_lb_tokens);
        initial_snap.daily_spend =
            tracker.snapshot_for_date(&today_date, today_cost_usd, initial_rate.usd_to_cny);

        Self {
            snapshot: RwLock::new(initial_snap),
            last_live_records: RwLock::new(Vec::new()),
            last_today_samples: RwLock::new(Vec::new()),
            last_window_entries: RwLock::new(HashMap::new()),
            exe_dir,
            data_dir,
            cache_path,
            refresh_lock: tokio::sync::Mutex::new(()),
            last_self_sync_ms: AtomicU64::new(0),
            last_sources_fp: AtomicU64::new(0),
            last_full_graph_ms: AtomicU64::new(0),
            last_graph_day: AtomicI64::new(-1),
            cached_tokscale_version: RwLock::new(None),
            rate_state: RwLock::new(initial_rate),
            daily_spend: Mutex::new(tracker),
            last_lingoball_today_tokens: AtomicU64::new(initial_lb_tokens),
        }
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

    pub fn sync_lingoball_today_tokens(&self, today_tokens: u64) {
        self.last_lingoball_today_tokens
            .store(today_tokens, Ordering::Relaxed);
    }

    pub fn update_limits(&self, mut limits: Vec<LimitProviderStatus>) -> MonitorSnapshot {
        let today_date = current_local_stamp().date;
        let now_ms = now_unix_ms();
        let lb_today_tokens = self.last_lingoball_today_tokens.load(Ordering::Relaxed);
        let snap = {
            let mut g = self.snapshot.write().unwrap_or_else(|p| p.into_inner());
            let fx = g.usd_to_cny;
            sort_limits_soonest_first(&mut limits, fx);
            let today_cost_usd = effective_today_estimated_usd(&g.periods, lb_today_tokens);
            let ds = {
                let mut tr = self.daily_spend.lock().unwrap_or_else(|p| p.into_inner());
                tr.ingest_limits_for_date(&limits, &today_date, now_ms);
                tr.snapshot_for_date(&today_date, today_cost_usd, fx)
            };
            g.limits = limits;
            g.daily_spend = ds;
            g.clone()
        };
        let mut disk_snap = snap.clone();
        disk_snap.loading = false;
        self.persist_cache(&disk_snap);
        snap
    }

    pub fn rebuild_from_cached_sources(
        &self,
        cfg: &AppConfig,
        lingoball_stats: &TokenStatsSnapshot,
    ) -> MonitorSnapshot {
        let live = self
            .last_live_records
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let today_samples = self
            .last_today_samples
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let stamp = current_local_stamp();

        let (mut periods, mut daily_history, kpis) = aggregate_monitor_data(
            &live,
            &[],
            &today_samples,
            lingoball_stats,
            &cfg.monitor.enabled_clients,
            stamp.epoch_days,
        );
        apply_cost_adjustments(&mut periods, &mut daily_history, cfg.monitor.relay_price_percent);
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

        let lb_today_tokens = lingoball_stats.today.total_tokens;
        self.sync_lingoball_today_tokens(lb_today_tokens);
        let snap = {
            let mut g = self.snapshot.write().unwrap_or_else(|p| p.into_inner());
            g.currency = cfg.monitor.currency;
            g.periods = periods;
            g.daily_history = daily_history;
            g.kpis = kpis;
            let today_cost_usd = effective_today_estimated_usd(&g.periods, lb_today_tokens);
            let fx = g.usd_to_cny;
            let ds = {
                let mut tr = self.daily_spend.lock().unwrap_or_else(|p| p.into_inner());
                tr.rollover_if_needed(&stamp.date);
                tr.snapshot_for_date(&stamp.date, today_cost_usd, fx)
            };
            g.daily_spend = ds;
            g.clone()
        };
        self.persist_cache(&snap);
        snap
    }

    pub async fn refresh_usage(
        &self,
        force: bool,
        cfg: &AppConfig,
        lingoball_stats: &TokenStatsSnapshot,
    ) -> MonitorSnapshot {
        let lb_today_tokens = lingoball_stats.today.total_tokens;
        self.sync_lingoball_today_tokens(lb_today_tokens);
        let _scan_guard = if force {
            self.refresh_lock.lock().await
        } else {
            match self.refresh_lock.try_lock() {
                Ok(g) => g,
                Err(_) => return self.get_snapshot(),
            }
        };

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
        let graph_due = force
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
        if !force
            && !graph_due
            && has_live_cache
            && current_sources_fp != 0
            && current_sources_fp == prev_sources_fp
        {
            let _ = self.rebuild_from_cached_sources(cfg, lingoball_stats);
            let now_ms = now_unix_ms();
            let mut g = self.snapshot.write().unwrap_or_else(|p| p.into_inner());
            g.loading = false;
            g.last_scan_ms = now_ms;
            return g.clone();
        }

        let last_sync = self.last_self_sync_ms.load(Ordering::Relaxed);
        let should_self_sync = force
            || last_sync == 0
            || now_before_sync.saturating_sub(last_sync) >= SELF_SYNC_THROTTLE_MS;

        let (tokscale_res, runtimes, rate_res) = tokio::join!(
            async {
                let Some(ref bin) = bin_opt else {
                    return (None, Vec::new(), Vec::new(), HashMap::new(), bootstrap_err.clone(), false);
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
                let graph_online = ["graph", "--no-spinner"];
                let graph_offline = ["graph", "--offline", "--no-spinner"];

                let mut win_online_owned: Vec<String> = vec!["--json".into()];
                let mut win_offline_owned: Vec<String> = vec!["--json".into(), "--offline".into()];
                for pkey in UsagePeriodKey::ALL_KEYS {
                    let spec = match period_start_epoch_day(pkey, stamp_for_cmd.epoch_days) {
                        Some(start) => format!("{}:{}:", pkey.as_str(), epoch_days_to_iso(start)),
                        None => format!("{}::", pkey.as_str()),
                    };
                    win_online_owned.push("--window".into());
                    win_online_owned.push(spec.clone());
                    win_offline_owned.push("--window".into());
                    win_offline_owned.push(spec);
                }
                for tail in [
                    "--group-by",
                    "client,workspace,session,model",
                    "--merge-worktrees",
                    "--no-spinner",
                ] {
                    win_online_owned.push(tail.into());
                    win_offline_owned.push(tail.into());
                }
                let win_online_refs: Vec<&str> = win_online_owned.iter().map(String::as_str).collect();
                let win_offline_refs: Vec<&str> = win_offline_owned.iter().map(String::as_str).collect();

                // Run full 370-day graph scan only when due (startup / force / day rollover / every 15m).
                // On intermediate updates when files changed, only run the single windowed scan (50%+ less disk I/O).
                // Bound initial online pricing fetch to 8s and fall back immediately to --offline on timeout/error,
                // or skip online fetch altogether when no local AI session directory exists (current_sources_fp == 0).
                const TOKSCALE_ONLINE_TIMEOUT: Duration = Duration::from_secs(8);
                const TOKSCALE_OFFLINE_TIMEOUT: Duration = Duration::from_secs(60);
                let has_local_sources = current_sources_fp != 0;
                let mut online_failed = false;
                let mut ran_graph = false;
                let graph_out = if graph_due {
                    ran_graph = true;
                    if should_try_tokscale_online(has_local_sources, online_failed) {
                        match run_hidden_command_stdout_with_proxy(
                            bin,
                            &graph_online,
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
                                    &graph_offline,
                                    TOKSCALE_OFFLINE_TIMEOUT,
                                    None,
                                )
                                .await
                            }
                        }
                    } else {
                        run_hidden_command_stdout_with_proxy(
                            bin,
                            &graph_offline,
                            TOKSCALE_OFFLINE_TIMEOUT,
                            None,
                        )
                        .await
                    }
                } else {
                    Ok(String::new())
                };
                let windows_out = if should_try_tokscale_online(has_local_sources, online_failed) {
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
                            err_msg = Some(e);
                            Vec::new()
                        }
                    }
                } else {
                    Vec::new()
                };
                let window_map = match windows_out {
                    Ok(s) => parse_tokscale_windowed_models_json(&s).unwrap_or_default(),
                    Err(e) => {
                        if err_msg.is_none() {
                            err_msg = Some(e);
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
                (ver, records, samples, window_map, err_msg, ran_graph)
            },
            scan_local_runtimes(),
            self.fetch_exchange_rate_if_stale(proxy_url.as_deref()),
        );

        let (tokscale_version, live_records, today_samples, window_entries, scan_err, ran_graph) = tokscale_res;
        let today_iso = epoch_days_to_iso(stamp_for_cmd.epoch_days);
        if !live_records.is_empty() {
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
        if current_sources_fp != 0 && scan_err.is_none() {
            self.last_sources_fp.store(current_sources_fp, Ordering::Relaxed);
        }
        if !today_samples.is_empty() {
            *self
                .last_today_samples
                .write()
                .unwrap_or_else(|p| p.into_inner()) = today_samples.clone();
        }
        if !window_entries.is_empty() {
            *self
                .last_window_entries
                .write()
                .unwrap_or_else(|p| p.into_inner()) = window_entries.clone();
        }

        let effective_live = if live_records.is_empty() {
            self.last_live_records
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .clone()
        } else {
            live_records
        };
        let effective_samples = if today_samples.is_empty() {
            self.last_today_samples
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .clone()
        } else {
            today_samples
        };
        let effective_windows = if window_entries.is_empty() {
            self.last_window_entries
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .clone()
        } else {
            window_entries
        };

        let stamp = current_local_stamp();
        let (mut periods, mut daily_history, kpis) = aggregate_monitor_data(
            &effective_live,
            &[],
            &effective_samples,
            lingoball_stats,
            &cfg.monitor.enabled_clients,
            stamp.epoch_days,
        );
        apply_cost_adjustments(&mut periods, &mut daily_history, cfg.monitor.relay_price_percent);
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

        let (usd_to_cny, rate_source) = rate_res;
        let now_ms = now_unix_ms();

        let (snap, preserved_cache) = {
            let mut g = self.snapshot.write().unwrap_or_else(|p| p.into_inner());
            let preserve_cache =
                should_preserve_cached_snapshot(&g, effective_live.is_empty(), scan_err.is_some());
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
            g.last_error = scan_err;
            let today_cost_usd = effective_today_estimated_usd(&g.periods, lb_today_tokens);
            let ds = {
                let mut tr = self.daily_spend.lock().unwrap_or_else(|p| p.into_inner());
                tr.rollover_if_needed(&stamp.date);
                tr.snapshot_for_date(&stamp.date, today_cost_usd, usd_to_cny)
            };
            g.daily_spend = ds;
            (g.clone(), preserve_cache)
        };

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
                        if let Ok(json) = resp.json::<Value>().await {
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
        if let Some(ref p) = self.cache_path {
            if let Ok(bytes) = serde_json::to_vec(snap) {
                let _ = crate::config::atomic_write_bytes(p, &bytes);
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
                if let Ok(body) = resp.json::<Value>().await {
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
                    if let Ok(body) = resp.json::<Value>().await {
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
                if let Ok(body) = resp.json::<Value>().await {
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
                    label: client_display_label(&id),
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
    lingoball_today_tokens: u64,
) -> f64 {
    let period_cost_usd = periods
        .get("today")
        .map(|p| p.cost_usd)
        .unwrap_or(0.0);
    if period_cost_usd > 0.0 {
        return period_cost_usd;
    }
    let lb_tokens = if lingoball_today_tokens > 0 {
        lingoball_today_tokens
    } else {
        periods
            .get("today")
            .and_then(|p| p.clients.iter().find(|c| c.id == "lingoball"))
            .map(|c| c.total_tokens)
            .unwrap_or(0)
    };
    if lb_tokens > 0 {
        fallback_model_price_usd("default", lb_tokens, 0, 0)
    } else {
        0.0
    }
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
            if c.id == "lingoball" {
                continue;
            }
            let mut client_cost = 0.0f64;
            for m in &mut c.models {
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
            if m.client_id == "lingoball" {
                continue;
            }
            let raw = if m.cost_usd > 0.0 {
                m.cost_usd
            } else {
                fallback_model_price_usd(&m.model, m.input_tokens, m.output_tokens, m.cache_read_tokens)
            };
            m.cost_usd = raw * mult;
        }
        stats.cost_usd = if stats.clients.is_empty() {
            stats.cost_usd * mult
        } else {
            recomputed_total
        };
    }
    if relay_percent != 100 {
        for day in daily_history.iter_mut() {
            day.cost_usd *= mult;
            for v in day.by_client_cost.values_mut() {
                *v *= mult;
            }
        }
    }
}

pub fn aggregate_monitor_data(
    live: &[DailyClientModelRecord],
    imported: &[DailyClientModelRecord],
    today_samples: &[ModelThroughputSample],
    lingoball_stats: &TokenStatsSnapshot,
    enabled_clients: &[String],
    today_epoch: i64,
) -> (
    HashMap<String, PeriodMonitorStats>,
    Vec<DailyUsageBucket>,
    MonitorSummaryKpis,
) {
    let mut merged = merge_daily_records(live, imported);

    // Overlay LingoBall's own MCP bridge daily heatmap into merged records
    for day in &lingoball_stats.heatmap {
        if day.tokens == 0 && day.calls == 0 {
            continue;
        }
        merged.push(DailyClientModelRecord {
            date: day.date.clone(),
            client_id: "lingoball".to_string(),
            model: "mcp-bridge".to_string(),
            provider: "lingoball".to_string(),
            input_tokens: day.tokens,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            total_tokens: day.tokens,
            cost_usd: 0.0,
            message_count: day.calls,
            source: "lingoball".to_string(),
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

    // Build KPIs from daily_history + all-time stats + lingoball_stats
    let kpis = compute_kpis(&daily_history, periods.get("all"), lingoball_stats, today_epoch);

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
                label: client_display_label(&id),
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
    lingoball_stats: &TokenStatsSnapshot,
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
        lingoball_saved_tokens: lingoball_stats.total.saved_tokens,
        lingoball_calls: lingoball_stats.total.call_count,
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
        assert_eq!(p_today.clients.len(), 2); // claude + lingoball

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
        assert_eq!(kpis.lingoball_saved_tokens, 200);
        assert_eq!(kpis.lingoball_calls, 1);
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
    fn lingoball_today_tokens_yields_estimated_cny_when_tokscale_cost_is_zero() {
        let engine = MonitorEngine::new_in_memory(CurrencyCode::CNY);
        engine.sync_lingoball_today_tokens(165_000);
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
                .any(|m| m.client_id != "lingoball" && m.total_tokens > 0)
        })
        .unwrap_or(false);
    has_daily || has_external_models
}
