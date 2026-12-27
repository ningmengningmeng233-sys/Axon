//! 异步用量扫描刷新、tokscale 超时自愈回退、本地运行时探测与汇率更新。

use super::aggregate::{
    aggregate_monitor_data, aggregate_projects_for_entries, apply_cost_adjustments,
    effective_today_estimated_usd, epoch_days_to_iso, merge_recent_records_with_history,
    period_start_epoch_day, synthesize_legacy_history_records_before,
    synthesize_today_records_from_window,
};
use super::state::{
    LocalRuntimeInfo, MonitorEngine, MonitorSnapshot, RecordCoverageRange,
    EXCHANGE_RATE_SOURCES, FULL_GRAPH_INTERVAL_MS, RATE_CACHE_TTL_MS, SELF_SYNC_THROTTLE_MS,
};
use crate::config::{AppConfig, UsagePeriodKey};
use crate::monitor::limits::now_unix_ms;
use crate::monitor::tokscale::{
    ensure_tokscale_binary, is_tokscale_timeout_error, parse_tokscale_graph_json,
    parse_tokscale_windowed_models_json, query_tokscale_version,
    run_hidden_command_stdout_with_proxy, run_pre_scan_self_syncs, DailyClientModelRecord,
    ModelThroughputSample, WindowedModelEntry,
};
use crate::token_stats::{current_local_stamp, TokenStatsSnapshot};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::RwLock;
use std::time::{Duration, UNIX_EPOCH};

impl MonitorEngine {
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

pub(super) fn parse_windows_output_strict(
    windows_out: Result<String, String>,
) -> Result<HashMap<String, Vec<WindowedModelEntry>>, String> {
    let raw = windows_out?;
    parse_tokscale_windowed_models_json(&raw)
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
