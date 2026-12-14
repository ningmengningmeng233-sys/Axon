use crate::config::atomic_write_bytes;
use crate::monitor::tokscale::DailyClientModelRecord;
use crate::token_stats::current_local_stamp;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const FLUSH_THROTTLE: Duration = Duration::from_secs(5);
const MAX_STORED_DAYS: usize = 370;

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
    dirty: bool,
    last_flush: Option<Instant>,
}

pub struct WebQuotaUsageStore {
    path: Option<PathBuf>,
    inner: Mutex<UsageInner>,
}

impl WebQuotaUsageStore {
    pub fn load_or_init(path: Option<PathBuf>) -> Self {
        let mut disk = path
            .as_ref()
            .filter(|p| p.is_file())
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|raw| serde_json::from_str::<UsageDisk>(&raw).ok())
            .unwrap_or_else(|| UsageDisk {
                version: 1,
                days: BTreeMap::new(),
            });
        if disk.version == 0 {
            disk.version = 1;
        }
        Self {
            path,
            inner: Mutex::new(UsageInner {
                disk,
                dirty: false,
                last_flush: None,
            }),
        }
    }

    pub fn from_data_dir(data_dir: Option<&Path>) -> Self {
        Self::load_or_init(data_dir.map(|d| d.join("webquota_usage.json")))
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
        {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            let day_map = guard.disk.days.entry(date.to_string()).or_default();
            let entry = day_map.entry(model_key).or_default();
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
            guard.dirty = true;
        }
        let _ = self.flush_if_due();
    }

    pub fn record_estimated(&self, model: &str, prompt_bytes: usize, completion_bytes: usize) {
        let prompt_tokens = (prompt_bytes / 4) as u64;
        let completion_tokens = (completion_bytes / 4) as u64;
        self.record(model, prompt_tokens, completion_tokens);
    }

    pub fn flush_if_due(&self) -> Result<(), String> {
        let snapshot = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if !guard.dirty {
                return Ok(());
            }
            if guard
                .last_flush
                .is_some_and(|t| t.elapsed() < FLUSH_THROTTLE)
            {
                return Ok(());
            }
            guard.dirty = false;
            guard.last_flush = Some(Instant::now());
            guard.disk.clone()
        };
        self.write_snapshot(&snapshot)
    }

    pub fn flush_now(&self) -> Result<(), String> {
        let snapshot = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            guard.dirty = false;
            guard.last_flush = Some(Instant::now());
            guard.disk.clone()
        };
        self.write_snapshot(&snapshot)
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
                    source: "lingoball".to_string(),
                });
            }
        }
        records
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
        assert_eq!(neon.source, "lingoball");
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
}
