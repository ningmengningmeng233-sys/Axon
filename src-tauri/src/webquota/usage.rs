use crate::config::atomic_write_bytes;
use crate::infra::time::now_unix_ms;
use crate::monitor::ports::{DailyClientModelRecord, ExternalUsageSource};
use crate::token_stats::current_local_stamp;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

const FLUSH_THROTTLE: Duration = Duration::from_secs(5);
const MAX_STORED_DAYS: usize = 370;
const EVENT_RETENTION_MS: i64 = 7 * 24 * 3600 * 1000;
const MAX_DEDUP_KEYS: usize = 8192;
const LIVE_RATE_WINDOW_MS: u64 = 60_000;

pub type WebQuotaLivePulseCallback = Arc<dyn Fn(u64, u64) + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageEventRecord {
    pub instance_id: String,
    pub account_alias: String,
    pub model_key: String,
    pub unit: String,
    pub event_id: String,
    pub event_time_ms: i64,
    pub amount: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub success: bool,
    #[serde(default)]
    pub rolling_rule_confirmed: bool,
    #[serde(default)]
    pub upstream_reset_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct UsageEventJournal {
    version: u32,
    seq_cursor: u64,
    confirmed_quota_baseline: bool,
    events: Vec<UsageEventRecord>,
    seen_keys: BTreeMap<String, i64>,
}

impl UsageEventJournal {
    fn new_empty() -> Self {
        Self {
            version: 1,
            seq_cursor: 0,
            confirmed_quota_baseline: false,
            events: Vec::new(),
            seen_keys: BTreeMap::new(),
        }
    }
}

pub fn event_dedup_key(
    instance_id: &str,
    account_alias: &str,
    model_key: &str,
    unit: &str,
    event_id: &str,
) -> String {
    format!(
        "{}\x1f{}\x1f{}\x1f{}\x1f{}",
        instance_id.trim(),
        account_alias.trim(),
        model_key.trim(),
        unit.trim(),
        event_id.trim()
    )
}

fn now_utc_ms() -> i64 {
    now_unix_ms() as i64
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct UsageDiskEntry {
    input_tokens: u64,
    output_tokens: u64,
    message_count: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct UsageDisk {
    version: u32,
    /// Map of local_date ("YYYY-MM-DD") -> (model_id -> UsageDiskEntry)
    days: BTreeMap<String, BTreeMap<String, UsageDiskEntry>>,
}

struct UsageInner {
    disk: UsageDisk,
    journal: UsageEventJournal,
    seen_set: HashSet<String>,
    recent_events: VecDeque<(u64, u64)>,
    dirty: bool,
    journal_dirty: bool,
    last_flush: Option<Instant>,
}

pub struct WebQuotaUsageStore {
    instance_id: String,
    path: Option<PathBuf>,
    events_path: Option<PathBuf>,
    inner: Mutex<UsageInner>,
    on_live_pulse: RwLock<Option<WebQuotaLivePulseCallback>>,
}

impl WebQuotaUsageStore {
    pub fn load_or_init(path: Option<PathBuf>) -> Self {
        Self::load_or_init_for_instance(path, "default")
    }

    pub fn load_or_init_for_instance(
        path: Option<PathBuf>,
        instance_id: impl Into<String>,
    ) -> Self {
        let raw_id = instance_id.into();
        let clean_id = raw_id.trim();
        let instance_id = if clean_id.is_empty() {
            "default".to_string()
        } else {
            clean_id.to_string()
        };
        let mut disk = path
            .as_ref()
            .filter(|p| p.is_file())
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|raw| serde_json::from_slice::<UsageDisk>(raw.as_bytes()).ok())
            .unwrap_or_else(|| UsageDisk {
                version: 1,
                days: BTreeMap::new(),
            });
        if disk.version == 0 {
            disk.version = 1;
        }
        let events_path = path.as_ref().map(|p| p.with_file_name("webquota_events.json"));
        let mut journal = events_path
            .as_ref()
            .filter(|p| p.is_file())
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|raw| serde_json::from_slice::<UsageEventJournal>(raw.as_bytes()).ok())
            .unwrap_or_else(UsageEventJournal::new_empty);
        if journal.version == 0 {
            journal.version = 1;
        }
        let mut seen_set: HashSet<String> = journal.seen_keys.keys().cloned().collect();
        for ev in &journal.events {
            let k = event_dedup_key(
                &ev.instance_id,
                &ev.account_alias,
                &ev.model_key,
                &ev.unit,
                &ev.event_id,
            );
            seen_set.insert(k.clone());
            journal.seen_keys.entry(k).or_insert(ev.event_time_ms);
        }
        Self {
            instance_id,
            path,
            events_path,
            inner: Mutex::new(UsageInner {
                disk,
                journal,
                seen_set,
                recent_events: VecDeque::new(),
                dirty: false,
                journal_dirty: false,
                last_flush: None,
            }),
            on_live_pulse: RwLock::new(None),
        }
    }

    pub fn from_data_dir(data_dir: Option<&Path>) -> Self {
        Self::from_data_dir_for_instance(data_dir, "default")
    }

    pub fn from_data_dir_for_instance(
        data_dir: Option<&Path>,
        instance_id: impl Into<String>,
    ) -> Self {
        Self::load_or_init_for_instance(
            data_dir.map(|d| d.join("webquota_usage.json")),
            instance_id,
        )
    }

    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }

    pub fn set_live_pulse_callback(&self, cb: WebQuotaLivePulseCallback) {
        *self
            .on_live_pulse
            .write()
            .unwrap_or_else(|p| p.into_inner()) = Some(cb);
    }

    fn prune_recent_locked(recent: &mut VecDeque<(u64, u64)>, now_ms: u64) {
        let cutoff = now_ms.saturating_sub(LIVE_RATE_WINDOW_MS);
        while recent.front().is_some_and(|(ts, _)| *ts < cutoff) {
            recent.pop_front();
        }
    }

    fn push_recent_rate_locked(
        recent: &mut VecDeque<(u64, u64)>,
        now_ms: u64,
        delta_tokens: u64,
    ) -> u64 {
        Self::prune_recent_locked(recent, now_ms);
        if delta_tokens > 0 {
            recent.push_back((now_ms, delta_tokens));
        }
        recent
            .iter()
            .fold(0u64, |acc, (_, tok)| acc.saturating_add(*tok))
    }

    fn emit_live_pulse(&self, delta_tokens: u64, est_rate: u64) {
        if delta_tokens == 0 || est_rate == 0 {
            return;
        }
        let cb_opt = self
            .on_live_pulse
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if let Some(cb) = cb_opt {
            cb(delta_tokens, est_rate);
        }
    }

    pub fn live_rate_tok_per_min(&self) -> u64 {
        self.live_rate_at_ms(now_unix_ms())
    }

    pub(crate) fn live_rate_at_ms(&self, now_ms: u64) -> u64 {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        Self::prune_recent_locked(&mut guard.recent_events, now_ms);
        guard
            .recent_events
            .iter()
            .fold(0u64, |acc, (_, tok)| acc.saturating_add(*tok))
    }

    pub fn record(&self, model: &str, prompt_tokens: u64, completion_tokens: u64) {
        let today = current_local_stamp().date;
        self.record_for_date(&today, model, prompt_tokens, completion_tokens);
    }

    pub fn record_for_date(
        &self,
        date: &str,
        model: &str,
        prompt_tokens: u64,
        completion_tokens: u64,
    ) {
        let model_key = {
            let trimmed = model.trim();
            if trimmed.is_empty() {
                "gemini-web".to_string()
            } else {
                trimmed.to_string()
            }
        };
        let now_ms = now_utc_ms();
        let delta_tokens = prompt_tokens.saturating_add(completion_tokens);
        let is_today = date == current_local_stamp().date;
        let pulse_rate = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            let day_map = guard.disk.days.entry(date.to_string()).or_default();
            let entry = day_map.entry(model_key.clone()).or_default();
            entry.input_tokens = entry.input_tokens.saturating_add(prompt_tokens);
            entry.output_tokens = entry.output_tokens.saturating_add(completion_tokens);
            entry.message_count = entry.message_count.saturating_add(1);
            while guard.disk.days.len() > MAX_STORED_DAYS {
                if let Some(oldest) = guard.disk.days.keys().next().cloned() {
                    guard.disk.days.remove(&oldest);
                } else {
                    break;
                }
            }
            guard.journal.seq_cursor = guard.journal.seq_cursor.saturating_add(1);
            let seq = guard.journal.seq_cursor;
            let event_id = format!("local-req-{}", seq);
            let key = event_dedup_key(&self.instance_id, "local", &model_key, "requests", &event_id);
            if guard.seen_set.insert(key.clone()) {
                guard.journal.seen_keys.insert(key, now_ms);
                guard.journal.events.push(UsageEventRecord {
                    instance_id: self.instance_id.clone(),
                    account_alias: "local".to_string(),
                    model_key,
                    unit: "requests".to_string(),
                    event_id,
                    event_time_ms: now_ms,
                    amount: 1,
                    input_tokens: prompt_tokens,
                    output_tokens: completion_tokens,
                    success: true,
                    rolling_rule_confirmed: false,
                    upstream_reset_at_ms: None,
                });
                let inner = &mut *guard;
                Self::prune_journal_locked(&mut inner.journal, &mut inner.seen_set, now_ms);
                inner.journal_dirty = true;
            }
            guard.dirty = true;
            if is_today && delta_tokens > 0 {
                let now_u64 = now_ms.max(0) as u64;
                Self::push_recent_rate_locked(&mut guard.recent_events, now_u64, delta_tokens)
            } else {
                0
            }
        };
        if pulse_rate > 0 {
            self.emit_live_pulse(delta_tokens, pulse_rate);
        }
        let _ = self.flush_if_due();
    }

    pub fn record_estimated(&self, model: &str, prompt_bytes: usize, completion_bytes: usize) {
        let prompt_tokens = (prompt_bytes / 4) as u64;
        let completion_tokens = (completion_bytes / 4) as u64;
        self.record(model, prompt_tokens, completion_tokens);
    }

    fn prune_journal_locked(
        journal: &mut UsageEventJournal,
        seen_set: &mut HashSet<String>,
        now_ms: i64,
    ) {
        let cutoff = now_ms.saturating_sub(EVENT_RETENTION_MS);
        journal.events.retain(|ev| ev.event_time_ms > cutoff);
        if journal.seen_keys.len() > MAX_DEDUP_KEYS {
            let mut entries: Vec<(String, i64)> =
                journal.seen_keys.iter().map(|(k, v)| (k.clone(), *v)).collect();
            entries.sort_by_key(|(_, ts)| *ts);
            let excess = journal.seen_keys.len().saturating_sub(MAX_DEDUP_KEYS);
            for (k, _) in entries.into_iter().take(excess) {
                journal.seen_keys.remove(&k);
                seen_set.remove(&k);
            }
        }
    }

    /// Transactionally records a deduplicated usage event (`instanceId + accountAlias + modelKey + unit + eventId`).
    /// Persists the window journal atomically before returning `Ok(true)`; on disk write failure, rolls back memory state.
    pub fn record_event_tx(
        &self,
        mut event: UsageEventRecord,
        also_daily_tokens: bool,
    ) -> Result<bool, String> {
        if event.event_id.trim().is_empty() {
            return Err("事件编号 eventId 不能为空".to_string());
        }
        if event.event_time_ms <= 0 {
            return Err("事件时间戳无效".to_string());
        }
        if event.instance_id.trim().is_empty() {
            event.instance_id = "default".to_string();
        }
        if event.account_alias.trim().is_empty() {
            event.account_alias = "local".to_string();
        }
        if event.model_key.trim().is_empty() {
            event.model_key = "gemini-web".to_string();
        }
        if event.unit.trim().is_empty() {
            event.unit = "requests".to_string();
        }

        let key = event_dedup_key(
            &event.instance_id,
            &event.account_alias,
            &event.model_key,
            &event.unit,
            &event.event_id,
        );

        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.seen_set.contains(&key) {
            return Ok(false);
        }

        let prev_journal = guard.journal.clone();
        let prev_disk = guard.disk.clone();

        guard.seen_set.insert(key.clone());
        guard.journal.seen_keys.insert(key.clone(), event.event_time_ms);
        guard.journal.seq_cursor = guard.journal.seq_cursor.saturating_add(1);
        guard.journal.events.push(event.clone());
        let inner = &mut *guard;
        Self::prune_journal_locked(&mut inner.journal, &mut inner.seen_set, event.event_time_ms);

        if also_daily_tokens && event.success && (event.input_tokens > 0 || event.output_tokens > 0)
        {
            let today = current_local_stamp().date;
            let day_map = guard.disk.days.entry(today).or_default();
            let entry = day_map.entry(event.model_key.clone()).or_default();
            entry.input_tokens = entry.input_tokens.saturating_add(event.input_tokens);
            entry.output_tokens = entry.output_tokens.saturating_add(event.output_tokens);
            entry.message_count = entry.message_count.saturating_add(1);
            guard.dirty = true;
        }

        if let Some(ref ev_path) = self.events_path {
            let bytes = serde_json::to_vec(&guard.journal)
                .map_err(|e| format!("序列化滚动窗口事件失败: {e}"))?;
            if let Err(e) = atomic_write_bytes(ev_path, &bytes) {
                guard.journal = prev_journal;
                guard.disk = prev_disk;
                guard.seen_set.remove(&key);
                return Err(format!("落盘滚动窗口事件失败，已回滚事务: {e}"));
            }
            guard.journal_dirty = false;
        } else {
            guard.journal_dirty = false;
        }

        if also_daily_tokens && guard.dirty {
            if let Some(ref path) = self.path {
                let bytes = serde_json::to_vec_pretty(&guard.disk)
                    .map_err(|e| format!("serialize webquota usage failed: {e}"))?;
                if atomic_write_bytes(path, &bytes).is_ok() {
                    guard.dirty = false;
                    guard.last_flush = Some(Instant::now());
                }
            }
        }
        let delta_tokens = event.input_tokens.saturating_add(event.output_tokens);
        let pulse_rate = if also_daily_tokens && event.success && delta_tokens > 0 {
            let now_u64 = now_unix_ms();
            let ev_u64 = event.event_time_ms.max(0) as u64;
            if now_u64.saturating_sub(ev_u64) <= LIVE_RATE_WINDOW_MS {
                Self::push_recent_rate_locked(&mut guard.recent_events, ev_u64, delta_tokens)
            } else {
                0
            }
        } else {
            0
        };
        drop(guard);
        if pulse_rate > 0 {
            self.emit_live_pulse(delta_tokens, pulse_rate);
        }
        Ok(true)
    }

    pub fn set_confirmed_quota_baseline(&self, confirmed: bool) -> Result<(), String> {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.journal.confirmed_quota_baseline = confirmed;
        if let Some(ref ev_path) = self.events_path {
            let bytes = serde_json::to_vec(&guard.journal)
                .map_err(|e| format!("序列化事件基线状态失败: {e}"))?;
            atomic_write_bytes(ev_path, &bytes)
                .map_err(|e| format!("写入事件基线状态失败: {e}"))?;
        }
        guard.journal_dirty = false;
        Ok(())
    }

    pub fn events_snapshot(&self) -> (Vec<UsageEventRecord>, bool) {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        (
            guard.journal.events.clone(),
            guard.journal.confirmed_quota_baseline,
        )
    }

    pub fn has_event_id(
        &self,
        instance_id: &str,
        account_alias: &str,
        model_key: &str,
        unit: &str,
        event_id: &str,
    ) -> bool {
        let key = event_dedup_key(instance_id, account_alias, model_key, unit, event_id);
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.seen_set.contains(&key)
    }

    pub fn flush_if_due(&self) -> Result<(), String> {
        let (snapshot, journal_opt) = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if !guard.dirty && !guard.journal_dirty {
                return Ok(());
            }
            if guard
                .last_flush
                .is_some_and(|t| t.elapsed() < FLUSH_THROTTLE)
            {
                return Ok(());
            }
            guard.dirty = false;
            let j_opt = if guard.journal_dirty {
                guard.journal_dirty = false;
                Some(guard.journal.clone())
            } else {
                None
            };
            guard.last_flush = Some(Instant::now());
            (guard.disk.clone(), j_opt)
        };
        if let Some(j) = journal_opt {
            self.write_journal(&j)?;
        }
        self.write_snapshot(&snapshot)
    }

    pub fn flush_now(&self) -> Result<(), String> {
        let (snapshot, journal_opt) = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            guard.dirty = false;
            let j_opt = if guard.journal_dirty {
                guard.journal_dirty = false;
                Some(guard.journal.clone())
            } else {
                None
            };
            guard.last_flush = Some(Instant::now());
            (guard.disk.clone(), j_opt)
        };
        if let Some(j) = journal_opt {
            self.write_journal(&j)?;
        }
        self.write_snapshot(&snapshot)
    }

    fn write_journal(&self, journal: &UsageEventJournal) -> Result<(), String> {
        let Some(ref ev_path) = self.events_path else {
            return Ok(());
        };
        let bytes = serde_json::to_vec(journal)
            .map_err(|e| format!("serialize webquota events failed: {e}"))?;
        if let Err(e) = atomic_write_bytes(ev_path, &bytes) {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            guard.journal_dirty = true;
            return Err(format!("write webquota events failed: {e}"));
        }
        Ok(())
    }

    fn write_snapshot(&self, snapshot: &UsageDisk) -> Result<(), String> {
        let Some(ref path) = self.path else {
            return Ok(());
        };
        let bytes = serde_json::to_vec_pretty(snapshot)
            .map_err(|e| format!("serialize webquota usage failed: {e}"))?;
        if let Err(e) = atomic_write_bytes(path, &bytes) {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            guard.dirty = true;
            return Err(format!("write webquota usage failed: {e}"));
        }
        Ok(())
    }

    pub fn today_tokens(&self) -> u64 {
        let today = current_local_stamp().date;
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .disk
            .days
            .get(&today)
            .map(|models| {
                models
                    .values()
                    .map(|e| e.input_tokens.saturating_add(e.output_tokens))
                    .sum()
            })
            .unwrap_or(0)
    }

    pub fn to_daily_records(&self) -> Vec<DailyClientModelRecord> {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let mut records = Vec::new();
        for (date, models) in &guard.disk.days {
            for (model, entry) in models {
                let total = entry.input_tokens.saturating_add(entry.output_tokens);
                records.push(DailyClientModelRecord {
                    date: date.clone(),
                    client_id: "webquota".to_string(),
                    model: model.clone(),
                    provider: "google".to_string(),
                    input_tokens: entry.input_tokens,
                    output_tokens: entry.output_tokens,
                    cache_read_tokens: 0,
                    cache_write_tokens: 0,
                    reasoning_tokens: 0,
                    total_tokens: total,
                    cost_usd: 0.0,
                    message_count: entry.message_count,
                    source: "axon".to_string(),
                });
            }
        }
        records
    }
}

impl ExternalUsageSource for WebQuotaUsageStore {
    fn to_daily_records(&self) -> Vec<DailyClientModelRecord> {
        WebQuotaUsageStore::to_daily_records(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_store_accumulates_per_day_and_model() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("webquota_usage.json");
        let store = WebQuotaUsageStore::load_or_init(Some(file.clone()));

        store.record("gemini-4-neon", 100, 50);
        store.record("gemini-4-neon", 200, 100);
        store.record("gemini-4-hydrogen", 40, 10);
        store.record_for_date("2026-12-13", "gemini-4-neon", 500, 250);
        store.flush_now().unwrap();

        assert_eq!(store.today_tokens(), 500);
        let recs = store.to_daily_records();
        assert_eq!(recs.len(), 3);

        let today = current_local_stamp().date;
        let neon = recs
            .iter()
            .find(|r| r.date == today && r.model == "gemini-4-neon")
            .unwrap();
        assert_eq!(neon.client_id, "webquota");
        assert_eq!(neon.provider, "google");
        assert_eq!(neon.source, "axon");
        assert_eq!(neon.cost_usd, 0.0);
        assert_eq!(neon.input_tokens, 300);
        assert_eq!(neon.output_tokens, 150);
        assert_eq!(neon.total_tokens, 450);
        assert_eq!(neon.message_count, 2);

        let reloaded = WebQuotaUsageStore::load_or_init(Some(file));
        assert_eq!(reloaded.today_tokens(), 500);
        assert_eq!(reloaded.to_daily_records().len(), 3);
    }

    #[test]
    fn usage_store_estimates_when_usage_missing() {
        let store = WebQuotaUsageStore::load_or_init(None);
        store.record_estimated("gemini-4-neon", 400, 200);
        assert_eq!(store.today_tokens(), 150);
        let recs = store.to_daily_records();
        assert_eq!(recs.len(), 1);
        assert_eq!(recs[0].input_tokens, 100);
        assert_eq!(recs[0].output_tokens, 50);
        assert_eq!(recs[0].total_tokens, 150);
        assert_eq!(recs[0].message_count, 1);
    }

    #[test]
    fn usage_store_flush_throttled_within_5s() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("webquota_usage.json");
        let store = WebQuotaUsageStore::load_or_init(Some(file.clone()));

        // First record triggers initial flush immediately
        store.record("gemini-4-neon", 10, 5);
        assert!(file.is_file());
        let first_text = fs::read_to_string(&file).unwrap();
        assert!(first_text.contains("\"input_tokens\": 10"));

        // Second record within 5s is throttled on disk until flush_now()
        store.record("gemini-4-neon", 20, 10);
        let throttled_text = fs::read_to_string(&file).unwrap();
        assert_eq!(throttled_text, first_text);

        store.flush_now().unwrap();
        let flushed_text = fs::read_to_string(&file).unwrap();
        assert!(flushed_text.contains("\"input_tokens\": 30"));
    }

    #[test]
    fn usage_store_records_real_instance_id_when_constructed_for_instance() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("webquota_usage.json");
        let store = WebQuotaUsageStore::load_or_init_for_instance(Some(file), "inst-custom-99");
        assert_eq!(store.instance_id(), "inst-custom-99");
        store.record("gemini-4-neon", 120, 80);
        let (events, _) = store.events_snapshot();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].instance_id, "inst-custom-99");
        assert!(store.has_event_id(
            "inst-custom-99",
            "local",
            "gemini-4-neon",
            "requests",
            &events[0].event_id
        ));
    }

    #[test]
    fn usage_store_implements_external_usage_source_port() {
        let store = std::sync::Arc::new(WebQuotaUsageStore::load_or_init(None));
        store.record("gemini-4-neon", 1200, 300);
        let port: std::sync::Arc<dyn ExternalUsageSource> = store;
        let recs = port.to_daily_records();
        assert_eq!(recs.len(), 1);
        assert_eq!(recs[0].client_id, "webquota");
        assert_eq!(recs[0].total_tokens, 1500);
    }

    #[test]
    fn usage_store_tracks_rolling_live_rate_and_pulse_callback() {
        use std::sync::atomic::{AtomicU64, Ordering};

        let store = WebQuotaUsageStore::load_or_init(None);
        let last_delta = Arc::new(AtomicU64::new(0));
        let last_rate = Arc::new(AtomicU64::new(0));
        let d_clone = Arc::clone(&last_delta);
        let r_clone = Arc::clone(&last_rate);
        store.set_live_pulse_callback(Arc::new(move |delta, rate| {
            d_clone.store(delta, Ordering::SeqCst);
            r_clone.store(rate, Ordering::SeqCst);
        }));

        assert_eq!(store.live_rate_tok_per_min(), 0);
        store.record("gemini-4-neon", 1200, 800);
        assert_eq!(store.live_rate_tok_per_min(), 2000);
        assert_eq!(last_delta.load(Ordering::SeqCst), 2000);
        assert_eq!(last_rate.load(Ordering::SeqCst), 2000);

        store.record("gemini-4-neon", 600, 400);
        assert_eq!(store.live_rate_tok_per_min(), 3000);
        assert_eq!(last_delta.load(Ordering::SeqCst), 1000);
        assert_eq!(last_rate.load(Ordering::SeqCst), 3000);

        // Historical dates must not pollute live rate.
        store.record_for_date("2025-01-01", "gemini-4-neon", 9000, 1000);
        assert_eq!(store.live_rate_tok_per_min(), 3000);

        // Entries older than 60s expire cleanly.
        let future_ms = now_unix_ms().saturating_add(LIVE_RATE_WINDOW_MS + 1000);
        assert_eq!(store.live_rate_at_ms(future_ms), 0);
    }
}
