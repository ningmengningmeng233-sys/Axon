//! Zero-overhead background AI task completion watchdog.
//!
//! Uses Windows kernel `ReadDirectoryChangesW` (0.00% idle CPU, reads only last 4KB tail
//! on active `.jsonl` writes) + in-process MCP bridge activity hooks + a 4-gate
//! anti-false-positive state machine (min duration, semantic tail check, foreground-window
//! suppression, and per-tool cooldown).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const TAIL_READ_BYTES: u64 = 4096;
const MIN_ARM_DURATION_MS: u64 = 45_000;
const MIN_ARM_EVENTS: u32 = 2;
const TURN_DONE_DEBOUNCE_MS: u64 = 8_000;
const GENERIC_QUIET_DEBOUNCE_MS: u64 = 90_000;
const STALE_TOOL_GC_MS: u64 = 600_000;
const PER_TOOL_COOLDOWN_MS: u64 = 120_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskCompletedEvent {
    pub tool_id: String,
    pub tool_label: String,
    pub duration_secs: u64,
    pub summary: String,
    pub play_sound: bool,
    pub completed_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveTrafficPulse {
    pub tool_id: String,
    pub delta_tokens: u64,
    pub est_rate_tok_per_min: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TailSignal {
    TurnDone,
    ToolRunning,
    Activity,
}

#[derive(Debug, Clone)]
struct TrackedSession {
    tool_id: String,
    first_seen_ms: u64,
    last_activity_ms: u64,
    event_count: u32,
    armed: bool,
    last_signal: TailSignal,
}

#[derive(Debug, Default)]
pub struct WatchdogTracker {
    sessions: HashMap<String, TrackedSession>,
    last_notified_by_tool: HashMap<String, u64>,
}

pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn tool_display_label(tool_id: &str) -> &'static str {
    match tool_id {
        "claude" => "Claude Code",
        "antigravity" => "Antigravity",
        "commandcode" => "Command Code",
        "codex" => "Codex",
        "zcode" => "ZCode",
        "mcp" => "云电脑 AI",
        _ => "AI 助手",
    }
}

pub fn format_duration_short(secs: u64) -> String {
    if secs < 60 {
        format!("{}秒", secs.max(1))
    } else {
        let mins = secs / 60;
        let rem = secs % 60;
        if rem == 0 {
            format!("{}分", mins)
        } else {
            format!("{}分{}秒", mins, rem)
        }
    }
}

/// Classify the last ~4KB tail of an AI tool's session `.jsonl` file into a semantic turn state.
pub fn classify_session_tail(tool_id: &str, tail: &str) -> TailSignal {
    let lines: Vec<Value> = tail
        .lines()
        .rev()
        .filter(|l| !l.trim().is_empty())
        .take(6)
        .filter_map(|l| serde_json::from_slice::<Value>(l.as_bytes()).ok())
        .collect();
    if lines.is_empty() {
        return TailSignal::Activity;
    }

    match tool_id {
        "claude" => {
            for v in &lines {
                let typ = v.get("type").and_then(Value::as_str).unwrap_or("");
                if matches!(typ, "cost-state" | "last-prompt") {
                    return TailSignal::TurnDone;
                }
                let stop = v
                    .get("message")
                    .and_then(|m| m.get("stop_reason"))
                    .or_else(|| v.get("stop_reason"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if matches!(stop, "end_turn" | "stop_sequence") {
                    return TailSignal::TurnDone;
                }
                if stop == "tool_use" || matches!(typ, "tool_use" | "tool_result") {
                    return TailSignal::ToolRunning;
                }
            }
            TailSignal::Activity
        }
        "codex" => {
            for v in &lines {
                let sub = v
                    .get("payload")
                    .and_then(|p| p.get("type"))
                    .or_else(|| v.get("type"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if matches!(sub, "task_complete" | "turn_aborted") {
                    return TailSignal::TurnDone;
                }
                if matches!(sub, "function_call" | "custom_tool_call" | "function_call_output") {
                    return TailSignal::ToolRunning;
                }
            }
            TailSignal::Activity
        }
        "commandcode" => {
            if let Some(last) = lines.first() {
                let typ = last.get("type").and_then(Value::as_str).unwrap_or("");
                let role = last
                    .get("message")
                    .and_then(|m| m.get("role"))
                    .or_else(|| last.get("role"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if typ == "message" && role == "assistant" {
                    let msg = last.get("message").unwrap_or(last);
                    let has_tools = msg
                        .get("tool_calls")
                        .and_then(Value::as_array)
                        .map(|a| !a.is_empty())
                        .unwrap_or(false)
                        || msg
                            .get("content")
                            .and_then(Value::as_array)
                            .map(|arr| {
                                arr.iter().any(|item| {
                                    matches!(
                                        item.get("type").and_then(Value::as_str),
                                        Some("tool_use" | "tool_call")
                                    )
                                })
                            })
                            .unwrap_or(false);
                    return if has_tools {
                        TailSignal::ToolRunning
                    } else {
                        TailSignal::TurnDone
                    };
                }
                if role == "tool" || role == "user" {
                    return TailSignal::ToolRunning;
                }
            }
            TailSignal::Activity
        }
        "antigravity" => {
            if let Some(last) = lines.first() {
                let status = last.get("status").and_then(Value::as_str).unwrap_or("");
                let typ = last.get("type").and_then(Value::as_str).unwrap_or("");
                let upper_t = typ.to_ascii_uppercase();
                let has_tool_calls = last
                    .get("tool_calls")
                    .and_then(Value::as_array)
                    .map(|a| !a.is_empty())
                    .unwrap_or(false);
                if status.eq_ignore_ascii_case("RUNNING")
                    || status.eq_ignore_ascii_case("PENDING")
                    || has_tool_calls
                    || matches!(upper_t.as_str(), "GENERIC" | "USER_INPUT" | "CHECKPOINT")
                    || upper_t.contains("TOOL")
                    || upper_t.contains("COMMAND")
                {
                    return TailSignal::ToolRunning;
                }
                let has_text = last
                    .get("content")
                    .and_then(Value::as_str)
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(false);
                if (status.eq_ignore_ascii_case("DONE") || status.eq_ignore_ascii_case("COMPLETED"))
                    && has_text
                    && (upper_t == "PLANNER_RESPONSE"
                        || upper_t.contains("NOTIFY")
                        || upper_t.contains("ASSISTANT"))
                {
                    return TailSignal::TurnDone;
                }
            }
            TailSignal::ToolRunning
        }
        _ => TailSignal::Activity,
    }
}

impl WatchdogTracker {
    pub fn has_active_sessions(&self) -> bool {
        !self.sessions.is_empty()
    }

    pub fn record_event(&mut self, tool_id: &str, session_key: &str, signal: TailSignal, now_ms: u64) {
        let key = format!("{}:{}", tool_id, session_key);
        let entry = self.sessions.entry(key).or_insert_with(|| TrackedSession {
            tool_id: tool_id.to_string(),
            first_seen_ms: now_ms,
            last_activity_ms: now_ms,
            event_count: 0,
            armed: false,
            last_signal: signal,
        });
        entry.last_activity_ms = now_ms;
        entry.event_count = entry.event_count.saturating_add(1);
        entry.last_signal = signal;
        if !entry.armed
            && now_ms.saturating_sub(entry.first_seen_ms) >= MIN_ARM_DURATION_MS
            && entry.event_count >= MIN_ARM_EVENTS
        {
            entry.armed = true;
        }
    }

    pub fn record_mcp_activity(&mut self, now_ms: u64, active_jobs: usize, _tool_name: &str) {
        let signal = if active_jobs > 0 {
            TailSignal::ToolRunning
        } else {
            TailSignal::Activity
        };
        self.record_event("mcp", "bridge", signal, now_ms);
    }

    pub fn poll_completions(&mut self, now_ms: u64, play_sound: bool) -> Vec<TaskCompletedEvent> {
        let mut completed = Vec::new();
        let mut to_remove = Vec::new();

        for (key, sess) in &self.sessions {
            let idle_ms = now_ms.saturating_sub(sess.last_activity_ms);
            if !sess.armed {
                if idle_ms >= GENERIC_QUIET_DEBOUNCE_MS {
                    to_remove.push(key.clone());
                }
                continue;
            }
            let ready = match sess.last_signal {
                TailSignal::TurnDone => idle_ms >= TURN_DONE_DEBOUNCE_MS,
                TailSignal::ToolRunning => {
                    if idle_ms >= STALE_TOOL_GC_MS {
                        to_remove.push(key.clone());
                    }
                    false
                }
                TailSignal::Activity => idle_ms >= GENERIC_QUIET_DEBOUNCE_MS,
            };
            if ready {
                to_remove.push(key.clone());
                let last_notified = self
                    .last_notified_by_tool
                    .get(&sess.tool_id)
                    .copied()
                    .unwrap_or(0);
                if now_ms.saturating_sub(last_notified) < PER_TOOL_COOLDOWN_MS {
                    continue;
                }
                let dur_secs = sess
                    .last_activity_ms
                    .saturating_sub(sess.first_seen_ms)
                    .div_ceil(1000)
                    .max(1);
                let label = tool_display_label(&sess.tool_id).to_string();
                let summary = format!("{} 已完成 · 耗时 {}", label, format_duration_short(dur_secs));
                self.last_notified_by_tool
                    .insert(sess.tool_id.clone(), now_ms);
                completed.push(TaskCompletedEvent {
                    tool_id: sess.tool_id.clone(),
                    tool_label: label,
                    duration_secs: dur_secs,
                    summary,
                    play_sound,
                    completed_at_ms: now_ms,
                });
            }
        }

        for k in to_remove {
            self.sessions.remove(&k);
        }
        completed
    }
}

pub fn is_foreground_matching_tool(tool_id: &str, fg: Option<&(String, String)>) -> bool {
    let Some((exe, title)) = fg else {
        return false;
    };
    match tool_id {
        "antigravity" => {
            exe.contains("antigravity")
                || title.contains("antigravity")
                || exe.contains("agy")
                || title.contains("agy lab")
        }
        "zcode" => exe.contains("zcode") || title.contains("zcode"),
        "claude" => {
            exe.contains("claude")
                || title.contains("claude")
                || (is_terminal_exe(exe) && title.contains("claude"))
        }
        "codex" => title.contains("codex"),
        "commandcode" => {
            title.contains("command code") || crate::ext::matches_private_commandcode_title(title)
        }
        _ => false,
    }
}

fn is_terminal_exe(exe: &str) -> bool {
    matches!(
        exe,
        "windowsterminal.exe" | "cmd.exe" | "powershell.exe" | "pwsh.exe" | "wezterm-gui.exe"
    )
}

fn read_tail_4kb(path: &Path) -> Option<String> {
    let mut f = File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let start = len.saturating_sub(TAIL_READ_BYTES);
    let _ = f.seek(SeekFrom::Start(start));
    let mut buf = Vec::with_capacity((len - start) as usize);
    f.read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// Estimate token activity from the tail of an active AI tool `.jsonl` session log.
pub fn extract_tail_tokens(tail: &str) -> u64 {
    let mut found: u64 = 0;
    for line in tail.lines().rev().filter(|l| !l.trim().is_empty()).take(3) {
        if let Ok(v) = serde_json::from_slice::<Value>(line.as_bytes()) {
            let direct = v.get("input_tokens").and_then(Value::as_u64).unwrap_or(0)
                + v.get("output_tokens").and_then(Value::as_u64).unwrap_or(0)
                + v.get("cache_read_tokens").and_then(Value::as_u64).unwrap_or(0);
            let nested = v
                .get("usage")
                .or_else(|| v.get("message").and_then(|m| m.get("usage")))
                .or_else(|| v.get("payload").and_then(|p| p.get("info")).and_then(|i| i.get("last_token_usage")))
                .map(|u| {
                    let parts = u.get("input_tokens").and_then(Value::as_u64).unwrap_or(0)
                        + u.get("output_tokens").and_then(Value::as_u64).unwrap_or(0)
                        + u.get("cache_read_input_tokens").and_then(Value::as_u64).unwrap_or(0)
                        + u.get("cache_read_tokens").and_then(Value::as_u64).unwrap_or(0);
                    let total = u.get("total_tokens").and_then(Value::as_u64).unwrap_or(0);
                    parts.max(total)
                })
                .unwrap_or(0);
            let best = direct.max(nested);
            if best > 0 {
                found = found.max(best);
                break;
            }
        }
    }
    if found > 0 {
        found.clamp(1_200, 3_000_000)
    } else {
        ((tail.len() as u64).saturating_mul(6)).clamp(2_400, 48_000)
    }
}

pub struct TaskWatchdog {
    enabled: AtomicBool,
    sound: AtomicBool,
    stop: AtomicBool,
    last_pulse_ms: AtomicU64,
    live_rate_tok_per_min: AtomicU64,
    tracker: Mutex<WatchdogTracker>,
}

impl TaskWatchdog {
    pub fn new(enabled: bool, sound: bool) -> Self {
        Self {
            enabled: AtomicBool::new(enabled),
            sound: AtomicBool::new(sound),
            stop: AtomicBool::new(false),
            last_pulse_ms: AtomicU64::new(0),
            live_rate_tok_per_min: AtomicU64::new(0),
            tracker: Mutex::new(WatchdogTracker::default()),
        }
    }

    pub fn live_rate_tok_per_min(&self) -> u64 {
        let last = self.last_pulse_ms.load(Ordering::Relaxed);
        if last == 0 || now_unix_ms().saturating_sub(last) > 25_000 {
            0
        } else {
            self.live_rate_tok_per_min.load(Ordering::Relaxed)
        }
    }

    pub(crate) fn note_live_pulse(&self, delta_tokens: u64) -> Option<u64> {
        let now = now_unix_ms();
        let prev = self.last_pulse_ms.load(Ordering::Relaxed);
        if now.saturating_sub(prev) < 600 {
            return None;
        }
        let gap_ms = if prev == 0 { 6_000 } else { now.saturating_sub(prev).clamp(800, 30_000) };
        let inst_rate = (delta_tokens.saturating_mul(60_000) / gap_ms).clamp(3_000, 3_500_000);
        let prev_rate = if now.saturating_sub(prev) > 25_000 {
            0
        } else {
            self.live_rate_tok_per_min.load(Ordering::Relaxed)
        };
        let smoothed = if prev_rate == 0 {
            inst_rate
        } else {
            (prev_rate.saturating_mul(45) + inst_rate.saturating_mul(55)) / 100
        };
        self.last_pulse_ms.store(now, Ordering::Relaxed);
        self.live_rate_tok_per_min.store(smoothed, Ordering::Relaxed);
        Some(smoothed)
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
        if !enabled {
            self.last_pulse_ms.store(0, Ordering::Relaxed);
            self.live_rate_tok_per_min.store(0, Ordering::Relaxed);
            let mut tr = self.tracker.lock().unwrap_or_else(|p| p.into_inner());
            tr.sessions.clear();
        }
    }

    pub fn set_sound(&self, sound: bool) {
        self.sound.store(sound, Ordering::Relaxed);
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub fn is_sound(&self) -> bool {
        self.sound.load(Ordering::Relaxed)
    }

    pub fn record_mcp_activity(&self, active_jobs: usize, tool_name: &str) {
        if !self.is_enabled() {
            return;
        }
        let mut tr = self.tracker.lock().unwrap_or_else(|p| p.into_inner());
        tr.record_mcp_activity(now_unix_ms(), active_jobs, tool_name);
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn start<F, P>(self: &Arc<Self>, on_complete: F, on_pulse: P)
    where
        F: Fn(TaskCompletedEvent) + Send + Sync + 'static,
        P: Fn(LiveTrafficPulse) + Send + Sync + 'static,
    {
        let pulse_cb = Arc::new(on_pulse);
        #[cfg(windows)]
        {
            for (tool_id, dir) in discover_watch_roots() {
                let wd = Arc::clone(self);
                let pcb = Arc::clone(&pulse_cb);
                let _ = std::thread::Builder::new()
                    .name(format!("axon-watch-{}", tool_id))
                    .spawn(move || watch_directory_win32(&wd, tool_id, dir, pcb));
            }
        }
        #[cfg(not(windows))]
        let _ = pulse_cb;

        let wd_poll = Arc::clone(self);
        let cb = Arc::new(on_complete);
        tauri::async_runtime::spawn(async move {
            loop {
                if wd_poll.stop.load(Ordering::Relaxed) {
                    break;
                }
                let has_active = {
                    let tr = wd_poll.tracker.lock().unwrap_or_else(|p| p.into_inner());
                    tr.has_active_sessions()
                };
                tokio::time::sleep(Duration::from_secs(if has_active { 1 } else { 4 })).await;
                if !wd_poll.is_enabled() {
                    continue;
                }
                let events = {
                    let mut tr = wd_poll.tracker.lock().unwrap_or_else(|p| p.into_inner());
                    tr.poll_completions(now_unix_ms(), wd_poll.is_sound())
                };
                if events.is_empty() {
                    continue;
                }
                let fg = crate::platform::foreground_window_info();
                for ev in events {
                    if is_foreground_matching_tool(&ev.tool_id, fg.as_ref()) {
                        continue;
                    }
                    cb(ev);
                }
            }
        });
    }
}

fn resolve_watchdog_home_dir_with(
    userprofile: Option<&std::ffi::OsStr>,
    home: Option<&std::ffi::OsStr>,
    fallback: Option<PathBuf>,
) -> Option<PathBuf> {
    userprofile
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.filter(|v| !v.is_empty()).map(PathBuf::from))
        .or(fallback)
}

#[cfg(windows)]
fn resolve_watchdog_home_dir() -> Option<PathBuf> {
    resolve_watchdog_home_dir_with(
        std::env::var_os("USERPROFILE").as_deref(),
        std::env::var_os("HOME").as_deref(),
        dirs::home_dir(),
    )
}

#[cfg(any(windows, test))]
fn discover_watch_roots_in(
    home: Option<PathBuf>,
    roaming: Option<PathBuf>,
) -> Vec<(&'static str, PathBuf)> {
    let mut out: Vec<(&'static str, PathBuf)> = Vec::new();
    let mut push_if_dir = |id: &'static str, p: PathBuf| {
        if p.is_dir() && !out.iter().any(|(_, existing)| existing == &p) {
            out.push((id, p));
        }
    };
    if let Some(home) = home {
        let candidates: [(&'static str, PathBuf); 7] = [
            ("claude", home.join(".claude").join("projects")),
            ("antigravity", home.join(".gemini").join("antigravity").join("brain")),
            ("antigravity", home.join(".gemini").join("antigravity-ide").join("brain")),
            ("antigravity", home.join(".gemini").join("antigravity-cli").join("brain")),
            ("commandcode", home.join(".commandcode")),
            ("codex", home.join(".codex").join("sessions")),
            ("zcode", home.join(".zcode")),
        ];
        for (id, p) in candidates {
            push_if_dir(id, p);
        }
    }
    if let Some(roaming) = roaming {
        push_if_dir(
            "antigravity",
            roaming.join("AGY Lab").join("gemini").join("agy-lab").join("brain"),
        );
    }
    out
}

#[cfg(windows)]
fn discover_watch_roots() -> Vec<(&'static str, PathBuf)> {
    let roaming = std::env::var_os("APPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(dirs::config_dir);
    discover_watch_roots_in(resolve_watchdog_home_dir(), roaming)
}

#[cfg(windows)]
fn watch_directory_win32<P>(
    wd: &Arc<TaskWatchdog>,
    tool_id: &'static str,
    root: PathBuf,
    on_pulse: Arc<P>,
) where
    P: Fn(LiveTrafficPulse) + Send + Sync + 'static,
{
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, ReadDirectoryChangesW, FILE_ACTION_ADDED, FILE_ACTION_MODIFIED,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_LAST_WRITE,
        FILE_NOTIFY_CHANGE_SIZE, FILE_NOTIFY_INFORMATION, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, OPEN_EXISTING,
    };

    let wide: Vec<u16> = OsStr::new(&root)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let handle = unsafe {
        CreateFileW(
            PCWSTR::from_raw(wide.as_ptr()),
            FILE_LIST_DIRECTORY.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
    };
    let Ok(dir_handle) = handle else { return };
    if dir_handle == INVALID_HANDLE_VALUE {
        return;
    }

    let mut buffer = vec![0u32; 4096];
    let buf_bytes = (buffer.len() * std::mem::size_of::<u32>()) as u32;
    let mut bytes_returned: u32 = 0;

    while !wd.stop.load(Ordering::Relaxed) {
        let ok = unsafe {
            ReadDirectoryChangesW(
                dir_handle,
                buffer.as_mut_ptr() as *mut _,
                buf_bytes,
                true,
                FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_SIZE,
                Some(&mut bytes_returned),
                None,
                None,
            )
        };
        if ok.is_err() || bytes_returned == 0 {
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }

        let valid_bytes = (bytes_returned as usize).min(buf_bytes as usize);
        let raw_ptr = buffer.as_ptr() as *const u8;
        let mut offset = 0usize;
        while offset % 4 == 0
            && offset + std::mem::size_of::<FILE_NOTIFY_INFORMATION>() <= valid_bytes
        {
            let info = unsafe { &*(raw_ptr.add(offset) as *const FILE_NOTIFY_INFORMATION) };
            let name_bytes = info.FileNameLength as usize;
            let name_offset = offset + 12;
            if name_offset + name_bytes > valid_bytes {
                break;
            }
            let name_len = name_bytes / 2;
            let name_ptr = info.FileName.as_ptr();
            let rel_name = unsafe {
                let slice = std::slice::from_raw_parts(name_ptr, name_len);
                String::from_utf16_lossy(slice)
            };

            let rel_low = rel_name.to_ascii_lowercase();
            if matches!(info.Action, FILE_ACTION_MODIFIED | FILE_ACTION_ADDED)
                && rel_low.ends_with(".jsonl")
                && !rel_low.contains("memory-")
                && !rel_low.ends_with(".checkpoints.jsonl")
                && !rel_low.ends_with("transcript_full.jsonl")
                && wd.is_enabled()
            {
                let full_path = root.join(&rel_name);
                if let Some(tail) = read_tail_4kb(&full_path) {
                    let delta_tok = extract_tail_tokens(&tail);
                    if let Some(est_rate) = wd.note_live_pulse(delta_tok) {
                        on_pulse(LiveTrafficPulse {
                            tool_id: tool_id.to_string(),
                            delta_tokens: delta_tok,
                            est_rate_tok_per_min: est_rate,
                        });
                    }
                    let sig = classify_session_tail(tool_id, &tail);
                    let session_key = full_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(&rel_name);
                    let mut tr = wd.tracker.lock().unwrap_or_else(|p| p.into_inner());
                    tr.record_event(tool_id, session_key, sig, now_unix_ms());
                }
            }

            if info.NextEntryOffset == 0 {
                break;
            }
            offset = offset.saturating_add(info.NextEntryOffset as usize);
        }
    }

    unsafe {
        let _ = CloseHandle(dir_handle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_turn_or_burst_under_45s_never_alerts() {
        let mut tr = WatchdogTracker::default();
        tr.record_event("claude", "s1", TailSignal::Activity, 1_000);
        tr.record_event("claude", "s1", TailSignal::Activity, 2_000);
        tr.record_event("claude", "s1", TailSignal::Activity, 3_000);
        tr.record_event("claude", "s1", TailSignal::TurnDone, 10_000);
        assert!(tr.poll_completions(20_000, true).is_empty());
        assert!(tr.poll_completions(120_000, true).is_empty());
    }

    #[test]
    fn claude_tool_use_does_not_prematurely_alert_and_end_turn_alerts_after_8s() {
        let mut tr = WatchdogTracker::default();
        let tool_line = r#"{"type":"assistant","message":{"role":"assistant","stop_reason":"tool_use"}}"#;
        let done_line = r#"{"type":"cost-state","sessionId":"s1","totalCostUSD":0.12}"#;
        assert_eq!(classify_session_tail("claude", tool_line), TailSignal::ToolRunning);
        assert_eq!(classify_session_tail("claude", done_line), TailSignal::TurnDone);

        tr.record_event("claude", "s1", TailSignal::ToolRunning, 1_000);
        tr.record_event("claude", "s1", TailSignal::ToolRunning, 50_000);
        // Even 60s of silence during long cargo build must NOT falsely alert done!
        assert!(tr.poll_completions(110_000, true).is_empty());

        tr.record_event("claude", "s1", TailSignal::TurnDone, 120_000);
        assert!(tr.poll_completions(125_000, true).is_empty());
        let done = tr.poll_completions(128_500, true);
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].tool_id, "claude");
        assert!(done[0].duration_secs >= 119);
    }

    #[test]
    fn antigravity_substeps_never_trigger_done_until_final_text_reply() {
        let tool_step = r#"{"type":"PLANNER_RESPONSE","status":"DONE","tool_calls":[{"name":"run_command"}]}"#;
        let generic_res = r#"{"type":"GENERIC","status":"DONE","content":"ok"}"#;
        let final_reply = r#"{"type":"PLANNER_RESPONSE","status":"DONE","content":"已全部完成"}"#;
        assert_eq!(classify_session_tail("antigravity", tool_step), TailSignal::ToolRunning);
        assert_eq!(classify_session_tail("antigravity", generic_res), TailSignal::ToolRunning);
        assert_eq!(classify_session_tail("antigravity", final_reply), TailSignal::TurnDone);
    }

    #[test]
    fn mcp_single_tool_finish_waits_for_long_quiet_instead_of_spamming() {
        let mut tr = WatchdogTracker::default();
        tr.record_mcp_activity(1_000, 1, "run_command");
        tr.record_mcp_activity(50_000, 1, "read_file");
        tr.record_mcp_activity(55_000, 0, "run_command");
        // Must NOT fire 3s or 30s after a single MCP tool call returns
        assert!(tr.poll_completions(60_000, false).is_empty());
        assert!(tr.poll_completions(100_000, false).is_empty());
        // Fires only after 90s of complete bridge quiet
        let events = tr.poll_completions(146_000, false);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].tool_id, "mcp");
    }

    #[test]
    fn set_enabled_false_clears_live_pulse_and_rate() {
        let wd = TaskWatchdog::new(true, false);
        assert!(wd.note_live_pulse(24_000).is_some());
        assert!(wd.live_rate_tok_per_min() > 0);
        wd.set_enabled(false);
        assert!(!wd.is_enabled());
        assert_eq!(wd.live_rate_tok_per_min(), 0);
    }

    #[test]
    fn resolve_watchdog_home_dir_prefers_sandbox_env_over_fallback() {
        use std::ffi::OsStr;
        let sb = OsStr::new(r"C:\sandbox_user");
        let hm = OsStr::new(r"C:\unix_home");
        let fb = Some(PathBuf::from(r"C:\real_host_user"));
        assert_eq!(
            resolve_watchdog_home_dir_with(Some(sb), Some(hm), fb.clone()),
            Some(PathBuf::from(r"C:\sandbox_user"))
        );
        assert_eq!(
            resolve_watchdog_home_dir_with(Some(OsStr::new("")), Some(hm), fb.clone()),
            Some(PathBuf::from(r"C:\unix_home"))
        );
        assert_eq!(
            resolve_watchdog_home_dir_with(None, Some(OsStr::new("")), fb.clone()),
            fb
        );
    }

    #[test]
    fn discover_watch_roots_includes_agy_lab_roaming_brain() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let roaming = dir.path().join("roaming");
        let agy_brain = roaming
            .join("AGY Lab")
            .join("gemini")
            .join("agy-lab")
            .join("brain");
        let claude_projects = home.join(".claude").join("projects");
        std::fs::create_dir_all(&agy_brain).unwrap();
        std::fs::create_dir_all(&claude_projects).unwrap();

        let roots = discover_watch_roots_in(Some(home), Some(roaming));
        assert!(roots.iter().any(|(id, p)| *id == "antigravity" && p == &agy_brain));
        assert!(roots.iter().any(|(id, p)| *id == "claude" && p == &claude_projects));
    }
}
