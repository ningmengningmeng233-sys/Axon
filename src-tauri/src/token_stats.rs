use crate::AppError;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::Notify;

const MAX_DAILY_BUCKETS: usize = 154;
const MAX_TOTAL_TREND_DAYS: usize = 30;
const MAX_SESSION_TREND_POINTS: usize = 24;

#[derive(Debug, Clone, Copy, Default)]
pub struct TokenDelta {
    pub read_context: u64,
    pub cmd_output: u64,
    pub tool_args: u64,
    pub saved_tokens: u64,
}

impl TokenDelta {
    pub fn total_tokens(self) -> u64 {
        self.read_context
            .saturating_add(self.cmd_output)
            .saturating_add(self.tool_args)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TokenToolEntry {
    pub name: String,
    pub calls: u64,
    pub tokens: u64,
    pub saved_tokens: u64,
    pub share: f64,
    #[serde(default)]
    pub read_context: u64,
    #[serde(default)]
    pub cmd_output: u64,
    #[serde(default)]
    pub tool_args: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenHeatmapDay {
    pub date: String,
    pub tokens: u64,
    pub saved_tokens: u64,
    pub calls: u64,
    pub weekday: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenTrendPoint {
    pub label: String,
    pub tokens: u64,
    pub saved_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TokenScopeStats {
    pub total_tokens: u64,
    pub read_context: u64,
    pub cmd_output: u64,
    pub tool_args: u64,
    pub saved_tokens: u64,
    pub call_count: u64,
    pub tools: Vec<TokenToolEntry>,
    pub trend: Vec<TokenTrendPoint>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TokenStatsSnapshot {
    pub session: TokenScopeStats,
    pub today: TokenScopeStats,
    pub total: TokenScopeStats,
    #[serde(default)]
    pub heatmap: Vec<TokenHeatmapDay>,
    pub rate_tok_per_min: f64,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct ToolCounters {
    calls: u64,
    tokens: u64,
    saved_tokens: u64,
    read_context: u64,
    cmd_output: u64,
    tool_args: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct ScopeAccumulator {
    read_context: u64,
    cmd_output: u64,
    tool_args: u64,
    saved_tokens: u64,
    call_count: u64,
    tools: HashMap<String, ToolCounters>,
}

impl ScopeAccumulator {
    fn total_tokens(&self) -> u64 {
        self.read_context
            .saturating_add(self.cmd_output)
            .saturating_add(self.tool_args)
    }

    fn record(&mut self, tool: &str, delta: TokenDelta) {
        self.read_context = self.read_context.saturating_add(delta.read_context);
        self.cmd_output = self.cmd_output.saturating_add(delta.cmd_output);
        self.tool_args = self.tool_args.saturating_add(delta.tool_args);
        self.saved_tokens = self.saved_tokens.saturating_add(delta.saved_tokens);
        self.call_count = self.call_count.saturating_add(1);

        let entry = self.tools.entry(tool.to_string()).or_default();
        entry.calls = entry.calls.saturating_add(1);
        entry.tokens = entry.tokens.saturating_add(delta.total_tokens());
        entry.saved_tokens = entry.saved_tokens.saturating_add(delta.saved_tokens);
        entry.read_context = entry.read_context.saturating_add(delta.read_context);
        entry.cmd_output = entry.cmd_output.saturating_add(delta.cmd_output);
        entry.tool_args = entry.tool_args.saturating_add(delta.tool_args);
    }

    fn to_scope_stats(&self, trend: Vec<TokenTrendPoint>) -> TokenScopeStats {
        let total_tokens = self.total_tokens();
        let mut tools: Vec<TokenToolEntry> = self
            .tools
            .iter()
            .map(|(name, c)| TokenToolEntry {
                name: name.clone(),
                calls: c.calls,
                tokens: c.tokens,
                saved_tokens: c.saved_tokens,
                share: if total_tokens > 0 {
                    c.tokens as f64 / total_tokens as f64
                } else {
                    0.0
                },
                read_context: c.read_context,
                cmd_output: c.cmd_output,
                tool_args: c.tool_args,
            })
            .collect();
        tools.sort_by(|a, b| {
            b.tokens
                .cmp(&a.tokens)
                .then_with(|| b.calls.cmp(&a.calls))
                .then_with(|| a.name.cmp(&b.name))
        });

        TokenScopeStats {
            total_tokens,
            read_context: self.read_context,
            cmd_output: self.cmd_output,
            tool_args: self.tool_args,
            saved_tokens: self.saved_tokens,
            call_count: self.call_count,
            tools,
            trend,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct HourBucket {
    tokens: u64,
    saved_tokens: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct DailyBucket {
    date: String,
    epoch_days: i64,
    scope: ScopeAccumulator,
    hours: Vec<HourBucket>,
}

impl Default for DailyBucket {
    fn default() -> Self {
        Self {
            date: String::new(),
            epoch_days: 0,
            scope: ScopeAccumulator::default(),
            hours: vec![HourBucket::default(); 24],
        }
    }
}

impl DailyBucket {
    fn new(date: String, epoch_days: i64) -> Self {
        Self {
            date,
            epoch_days,
            scope: ScopeAccumulator::default(),
            hours: vec![HourBucket::default(); 24],
        }
    }

    fn normalize_hours(&mut self) {
        if self.hours.len() < 24 {
            self.hours.resize(24, HourBucket::default());
        } else if self.hours.len() > 24 {
            self.hours.truncate(24);
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct TokenStatsDisk {
    version: u32,
    total: ScopeAccumulator,
    daily: Vec<DailyBucket>,
}

impl Default for TokenStatsDisk {
    fn default() -> Self {
        Self {
            version: 1,
            total: ScopeAccumulator::default(),
            daily: Vec::new(),
        }
    }
}

impl TokenStatsDisk {
    fn prune(&mut self, today_epoch_days: i64) {
        self.daily
            .retain(|b| today_epoch_days.saturating_sub(b.epoch_days) < MAX_DAILY_BUCKETS as i64);
        self.daily.sort_by_key(|b| b.epoch_days);
        if self.daily.len() > MAX_DAILY_BUCKETS {
            let excess = self.daily.len() - MAX_DAILY_BUCKETS;
            self.daily.drain(0..excess);
        }
        for b in &mut self.daily {
            b.normalize_hours();
        }
    }
}

#[derive(Debug, Clone)]
pub struct LocalStamp {
    pub date: String,
    pub epoch_days: i64,
    pub hour: usize,
    pub epoch_min: u64,
    pub hh_mm: String,
    pub unix_ms: u64,
}

#[derive(Debug, Clone)]
struct SessionMinuteBucket {
    epoch_min: u64,
    label: String,
    tokens: u64,
    saved_tokens: u64,
}

struct TokenStatsInner {
    disk: TokenStatsDisk,
    session: ScopeAccumulator,
    session_minutes: VecDeque<SessionMinuteBucket>,
    recent_events: VecDeque<(u64, u64)>,
    updated_at_ms: u64,
}

pub type TokenStatsUpdateCallback = Arc<dyn Fn(TokenStatsSnapshot) + Send + Sync>;

pub struct TokenStatsEngine {
    inner: Mutex<TokenStatsInner>,
    file_path: Option<PathBuf>,
    dirty: AtomicBool,
    flush_notify: Notify,
    on_update: RwLock<Option<TokenStatsUpdateCallback>>,
}

impl TokenStatsEngine {
    pub fn new(file_path: Option<PathBuf>) -> Result<Self, AppError> {
        let now_stamp = current_local_stamp();
        let mut disk = match file_path.as_ref() {
            Some(path) if path.exists() => match fs::read_to_string(path) {
                Ok(raw) => serde_json::from_slice::<TokenStatsDisk>(raw.as_bytes()).unwrap_or_default(),
                Err(_) => TokenStatsDisk::default(),
            },
            _ => TokenStatsDisk::default(),
        };
        if disk.version == 0 {
            disk.version = 1;
        }
        disk.prune(now_stamp.epoch_days);

        Ok(Self {
            inner: Mutex::new(TokenStatsInner {
                disk,
                session: ScopeAccumulator::default(),
                session_minutes: VecDeque::new(),
                recent_events: VecDeque::new(),
                updated_at_ms: now_stamp.unix_ms,
            }),
            file_path,
            dirty: AtomicBool::new(false),
            flush_notify: Notify::new(),
            on_update: RwLock::new(None),
        })
    }

    pub fn new_in_memory() -> Self {
        Self::new(None).expect("in-memory TokenStatsEngine")
    }

    pub fn load_or_init(file_path: Option<PathBuf>) -> Self {
        Self::new(file_path).unwrap_or_else(|_| Self::new_in_memory())
    }

    pub fn set_update_callback(&self, cb: TokenStatsUpdateCallback) {
        *self
            .on_update
            .write()
            .unwrap_or_else(|p| p.into_inner()) = Some(cb);
    }

    pub fn record_tool_call(&self, tool: &str, delta: TokenDelta) -> TokenStatsSnapshot {
        self.record_tool_call_at(tool, delta, current_local_stamp())
    }

    pub fn record_tool_call_at(
        &self,
        tool: &str,
        delta: TokenDelta,
        stamp: LocalStamp,
    ) -> TokenStatsSnapshot {
        let snapshot = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            let total_tok = delta.total_tokens();

            guard.session.record(tool, delta);
            guard.disk.total.record(tool, delta);
            guard.disk.prune(stamp.epoch_days);

            let daily_idx = if let Some(idx) = guard
                .disk
                .daily
                .iter()
                .position(|b| b.date == stamp.date)
            {
                idx
            } else {
                guard
                    .disk
                    .daily
                    .push(DailyBucket::new(stamp.date.clone(), stamp.epoch_days));
                guard.disk.prune(stamp.epoch_days);
                guard
                    .disk
                    .daily
                    .iter()
                    .position(|b| b.date == stamp.date)
                    .unwrap_or_else(|| {
                        guard
                            .disk
                            .daily
                            .push(DailyBucket::new(stamp.date.clone(), stamp.epoch_days));
                        guard.disk.daily.len() - 1
                    })
            };

            let bucket = &mut guard.disk.daily[daily_idx];
            bucket.normalize_hours();
            bucket.scope.record(tool, delta);
            let h = stamp.hour.min(23);
            bucket.hours[h].tokens = bucket.hours[h].tokens.saturating_add(total_tok);
            bucket.hours[h].saved_tokens =
                bucket.hours[h].saved_tokens.saturating_add(delta.saved_tokens);

            if let Some(last) = guard
                .session_minutes
                .back_mut()
                .filter(|b| b.epoch_min == stamp.epoch_min)
            {
                last.tokens = last.tokens.saturating_add(total_tok);
                last.saved_tokens = last.saved_tokens.saturating_add(delta.saved_tokens);
            } else {
                guard.session_minutes.push_back(SessionMinuteBucket {
                    epoch_min: stamp.epoch_min,
                    label: stamp.hh_mm.clone(),
                    tokens: total_tok,
                    saved_tokens: delta.saved_tokens,
                });
                while guard.session_minutes.len() > MAX_SESSION_TREND_POINTS {
                    guard.session_minutes.pop_front();
                }
            }

            let cutoff = stamp.unix_ms.saturating_sub(60_000);
            while guard
                .recent_events
                .front()
                .is_some_and(|(ts, _)| *ts < cutoff)
            {
                guard.recent_events.pop_front();
            }
            guard.recent_events.push_back((stamp.unix_ms, total_tok));
            guard.updated_at_ms = stamp.unix_ms;

            build_snapshot(&guard, &stamp)
        };

        self.dirty.store(true, Ordering::Release);
        self.flush_notify.notify_one();

        let cb_opt = self
            .on_update
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if let Some(cb) = cb_opt {
            cb(snapshot.clone());
        }

        snapshot
    }

    pub fn snapshot(&self) -> TokenStatsSnapshot {
        self.snapshot_at(&current_local_stamp())
    }

    pub fn snapshot_at(&self, stamp: &LocalStamp) -> TokenStatsSnapshot {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let cutoff = stamp.unix_ms.saturating_sub(60_000);
        while guard
            .recent_events
            .front()
            .is_some_and(|(ts, _)| *ts < cutoff)
        {
            guard.recent_events.pop_front();
        }
        build_snapshot(&guard, stamp)
    }

    pub fn live_rate_tok_per_min(&self) -> u64 {
        let cutoff = crate::infra::time::now_unix_ms().saturating_sub(60_000);
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        while guard
            .recent_events
            .front()
            .is_some_and(|(ts, _)| *ts < cutoff)
        {
            guard.recent_events.pop_front();
        }
        guard
            .recent_events
            .iter()
            .fold(0u64, |acc, (_, t)| acc.saturating_add(*t))
    }

    pub async fn wait_dirty(&self) {
        self.flush_notify.notified().await;
    }

    pub fn flush_if_dirty(&self) -> Result<(), AppError> {
        let Some(ref path) = self.file_path else {
            self.dirty.store(false, Ordering::Release);
            return Ok(());
        };
        if !self.dirty.swap(false, Ordering::AcqRel) {
            return Ok(());
        }

        let disk_clone = {
            let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            guard.disk.clone()
        };

        let bytes = match serde_json::to_vec(&disk_clone) {
            Ok(b) => b,
            Err(e) => {
                self.dirty.store(true, Ordering::Release);
                return Err(AppError::from(e));
            }
        };

        if let Err(e) = crate::config::atomic_write_bytes(path, &bytes) {
            self.dirty.store(true, Ordering::Release);
            return Err(e);
        }
        Ok(())
    }

    pub fn has_recent_events(&self) -> bool {
        !self
            .inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .recent_events
            .is_empty()
    }

    pub fn spawn_flush_loop(self: Arc<Self>) {
        tauri::async_runtime::spawn(async move {
            loop {
                if self.has_recent_events() {
                    tokio::select! {
                        _ = self.wait_dirty() => {
                            tokio::time::sleep(Duration::from_millis(500)).await;
                            let engine = Arc::clone(&self);
                            let _ = tokio::task::spawn_blocking(move || engine.flush_if_dirty()).await;
                        }
                        _ = tokio::time::sleep(Duration::from_secs(15)) => {
                            // Prune expired >60s sliding-window events and notify UI so live tok/m & orb smoothly cool down when idle
                            let snap = self.snapshot();
                            let cb_opt = self
                                .on_update
                                .read()
                                .unwrap_or_else(|p| p.into_inner())
                                .clone();
                            if let Some(cb) = cb_opt {
                                cb(snap);
                            }
                        }
                    }
                } else {
                    // Zero active recent events: block indefinitely with 0% idle CPU
                    self.wait_dirty().await;
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    let engine = Arc::clone(&self);
                    let _ = tokio::task::spawn_blocking(move || engine.flush_if_dirty()).await;
                }
            }
        });
    }
}

fn build_snapshot(inner: &TokenStatsInner, stamp: &LocalStamp) -> TokenStatsSnapshot {
    let session_trend: Vec<TokenTrendPoint> = inner
        .session_minutes
        .iter()
        .map(|b| TokenTrendPoint {
            label: b.label.clone(),
            tokens: b.tokens,
            saved_tokens: b.saved_tokens,
        })
        .collect();
    let session = inner.session.to_scope_stats(session_trend);

    let today = if let Some(bucket) = inner.disk.daily.iter().find(|b| b.date == stamp.date) {
        let trend: Vec<TokenTrendPoint> = (0..24)
            .map(|h| {
                let hb = bucket.hours.get(h);
                TokenTrendPoint {
                    label: format!("{:02}", h),
                    tokens: hb.map(|x| x.tokens).unwrap_or(0),
                    saved_tokens: hb.map(|x| x.saved_tokens).unwrap_or(0),
                }
            })
            .collect();
        bucket.scope.to_scope_stats(trend)
    } else {
        let trend = (0..24)
            .map(|h| TokenTrendPoint {
                label: format!("{:02}", h),
                tokens: 0,
                saved_tokens: 0,
            })
            .collect();
        ScopeAccumulator::default().to_scope_stats(trend)
    };

    let trend_skip = inner.disk.daily.len().saturating_sub(MAX_TOTAL_TREND_DAYS);
    let total_trend: Vec<TokenTrendPoint> = inner
        .disk
        .daily
        .iter()
        .skip(trend_skip)
        .map(|b| {
            let label = if b.date.len() >= 10 && b.date.is_char_boundary(5) && b.date.is_char_boundary(10) {
                b.date[5..10].to_string()
            } else {
                b.date.clone()
            };
            TokenTrendPoint {
                label,
                tokens: b.scope.total_tokens(),
                saved_tokens: b.scope.saved_tokens,
            }
        })
        .collect();
    let total = inner.disk.total.to_scope_stats(total_trend);

    let daily_by_epoch: HashMap<i64, &DailyBucket> = inner
        .disk
        .daily
        .iter()
        .map(|b| (b.epoch_days, b))
        .collect();
    let start_day = stamp.epoch_days - (MAX_DAILY_BUCKETS as i64 - 1);
    let heatmap: Vec<TokenHeatmapDay> = (0..MAX_DAILY_BUCKETS as i64)
        .map(|offset| {
            let day = start_day + offset;
            let (y, m, d) = civil_from_days(day);
            let weekday = (day + 4).rem_euclid(7) as u8;
            if let Some(b) = daily_by_epoch.get(&day) {
                TokenHeatmapDay {
                    date: b.date.clone(),
                    tokens: b.scope.total_tokens(),
                    saved_tokens: b.scope.saved_tokens,
                    calls: b.scope.call_count,
                    weekday,
                }
            } else {
                TokenHeatmapDay {
                    date: format!("{:04}-{:02}-{:02}", y, m, d),
                    tokens: 0,
                    saved_tokens: 0,
                    calls: 0,
                    weekday,
                }
            }
        })
        .collect();

    let recent_sum: u64 = inner
        .recent_events
        .iter()
        .fold(0u64, |acc, (_, t)| acc.saturating_add(*t));
    TokenStatsSnapshot {
        session,
        today,
        total,
        heatmap,
        rate_tok_per_min: recent_sum as f64,
        updated_at_ms: inner.updated_at_ms,
    }
}

pub fn estimate_tokens(text: &str) -> u64 {
    if text.is_empty() {
        return 0;
    }
    let mut milli_tokens: u64 = 0;
    for ch in text.chars() {
        let weight = if is_cjk(ch) {
            1400
        } else if ch.is_ascii_alphanumeric() {
            250
        } else if ch.is_ascii() {
            if ch == '\n' {
                350
            } else if ch.is_ascii_whitespace() {
                150
            } else {
                500
            }
        } else {
            1000
        };
        milli_tokens = milli_tokens.saturating_add(weight);
    }
    milli_tokens.div_ceil(1000)
}

fn is_cjk(ch: char) -> bool {
    matches!(
        ch,
        '\u{4E00}'..='\u{9FFF}'
            | '\u{3400}'..='\u{4DBF}'
            | '\u{20000}'..='\u{2A6DF}'
            | '\u{3000}'..='\u{30FF}'
            | '\u{AC00}'..='\u{D7AF}'
            | '\u{FF00}'..='\u{FFEF}'
    )
}

pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let m_i = m as i64;
    let d_i = d as i64;
    let y_adj = y - if m_i <= 2 { 1 } else { 0 };
    let era = if y_adj >= 0 { y_adj } else { y_adj - 399 } / 400;
    let yoe = y_adj - era * 400;
    let doy = (153 * (m_i + if m_i > 2 { -3 } else { 9 }) + 2) / 5 + d_i - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m as u32, d as u32)
}

pub fn local_stamp_from_parts(
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    unix_ms: u64,
) -> LocalStamp {
    let epoch_days = days_from_civil(year, month, day);
    let date = format!("{:04}-{:02}-{:02}", year, month, day);
    let h = (hour as usize).min(23);
    let m = minute.min(59);
    let epoch_min = (epoch_days.max(0) as u64) * 1440 + (h as u64) * 60 + (m as u64);
    LocalStamp {
        date,
        epoch_days,
        hour: h,
        epoch_min,
        hh_mm: format!("{:02}:{:02}", h, m),
        unix_ms,
    }
}

pub fn current_local_stamp() -> LocalStamp {
    let unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    #[cfg(windows)]
    {
        use windows::Win32::Foundation::SYSTEMTIME;
        extern "system" {
            fn GetLocalTime(lpSystemTime: *mut SYSTEMTIME);
        }
        let mut st = SYSTEMTIME::default();
        unsafe {
            GetLocalTime(&mut st);
        }
        return local_stamp_from_parts(
            st.wYear as i64,
            st.wMonth as u32,
            st.wDay as u32,
            st.wHour as u32,
            st.wMinute as u32,
            unix_ms,
        );
    }

    #[cfg(unix)]
    {
        let seconds = (unix_ms / 1000) as libc::time_t;
        let mut local = std::mem::MaybeUninit::<libc::tm>::uninit();
        if !unsafe { libc::localtime_r(&seconds, local.as_mut_ptr()) }.is_null() {
            let local = unsafe { local.assume_init() };
            return local_stamp_from_parts(
                i64::from(local.tm_year) + 1900,
                (local.tm_mon + 1) as u32,
                local.tm_mday as u32,
                local.tm_hour as u32,
                local.tm_min as u32,
                unix_ms,
            );
        }
    }

    #[cfg(not(windows))]
    {
        let secs = (unix_ms / 1000) as i64;
        let days = secs.div_euclid(86400);
        let rem = secs.rem_euclid(86400);
        let (y, m, d) = civil_from_days(days);
        let hour = (rem / 3600) as u32;
        let minute = ((rem % 3600) / 60) as u32;
        local_stamp_from_parts(y, m, d, hour, minute, unix_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

    #[test]
    fn estimate_tokens_handles_empty_ascii_code_and_cjk() {
        assert_eq!(estimate_tokens(""), 0);
        let ascii = estimate_tokens("hello world from rust");
        assert!((4..=8).contains(&ascii), "ascii={}", ascii);

        let code = estimate_tokens("fn main() { println!(\"ok\"); }");
        assert!(code >= 8, "code={}", code);

        let cjk = estimate_tokens("智枢悬浮球本地工作区规则校验");
        assert!((14..=24).contains(&cjk), "cjk={}", cjk);
    }

    #[test]
    fn civil_date_roundtrip_and_30_day_pruning() {
        for (y, m, d) in [(1970, 1, 1), (2024, 2, 29), (2026, 11, 26), (2026, 12, 31)] {
            let days = days_from_civil(y, m, d);
            assert_eq!(civil_from_days(days), (y, m, d));
        }

        let dir = tempfile::tempdir().unwrap();
        let stats_path = dir.path().join("token_stats.json");
        let engine = TokenStatsEngine::new(Some(stats_path.clone())).unwrap();

        // Record across 35 consecutive days starting from 2026-10-01
        let base_day = days_from_civil(2026, 10, 1);
        for offset in 0..35i64 {
            let (y, m, d) = civil_from_days(base_day + offset);
            let stamp = local_stamp_from_parts(y, m, d, 10, 0, (offset as u64 + 1) * 1000);
            engine.record_tool_call_at(
                "read_file",
                TokenDelta {
                    read_context: 100,
                    cmd_output: 0,
                    tool_args: 10,
                    saved_tokens: 20,
                },
                stamp,
            );
        }

        let last_stamp = {
            let (y, m, d) = civil_from_days(base_day + 34);
            local_stamp_from_parts(y, m, d, 10, 5, 40_000)
        };
        let snap = engine.snapshot_at(&last_stamp);
        assert!(snap.total.trend.len() <= 30);
        assert_eq!(snap.total.trend.len(), 30);
        // Total accumulator retains all 35 calls even after daily bucket pruning
        assert_eq!(snap.total.call_count, 35);
        assert_eq!(snap.total.read_context, 3500);
        assert_eq!(snap.total.saved_tokens, 700);
        // Today only has day 34
        assert_eq!(snap.today.call_count, 1);
        assert_eq!(snap.today.trend.len(), 24);
        assert_eq!(snap.today.trend[10].tokens, 110);
        assert_eq!(snap.today.trend[10].saved_tokens, 20);
    }

    #[test]
    fn scopes_splits_ranking_etag_saved_rate_and_json_persistence() {
        let dir = tempfile::tempdir().unwrap();
        let stats_path = dir.path().join("token_stats.json");

        {
            let engine = TokenStatsEngine::new(Some(stats_path.clone())).unwrap();
            let t1 = local_stamp_from_parts(2026, 11, 26, 14, 10, 100_000);
            let t2 = local_stamp_from_parts(2026, 11, 26, 14, 10, 120_000);
            let t3 = local_stamp_from_parts(2026, 11, 26, 14, 11, 130_000);

            engine.record_tool_call_at(
                "read_file",
                TokenDelta {
                    read_context: 400,
                    cmd_output: 0,
                    tool_args: 20,
                    saved_tokens: 0,
                },
                t1,
            );
            engine.record_tool_call_at(
                "read_file",
                TokenDelta {
                    read_context: 15,
                    cmd_output: 0,
                    tool_args: 15,
                    saved_tokens: 400,
                },
                t2,
            );
            let snap = engine.record_tool_call_at(
                "run_command",
                TokenDelta {
                    read_context: 0,
                    cmd_output: 150,
                    tool_args: 50,
                    saved_tokens: 0,
                },
                t3,
            );

            assert_eq!(snap.session.read_context, 415);
            assert_eq!(snap.session.cmd_output, 150);
            assert_eq!(snap.session.tool_args, 85);
            assert_eq!(snap.session.total_tokens, 650);
            assert_eq!(snap.session.saved_tokens, 400);
            assert_eq!(snap.session.call_count, 3);
            assert_eq!(snap.session.tools[0].name, "read_file");
            assert_eq!(snap.session.tools[0].calls, 2);
            assert_eq!(snap.session.tools[0].tokens, 450);
            assert_eq!(snap.session.tools[0].saved_tokens, 400);
            assert_eq!(snap.session.tools[0].read_context, 415);
            assert_eq!(snap.session.tools[0].tool_args, 35);
            assert_eq!(snap.session.tools[1].name, "run_command");
            assert_eq!(snap.session.tools[1].cmd_output, 150);
            assert_eq!(snap.heatmap.len(), MAX_DAILY_BUCKETS);
            assert_eq!(snap.heatmap.last().unwrap().date, "2026-11-26");
            assert_eq!(snap.heatmap.last().unwrap().tokens, 650);
            assert_eq!(snap.heatmap.last().unwrap().calls, 3);
            let share_sum: f64 = snap.session.tools.iter().map(|t| t.share).sum();
            assert!((share_sum - 1.0).abs() < 1e-6);
            assert_eq!(snap.session.trend.len(), 2);
            assert_eq!(snap.session.trend[0].label, "14:10");
            assert_eq!(snap.session.trend[1].label, "14:11");
            assert_eq!(snap.rate_tok_per_min, 650.0);

            engine.flush_if_dirty().unwrap();
        }

        // Reload from disk: session resets to 0, today/total persist
        let reloaded = TokenStatsEngine::new(Some(stats_path.clone())).unwrap();
        let day_stamp = local_stamp_from_parts(2026, 11, 26, 15, 0, 500_000);
        let snap = reloaded.snapshot_at(&day_stamp);
        assert_eq!(snap.session.total_tokens, 0);
        assert_eq!(snap.today.total_tokens, 650);
        assert_eq!(snap.today.saved_tokens, 400);
        assert_eq!(snap.total.total_tokens, 650);
        assert_eq!(snap.total.saved_tokens, 400);

        // Midnight rollover: next day resets today, preserves total
        let next_day = local_stamp_from_parts(2026, 11, 27, 0, 5, 900_000);
        let next_snap = reloaded.snapshot_at(&next_day);
        assert_eq!(next_snap.today.total_tokens, 0);
        assert_eq!(next_snap.total.total_tokens, 650);
        assert_eq!(next_snap.total.saved_tokens, 400);

        // Corrupt JSON recovers gracefully to empty
        std::fs::write(&stats_path, b"{not-valid-json").unwrap();
        let recovered = TokenStatsEngine::load_or_init(Some(stats_path));
        assert_eq!(recovered.snapshot().total.total_tokens, 0);
    }

    #[test]
    fn update_callback_invoked_without_holding_lock() {
        let engine = Arc::new(TokenStatsEngine::new_in_memory());
        let engine_cb = Arc::clone(&engine);
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_cb = Arc::clone(&hits);

        engine.set_update_callback(Arc::new(move |_snap| {
            // Re-entering engine.snapshot() inside callback must NOT deadlock
            let inner_snap = engine_cb.snapshot();
            assert_eq!(inner_snap.session.call_count, 1);
            hits_cb.fetch_add(1, AtomicOrdering::SeqCst);
        }));

        engine.record_tool_call(
            "workspace_info",
            TokenDelta {
                read_context: 42,
                ..Default::default()
            },
        );
        assert_eq!(hits.load(AtomicOrdering::SeqCst), 1);
    }

    #[test]
    fn recent_rate_sum_saturates_without_u64_overflow_panic() {
        let engine = TokenStatsEngine::new_in_memory();
        let t1 = local_stamp_from_parts(2026, 11, 26, 14, 10, 100_000);
        let t2 = local_stamp_from_parts(2026, 11, 26, 14, 10, 105_000);
        engine.record_tool_call_at(
            "read_file",
            TokenDelta {
                read_context: u64::MAX - 5,
                cmd_output: 0,
                tool_args: 0,
                saved_tokens: 0,
            },
            t1,
        );
        let snap = engine.record_tool_call_at(
            "read_file",
            TokenDelta {
                read_context: 100,
                cmd_output: 0,
                tool_args: 0,
                saved_tokens: 0,
            },
            t2,
        );
        assert_eq!(snap.rate_tok_per_min, u64::MAX as f64);
    }
}
