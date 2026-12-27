//! 多客户端用量聚合、历史记录去重合并、周期窗口统计与成本换算。

use super::state::{
    ClientUsageItem, DailyUsageBucket, ModelUsageItem, MonitorSummaryKpis, PeriodMonitorStats,
    ProjectClientShare, ProjectUsageItem, MAX_DAILY_HISTORY_DAYS,
};
use crate::config::UsagePeriodKey;
use crate::monitor::tokscale::{
    self, client_display_label, normalize_project_identity, DailyClientModelRecord,
    ModelThroughputSample, WindowedModelEntry,
};
use crate::token_stats::{civil_from_days, days_from_civil, TokenStatsSnapshot};
use std::collections::{BTreeMap, HashMap, HashSet};

pub(super) fn synthesize_today_records_from_window(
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

pub(super) fn effective_today_estimated_usd(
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

pub(super) fn apply_cost_adjustments(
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

pub(super) fn synthesize_legacy_history_records_before(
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
