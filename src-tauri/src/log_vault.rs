use crate::AppError;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

pub const DEFAULT_MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActivityStatus {
    Running,
    Success,
    Denied,
    Unchanged,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityEvent {
    pub id: String,
    pub ts_unix_ms: u64,
    pub workspace_id: String,
    pub tool: String,
    pub summary: String,
    pub status: ActivityStatus,
    pub checkpoint_id: Option<String>,
    pub diff_preview: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivitySessionGroup {
    pub session_id: String,
    pub workspace_id: String,
    pub started_at_ms: u64,
    pub ended_at_ms: u64,
    pub total_steps: usize,
    pub mutating_steps: usize,
    pub failed_steps: usize,
    pub checkpoint_ids: Vec<String>,
    pub files_touched: Vec<String>,
    pub events: Vec<ActivityEvent>,
}

pub const DEFAULT_SESSION_GAP_MS: u64 = 10 * 60 * 1000;

fn is_mutating_event(ev: &ActivityEvent) -> bool {
    ev.checkpoint_id.is_some()
        || matches!(
            ev.tool.as_str(),
            "write_file"
                | "edit_file"
                | "delete_path"
                | "move_path"
                | "create_dir"
                | "run_command"
        )
}

fn extract_touched_file(ev: &ActivityEvent) -> Option<String> {
    if let Some(ref diff) = ev.diff_preview {
        for line in diff.lines() {
            if let Some(rest) = line.strip_prefix("+++ b/").or_else(|| line.strip_prefix("+++ ")) {
                let p = rest.trim();
                if !p.is_empty() && p != "/dev/null" {
                    return Some(p.to_string());
                }
            }
        }
    }
    let trimmed = ev.summary.trim();
    if trimmed.is_empty() {
        return None;
    }
    for token in trimmed.split_whitespace() {
        let cleaned = token.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | '(' | ')' | '`'));
        if (cleaned.contains('/') || cleaned.contains('\\') || cleaned.contains('.'))
            && !cleaned.starts_with("http://")
            && !cleaned.starts_with("https://")
            && cleaned.len() >= 3
            && cleaned.len() <= 200
        {
            return Some(cleaned.replace('\\', "/"));
        }
    }
    None
}

/// Groups a workspace's activity events into task sessions whenever adjacent events
/// are separated by more than `gap_ms`. Returns sessions ordered newest-first.
pub fn group_activities_into_sessions(
    events: &[ActivityEvent],
    gap_ms: u64,
    limit: usize,
) -> Vec<ActivitySessionGroup> {
    if events.is_empty() || limit == 0 {
        return Vec::new();
    }
    let mut sorted = events.to_vec();
    sorted.sort_by_key(|e| e.ts_unix_ms);

    let mut groups: Vec<Vec<ActivityEvent>> = Vec::new();
    for ev in sorted {
        let start_new = match groups.last().and_then(|g| g.last()) {
            None => true,
            Some(prev) => {
                prev.workspace_id != ev.workspace_id
                    || ev.ts_unix_ms.saturating_sub(prev.ts_unix_ms) > gap_ms
            }
        };
        if start_new {
            groups.push(vec![ev]);
        } else if let Some(last) = groups.last_mut() {
            last.push(ev);
        }
    }

    let mut out: Vec<ActivitySessionGroup> = groups
        .into_iter()
        .map(|ev_list| {
            let started_at_ms = ev_list.first().map(|e| e.ts_unix_ms).unwrap_or(0);
            let ended_at_ms = ev_list.last().map(|e| e.ts_unix_ms).unwrap_or(started_at_ms);
            let workspace_id = ev_list
                .first()
                .map(|e| e.workspace_id.clone())
                .unwrap_or_default();
            let total_steps = ev_list.len();
            let mut mutating_steps = 0usize;
            let mut failed_steps = 0usize;
            let mut checkpoint_ids: Vec<String> = Vec::new();
            let mut files_touched: Vec<String> = Vec::new();

            for ev in &ev_list {
                if is_mutating_event(ev) {
                    mutating_steps += 1;
                }
                if matches!(ev.status, ActivityStatus::Failed | ActivityStatus::Denied) {
                    failed_steps += 1;
                }
                if let Some(ref cp) = ev.checkpoint_id {
                    if !cp.is_empty() && !checkpoint_ids.contains(cp) {
                        checkpoint_ids.push(cp.clone());
                    }
                }
                if let Some(path) = extract_touched_file(ev) {
                    if !files_touched.contains(&path) {
                        files_touched.push(path);
                    }
                }
            }

            ActivitySessionGroup {
                session_id: format!("sess_{}_{}", workspace_id, started_at_ms),
                workspace_id,
                started_at_ms,
                ended_at_ms,
                total_steps,
                mutating_steps,
                failed_steps,
                checkpoint_ids,
                files_touched,
                events: ev_list,
            }
        })
        .collect();

    out.reverse();
    out.truncate(limit);
    out
}

struct LogVaultInner {
    log_path: PathBuf,
    activities_path: PathBuf,
    max_log_bytes: u64,
    capacity: usize,
    logs: VecDeque<String>,
    activities: HashMap<String, VecDeque<ActivityEvent>>,
}

#[derive(Clone)]
pub struct LogVault {
    inner: Arc<Mutex<LogVaultInner>>,
}

enum RedactionRule {
    Replace(Regex, &'static str),
    SkipIfKeyContext(Regex, &'static str),
}

fn redaction_rules() -> &'static Vec<RedactionRule> {
    static RULES: OnceLock<Vec<RedactionRule>> = OnceLock::new();
    RULES.get_or_init(|| {
        vec![
            RedactionRule::Replace(
                Regex::new(r"/mcp/[A-Za-z0-9_-]{8,}").expect("valid redaction regex"),
                "/mcp/[REDACTED]",
            ),
            RedactionRule::Replace(
                Regex::new(r"/webquota/[A-Za-z0-9_-]{8,}").expect("valid redaction regex"),
                "/webquota/[REDACTED]",
            ),
            RedactionRule::Replace(
                Regex::new(r"(?i)\b(Set-Cookie|Cookie)\s*:\s*[^\r\n]+")
                    .expect("valid redaction regex"),
                "${1}: [REDACTED]",
            ),
            RedactionRule::Replace(
                Regex::new(
                    r#"(?i)\b(__Secure-1PSIDTS|__Secure-1PSIDCC|__Secure-1PSID|__Secure-3PSID|SAPISID|APISID|OSID|HSID|SSID|SID)\s*=\s*[^;\s\r\n"']+"#,
                )
                .expect("valid redaction regex"),
                "${1}=[REDACTED]",
            ),
            RedactionRule::Replace(
                Regex::new(
                    r#"(?i)((?:Authorization|x-api-key|x-goog-api-key|x-device-mid)["']?\s*[:=]\s*["']?(?:(?:Bearer|Basic|Token)\s+)?)[A-Za-z0-9._~+/=-]+"#,
                )
                .expect("valid redaction regex"),
                "${1}[REDACTED]",
            ),
            RedactionRule::Replace(
                Regex::new(r"(?i)(WorkosCursorSessionToken=)[A-Za-z0-9._~+%=-]+")
                    .expect("valid redaction regex"),
                "${1}[REDACTED]",
            ),
            RedactionRule::Replace(
                Regex::new(r"(?i)(Bearer\s+)[A-Za-z0-9._~+/=-]{6,}")
                    .expect("valid redaction regex"),
                "${1}[REDACTED]",
            ),
            RedactionRule::Replace(
                Regex::new(r#"(?i)((?:--admin-token|--api-key|--token|-t)(?:\s+|=)["']?)[A-Za-z0-9._~+/=-]+"#)
                    .expect("valid redaction regex"),
                "${1}[REDACTED]",
            ),
            RedactionRule::Replace(
                Regex::new(r#"(?i)([?&](?:token|access_token|auth|key|admin_token|webquota_local_key|webquota_remote_key|webquota_gateway_api_key|webquota_admin_token)=)[^&\s"']+"#)
                    .expect("valid redaction regex"),
                "${1}[REDACTED]",
            ),
            RedactionRule::Replace(
                Regex::new(
                    r#"(?i)((?:ngrok_authtoken|cf_tunnel_token|cloudflare_token|tunnel_token|custom_token|access_token|mcp_token|authtoken|webquota_local_key|webquota_remote_key|webquota_gateway_api_key|webquota_admin_token|admin_token|x[-_]?api[-_]?key|x[-_]?goog[-_]?api[-_]?key|x[-_]?device[-_]?mid|api[-_]?key|billing_?jwt|credential_?token|session_?token|zcodejwttoken|device_?mid|secret)["']?\s*[=:]\s*["']?)[A-Za-z0-9._~+/=-]+"#,
                )
                .expect("valid redaction regex"),
                "${1}[REDACTED]",
            ),
            RedactionRule::SkipIfKeyContext(
                Regex::new(r#"\b(?:cf|ngrok|tok)_[A-Za-z0-9_-]{8,}\b(\s*["']?\s*[=:])?"#)
                    .expect("valid redaction regex"),
                "[REDACTED]",
            ),
            RedactionRule::Replace(
                Regex::new(r"\bsk-(?:proj-|svcacct-|ant-[A-Za-z0-9-]+-)?[A-Za-z0-9_-]{16,}\b")
                    .expect("valid redaction regex"),
                "[REDACTED_API_KEY]",
            ),
            RedactionRule::Replace(
                Regex::new(r"\b[0-9a-fA-F]{24,}\.[A-Za-z0-9_-]{10,}\b")
                    .expect("valid redaction regex"),
                "[REDACTED_API_KEY]",
            ),
            RedactionRule::Replace(
                Regex::new(r"\bAIza[0-9A-Za-z_-]{20,}\b").expect("valid redaction regex"),
                "[REDACTED_API_KEY]",
            ),
            RedactionRule::Replace(
                Regex::new(r"\b(?:ghp|gho|ghu|ghs|github_pat)_[A-Za-z0-9_]{16,}\b")
                    .expect("valid redaction regex"),
                "[REDACTED_GH_TOKEN]",
            ),
            RedactionRule::Replace(
                Regex::new(r"\btskey-(?:auth|api|client)-[A-Za-z0-9_-]{10,}\b")
                    .expect("valid redaction regex"),
                "[REDACTED_TS_KEY]",
            ),
            RedactionRule::Replace(
                Regex::new(r"\beyJ[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}(?:\.[A-Za-z0-9_-]*)?\b")
                    .expect("valid redaction regex"),
                "[REDACTED_JWT]",
            ),
            RedactionRule::Replace(
                Regex::new(r"eyJ[A-Za-z0-9_.-]{10,}").expect("valid redaction regex"),
                "[REDACTED_JWT]",
            ),
        ]
    })
}

pub fn redact_str(input: &str) -> String {
    LogVault::redact(input)
}

impl LogVault {
    pub fn new(logs_dir: &Path, capacity: usize) -> Result<Self, AppError> {
        Self::new_with_max_bytes(logs_dir, capacity, DEFAULT_MAX_LOG_BYTES)
    }

    pub fn new_with_max_bytes(
        logs_dir: &Path,
        capacity: usize,
        max_log_bytes: u64,
    ) -> Result<Self, AppError> {
        fs::create_dir_all(logs_dir)?;
        let log_path = logs_dir.join("lingoball.log");
        let activities_path = logs_dir.join("activities.jsonl");
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)?;

        let cap = capacity.max(1);
        let mut activities: HashMap<String, VecDeque<ActivityEvent>> = HashMap::new();
        if let Ok(raw) = fs::read_to_string(&activities_path) {
            for line in raw.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Ok(ev) = serde_json::from_slice::<ActivityEvent>(trimmed.as_bytes()) {
                    let bucket = activities.entry(ev.workspace_id.clone()).or_default();
                    if bucket.len() >= cap {
                        bucket.pop_front();
                    }
                    bucket.push_back(ev);
                }
            }
        }

        Ok(Self {
            inner: Arc::new(Mutex::new(LogVaultInner {
                log_path,
                activities_path,
                max_log_bytes: max_log_bytes.max(1),
                capacity: cap,
                logs: VecDeque::new(),
                activities,
            })),
        })
    }

    pub fn redact(input: &str) -> String {
        let mut out = input.to_string();
        for rule in redaction_rules() {
            match rule {
                RedactionRule::Replace(re, rep) => {
                    if re.is_match(&out) {
                        out = re.replace_all(&out, *rep).into_owned();
                    }
                }
                RedactionRule::SkipIfKeyContext(re, rep) => {
                    if re.is_match(&out) {
                        out = re
                            .replace_all(&out, |caps: &regex::Captures<'_>| {
                                if caps.get(1).is_some() {
                                    caps[0].to_string()
                                } else {
                                    (*rep).to_string()
                                }
                            })
                            .into_owned();
                    }
                }
            }
        }
        out
    }

    pub fn emit_log(&self, level: &str, target: &str, msg: &str) {
        let clean = Self::redact(msg);
        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let line = format!("[{}] [{}] [{}] {}", ts_ms, level, target, clean);

        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.logs.len() >= guard.capacity {
            guard.logs.pop_front();
        }
        guard.logs.push_back(line.clone());

        let current_len = fs::metadata(&guard.log_path).map(|m| m.len()).unwrap_or(0);
        let write_len = line.len() as u64 + 1;
        if current_len > 0 && current_len + write_len > guard.max_log_bytes {
            let rotated = guard.log_path.with_file_name("lingoball.log.1");
            let _ = fs::remove_file(&rotated);
            let _ = fs::rename(&guard.log_path, &rotated);
        }

        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&guard.log_path)
        {
            let _ = writeln!(file, "{}", line);
        }
    }

    pub fn push_activity(&self, mut event: ActivityEvent) -> ActivityEvent {
        event.summary = Self::redact(&event.summary);
        event.diff_preview = event.diff_preview.as_deref().map(Self::redact);

        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let cap = guard.capacity;
        let path = guard.activities_path.clone();
        let bucket = guard
            .activities
            .entry(event.workspace_id.clone())
            .or_default();
        if bucket.len() >= cap {
            bucket.pop_front();
        }
        bucket.push_back(event.clone());

        let cur_len = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if cur_len > 1_048_576 {
            let mut all_lines = String::new();
            for q in guard.activities.values() {
                for item in q {
                    if let Ok(line) = serde_json::to_string(item) {
                        all_lines.push_str(&line);
                        all_lines.push('\n');
                    }
                }
            }
            let _ = fs::write(&path, all_lines);
        } else if let Ok(line) = serde_json::to_string(&event) {
            if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
                let _ = writeln!(file, "{}", line);
            }
        }
        event
    }

    pub fn list_activities(&self, workspace_id: &str) -> Vec<ActivityEvent> {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .activities
            .get(workspace_id)
            .map(|q| q.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn list_activity_sessions(
        &self,
        workspace_id: &str,
        limit: usize,
    ) -> Vec<ActivitySessionGroup> {
        let events = self.list_activities(workspace_id);
        group_activities_into_sessions(&events, DEFAULT_SESSION_GAP_MS, limit)
    }

    pub fn recent_logs(&self) -> Vec<String> {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.logs.iter().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_strips_mcp_path_bearer_authtoken_cf_token_and_jwt() {
        let raw = "POST /mcp/abcDEF1234567890 Authorization: Bearer tok_test_secret_xyz authtoken=ngrok_dummy_12345 --token cf_dummy_token_999 eyJhbGciOiJIUzI1NiJ9.payload.sig";
        let out = LogVault::redact(raw);
        for leaked in [
            "abcDEF1234567890",
            "tok_test_secret_xyz",
            "ngrok_dummy_12345",
            "cf_dummy_token_999",
            "eyJhbGciOiJIUzI1NiJ9",
        ] {
            assert!(!out.contains(leaked), "redacted output leaked {}", leaked);
        }
        assert!(out.contains("/mcp/[REDACTED]"));
    }

    #[test]
    fn activities_are_isolated_by_workspace_id_and_ring_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let vault = LogVault::new(dir.path(), 2).unwrap();
        vault.push_activity(ActivityEvent {
            id: "1".into(),
            ts_unix_ms: 1,
            workspace_id: "ws_a".into(),
            tool: "read_file".into(),
            summary: "Bearer secret_1".into(),
            status: ActivityStatus::Success,
            checkpoint_id: None,
            diff_preview: Some("?token=query_secret_1".into()),
        });
        vault.push_activity(ActivityEvent {
            id: "2".into(),
            ts_unix_ms: 2,
            workspace_id: "ws_b".into(),
            tool: "edit_file".into(),
            summary: "ok".into(),
            status: ActivityStatus::Success,
            checkpoint_id: Some("cp1".into()),
            diff_preview: None,
        });
        vault.push_activity(ActivityEvent {
            id: "3".into(),
            ts_unix_ms: 3,
            workspace_id: "ws_a".into(),
            tool: "write_file".into(),
            summary: "second".into(),
            status: ActivityStatus::Success,
            checkpoint_id: None,
            diff_preview: None,
        });
        vault.push_activity(ActivityEvent {
            id: "4".into(),
            ts_unix_ms: 4,
            workspace_id: "ws_a".into(),
            tool: "delete_path".into(),
            summary: "third".into(),
            status: ActivityStatus::Denied,
            checkpoint_id: None,
            diff_preview: None,
        });
        let a_list = vault.list_activities("ws_a");
        assert_eq!(a_list.len(), 2);
        assert_eq!(a_list[0].id, "3");
        assert_eq!(a_list[1].id, "4");
        assert_eq!(vault.list_activities("ws_b").len(), 1);
        assert_eq!(vault.list_activities("ws_b")[0].id, "2");
    }

    #[test]
    fn emit_log_redacts_to_memory_and_disk_and_rotates_at_max_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let vault = LogVault::new_with_max_bytes(dir.path(), 4, 180).unwrap();
        for i in 0..5 {
            vault.emit_log(
                "INFO",
                "mcp",
                &format!("req {} Authorization: Basic bXlfdXNlcjpwYXNz_{}", i, i),
            );
        }
        let logs = vault.recent_logs();
        assert_eq!(logs.len(), 4);
        for line in &logs {
            assert!(!line.contains("bXlfdXNlcjpwYXNz"));
        }
        let cur = std::fs::read_to_string(dir.path().join("lingoball.log")).unwrap();
        let rot = std::fs::read_to_string(dir.path().join("lingoball.log.1")).unwrap();
        assert!(!cur.contains("bXlfdXNlcjpwYXNz"));
        assert!(!rot.contains("bXlfdXNlcjpwYXNz"));
        assert!(!rot.is_empty());
    }

    #[test]
    fn redact_strips_cli_equals_and_json_values_while_preserving_keys() {
        let cases = [
            (
                "cloudflared tunnel run --token=raw_equals_cf_secret_111",
                "raw_equals_cf_secret_111",
                None,
            ),
            (
                "tool -t=raw_short_eq_secret_222",
                "raw_short_eq_secret_222",
                None,
            ),
            (
                r#"{"authtoken": "json_raw_ngrok_secret_333"}"#,
                "json_raw_ngrok_secret_333",
                Some("\"authtoken\""),
            ),
            (
                r#"{"ngrok_authtoken": "json_raw_ngrok_secret_444"}"#,
                "json_raw_ngrok_secret_444",
                Some("\"ngrok_authtoken\""),
            ),
            (
                r#"{"cloudflare_token": "cf_raw_val_555", "api_key": "key_raw_val_666"}"#,
                "cf_raw_val_555",
                Some("\"cloudflare_token\""),
            ),
            (
                r#"{"cloudflare_token": "cf_raw_val_555", "api_key": "key_raw_val_666"}"#,
                "key_raw_val_666",
                Some("\"api_key\""),
            ),
        ];

        for (input, secret, expected_key) in cases {
            let out = LogVault::redact(input);
            assert!(!out.contains(secret), "leaked {} in {}", secret, out);
            if let Some(key) = expected_key {
                assert!(out.contains(key), "corrupted key {} in {}", key, out);
            }
        }
    }

    #[test]
    fn activity_sessions_group_by_time_gap_and_extract_checkpoints_and_files() {
        let events = vec![
            ActivityEvent {
                id: "e1".into(),
                ts_unix_ms: 1_000,
                workspace_id: "ws1".into(),
                tool: "read_file".into(),
                summary: "read src/main.rs".into(),
                status: ActivityStatus::Success,
                checkpoint_id: None,
                diff_preview: None,
            },
            ActivityEvent {
                id: "e2".into(),
                ts_unix_ms: 61_000,
                workspace_id: "ws1".into(),
                tool: "edit_file".into(),
                summary: "edit src/main.rs".into(),
                status: ActivityStatus::Success,
                checkpoint_id: Some("cp_1".into()),
                diff_preview: Some("--- a/src/main.rs\n+++ b/src/main.rs\n@@ -1 +1 @@".into()),
            },
            ActivityEvent {
                id: "e3".into(),
                ts_unix_ms: 1_000_000,
                workspace_id: "ws1".into(),
                tool: "write_file".into(),
                summary: "write src/lib.rs".into(),
                status: ActivityStatus::Failed,
                checkpoint_id: Some("cp_2".into()),
                diff_preview: None,
            },
        ];

        let sessions = group_activities_into_sessions(&events, 600_000, 10);
        assert_eq!(sessions.len(), 2);
        // Newest session first
        assert_eq!(sessions[0].total_steps, 1);
        assert_eq!(sessions[0].mutating_steps, 1);
        assert_eq!(sessions[0].failed_steps, 1);
        assert_eq!(sessions[0].checkpoint_ids, vec!["cp_2".to_string()]);
        assert_eq!(sessions[0].files_touched, vec!["src/lib.rs".to_string()]);

        assert_eq!(sessions[1].total_steps, 2);
        assert_eq!(sessions[1].mutating_steps, 1);
        assert_eq!(sessions[1].failed_steps, 0);
        assert_eq!(sessions[1].checkpoint_ids, vec!["cp_1".to_string()]);
        assert_eq!(sessions[1].files_touched, vec!["src/main.rs".to_string()]);
    }

    #[test]
    fn redact_strips_webquota_paths_cookies_and_secrets() {
        let path_line = "POST /webquota/wq_remote_secret_123456/v1/chat/completions 200";
        let path_out = LogVault::redact(path_line);
        assert!(!path_out.contains("wq_remote_secret_123456"));
        assert!(path_out.contains("/webquota/[REDACTED]/v1/chat/completions"));

        let header_line =
            "Cookie: __Secure-1PSID=sec_psid_111; SID=sec_sid_222\nSet-Cookie: OSID=sec_osid_333; Path=/; HttpOnly";
        let header_out = LogVault::redact(header_line);
        assert!(!header_out.contains("sec_psid_111"));
        assert!(!header_out.contains("sec_sid_222"));
        assert!(!header_out.contains("sec_osid_333"));
        assert!(header_out.contains("Cookie: [REDACTED]"));
        assert!(header_out.contains("Set-Cookie: [REDACTED]"));

        let all_cookie_names = [
            "__Secure-1PSID",
            "__Secure-1PSIDTS",
            "__Secure-1PSIDCC",
            "__Secure-3PSID",
            "OSID",
            "SAPISID",
            "APISID",
            "HSID",
            "SSID",
            "SID",
        ];
        for (idx, name) in all_cookie_names.iter().enumerate() {
            let secret = format!("val_secret_{}_{}", idx, name.replace('-', "_"));
            let sample = format!("{}={}; Path=/", name, secret);
            let out = LogVault::redact(&sample);
            assert!(!out.contains(&secret), "leaked {} in {}", secret, out);
            assert!(out.contains(&format!("{}=[REDACTED]", name)), "missing redacted label for {} in {}", name, out);
        }

        let kv_samples = [
            (r#"{"admin_token":"adm_secret_001"}"#, "adm_secret_001"),
            (r#"{"webquota_local_key":"wq_loc_002"}"#, "wq_loc_002"),
            (r#"{"webquota_remote_key":"wq_rem_003"}"#, "wq_rem_003"),
            (r#"{"webquota_gateway_api_key":"wq_gw_004"}"#, "wq_gw_004"),
            (r#"{"webquota_admin_token":"wq_adm_005"}"#, "wq_adm_005"),
            ("GET /admin?admin_token=adm_q_006&webquota_local_key=wq_q_007", "adm_q_006"),
            ("GET /admin?admin_token=adm_q_006&webquota_local_key=wq_q_007", "wq_q_007"),
            ("gateway --admin-token adm_cli_008 --api-key gw_cli_009", "adm_cli_008"),
            ("gateway --admin-token adm_cli_008 --api-key gw_cli_009", "gw_cli_009"),
        ];
        for (raw, sec) in kv_samples {
            let out = LogVault::redact(raw);
            assert!(!out.contains(sec), "leaked {} in {}", sec, out);
        }
    }
}
