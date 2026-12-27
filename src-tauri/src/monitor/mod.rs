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
pub mod quota_alerts;
pub mod task_watchdog;
pub mod tokscale;
pub use axon_core::zcode_discovery;

mod aggregate;
mod persist;
mod refresh;
mod state;
#[cfg(test)]
mod mod_tests;

pub use crate::monitor::daily_spend::{
    DailySpendChannelRecord, DailySpendDisk, DailySpendSnapshot, DailySpendTracker,
};
pub use crate::monitor::pushed_store::{
    DiskPushedStoreIo, FnPushedStoreIo, InMemoryPushedStoreIo, PlanPushOutcome, PlanPushRequest,
    PlanRevocationNotice, PlanRevocationRecord, PlanRevokeAckOutcome, PlanRevokeAckRequest,
    PlanRevokeOutcome, PushedPlanBinding, PushedPlanStore, PushedStoreIo, PushedStoreLoadState,
    PushPlanError, RawStoreRead, MAX_PUSHED_PLANS,
};
pub use crate::monitor::quota_alerts::{
    QuotaWatermarkConfig, QuotaWatermarkTracker, QuotaWindowAlert, QuotaWindowKind,
    QuotaWindowSample,
};
pub use aggregate::{
    aggregate_monitor_data, aggregate_projects_for_entries, epoch_days_to_iso,
    merge_daily_records, parse_date_to_epoch_days, period_start_epoch_day,
};
pub use refresh::scan_local_runtimes;
pub(crate) use state::deserialize_legacy_client_or_source;
pub use state::{
    sanitize_console_url, ClientUsageItem, DailyUsageBucket, LimitProviderStatus,
    LimitWindowItem, LimitsRefreshTicket, LocalRuntimeInfo, ModelUsageItem, MonitorEngine,
    MonitorSnapshot, MonitorSummaryKpis, PeriodMonitorStats, ProjectClientShare,
    ProjectUsageItem, RecordCoverageRange,
};

use crate::config::{AppConfig, CurrencyCode, CustomApiPlanConfig, UsagePeriodKey};
use crate::monitor::limits::{now_unix_ms, sort_limits_soonest_first};
use crate::monitor::ports::ExternalUsageSource;
use crate::monitor::tokscale::DailyClientModelRecord;
use crate::token_stats::{current_local_stamp, TokenStatsSnapshot};
use aggregate::{apply_cost_adjustments, effective_today_estimated_usd};
use persist::project_authoritative_pushed_cards;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;

impl MonitorEngine {
    pub fn set_webquota_usage<S: ExternalUsageSource + 'static>(&self, store: Arc<S>) {
        *self
            .webquota_usage
            .write()
            .unwrap_or_else(|p| p.into_inner()) = Some(store);
    }

    pub(super) fn webquota_daily_records(&self) -> Vec<DailyClientModelRecord> {
        self.webquota_usage
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .map(|s| s.to_daily_records())
            .unwrap_or_default()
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
}
