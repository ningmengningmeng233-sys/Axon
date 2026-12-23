use crate::config::atomic_write_bytes;
use crate::diagnostics::scrub_user_paths;
use crate::AppError;
use serde::{Deserialize, Serialize};
use std::fs;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_CRASH_EXCERPT_BYTES: usize = 8 * 1024;
const CRASH_JSON_FILE: &str = "last_crash.json";
const CRASH_LOG_FILE: &str = "last_crash.log";

static PANIC_HOOK_INSTALLED: Once = Once::new();

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastCrashSummary {
    pub ts_unix_ms: u64,
    pub app_version: String,
    pub os: String,
    pub arch: String,
    pub thread: String,
    pub location: String,
    pub message: String,
    pub raw_excerpt: String,
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn truncate_utf8_bytes(input: &str, max_bytes: usize) -> String {
    if input.len() <= max_bytes {
        return input.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...(truncated)", &input[..end])
}

pub fn format_panic_summary(
    thread_name: &str,
    location: Option<(&str, u32, u32)>,
    payload_message: &str,
) -> LastCrashSummary {
    let ts_unix_ms = now_unix_ms();
    let app_version = env!("CARGO_PKG_VERSION").to_string();
    let os = std::env::consts::OS.to_string();
    let arch = std::env::consts::ARCH.to_string();
    let thread = scrub_user_paths(thread_name.trim());
    let loc_raw = match location {
        Some((file, line, col)) => format!("{}:{}:{}", file, line, col),
        None => "unknown".to_string(),
    };
    let location_clean = scrub_user_paths(&loc_raw);
    let msg_clean = truncate_utf8_bytes(&scrub_user_paths(payload_message.trim()), 1024);
    let excerpt_raw = format!(
        "[CRASH v{} {}/{}] ts={} thread={} loc={}\nmessage: {}\n",
        app_version, os, arch, ts_unix_ms, thread, location_clean, msg_clean
    );
    let raw_excerpt = truncate_utf8_bytes(&scrub_user_paths(&excerpt_raw), MAX_CRASH_EXCERPT_BYTES);
    LastCrashSummary {
        ts_unix_ms,
        app_version,
        os,
        arch,
        thread,
        location: location_clean,
        message: msg_clean,
        raw_excerpt,
    }
}

fn extract_panic_payload(info: &PanicHookInfo<'_>) -> String {
    if let Some(s) = info.payload().downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "non-string panic payload".to_string()
    }
}

pub fn persist_crash_summary(logs_dir: &Path, summary: &LastCrashSummary) -> Result<(), AppError> {
    fs::create_dir_all(logs_dir)?;
    let json_bytes = serde_json::to_vec_pretty(summary)?;
    atomic_write_bytes(&logs_dir.join(CRASH_JSON_FILE), &json_bytes)?;
    atomic_write_bytes(
        &logs_dir.join(CRASH_LOG_FILE),
        summary.raw_excerpt.as_bytes(),
    )?;
    Ok(())
}

pub fn read_last_crash(logs_dir: &Path) -> Option<LastCrashSummary> {
    let json_path = logs_dir.join(CRASH_JSON_FILE);
    let raw = fs::read(&json_path).ok()?;
    let mut parsed: LastCrashSummary = serde_json::from_slice(&raw).ok()?;
    parsed.thread = scrub_user_paths(&parsed.thread);
    parsed.location = scrub_user_paths(&parsed.location);
    parsed.message = scrub_user_paths(&parsed.message);
    parsed.raw_excerpt = scrub_user_paths(&parsed.raw_excerpt);
    Some(parsed)
}

pub fn clear_last_crash(logs_dir: &Path) -> Result<(), AppError> {
    for fname in [CRASH_JSON_FILE, CRASH_LOG_FILE] {
        let p = logs_dir.join(fname);
        if p.exists() {
            let _ = fs::remove_file(p);
        }
    }
    Ok(())
}

/// Installs a global panic hook that synchronously captures, scrubs, and persists crash context
/// to `<logs_dir>/last_crash.json`, `<logs_dir>/last_crash.log`, and legacy `<data_root>/crash.log`
/// before `panic = "abort"` terminates.
pub fn install_panic_hook(data_root: PathBuf, logs_dir: PathBuf) {
    PANIC_HOOK_INSTALLED.call_once(move || {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            use std::io::Write;
            let thread = std::thread::current()
                .name()
                .unwrap_or("unnamed")
                .to_string();
            let loc = info.location().map(|l| (l.file(), l.line(), l.column()));
            let payload = extract_panic_payload(info);
            let summary = format_panic_summary(&thread, loc, &payload);
            let _ = persist_crash_summary(&logs_dir, &summary);

            let crash_log = data_root.join("crash.log");
            if fs::metadata(&crash_log).map(|m| m.len()).unwrap_or(0) > 512 * 1024 {
                let bak = crash_log.with_file_name("crash.log.1");
                let _ = fs::remove_file(&bak);
                let _ = fs::rename(&crash_log, &bak);
            }
            if let Ok(mut f) = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&crash_log)
            {
                let _ = f.write_all(summary.raw_excerpt.as_bytes());
            }
            prev(info);
        }));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_and_persist_crash_summary_scrubs_secrets_and_roundtrips() {
        let tmp = tempfile::tempdir().unwrap();
        let summary = format_panic_summary(
            "worker-1",
            Some((r"C:\Users\Alice\proj\src\lib.rs", 42, 7)),
            "panic with Bearer secret_token_123456 and sk-proj-abcdefghijklmnop1234",
        );
        assert!(!summary.message.contains("secret_token_123456"));
        assert!(!summary.message.contains("sk-proj-abcdefghijklmnop1234"));
        assert!(summary.raw_excerpt.contains("worker-1"));

        persist_crash_summary(tmp.path(), &summary).unwrap();
        assert!(tmp.path().join(CRASH_JSON_FILE).is_file());
        assert!(tmp.path().join(CRASH_LOG_FILE).is_file());

        let loaded = read_last_crash(tmp.path()).expect("last crash should load");
        assert_eq!(loaded.thread, "worker-1");
        assert!(!loaded.message.contains("secret_token_123456"));

        clear_last_crash(tmp.path()).unwrap();
        assert!(read_last_crash(tmp.path()).is_none());
        assert!(!tmp.path().join(CRASH_LOG_FILE).exists());
    }
}
