use super::{
    error_status, finish_status, make_window, now_unix_ms, now_unix_secs, num_f64,
    parse_timestamp_to_unix_secs, unconfigured,
};
use crate::monitor::{LimitProviderStatus, LimitWindowItem};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, UNIX_EPOCH};

#[cfg(windows)]
fn has_antigravity_process_fast() -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return true;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = false;
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let len = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let exe = String::from_utf16_lossy(&entry.szExeFile[..len]).to_ascii_lowercase();
                if exe.starts_with("language_server") || exe.starts_with("language-server") {
                    found = true;
                    break;
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        found
    }
}

#[allow(dead_code)]
pub(super) struct AgProc {
    pub(super) pid: u32,
    pub(super) rank: u8,
    pub(super) csrf: String,
    pub(super) hub_port: Option<u16>,
    pub(super) ext_port: Option<u16>,
    pub(super) ext_csrf: Option<String>,
    pub(super) has_stdin_bridge_token: bool,
}

fn extract_cli_flag(cmd: &str, flag: &str) -> Option<String> {
    let idx = cmd.find(flag)?;
    let rest = cmd[idx + flag.len()..].trim_start_matches(['=', ' ']);
    let val = rest.split_whitespace().next()?.trim_matches(['"', '\'']);
    (!val.is_empty()).then(|| val.to_string())
}

pub(super) fn parse_antigravity_ps_line(line: &str) -> Option<(AgProc, Vec<u16>)> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut parts = trimmed.splitn(3, '|');
    let pid_str = parts.next()?.trim();
    let ports_str = parts.next()?.trim();
    let cmd = parts.next()?.trim();
    let pid = pid_str.parse::<u32>().ok()?;
    let lower = cmd.to_ascii_lowercase();
    let is_ls = lower.contains("language_server") || lower.contains("language-server");
    let is_ag = lower.contains("antigravity") || lower.contains("\\agy") || lower.contains("/agy");
    if !is_ls || !is_ag {
        return None;
    }
    let csrf = extract_cli_flag(cmd, "--csrf_token").unwrap_or_default();
    let hub_port = extract_cli_flag(cmd, "--hub-port").and_then(|s| s.parse::<u16>().ok());
    let ext_port =
        extract_cli_flag(cmd, "--extension_server_port").and_then(|s| s.parse::<u16>().ok());
    let ext_csrf = extract_cli_flag(cmd, "--extension_server_csrf_token");
    let has_stdin_bridge_token = lower.contains("--read_host_bridge_token_from_stdin");
    let rank = if !csrf.is_empty() {
        0
    } else if lower.contains("--standalone") || lower.contains("agy") {
        1
    } else {
        2
    };
    let mut ports: Vec<u16> = ports_str
        .split(',')
        .filter_map(|s| s.trim().parse::<u16>().ok())
        .collect();
    ports.sort_unstable();
    ports.dedup();
    Some((
        AgProc {
            pid,
            rank,
            csrf,
            hub_port,
            ext_port,
            ext_csrf,
            has_stdin_bridge_token,
        },
        ports,
    ))
}

fn antigravity_timeout_status(process_present: bool) -> LimitProviderStatus {
    if process_present {
        error_status(
            "antigravity",
            "Antigravity",
            "local_auto".into(),
            "检测到 Antigravity 本地进程，但本次额度探测超时，稍后将自动重试".into(),
        )
    } else {
        unconfigured("antigravity", "Antigravity")
    }
}

fn classify_antigravity_probe_miss(attempted_classic_ide_rpc: bool) -> LimitProviderStatus {
    if attempted_classic_ide_rpc {
        antigravity_timeout_status(true)
    } else {
        // AGY Lab stdin-bridge-only processes have no legacy --csrf_token RPC; treat silently as unconfigured.
        unconfigured("antigravity", "Antigravity")
    }
}

const USAGE_MONITOR_CACHE_MAX_AGE_MS: u64 = 24 * 3600 * 1000;
const ANTIGRAVITY_PROBE_META_BODY: &str =
    r#"{"metadata":{"ideName":"antigravity","extensionName":"antigravity","ideVersion":"unknown","locale":"en"}}"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LocalRpcTransport {
    Https,
    Http1,
    H2c,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DaemonHubEntry {
    https_port: Option<u16>,
    http_port: Option<u16>,
    csrf_token: String,
    version: Option<String>,
    mtime_secs: u64,
}

static HUB_TRANSPORT_CACHE: OnceLock<Mutex<HashMap<u16, LocalRpcTransport>>> = OnceLock::new();

fn hub_transport_cache() -> &'static Mutex<HashMap<u16, LocalRpcTransport>> {
    HUB_TRANSPORT_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cached_hub_transport(port: u16) -> Option<LocalRpcTransport> {
    hub_transport_cache()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&port)
        .copied()
}

fn remember_hub_transport(port: u16, transport: LocalRpcTransport) {
    let mut cache = hub_transport_cache()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if cache.len() >= 64 {
        cache.clear();
    }
    cache.insert(port, transport);
}

fn version_supports_h2c(version: Option<&str>) -> Option<bool> {
    let raw = version?.trim().trim_start_matches(['v', 'V']);
    if raw.is_empty() {
        return None;
    }
    let core = raw.split(['-', '+', ' ']).next().unwrap_or(raw);
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let parsed = semver::Version::new(major, minor, patch);
    let threshold = semver::Version::new(2, 41, 1);
    Some(parsed >= threshold)
}

fn build_loopback_http_client(timeout: Duration) -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .connect_timeout(Duration::from_millis(500))
        .timeout(timeout)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
}

fn build_loopback_h2c_client(timeout: Duration) -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .http2_prior_knowledge()
        .connect_timeout(Duration::from_millis(500))
        .timeout(timeout)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
}

fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim().trim_matches(['[', ']']);
    trimmed.eq_ignore_ascii_case("localhost") || trimmed == "127.0.0.1" || trimmed == "::1"
}

fn build_loopback_rpc_url(host: &str, scheme: &str, port: u16, method: &str) -> Option<String> {
    if port == 0 || !matches!(scheme, "http" | "https") || !is_loopback_host(host) {
        return None;
    }
    let formatted_host = if host.contains(':') && !host.starts_with('[') {
        format!("[{}]", host.trim())
    } else {
        host.trim().to_string()
    };
    Some(format!(
        "{}://{}:{}/exa.language_server_pb.LanguageServerService/{}",
        scheme, formatted_host, port, method
    ))
}

/// Selects a single transport+port from known version, port shape, or cached probe evidence.
/// Returns `None` when version is unknown and an open `http_port` requires a payload-free probe.
fn select_hub_transport_from_evidence(
    hub: &DaemonHubEntry,
    cached_http: Option<LocalRpcTransport>,
    https_open: bool,
    http_open: bool,
) -> Option<(LocalRpcTransport, u16)> {
    let https_port = hub.https_port.filter(|_| https_open);
    let http_port = hub.http_port.filter(|_| http_open);

    match version_supports_h2c(hub.version.as_deref()) {
        Some(true) => {
            if let Some(p) = http_port {
                return Some((LocalRpcTransport::H2c, p));
            }
            if let Some(hp) = https_port {
                return Some((LocalRpcTransport::Https, hp));
            }
            return None;
        }
        Some(false) => {
            if let Some(hp) = https_port {
                return Some((LocalRpcTransport::Https, hp));
            }
            if let Some(p) = http_port {
                return Some((LocalRpcTransport::Http1, p));
            }
            return None;
        }
        None => {}
    }

    if let Some(p) = http_port {
        if let Some(cached) = cached_http {
            return Some((cached, p));
        }
        if https_port.is_none() {
            // Open HTTP-only port with unknown version -> caller runs payload-free h2c probe first.
            return None;
        }
    }

    if let Some(hp) = https_port {
        return Some((LocalRpcTransport::Https, hp));
    }
    None
}

/// Lightweight payload-free protocol probe (`HEAD /`) on loopback to detect h2c support
/// without ever sending or replaying a business POST across protocols.
async fn probe_loopback_http_transport(
    h2c_cli: &reqwest::Client,
    port: u16,
) -> LocalRpcTransport {
    if let Some(cached) = cached_hub_transport(port) {
        return cached;
    }
    let url = format!("http://127.0.0.1:{}/", port);
    let detected = match h2c_cli.head(&url).send().await {
        Ok(resp) if resp.version() == reqwest::Version::HTTP_2 => LocalRpcTransport::H2c,
        Ok(_) => LocalRpcTransport::Http1,
        Err(_) => LocalRpcTransport::Http1,
    };
    remember_hub_transport(port, detected);
    detected
}

fn discover_usage_monitor_data_dirs_with_roots(
    roaming_app_data: Option<&Path>,
    home_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let mut dirs_out = Vec::new();
    if let Ok(explicit) = std::env::var("USAGE_MONITOR_DATA_DIR") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            dirs_out.push(PathBuf::from(trimmed));
        }
    }
    if let Some(roaming) = roaming_app_data {
        let agy_gemini = roaming.join("AGY Lab").join("gemini");
        dirs_out.push(
            agy_gemini
                .join("agy-lab")
                .join("sidecar_data")
                .join("usage-monitor")
                .join("panel")
                .join("data"),
        );
        dirs_out.push(
            agy_gemini
                .join("config")
                .join("plugins")
                .join("usage-monitor")
                .join("sidecars")
                .join("panel")
                .join(".data"),
        );
    }
    if let Some(home) = home_dir {
        let gem = home.join(".gemini");
        for product in ["antigravity", "antigravity-ide", "antigravity-cli"] {
            dirs_out.push(
                gem.join(product)
                    .join("sidecar_data")
                    .join("usage-monitor")
                    .join("panel")
                    .join("data"),
            );
        }
        dirs_out.push(
            gem.join("config")
                .join("plugins")
                .join("usage-monitor")
                .join("sidecars")
                .join("panel")
                .join(".data"),
        );
    }
    dirs_out
}

fn discover_usage_monitor_ports(data_dirs: &[PathBuf]) -> Vec<u16> {
    let mut ports: Vec<u16> = Vec::new();
    let mut push_unique = |p: u16| {
        if p > 0 && !ports.contains(&p) {
            ports.push(p);
        }
    };
    if let Ok(raw) = std::env::var("USAGE_MONITOR_STANDALONE_PORT") {
        if let Ok(p) = raw.trim().parse::<u16>() {
            push_unique(p);
        }
    }
    for dir in data_dirs {
        let settings = dir.join("settings.json");
        if let Ok(raw) = fs::read_to_string(&settings) {
            if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                if let Some(p) = v
                    .get("standalonePort")
                    .and_then(|x| x.as_u64())
                    .and_then(|n| u16::try_from(n).ok())
                {
                    push_unique(p);
                }
            }
        }
    }
    push_unique(8788);
    push_unique(8787);
    ports
}

fn format_usage_monitor_plan(
    tier_name: Option<&str>,
    tier_multiplier: Option<&str>,
    plan_name: Option<&str>,
) -> Option<String> {
    let tn = tier_name.map(str::trim).filter(|s| !s.is_empty());
    let tm = tier_multiplier.map(str::trim).filter(|s| !s.is_empty());
    let pn = plan_name.map(str::trim).filter(|s| !s.is_empty());
    match (tn, tm) {
        (Some(t), Some(m)) => {
            if t.to_ascii_lowercase().contains(&m.to_ascii_lowercase()) {
                Some(t.to_string())
            } else {
                Some(format!("{} {}", t, m))
            }
        }
        (Some(t), None) => Some(t.to_string()),
        (None, Some(m)) => Some(m.to_string()),
        (None, None) => pn.map(str::to_string),
    }
}

fn append_usage_monitor_pool_windows(
    pool: &Value,
    out: &mut Vec<LimitWindowItem>,
    seen_labels: &mut HashSet<String>,
) {
    let Some(obj) = pool.as_object() else {
        return;
    };
    if obj.get("isAvailable").and_then(|v| v.as_bool()) == Some(false) {
        return;
    }
    let raw_label = obj
        .get("poolLabel")
        .or_else(|| obj.get("poolKey"))
        .or_else(|| obj.get("family"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    if raw_label.is_empty() || raw_label.eq_ignore_ascii_case("unknown") {
        return;
    }

    // 5h window
    if obj.get("has5h").and_then(|v| v.as_bool()) != Some(false) {
        let rem_5h = num_f64(obj.get("remainingPct").or_else(|| obj.get("remaining5hPct")))
            .or_else(|| num_f64(obj.get("remainingFraction")).map(|f| f * 100.0))
            .or_else(|| num_f64(obj.get("usedPct")).map(|u| 100.0 - u));
        if let Some(rem) = rem_5h {
            let label_5h = format!("{} 5h", raw_label);
            if seen_labels.insert(label_5h.to_ascii_lowercase()) {
                let used = (100.0 - rem).clamp(0.0, 100.0);
                let reset = parse_timestamp_to_unix_secs(
                    obj.get("resetTime").or_else(|| obj.get("reset5h")),
                );
                out.push(make_window(&label_5h, used, reset, None, None));
            }
        }
    }

    // Weekly window
    if obj.get("hasWeekly").and_then(|v| v.as_bool()) != Some(false) {
        let rem_wk = num_f64(
            obj.get("weeklyRemainingPct")
                .or_else(|| obj.get("remainingWeeklyPct")),
        )
        .or_else(|| num_f64(obj.get("weeklyRemainingFraction")).map(|f| f * 100.0))
        .or_else(|| num_f64(obj.get("weeklyUsedPct")).map(|u| 100.0 - u));
        if let Some(rem) = rem_wk {
            let label_wk = format!("{} 周", raw_label);
            if seen_labels.insert(label_wk.to_ascii_lowercase()) {
                let used = (100.0 - rem).clamp(0.0, 100.0);
                let reset = parse_timestamp_to_unix_secs(
                    obj.get("weeklyResetTime").or_else(|| obj.get("resetWeekly")),
                );
                out.push(make_window(&label_wk, used, reset, None, None));
            }
        }
    }
}

fn parse_usage_monitor_telemetry_status(
    body: &Value,
    extra_history_pools: Option<&[Value]>,
) -> Option<LimitProviderStatus> {
    let quotas = body.get("quotas")?.as_object()?;
    let mut windows = Vec::new();
    let mut seen = HashSet::new();

    if let Some(pools) = quotas.get("pools").and_then(|v| v.as_array()) {
        for p in pools {
            append_usage_monitor_pool_windows(p, &mut windows, &mut seen);
        }
    }
    if let Some(active) = quotas.get("activePool") {
        append_usage_monitor_pool_windows(active, &mut windows, &mut seen);
    }
    if let Some(extra) = extra_history_pools {
        for p in extra {
            append_usage_monitor_pool_windows(p, &mut windows, &mut seen);
        }
    }
    if windows.is_empty() {
        return None;
    }

    let acct = body.get("account");
    let plan = format_usage_monitor_plan(
        acct.and_then(|a| a.get("tierName")).and_then(|v| v.as_str()),
        acct.and_then(|a| a.get("tierMultiplier"))
            .and_then(|v| v.as_str()),
        acct.and_then(|a| a.get("planName")).and_then(|v| v.as_str()),
    )
    .or_else(|| Some("Usage Monitor".into()));

    Some(finish_status(
        "antigravity",
        "Antigravity",
        "local_auto".into(),
        "subscription",
        plan,
        windows,
        "",
        None,
        None,
        None,
    ))
}

fn parse_usage_monitor_history_snapshot(
    body: &Value,
    now_ms: u64,
    max_age_ms: u64,
) -> Option<(u64, Option<String>, Vec<Value>)> {
    let accounts = body.get("accounts")?.as_object()?;
    let mut best: Option<(u64, Option<String>, Vec<Value>)> = None;
    for acct in accounts.values() {
        let Some(snap) = acct.get("latestSnapshot").and_then(|v| v.as_object()) else {
            continue;
        };
        let fetched_at = snap
            .get("fetchedAt")
            .and_then(|v| v.as_u64())
            .or_else(|| body.get("updatedAt").and_then(|v| v.as_u64()))
            .unwrap_or(0);
        if fetched_at > 0 && now_ms > fetched_at && now_ms - fetched_at > max_age_ms {
            continue;
        }
        let Some(pools) = snap.get("pools").and_then(|v| v.as_array()) else {
            continue;
        };
        if pools.is_empty() {
            continue;
        }
        let plan = format_usage_monitor_plan(
            snap.get("tierName").and_then(|v| v.as_str()),
            snap.get("tierMultiplier").and_then(|v| v.as_str()),
            snap.get("planName").and_then(|v| v.as_str()),
        );
        if best.as_ref().is_none_or(|b| fetched_at >= b.0) {
            best = Some((fetched_at, plan, pools.clone()));
        }
    }
    best
}

fn load_freshest_usage_monitor_cache_in_dirs(
    data_dirs: &[PathBuf],
    now_ms: u64,
) -> Option<(Option<String>, Vec<Value>)> {
    let mut best_hist: Option<(u64, Option<String>, Vec<Value>)> = None;
    for dir in data_dirs {
        let hist_path = dir.join("account_quota_history.json");
        if let Ok(raw) = fs::read_to_string(&hist_path) {
            if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                if let Some(cand) =
                    parse_usage_monitor_history_snapshot(&v, now_ms, USAGE_MONITOR_CACHE_MAX_AGE_MS)
                {
                    if best_hist.as_ref().is_none_or(|b| cand.0 >= b.0) {
                        best_hist = Some(cand);
                    }
                }
            }
        }
    }
    if let Some((_, plan, pools)) = best_hist {
        return Some((plan, pools));
    }

    // Fallback: cli-status-snapshot.json
    let mut best_cli: Option<(u64, Value)> = None;
    for dir in data_dirs {
        let snap_path = dir.join("cli-status-snapshot.json");
        if let Ok(raw) = fs::read_to_string(&snap_path) {
            if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                let ts = v
                    .pointer("/quotas/meta/fetchedAtMs")
                    .or_else(|| v.get("updatedAtMs"))
                    .and_then(|x| x.as_u64())
                    .unwrap_or(0);
                if ts > 0 && now_ms > ts && now_ms - ts > USAGE_MONITOR_CACHE_MAX_AGE_MS {
                    continue;
                }
                if let Some(pool) = v.pointer("/quotas/activePool") {
                    if best_cli.as_ref().is_none_or(|b| ts >= b.0) {
                        best_cli = Some((ts, pool.clone()));
                    }
                }
            }
        }
    }
    best_cli.map(|(_, pool)| (Some("Usage Monitor".into()), vec![pool]))
}

async fn probe_antigravity_via_usage_monitor_http(data_dirs: &[PathBuf]) -> Option<LimitProviderStatus> {
    let ports = discover_usage_monitor_ports(data_dirs);
    let cli = reqwest::Client::builder()
        .connect_timeout(Duration::from_millis(500))
        .timeout(Duration::from_millis(3500))
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .ok()?;
    let cached_pools =
        load_freshest_usage_monitor_cache_in_dirs(data_dirs, now_unix_ms()).map(|(_, p)| p);

    for port in ports {
        if !crate::hub::services::is_local_port_open(port) {
            continue;
        }
        let url = format!("http://127.0.0.1:{}/api/telemetry?scope=conversation", port);
        let Ok(resp) = cli.get(&url).send().await else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        let Ok(body) = crate::crypto_util::read_json_value(resp).await else {
            continue;
        };
        if let Some(status) = parse_usage_monitor_telemetry_status(&body, cached_pools.as_deref()) {
            return Some(status);
        }
    }
    None
}

fn probe_antigravity_via_usage_monitor_cache(data_dirs: &[PathBuf]) -> Option<LimitProviderStatus> {
    let (plan, pools) = load_freshest_usage_monitor_cache_in_dirs(data_dirs, now_unix_ms())?;
    let mut windows = Vec::new();
    let mut seen = HashSet::new();
    for p in &pools {
        append_usage_monitor_pool_windows(p, &mut windows, &mut seen);
    }
    if windows.is_empty() {
        return None;
    }
    Some(finish_status(
        "antigravity",
        "Antigravity",
        "local_auto".into(),
        "subscription",
        plan.or_else(|| Some("Usage Monitor".into())),
        windows,
        "",
        None,
        None,
        None,
    ))
}

fn discover_antigravity_daemon_hubs_in_dirs(daemon_dirs: &[PathBuf]) -> Vec<DaemonHubEntry> {
    let mut out = Vec::new();
    for dir in daemon_dirs {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for ent in entries.flatten() {
            let p = ent.path();
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !(name.starts_with("hub_") && name.ends_with(".json")) {
                continue;
            }
            let mtime_secs = ent
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let Ok(raw) = fs::read_to_string(&p) else {
                continue;
            };
            let Ok(v) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            let csrf = v
                .get("csrfToken")
                .and_then(|x| x.as_str())
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            let https_port = v
                .get("httpsPort")
                .and_then(|x| x.as_u64())
                .and_then(|n| u16::try_from(n).ok())
                .filter(|&port| port > 0);
            let http_port = v
                .get("httpPort")
                .and_then(|x| x.as_u64())
                .and_then(|n| u16::try_from(n).ok())
                .filter(|&port| port > 0);
            if https_port.is_none() && http_port.is_none() {
                continue;
            }
            let version = v
                .get("version")
                .or_else(|| v.get("ideVersion"))
                .or_else(|| v.get("appVersion"))
                .or_else(|| v.get("serverVersion"))
                .and_then(|x| x.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            out.push(DaemonHubEntry {
                https_port,
                http_port,
                csrf_token: csrf,
                version,
                mtime_secs,
            });
        }
    }
    out.sort_by(|a, b| b.mtime_secs.cmp(&a.mtime_secs));
    out
}

async fn probe_antigravity_via_daemon_hubs_entries(
    hubs: Vec<DaemonHubEntry>,
) -> Option<LimitProviderStatus> {
    if hubs.is_empty() {
        return None;
    }

    let local_cli = build_loopback_http_client(Duration::from_millis(1200)).ok()?;
    let h2c_cli = build_loopback_h2c_client(Duration::from_millis(1200)).ok()?;

    let mut probed = 0usize;
    for hub in hubs {
        if probed >= 4 {
            break;
        }
        let https_open = hub
            .https_port
            .is_some_and(crate::hub::services::is_local_port_open);
        let http_open = hub
            .http_port
            .is_some_and(crate::hub::services::is_local_port_open);
        if !https_open && !http_open {
            continue;
        }
        probed += 1;

        let cached_http = hub.http_port.and_then(cached_hub_transport);
        let chosen = match select_hub_transport_from_evidence(&hub, cached_http, https_open, http_open) {
            Some(pair) => pair,
            None => {
                let Some(http_port) = hub.http_port.filter(|_| http_open) else {
                    continue;
                };
                let transport = probe_loopback_http_transport(&h2c_cli, http_port).await;
                (transport, http_port)
            }
        };

        let (transport, port) = chosen;
        let (client, scheme) = match transport {
            LocalRpcTransport::Https => (&local_cli, "https"),
            LocalRpcTransport::Http1 => (&local_cli, "http"),
            LocalRpcTransport::H2c => (&h2c_cli, "http"),
        };

        // Strictly send the business POST at most once per hub — never replay across protocols.
        if let Some(body) = call_antigravity_rpc(
            client,
            scheme,
            port,
            &hub.csrf_token,
            "RetrieveUserQuotaSummary",
            r#"{"forceRefresh":false}"#,
        )
        .await
        {
            let windows = parse_antigravity_quota_windows(&body);
            if !windows.is_empty() {
                let plan = call_antigravity_rpc(
                    client,
                    scheme,
                    port,
                    &hub.csrf_token,
                    "GetUserStatus",
                    ANTIGRAVITY_PROBE_META_BODY,
                )
                .await
                .and_then(|st| extract_antigravity_plan(&st))
                .or_else(|| Some("Local RPC".into()));
                return Some(finish_status(
                    "antigravity",
                    "Antigravity",
                    "local_auto".into(),
                    "subscription",
                    plan,
                    windows,
                    "",
                    None,
                    None,
                    None,
                ));
            }
        }
    }
    None
}

async fn probe_antigravity_via_daemon_hubs(
    roaming_app_data: Option<&Path>,
    home_dir: Option<&Path>,
) -> Option<LimitProviderStatus> {
    let mut daemon_dirs = Vec::new();
    if let Some(roaming) = roaming_app_data {
        daemon_dirs.push(roaming.join("AGY Lab").join("gemini").join("agy-lab").join("daemon"));
    }
    if let Some(home) = home_dir {
        let gem = home.join(".gemini");
        for product in ["antigravity", "antigravity-ide", "antigravity-cli"] {
            daemon_dirs.push(gem.join(product).join("daemon"));
        }
    }
    let hubs = discover_antigravity_daemon_hubs_in_dirs(&daemon_dirs);
    probe_antigravity_via_daemon_hubs_entries(hubs).await
}

pub(super) async fn probe_antigravity() -> LimitProviderStatus {
    let roaming = std::env::var_os("APPDATA").map(PathBuf::from);
    let home = dirs::home_dir();
    let um_dirs = discover_usage_monitor_data_dirs_with_roots(roaming.as_deref(), home.as_deref());

    // Tier 0: Live local usage-monitor standalone HTTP API (8788 / 8787 / configured standalonePort)
    if let Some(status) = probe_antigravity_via_usage_monitor_http(&um_dirs).await {
        return status;
    }

    // Tier 1: Millisecond native Antigravity 2.x daemon/hub_*.json discovery (zero PowerShell, cross-platform)
    if let Some(status) =
        probe_antigravity_via_daemon_hubs(roaming.as_deref(), home.as_deref()).await
    {
        return status;
    }

    // Tier 2: Zero-latency usage-monitor local plugin snapshot (works even without standalone HTTP)
    if let Some(status) = probe_antigravity_via_usage_monitor_cache(&um_dirs) {
        return status;
    }

    // Tier 3: Legacy Windows language_server CLI --csrf_token RPC fallback
    #[cfg(windows)]
    {
        if !has_antigravity_process_fast() {
            return unconfigured("antigravity", "Antigravity");
        }
        match tokio::time::timeout(Duration::from_secs(14), probe_antigravity_inner()).await {
            Ok(status) => status,
            // Do NOT silently swallow a genuine probe timeout when a local process is running.
            Err(_) => antigravity_timeout_status(true),
        }
    }
    #[cfg(not(windows))]
    {
        unconfigured("antigravity", "Antigravity")
    }
}

async fn probe_antigravity_inner() -> LimitProviderStatus {
    #[cfg(windows)]
    {
        use std::path::Path;
        if !has_antigravity_process_fast() {
            return unconfigured("antigravity", "Antigravity");
        }
        let ps = Path::new("powershell.exe");
        // Fast phase: inspect language_server command lines first without running a full netstat table
        // when only AGY Lab stdin-bridge processes (without legacy --csrf_token) are present.
        let script = r#"$procs = @(Get-CimInstance Win32_Process -Filter "Name LIKE 'language_server%' OR Name LIKE 'language-server%'"); $needPorts = $false; foreach ($p in $procs) { $c = "$($p.CommandLine)"; if ($c -match '--csrf_token|--extension_server_port|--hub-port') { $needPorts = $true; break } }; $ns = if ($needPorts) { netstat -ano -p tcp } else { @() }; foreach ($p in $procs) { $pidStr = "$($p.ProcessId)"; $ports = if ($needPorts) { ($ns | Select-String "LISTENING\s+$pidStr$" | ForEach-Object { if ($_ -match ':(\d+)\s+\S+\s+LISTENING') { $Matches[1] } } | Select-Object -Unique) -join ',' } else { '' }; "$($p.ProcessId)|$ports|$($p.CommandLine)" }"#;
        let stdout = match crate::monitor::tokscale::run_hidden_command_stdout(
            ps,
            &["-NoProfile", "-NonInteractive", "-Command", script],
            Duration::from_secs(10),
        )
        .await
        {
            Ok(out) => out,
            Err(_) => return antigravity_timeout_status(true),
        };

        let mut procs: Vec<(AgProc, Vec<u16>)> = stdout
            .lines()
            .filter_map(parse_antigravity_ps_line)
            .collect();

        if procs.is_empty() {
            return unconfigured("antigravity", "Antigravity");
        }
        procs.sort_by_key(|(p, _)| (p.rank, p.pid));

        let Ok(local_cli) = build_loopback_http_client(Duration::from_millis(1200)) else {
            return antigravity_timeout_status(true);
        };

        const PROBE_META_BODY: &str = r#"{"metadata":{"ideName":"antigravity","extensionName":"antigravity","ideVersion":"unknown","locale":"en"}}"#;

        let mut tried_stdin_bridge = false;
        let mut attempted_non_stdin_rpc = false;
        for (proc_info, ports) in procs.into_iter().take(4) {
            let stdin_bridge_no_csrf = proc_info.has_stdin_bridge_token
                && proc_info.csrf.is_empty()
                && proc_info.ext_port.is_none();
            if stdin_bridge_no_csrf {
                if tried_stdin_bridge {
                    continue;
                }
                tried_stdin_bridge = true;
            }
            let mut candidates: Vec<(&'static str, u16, String)> = Vec::new();
            if let Some(hp) = proc_info.hub_port {
                candidates.push(("https", hp, proc_info.csrf.clone()));
                candidates.push(("http", hp, proc_info.csrf.clone()));
            }
            let max_ports = if stdin_bridge_no_csrf { 2 } else { 6 };
            for p in ports.into_iter().take(max_ports) {
                candidates.push(("https", p, proc_info.csrf.clone()));
                candidates.push(("http", p, proc_info.csrf.clone()));
            }
            if let Some(ep) = proc_info.ext_port {
                let tok = proc_info
                    .ext_csrf
                    .clone()
                    .unwrap_or_else(|| proc_info.csrf.clone());
                candidates.push(("http", ep, tok));
            }

            if !candidates.is_empty() && !stdin_bridge_no_csrf {
                attempted_non_stdin_rpc = true;
            }

            // Tier 1: Grouped RetrieveUserQuotaSummary
            for (scheme, port, token) in &candidates {
                if let Some(body) = call_antigravity_rpc(
                    &local_cli,
                    scheme,
                    *port,
                    token,
                    "RetrieveUserQuotaSummary",
                    r#"{"forceRefresh":true}"#,
                )
                .await
                {
                    let windows = parse_antigravity_quota_windows(&body);
                    if !windows.is_empty() {
                        let plan = call_antigravity_rpc(
                            &local_cli,
                            scheme,
                            *port,
                            token,
                            "GetUserStatus",
                            PROBE_META_BODY,
                        )
                        .await
                        .and_then(|st| extract_antigravity_plan(&st))
                        .or_else(|| Some("Local RPC".into()));
                        return finish_status("antigravity", "Antigravity", "local_auto".into(), "subscription", plan, windows, "", None, None, None);
                    }
                }
            }

            if stdin_bridge_no_csrf {
                continue;
            }

            // Tier 2: Legacy GetUserStatus -> cascadeModelConfigData.clientModelConfigs
            for (scheme, port, token) in &candidates {
                if let Some(body) = call_antigravity_rpc(
                    &local_cli,
                    scheme,
                    *port,
                    token,
                    "GetUserStatus",
                    PROBE_META_BODY,
                )
                .await
                {
                    let windows = parse_antigravity_model_config_pools(
                        body.pointer("/userStatus/cascadeModelConfigData/clientModelConfigs"),
                    );
                    if !windows.is_empty() {
                        let plan = extract_antigravity_plan(&body).or_else(|| Some("Local RPC".into()));
                        return finish_status("antigravity", "Antigravity", "local_auto".into(), "subscription", plan, windows, "", None, None, None);
                    }
                }
            }

            // Tier 3: Fallback GetCommandModelConfigs
            for (scheme, port, token) in &candidates {
                if let Some(body) = call_antigravity_rpc(
                    &local_cli,
                    scheme,
                    *port,
                    token,
                    "GetCommandModelConfigs",
                    PROBE_META_BODY,
                )
                .await
                {
                    let windows =
                        parse_antigravity_model_config_pools(body.get("clientModelConfigs"));
                    if !windows.is_empty() {
                        return finish_status("antigravity", "Antigravity", "local_auto".into(), "subscription", Some("Local RPC".into()), windows, "", None, None, None);
                    }
                }
            }
        }

        classify_antigravity_probe_miss(attempted_non_stdin_rpc)
    }

    #[cfg(not(windows))]
    {
        unconfigured("antigravity", "Antigravity")
    }
}

async fn call_antigravity_rpc(
    client: &reqwest::Client,
    scheme: &str,
    port: u16,
    csrf: &str,
    method: &str,
    body_json: &str,
) -> Option<Value> {
    call_antigravity_rpc_on_host(client, "127.0.0.1", scheme, port, csrf, method, body_json).await
}

async fn call_antigravity_rpc_on_host(
    client: &reqwest::Client,
    host: &str,
    scheme: &str,
    port: u16,
    csrf: &str,
    method: &str,
    body_json: &str,
) -> Option<Value> {
    let url = build_loopback_rpc_url(host, scheme, port, method)?;
    let mut req = client
        .post(&url)
        .header("content-type", "application/json")
        .header("connect-protocol-version", "1")
        .body(body_json.to_string());
    if !csrf.is_empty() {
        req = req.header("x-codeium-csrf-token", csrf);
    }
    let resp = req.send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    crate::crypto_util::read_json_value(resp).await.ok()
}

fn extract_antigravity_plan(body: &Value) -> Option<String> {
    let candidates = [
        body.pointer("/userStatus/userTier/name"),
        body.pointer("/userStatus/planStatus/planInfo/planDisplayName"),
        body.pointer("/userStatus/planStatus/planInfo/displayName"),
        body.pointer("/userStatus/planStatus/planInfo/planName"),
    ];
    candidates
        .into_iter()
        .flatten()
        .find_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()))
        .map(str::to_string)
}

#[cfg(windows)]
fn parse_antigravity_model_config_pools(configs: Option<&Value>) -> Vec<LimitWindowItem> {
    let Some(arr) = configs.and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut pools: HashMap<&'static str, (f64, Option<i64>)> = HashMap::new();
    for cfg in arr {
        let model_id = cfg
            .pointer("/modelOrAlias/model")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if model_id.is_empty() || model_id.starts_with("MODEL_PLACEHOLDER_") {
            continue;
        }
        let Some(rem) = num_f64(cfg.pointer("/quotaInfo/remainingFraction")) else {
            continue;
        };
        let label = cfg
            .get("label")
            .and_then(|v| v.as_str())
            .unwrap_or(model_id);
        let lc = format!("{} {}", label, model_id).to_ascii_lowercase();
        let pool_name = if lc.contains("gemini") && lc.contains("pro") {
            "Gemini Pro"
        } else if lc.contains("gemini") && lc.contains("flash") {
            "Gemini Flash"
        } else {
            "Claude"
        };
        let reset = parse_timestamp_to_unix_secs(cfg.pointer("/quotaInfo/resetTime"));
        let entry = pools.entry(pool_name).or_insert((rem, reset));
        if rem < entry.0 {
            *entry = (rem, reset);
        }
    }
    let mut out = Vec::new();
    for name in ["Gemini Pro", "Gemini Flash", "Claude"] {
        if let Some((rem, reset)) = pools.get(name) {
            let used = ((1.0 - *rem) * 100.0).clamp(0.0, 100.0);
            out.push(make_window(name, used, *reset, None, None));
        }
    }
    out
}

fn parse_antigravity_quota_windows(body: &Value) -> Vec<LimitWindowItem> {
    let summary = body
        .get("response")
        .or_else(|| body.get("summary"))
        .unwrap_or(body);
    let Some(groups) = summary.get("groups").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let now_s = now_unix_secs();
    let mut out = Vec::new();
    for g in groups {
        let gname = g
            .get("displayName")
            .and_then(|v| v.as_str())
            .unwrap_or("Quota")
            .trim();
        let Some(buckets) = g.get("buckets").and_then(|v| v.as_array()) else {
            continue;
        };
        for b in buckets {
            if b.get("disabled").and_then(|v| v.as_bool()) == Some(true) {
                continue;
            }
            let reset = parse_timestamp_to_unix_secs(b.get("resetTime"));
            let frac = num_f64(b.get("remainingFraction"))
                .or_else(|| {
                    b.get("remaining")
                        .and_then(|r| num_f64(r.get("remainingFraction").or_else(|| r.get("value"))))
                })
                // Proto3 omits numeric 0.0 when a quota bucket is fully exhausted; treat a valid future resetTime as 0% remaining.
                .or_else(|| reset.filter(|&ts| ts > now_s).map(|_| 0.0));
            let Some(rem_frac) = frac else {
                continue;
            };
            let used = ((1.0 - rem_frac) * 100.0).clamp(0.0, 100.0);
            let b_label = b
                .get("displayName")
                .or_else(|| b.get("window"))
                .and_then(|v| v.as_str())
                .unwrap_or("窗口");
            out.push(make_window(
                &format!("{} {}", gname, b_label),
                used,
                reset,
                None,
                None,
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::http::friendly_parse_error_hint;
    use super::super::{fallback_with_cache, now_unix_secs, tests::mk_test_lim};

    #[test]
    fn antigravity_timeout_returns_error_when_process_exists_and_parses_single_ps_line() {
        let err_st = antigravity_timeout_status(true);
        assert_eq!(err_st.status, "error");
        let prev = mk_test_lim("antigravity", "Antigravity", "ok", "subscription", Some(60.0), None, None, None);
        let cached = fallback_with_cache(err_st, Some(&prev));
        assert_eq!(cached.status, "cached");
        assert_eq!(cached.windows.len(), 1);

        let uncfg_st = antigravity_timeout_status(false);
        assert_eq!(uncfg_st.status, "unconfigured");

        let parsed = parse_antigravity_ps_line(
            r#"4242|50101,50102|"C:\Program Files\Antigravity\language_server_windows_x64.exe" --csrf_token tok123 --hub-port 50101"#,
        )
        .expect("expected parsed AgProc");
        assert_eq!(parsed.0.pid, 4242);
        assert_eq!(parsed.0.csrf, "tok123");
        assert_eq!(parsed.0.hub_port, Some(50101));
        assert_eq!(parsed.1, vec![50101, 50102]);

        // AGY Lab stdin-bridge-only (no --csrf_token) -> unconfigured; classic IDE RPC timeout -> error
        assert_eq!(classify_antigravity_probe_miss(false).status, "unconfigured");
        let ide_miss = classify_antigravity_probe_miss(true);
        assert_eq!(ide_miss.status, "error");
        assert!(ide_miss.error_message.as_deref().unwrap_or("").contains("探测超时"));
        assert!(!friendly_parse_error_hint("unexpected EOF").contains("EOF"));
    }

    #[test]
    fn parse_usage_monitor_telemetry_and_history_handles_multi_pool_and_rejects_unrelated_json() {
        // Non-usage-monitor response (e.g. cmdc-pak on 8787) must be ignored cleanly
        let unrelated = serde_json::json!({ "ok": true, "service": "cmdc-pak" });
        assert!(parse_usage_monitor_telemetry_status(&unrelated, None).is_none());

        let telemetry = serde_json::json!({
            "account": {
                "status": "signedIn",
                "tierName": "Google AI Ultra",
                "tierMultiplier": "20x",
                "planName": "20x"
            },
            "quotas": {
                "activePool": {
                    "poolKey": "Gemini",
                    "poolLabel": "Gemini",
                    "isAvailable": true,
                    "has5h": true,
                    "hasWeekly": true,
                    "remainingPct": 84.6,
                    "weeklyRemainingPct": 50.1,
                    "resetTime": "2026-12-24T11:27:12Z",
                    "weeklyResetTime": "2026-12-29T05:10:50Z"
                }
            }
        });
        let extra = vec![serde_json::json!({
            "poolKey": "Claude & GPT",
            "poolLabel": "Claude & GPT",
            "remainingPct": 0.0,
            "weeklyRemainingPct": 25.0,
            "weeklyResetTime": "2026-12-25T14:26:10.000Z"
        })];

        let st = parse_usage_monitor_telemetry_status(&telemetry, Some(&extra))
            .expect("expected parsed usage-monitor status");
        assert_eq!(st.id, "antigravity");
        assert_eq!(st.credential_source, "local_auto");
        assert_eq!(st.plan_label.as_deref(), Some("Google AI Ultra 20x"));
        assert_eq!(st.windows.len(), 4);
        assert_eq!(st.windows[0].label, "Gemini 5h");
        assert!((st.windows[0].used_percent - 15.4).abs() < 0.05);
        assert_eq!(st.windows[1].label, "Gemini 周");
        assert!((st.windows[1].used_percent - 49.9).abs() < 0.05);
        assert_eq!(st.windows[2].label, "Claude & GPT 5h");
        assert!((st.windows[2].used_percent - 100.0).abs() < 0.05);
        assert_eq!(st.windows[3].label, "Claude & GPT 周");
        assert!((st.windows[3].used_percent - 75.0).abs() < 0.05);

        // Fresh vs stale history snapshots
        let now_ms = 2_000_000_000_000u64;
        let hist = serde_json::json!({
            "accounts": {
                "stale@example.com": {
                    "latestSnapshot": {
                        "fetchedAt": now_ms - (30 * 3600 * 1000),
                        "tierName": "Old Tier",
                        "pools": [{ "poolKey": "Gemini", "remainingPct": 10.0 }]
                    }
                },
                "active@example.com": {
                    "latestSnapshot": {
                        "fetchedAt": now_ms - 60_000,
                        "tierName": "Google AI Ultra",
                        "tierMultiplier": "20x",
                        "pools": [{ "poolKey": "Gemini", "remainingPct": 80.0, "weeklyRemainingPct": 60.0 }]
                    }
                }
            }
        });
        let parsed_hist =
            parse_usage_monitor_history_snapshot(&hist, now_ms, USAGE_MONITOR_CACHE_MAX_AGE_MS)
                .expect("expected fresh snapshot");
        assert_eq!(parsed_hist.1.as_deref(), Some("Google AI Ultra 20x"));
        assert_eq!(parsed_hist.2.len(), 1);
    }

    #[test]
    fn parse_antigravity_quota_windows_handles_proto3_omitted_zero_and_daemon_hub_discovery() {
        let future_ts = now_unix_secs() + 7200;
        let rpc_body = serde_json::json!({
            "groups": [{
                "displayName": "Claude & GPT",
                "buckets": [{
                    "displayName": "5h",
                    "resetTime": future_ts
                }]
            }]
        });
        let windows = parse_antigravity_quota_windows(&rpc_body);
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].label, "Claude & GPT 5h");
        assert!((windows[0].used_percent - 100.0).abs() < 0.01);

        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path().join("daemon");
        fs::create_dir_all(&d).unwrap();
        fs::write(
            d.join("hub_19010.json"),
            r#"{"pid":1234,"httpsPort":19009,"httpPort":19010,"csrfToken":"tok_abc"}"#,
        )
        .unwrap();
        fs::write(d.join("unrelated.json"), r#"{"httpPort":9999}"#).unwrap();

        let hubs = discover_antigravity_daemon_hubs_in_dirs(&[d]);
        assert_eq!(hubs.len(), 1);
        assert_eq!(hubs[0].https_port, Some(19009));
        assert_eq!(hubs[0].http_port, Some(19010));
        assert_eq!(hubs[0].csrf_token, "tok_abc");
    }

    #[test]
    fn h2c_client_builder_and_protocol_selection_by_version_and_port() {
        // Both loopback HTTP/1.1+HTTPS and h2c clients must build cleanly with reqwest/http2 enabled.
        assert!(build_loopback_http_client(Duration::from_millis(800)).is_ok());
        assert!(build_loopback_h2c_client(Duration::from_millis(800)).is_ok());

        assert_eq!(version_supports_h2c(Some("2.41.1")), Some(true));
        assert_eq!(version_supports_h2c(Some("v2.42.0-beta.1")), Some(true));
        assert_eq!(version_supports_h2c(Some("2.41.0")), Some(false));
        assert_eq!(version_supports_h2c(Some("1.9.3")), Some(false));
        assert_eq!(version_supports_h2c(None), None);

        let modern_hub = DaemonHubEntry {
            https_port: Some(19009),
            http_port: Some(19010),
            csrf_token: "tok".into(),
            version: Some("2.41.1".into()),
            mtime_secs: 10,
        };
        assert_eq!(
            select_hub_transport_from_evidence(&modern_hub, None, true, true),
            Some((LocalRpcTransport::H2c, 19010))
        );

        let legacy_hub = DaemonHubEntry {
            https_port: Some(19009),
            http_port: Some(19010),
            csrf_token: "tok".into(),
            version: Some("2.40.0".into()),
            mtime_secs: 10,
        };
        assert_eq!(
            select_hub_transport_from_evidence(&legacy_hub, None, true, true),
            Some((LocalRpcTransport::Https, 19009))
        );
        assert_eq!(
            select_hub_transport_from_evidence(&legacy_hub, None, false, true),
            Some((LocalRpcTransport::Http1, 19010))
        );

        let unknown_http_only = DaemonHubEntry {
            https_port: None,
            http_port: Some(19010),
            csrf_token: "tok".into(),
            version: None,
            mtime_secs: 10,
        };
        assert_eq!(
            select_hub_transport_from_evidence(&unknown_http_only, None, false, true),
            None
        );
        assert_eq!(
            select_hub_transport_from_evidence(
                &unknown_http_only,
                Some(LocalRpcTransport::H2c),
                false,
                true
            ),
            Some((LocalRpcTransport::H2c, 19010))
        );
    }

    #[tokio::test]
    async fn loopback_rpc_rejects_non_loopback_hosts_without_sending() {
        assert!(build_loopback_rpc_url("127.0.0.1", "http", 19010, "GetUserStatus").is_some());
        assert!(build_loopback_rpc_url("localhost", "https", 19009, "GetUserStatus").is_some());
        assert!(build_loopback_rpc_url("::1", "http", 19010, "GetUserStatus").is_some());
        assert!(build_loopback_rpc_url("192.168.1.10", "http", 19010, "GetUserStatus").is_none());
        assert!(build_loopback_rpc_url("example.com", "https", 443, "GetUserStatus").is_none());
        assert!(build_loopback_rpc_url("169.254.169.254", "http", 80, "GetUserStatus").is_none());
        assert!(build_loopback_rpc_url("127.0.0.1", "ftp", 19010, "GetUserStatus").is_none());
        assert!(build_loopback_rpc_url("127.0.0.1", "http", 0, "GetUserStatus").is_none());

        let cli = build_loopback_http_client(Duration::from_millis(500)).unwrap();
        let res = call_antigravity_rpc_on_host(
            &cli,
            "192.168.1.10",
            "http",
            19010,
            "tok",
            "RetrieveUserQuotaSummary",
            "{}",
        )
        .await;
        assert!(res.is_none());
    }

    #[tokio::test]
    async fn daemon_hub_unknown_version_probes_without_payload_and_sends_post_at_most_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let h2c_probes = Arc::new(AtomicUsize::new(0));
        let post_hits = Arc::new(AtomicUsize::new(0));
        let h2c_probes_srv = Arc::clone(&h2c_probes);
        let post_hits_srv = Arc::clone(&post_hits);

        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let h2c_c = Arc::clone(&h2c_probes_srv);
                let post_c = Arc::clone(&post_hits_srv);
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    let Ok(n) = sock.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    let head = &buf[..n];
                    if head.starts_with(b"PRI * HTTP/2.0") {
                        h2c_c.fetch_add(1, Ordering::SeqCst);
                        // Reject h2c cleanly so payload-free probe selects HTTP/1.1.
                        let _ = sock
                            .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                    } else if head.starts_with(b"POST ") {
                        post_c.fetch_add(1, Ordering::SeqCst);
                        // Return 500 to prove a failed business POST is never replayed across protocols.
                        let _ = sock
                            .write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                    } else {
                        let _ = sock
                            .write_all(b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                    }
                });
            }
        });

        let hub = DaemonHubEntry {
            https_port: None,
            http_port: Some(port),
            csrf_token: "tok_single_post".into(),
            version: None,
            mtime_secs: 1,
        };
        let status = probe_antigravity_via_daemon_hubs_entries(vec![hub]).await;
        assert!(status.is_none());
        assert!(
            h2c_probes.load(Ordering::SeqCst) >= 1,
            "unknown-version HTTP hub must run payload-free h2c probe first"
        );
        assert_eq!(
            post_hits.load(Ordering::SeqCst),
            1,
            "business POST must be sent strictly at most once even when it fails"
        );
        assert_eq!(cached_hub_transport(port), Some(LocalRpcTransport::Http1));

        srv.abort();
    }
}
