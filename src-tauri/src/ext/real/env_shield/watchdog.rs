use super::config_gen::{generate_mihomo_config_yaml, ChannelListenerSpec, ProxyNodeSpec};
use super::EnvShieldError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::{IpAddr, TcpListener as StdTcpListener};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::process::Child;
use tokio::sync::Mutex as AsyncMutex;

pub const PRE_OPEN_VERIFY_TIMEOUT: Duration = Duration::from_secs(4);

pub const UNSUPPORTED_EXIT_COUNTRIES: &[&str] = &[
    "CN", "HK", "MO", "RU", "BY", "KP", "IR", "CU", "SY", "VE",
];

/// Progressive backoff ladder (seconds) for static-residential IP drift wait-and-recover
/// (adapted from Claude-Cage v0.2.9 PR #2063).
pub const IP_DRIFT_RECOVERY_BACKOFF_SECS: [u64; 5] = [30, 60, 120, 240, 300];

/// Returns the wait delay in seconds for the given zero-based retry attempt, capped at 300s
/// (`30 -> 60 -> 120 -> 240 -> 300 -> 300`).
pub fn drift_recovery_backoff_for_attempt(attempt: u32) -> u64 {
    let idx = (attempt as usize).min(IP_DRIFT_RECOVERY_BACKOFF_SECS.len() - 1);
    IP_DRIFT_RECOVERY_BACKOFF_SECS[idx]
}

fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Strict eligibility classification for automatic static-residential IP drift recovery.
/// Only already-verified `Protected` static-residential channels with pure IP drift in an
/// allowed, expected country are eligible.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriftRecoveryEligibility {
    Eligible,
    NotVerifiedProtected,
    NotStaticResidential,
    RestrictedRegion,
    CountryDrift,
    ManuallyPausedOrStopped,
    ProbeOrInvalidExit,
}

/// Diagnostic snapshot of a channel's static-residential IP drift recovery state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriftRecoveryStatus {
    pub active: bool,
    pub attempt: u32,
    pub next_retry_at_unix: Option<u64>,
    pub last_sample_error: Option<String>,
    pub last_recheck_error: Option<String>,
    pub generation: u64,
    pub expected_ip: Option<String>,
}

/// Outcome of a single retry step evaluated by `DriftRecoveryPlan`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriftRecoveryStepOutcome {
    /// Recovery task was already inactive or superseded by a newer generation (switch/pause/stop).
    Cancelled,
    /// Original static IP returned AND full `evaluate_exit_policy` recheck passed.
    Recovered { exit_ip: String, country: String },
    /// Probe failed, IP still drifted, or full policy recheck failed -> remain tripped and wait.
    RetryScheduled {
        attempt: u32,
        delay_secs: u64,
        next_retry_at_unix: u64,
    },
    /// Exit shifted into a restricted/high-risk region -> cancel auto-recovery immediately.
    AbortedNonRecoverable { reason: String },
}

/// Pure wait-and-recover state machine for static-residential IP drift (Claude-Cage v0.2.9 PR #2063).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriftRecoveryPlan {
    pub active: bool,
    pub attempt: u32,
    pub next_retry_at_unix: u64,
    pub last_sample_error: Option<String>,
    pub last_recheck_error: Option<String>,
    pub generation: u64,
    pub expected_ip: String,
    pub expected_country: Option<String>,
}

impl DriftRecoveryPlan {
    pub fn start(
        expected_ip: String,
        expected_country: Option<String>,
        generation: u64,
        now_unix: u64,
        initial_sample_error: String,
    ) -> Self {
        let initial_delay = drift_recovery_backoff_for_attempt(0);
        Self {
            active: true,
            attempt: 0,
            next_retry_at_unix: now_unix.saturating_add(initial_delay),
            last_sample_error: Some(initial_sample_error),
            last_recheck_error: None,
            generation,
            expected_ip,
            expected_country,
        }
    }

    /// Cancels any pending recovery retry when switching nodes, pausing, or stopping the channel,
    /// advancing `generation` while preserving recent sample/recheck errors for diagnostics.
    pub fn cancel(&mut self, next_generation: u64) {
        self.active = false;
        self.generation = next_generation;
    }

    pub fn status(&self) -> DriftRecoveryStatus {
        DriftRecoveryStatus {
            active: self.active,
            attempt: self.attempt,
            next_retry_at_unix: self.active.then_some(self.next_retry_at_unix),
            last_sample_error: self.last_sample_error.clone(),
            last_recheck_error: self.last_recheck_error.clone(),
            generation: self.generation,
            expected_ip: Some(self.expected_ip.clone()),
        }
    }

    /// Evaluates one recovery sample against `expected_generation` and the full exit policy gate.
    pub fn evaluate_retry(
        &mut self,
        expected_generation: u64,
        obs: Result<&ExitObservation, &str>,
        now_unix: u64,
    ) -> DriftRecoveryStepOutcome {
        if !self.active || self.generation != expected_generation {
            return DriftRecoveryStepOutcome::Cancelled;
        }

        let exit_obs = match obs {
            Ok(o) => o,
            Err(sample_err) => {
                self.last_sample_error = Some(sample_err.to_string());
                self.attempt = self.attempt.saturating_add(1);
                let delay = drift_recovery_backoff_for_attempt(self.attempt);
                self.next_retry_at_unix = now_unix.saturating_add(delay);
                return DriftRecoveryStepOutcome::RetryScheduled {
                    attempt: self.attempt,
                    delay_secs: delay,
                    next_retry_at_unix: self.next_retry_at_unix,
                };
            }
        };

        let observed_country = exit_obs.country_code.trim().to_ascii_uppercase();
        if UNSUPPORTED_EXIT_COUNTRIES.contains(&observed_country.as_str()) {
            let reason = evaluate_exit_policy(
                Some(&self.expected_ip),
                self.expected_country.as_deref(),
                Ok(exit_obs),
            )
            .err()
            .unwrap_or_else(|| {
                format!(
                    "复检期间出口落在受限地区（{}），已终止自动恢复（代码 env.region_blocked）",
                    observed_country
                )
            });
            self.last_recheck_error = Some(reason.clone());
            self.active = false;
            return DriftRecoveryStepOutcome::AbortedNonRecoverable { reason };
        }

        let observed_ip = exit_obs.ip.trim();
        let expected_ip = self.expected_ip.trim();
        if observed_ip != expected_ip {
            self.last_sample_error = Some(format!(
                "固定住宅出口 IP 尚未恢复（锁定 {}，实测 {}）（代码 env.ip_mismatch）",
                expected_ip, observed_ip
            ));
            self.attempt = self.attempt.saturating_add(1);
            let delay = drift_recovery_backoff_for_attempt(self.attempt);
            self.next_retry_at_unix = now_unix.saturating_add(delay);
            return DriftRecoveryStepOutcome::RetryScheduled {
                attempt: self.attempt,
                delay_secs: delay,
                next_retry_at_unix: self.next_retry_at_unix,
            };
        }

        // Original IP returned -> MUST pass complete `evaluate_exit_policy` recheck before releasing!
        match evaluate_exit_policy(
            Some(expected_ip),
            self.expected_country.as_deref(),
            Ok(exit_obs),
        ) {
            Ok(()) => {
                self.active = false;
                self.last_recheck_error = None;
                DriftRecoveryStepOutcome::Recovered {
                    exit_ip: observed_ip.to_string(),
                    country: observed_country,
                }
            }
            Err(recheck_err) => {
                self.last_recheck_error = Some(recheck_err);
                self.attempt = self.attempt.saturating_add(1);
                let delay = drift_recovery_backoff_for_attempt(self.attempt);
                self.next_retry_at_unix = now_unix.saturating_add(delay);
                DriftRecoveryStepOutcome::RetryScheduled {
                    attempt: self.attempt,
                    delay_secs: delay,
                    next_retry_at_unix: self.next_retry_at_unix,
                }
            }
        }
    }
}

/// Strictly classifies whether a tripped channel may enter automatic static-residential IP drift
/// recovery. Restricted regions, country drift, unverified drafts, non-residential nodes, and
/// manually paused/stopped channels are unconditionally denied.
pub fn classify_drift_recovery_eligibility(
    prev_state: &ChannelGuardState,
    manually_paused: bool,
    lock_exit_ip: bool,
    locked_ip: Option<&str>,
    expected_country: Option<&str>,
    obs: Result<&ExitObservation, &str>,
) -> DriftRecoveryEligibility {
    if manually_paused || matches!(prev_state, ChannelGuardState::Stopped) {
        return DriftRecoveryEligibility::ManuallyPausedOrStopped;
    }
    if !prev_state.is_protected() {
        return DriftRecoveryEligibility::NotVerifiedProtected;
    }
    let Some(lock_ip) = locked_ip.map(str::trim).filter(|s| !s.is_empty()) else {
        return DriftRecoveryEligibility::NotStaticResidential;
    };
    if !lock_exit_ip {
        return DriftRecoveryEligibility::NotStaticResidential;
    }
    let Ok(exit_obs) = obs else {
        return DriftRecoveryEligibility::ProbeOrInvalidExit;
    };

    let observed_ip = exit_obs.ip.trim();
    if observed_ip.is_empty() {
        return DriftRecoveryEligibility::ProbeOrInvalidExit;
    }
    if let Ok(parsed_ip) = observed_ip.parse::<IpAddr>() {
        if parsed_ip.is_loopback() || parsed_ip.is_unspecified() {
            return DriftRecoveryEligibility::ProbeOrInvalidExit;
        }
    }

    let country = exit_obs.country_code.trim().to_ascii_uppercase();
    if country.len() != 2 || !country.chars().all(|c| c.is_ascii_alphabetic()) {
        return DriftRecoveryEligibility::ProbeOrInvalidExit;
    }
    if UNSUPPORTED_EXIT_COUNTRIES.contains(&country.as_str()) {
        return DriftRecoveryEligibility::RestrictedRegion;
    }
    if let Some(exp_c) = expected_country.map(str::trim).filter(|s| !s.is_empty()) {
        if country != exp_c.to_ascii_uppercase() {
            return DriftRecoveryEligibility::CountryDrift;
        }
    }

    if observed_ip != lock_ip {
        DriftRecoveryEligibility::Eligible
    } else {
        DriftRecoveryEligibility::ProbeOrInvalidExit
    }
}

#[cfg(windows)]
const CREATE_NO_WINDOW_FLAG: u32 = 0x0800_0000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitObservation {
    pub ip: String,
    pub country_code: String,
    pub latency_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ChannelGuardState {
    Stopped,
    Verifying,
    Protected { exit_ip: String, country: String },
    TrippedReject { reason: String },
}

impl ChannelGuardState {
    pub fn short_state_tag(&self) -> &'static str {
        match self {
            Self::Stopped => "stopped",
            Self::Verifying => "verifying",
            Self::Protected { .. } => "protected",
            Self::TrippedReject { .. } => "tripped_reject",
        }
    }

    pub fn is_protected(&self) -> bool {
        matches!(self, Self::Protected { .. })
    }
}

/// Pure policy evaluator for pre-open verification and runtime exit-drift detection.
/// Rejects probe failures/timeouts, loopback/invalid IPs, unsupported high-risk regions (`CN/HK/MO/RU/...`),
/// country drift, and static residential IP drift.
pub fn evaluate_exit_policy(
    locked_ip: Option<&str>,
    expected_country: Option<&str>,
    obs: Result<&ExitObservation, &str>,
) -> Result<(), String> {
    let observation = obs.map_err(|e| {
        format!(
            "专属通道 4 秒出口连通性校验未通过（{}），已按零直连策略阻断",
            e
        )
    })?;

    let ip_trimmed = observation.ip.trim();
    if ip_trimmed.is_empty() {
        return Err("出口探测未返回有效公网 IP，已阻断通道".to_string());
    }
    if let Ok(parsed_ip) = ip_trimmed.parse::<IpAddr>() {
        if parsed_ip.is_loopback() || parsed_ip.is_unspecified() {
            return Err(format!(
                "出口 IP 异常指向本地回环或未指定地址（{}），已阻断通道",
                ip_trimmed
            ));
        }
    }

    let country = observation.country_code.trim().to_ascii_uppercase();
    if country.len() != 2 || !country.chars().all(|c| c.is_ascii_alphabetic()) {
        return Err("未能识别出口所属国家/地区代码，已按零直连策略阻断".to_string());
    }

    if UNSUPPORTED_EXIT_COUNTRIES.contains(&country.as_str()) {
        return Err(format!(
            "出口落在平台受限或高风控地区（{}），已自动熔断防止账号连坐",
            country
        ));
    }

    if let Some(exp_c) = expected_country.map(str::trim).filter(|s| !s.is_empty()) {
        let exp_upper = exp_c.to_ascii_uppercase();
        if country != exp_upper {
            return Err(format!(
                "出口国家发生漂移（绑定 {}，实测 {}），已触发断网熔断",
                exp_upper, country
            ));
        }
    }

    if let Some(lock_ip) = locked_ip.map(str::trim).filter(|s| !s.is_empty()) {
        if ip_trimmed != lock_ip {
            return Err(format!(
                "固定住宅出口 IP 发生漂移（锁定 {}，实测 {}），已立即掐断连接防掉线",
                lock_ip, ip_trimmed
            ));
        }
    }

    Ok(())
}

fn sanitize_channel_key(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "slot".to_string()
    } else {
        cleaned
    }
}

pub fn parse_exit_probe_body(body: &str, latency_ms: u64) -> Result<ExitObservation, String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Err("出口探测响应为空".to_string());
    }
    if trimmed.starts_with('{') {
        let val: Value =
            serde_json::from_str(trimmed).map_err(|e| format!("解析出口探测 JSON 失败: {}", e))?;
        let ip = val
            .get("ip")
            .or_else(|| val.get("query"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let country = val
            .get("country_code")
            .or_else(|| val.get("country"))
            .or_else(|| val.get("countryCode"))
            .or_else(|| val.get("loc"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_ascii_uppercase();
        if ip.is_empty() || country.is_empty() {
            return Err("出口探测 JSON 缺少 ip 或 country 字段".to_string());
        }
        return Ok(ExitObservation {
            ip,
            country_code: country,
            latency_ms,
        });
    }

    // Also support Cloudflare `cdn-cgi/trace` key=value lines (`ip=...\nloc=US\n`)
    let mut ip = String::new();
    let mut loc = String::new();
    for line in trimmed.lines() {
        if let Some(v) = line.strip_prefix("ip=") {
            ip = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("loc=") {
            loc = v.trim().to_ascii_uppercase();
        }
    }
    if !ip.is_empty() && !loc.is_empty() {
        return Ok(ExitObservation {
            ip,
            country_code: loc,
            latency_ms,
        });
    }
    Err("无法识别的出口探测返回格式".to_string())
}

/// Probes outbound IP & country strictly through `http://127.0.0.1:<local_proxy_port>` within `timeout` (default 4s).
pub async fn probe_exit_via_local_port(
    local_proxy_port: u16,
    probe_url: &str,
    timeout: Duration,
) -> Result<ExitObservation, String> {
    let capped_timeout = timeout.min(PRE_OPEN_VERIFY_TIMEOUT);
    let proxy_uri = format!("http://127.0.0.1:{}", local_proxy_port);
    let proxy = reqwest::Proxy::all(&proxy_uri)
        .map_err(|e| format!("构造本地通道代理失败: {}", e))?;
    let client = reqwest::Client::builder()
        .proxy(proxy)
        .connect_timeout(capped_timeout)
        .timeout(capped_timeout)
        .user_agent("curl/8.7.1")
        .build()
        .map_err(|e| format!("初始化出口核验客户端失败: {}", e))?;

    let start = Instant::now();
    let resp = tokio::time::timeout(capped_timeout, client.get(probe_url).send())
        .await
        .map_err(|_| "4 秒出口连通超时".to_string())?
        .map_err(|e| {
            if e.is_timeout() {
                "4 秒出口连通超时".to_string()
            } else {
                "无法通过所选代理节点连通出口".to_string()
            }
        })?;

    if !resp.status().is_success() {
        return Err(format!("探测服务返回 HTTP {}", resp.status().as_u16()));
    }
    let text = tokio::time::timeout(capped_timeout, resp.text())
        .await
        .map_err(|_| "读取出口探测响应超时".to_string())?
        .map_err(|e| format!("读取出口探测响应失败: {}", e))?;
    let latency_ms = start.elapsed().as_millis() as u64;
    parse_exit_probe_body(&text, latency_ms)
}

/// Pure policy wrapper used by `precheck_exit_before_bind` and offline tests to verify
/// outbound connectivity, restricted-country compliance, expected country, and optional static IP.
pub fn evaluate_precheck_exit_observation(
    expected_country: Option<&str>,
    locked_ip: Option<&str>,
    probe_result: Result<ExitObservation, String>,
) -> Result<ExitObservation, String> {
    match probe_result {
        Ok(obs) => {
            evaluate_exit_policy(locked_ip, expected_country, Ok(&obs))?;
            Ok(obs)
        }
        Err(err) => {
            let reason = evaluate_exit_policy(locked_ip, expected_country, Err(&err))
                .err()
                .unwrap_or(err);
            Err(reason)
        }
    }
}

/// Pre-bind network exit precheck (4-second hard timeout): verifies proxy reachability and
/// region/IP compliance via `probe_exit_via_local_port` + `evaluate_exit_policy` BEFORE writing
/// a new account-slot binding. Does not mutate channel watchdog state.
pub async fn precheck_exit_before_bind(
    local_proxy_port: u16,
    expected_country: Option<&str>,
    locked_ip: Option<&str>,
    probe_url: &str,
) -> Result<ExitObservation, String> {
    if local_proxy_port == 0 {
        return Err("绑定前出口预检失败：本地代理端口无效（代码 env.proxy_unreachable）".to_string());
    }
    let probe_res =
        probe_exit_via_local_port(local_proxy_port, probe_url, PRE_OPEN_VERIFY_TIMEOUT).await;
    evaluate_precheck_exit_observation(expected_country, locked_ip, probe_res)
}

#[derive(Debug, Clone)]
pub struct ChannelWatchMeta {
    pub channel_id: String,
    pub local_port: u16,
    pub lock_exit_ip: bool,
    pub locked_ip: Option<String>,
    pub expected_country: Option<String>,
    pub bound_node_id: Option<String>,
    pub consecutive_probe_failures: u32,
    pub state: ChannelGuardState,
    pub manually_paused: bool,
    pub generation: u64,
    pub drift_recovery: Option<DriftRecoveryPlan>,
}

fn redact_mihomo_diagnostic(raw: &str, secrets: &[&str]) -> String {
    let mut cleaned = crate::log_vault::LogVault::redact(raw);
    for s in secrets {
        let trimmed = s.trim();
        if trimmed.len() >= 4 {
            cleaned = cleaned.replace(trimmed, "[REDACTED]");
        }
    }
    let tail: Vec<&str> = cleaned
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .rev()
        .take(5)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    tail.join(" | ")
}

pub(crate) fn translate_mihomo_exit_error(stderr_tail: &str, exit_desc: &str) -> String {
    let lower = stderr_tail.to_ascii_lowercase();
    if lower.contains("address already in use") || lower.contains("bind:") {
        return format!(
            "代理内核启动失败：专属监听端口已被其他程序占用（请关闭占用端口的程序后重试）。摘要：{}",
            stderr_tail
        );
    }
    if lower.contains("permission denied") || lower.contains("access is denied") {
        return format!(
            "代理内核启动失败：权限不足或被安全软件拦截（请检查杀毒软件是否隔离了 mihomo）。摘要：{}",
            stderr_tail
        );
    }
    if lower.contains("invalid") || lower.contains("yaml") || lower.contains("parse") || lower.contains("config") {
        return format!(
            "代理内核拒绝了生成的节点配置（请检查节点地址、协议与密码/UUID 是否完整）。摘要：{}",
            stderr_tail
        );
    }
    if stderr_tail.is_empty() {
        format!(
            "代理内核启动后立即退出（{}），请检查节点配置或是否被系统安全软件拦截",
            exit_desc
        )
    } else {
        format!("代理内核启动异常退出（{}）：{}", exit_desc, stderr_tail)
    }
}

struct ManagedMihomoChild {
    child: Option<Child>,
    #[cfg(windows)]
    job: Option<crate::platform::win::KillOnCloseJob>,
    #[cfg(unix)]
    pgid: Option<i32>,
}

impl ManagedMihomoChild {
    async fn kill_and_cleanup(&mut self) {
        #[cfg(windows)]
        {
            if let Some(ref job) = self.job {
                let _ = crate::platform::win::terminate_job(job);
            }
        }
        #[cfg(unix)]
        {
            if let Some(pgid) = self.pgid {
                if pgid > 0 {
                    unsafe {
                        let _ = libc::killpg(pgid, libc::SIGTERM);
                    }
                }
            }
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.kill().await;
            let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
        }
        #[cfg(unix)]
        {
            if let Some(pgid) = self.pgid.take() {
                if pgid > 0 {
                    unsafe {
                        let _ = libc::killpg(pgid, libc::SIGKILL);
                    }
                }
            }
        }
        #[cfg(windows)]
        {
            self.job = None;
        }
    }
}

impl Drop for ManagedMihomoChild {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            if let Some(ref job) = self.job {
                let _ = crate::platform::win::terminate_job(job);
            }
        }
        #[cfg(unix)]
        {
            if let Some(pgid) = self.pgid.take() {
                if pgid > 0 {
                    unsafe {
                        let _ = libc::killpg(pgid, libc::SIGKILL);
                    }
                }
            }
        }
    }
}

#[derive(Clone)]
struct ControllerRuntimeSnapshot {
    ctrl_port: u16,
    ctrl_secret: String,
    physical_iface: String,
    enable_tun: bool,
    nodes: Vec<ProxyNodeSpec>,
    resolved_secrets: HashMap<String, String>,
    listeners: Vec<ChannelListenerSpec>,
    runtime_yaml_path: Option<PathBuf>,
}

type TripHook = Arc<dyn Fn(&str, &str) + Send + Sync>;

/// Supervises the isolated external `mihomo` process (zero orphan residue on exit),
/// enforces pre-open 4s exit verification, and trips any drifted channel to `REJECT`
/// while immediately severing active connections via `DELETE /connections`.
pub struct EnvShieldWatchdog {
    ctrl_client: reqwest::Client,
    runtime: Arc<RwLock<ControllerRuntimeSnapshot>>,
    channels: Arc<RwLock<HashMap<String, ChannelWatchMeta>>>,
    process: Arc<AsyncMutex<Option<ManagedMihomoChild>>>,
    monitor_task: Arc<AsyncMutex<Option<tokio::task::JoinHandle<()>>>>,
    trip_hook: Arc<RwLock<Option<TripHook>>>,
}

impl Default for EnvShieldWatchdog {
    fn default() -> Self {
        Self::new()
    }
}

impl EnvShieldWatchdog {
    pub fn new() -> Self {
        let mut raw_secret = [0u8; 32];
        crate::crypto_util::random_bytes(&mut raw_secret);
        let ctrl_secret = crate::crypto_util::hex_encode(&raw_secret);
        let ctrl_client = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        Self {
            ctrl_client,
            runtime: Arc::new(RwLock::new(ControllerRuntimeSnapshot {
                ctrl_port: 0,
                ctrl_secret,
                physical_iface: String::new(),
                enable_tun: false,
                nodes: Vec::new(),
                resolved_secrets: HashMap::new(),
                listeners: Vec::new(),
                runtime_yaml_path: None,
            })),
            channels: Arc::new(RwLock::new(HashMap::new())),
            process: Arc::new(AsyncMutex::new(None)),
            monitor_task: Arc::new(AsyncMutex::new(None)),
            trip_hook: Arc::new(RwLock::new(None)),
        }
    }

    /// Registers a real-time callback fired whenever a channel transitions to `TrippedReject`.
    pub fn set_trip_hook<F>(&self, hook: F)
    where
        F: Fn(&str, &str) + Send + Sync + 'static,
    {
        if let Ok(mut guard) = self.trip_hook.write() {
            *guard = Some(Arc::new(hook));
        }
    }

    /// Starts (or restarts) a lightweight background exit-drift patrol loop that re-verifies all
    /// currently `Protected` channels every `interval` and immediately trips to `REJECT` + severs
    /// connections upon any residential IP or country drift.
    pub async fn start_drift_monitor(
        self: &Arc<Self>,
        interval: Duration,
        probe_url: String,
    ) {
        let mut mon_guard = self.monitor_task.lock().await;
        if let Some(old) = mon_guard.take() {
            old.abort();
        }
        let wd = Arc::clone(self);
        let safe_interval = interval.max(Duration::from_secs(10));
        let handle = tokio::spawn(async move {
            let mut ticker = tokio::time::interval(safe_interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            // Skip immediate tick because pre-open verification just completed.
            ticker.tick().await;
            loop {
                ticker.tick().await;
                let now_unix = current_unix_secs();
                let (protected_targets, due_recovery_targets, has_any_recovery) = wd
                    .channels
                    .read()
                    .map(|m| {
                        let mut protected = Vec::new();
                        let mut due_recovery = Vec::new();
                        let mut any_recovery = false;
                        for c in m.values() {
                            if c.local_port == 0 || c.manually_paused {
                                continue;
                            }
                            if c.state.is_protected() {
                                protected.push((c.channel_id.clone(), c.local_port));
                            } else if let Some(ref plan) = c.drift_recovery {
                                if plan.active && plan.generation == c.generation {
                                    any_recovery = true;
                                    if plan.next_retry_at_unix <= now_unix {
                                        due_recovery.push((
                                            c.channel_id.clone(),
                                            c.local_port,
                                            c.generation,
                                        ));
                                    }
                                }
                            }
                        }
                        (protected, due_recovery, any_recovery)
                    })
                    .unwrap_or_default();
                if protected_targets.is_empty() && !has_any_recovery {
                    break;
                }
                for (ch_id, local_port) in protected_targets {
                    let probe_res = probe_exit_via_local_port(
                        local_port,
                        &probe_url,
                        PRE_OPEN_VERIFY_TIMEOUT,
                    )
                    .await;
                    match probe_res {
                        Ok(obs) => {
                            let _ = wd.inspect_channel_observation(&ch_id, Ok(&obs)).await;
                        }
                        Err(err_msg) => {
                            let _ = wd.inspect_channel_observation(&ch_id, Err(&err_msg)).await;
                        }
                    }
                }
                for (ch_id, local_port, expected_gen) in due_recovery_targets {
                    let probe_res = probe_exit_via_local_port(
                        local_port,
                        &probe_url,
                        PRE_OPEN_VERIFY_TIMEOUT,
                    )
                    .await;
                    let step_now = current_unix_secs();
                    let _ = wd
                        .attempt_drift_recovery_step(
                            &ch_id,
                            expected_gen,
                            probe_res.as_ref().map_err(|s| s.as_str()),
                            step_now,
                        )
                        .await;
                }
            }
        });
        *mon_guard = Some(handle);
    }

    pub fn configure_controller_context(
        &self,
        ctrl_port: u16,
        ctrl_secret: &str,
        physical_iface: &str,
        enable_tun: bool,
        nodes: Vec<ProxyNodeSpec>,
        resolved_secrets: HashMap<String, String>,
        listeners: Vec<ChannelListenerSpec>,
        runtime_yaml_path: Option<PathBuf>,
    ) {
        if let Ok(mut ch_map) = self.channels.write() {
            for lsn in &listeners {
                let bound_node = lsn
                    .bound_node_id
                    .as_ref()
                    .and_then(|nid| nodes.iter().find(|n| &n.id == nid));
                let exp_country = bound_node.and_then(|n| n.expected_country.clone());
                let lock_ip = bound_node.map(|n| n.is_residential).unwrap_or(false);
                ch_map
                    .entry(lsn.channel_id.clone())
                    .and_modify(|m| {
                        let node_changed = m.bound_node_id != lsn.bound_node_id;
                        let policy_changed = node_changed
                            || m.lock_exit_ip != lock_ip
                            || m.expected_country != exp_country;
                        m.local_port = lsn.local_port;
                        m.expected_country = exp_country.clone();
                        m.lock_exit_ip = lock_ip;
                        m.bound_node_id = lsn.bound_node_id.clone();
                        if !lock_ip || node_changed {
                            m.locked_ip = None;
                        }
                        if policy_changed {
                            m.generation = m.generation.saturating_add(1);
                            if let Some(ref mut plan) = m.drift_recovery {
                                plan.cancel(m.generation);
                            }
                        }
                    })
                    .or_insert_with(|| ChannelWatchMeta {
                        channel_id: lsn.channel_id.clone(),
                        local_port: lsn.local_port,
                        lock_exit_ip: lock_ip,
                        locked_ip: None,
                        expected_country: exp_country,
                        bound_node_id: lsn.bound_node_id.clone(),
                        consecutive_probe_failures: 0,
                        state: if lsn.force_reject {
                            ChannelGuardState::TrippedReject {
                                reason: "通道处于熔断拒绝保护态".to_string(),
                            }
                        } else {
                            ChannelGuardState::Stopped
                        },
                        manually_paused: false,
                        generation: 1,
                        drift_recovery: None,
                    });
            }
        }

        if let Ok(mut rt) = self.runtime.write() {
            rt.ctrl_port = ctrl_port;
            rt.ctrl_secret = ctrl_secret.to_string();
            rt.physical_iface = physical_iface.to_string();
            rt.enable_tun = enable_tun;
            rt.nodes = nodes;
            rt.resolved_secrets = resolved_secrets;
            rt.listeners = listeners;
            rt.runtime_yaml_path = runtime_yaml_path;
        }
    }

    pub fn register_channel_policy_with_lock(
        &self,
        channel_id: &str,
        local_port: u16,
        lock_exit_ip: bool,
        locked_ip: Option<String>,
        expected_country: Option<String>,
        initial_state: ChannelGuardState,
    ) {
        if let Ok(mut map) = self.channels.write() {
            let (next_gen, mut prev_recovery) = map
                .get(channel_id)
                .map(|old| (old.generation.saturating_add(1), old.drift_recovery.clone()))
                .unwrap_or((1, None));
            if let Some(ref mut plan) = prev_recovery {
                plan.cancel(next_gen);
            }
            map.insert(
                channel_id.to_string(),
                ChannelWatchMeta {
                    channel_id: channel_id.to_string(),
                    local_port,
                    lock_exit_ip,
                    locked_ip,
                    expected_country,
                    bound_node_id: None,
                    consecutive_probe_failures: 0,
                    state: initial_state,
                    manually_paused: false,
                    generation: next_gen,
                    drift_recovery: prev_recovery,
                },
            );
        }
    }

    pub fn register_channel_policy(
        &self,
        channel_id: &str,
        local_port: u16,
        locked_ip: Option<String>,
        expected_country: Option<String>,
        initial_state: ChannelGuardState,
    ) {
        let lock = locked_ip.is_some();
        self.register_channel_policy_with_lock(
            channel_id,
            local_port,
            lock,
            locked_ip,
            expected_country,
            initial_state,
        );
    }

    pub async fn has_active_process(&self) -> bool {
        self.process.lock().await.is_some()
    }

    pub fn channel_state(&self, channel_id: &str) -> ChannelGuardState {
        self.channels
            .read()
            .ok()
            .and_then(|m| m.get(channel_id).map(|c| c.state.clone()))
            .unwrap_or(ChannelGuardState::Stopped)
    }

    pub fn all_channel_states(&self) -> HashMap<String, ChannelGuardState> {
        self.channels
            .read()
            .map(|m| {
                m.iter()
                    .map(|(k, v)| (k.clone(), v.state.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn channel_generation(&self, channel_id: &str) -> u64 {
        self.channels
            .read()
            .ok()
            .and_then(|m| m.get(channel_id).map(|c| c.generation))
            .unwrap_or(0)
    }

    pub fn drift_recovery_status(&self, channel_id: &str) -> Option<DriftRecoveryStatus> {
        self.channels
            .read()
            .ok()
            .and_then(|m| m.get(channel_id)?.drift_recovery.as_ref().map(DriftRecoveryPlan::status))
    }

    /// Manually pauses a channel, immediately incrementing its `generation` and cancelling any
    /// pending static-IP drift recovery while preserving recent diagnostic errors.
    pub fn pause_channel(&self, channel_id: &str) -> u64 {
        if let Ok(mut ch_map) = self.channels.write() {
            if let Some(meta) = ch_map.get_mut(channel_id) {
                meta.manually_paused = true;
                meta.state = ChannelGuardState::Stopped;
                meta.generation = meta.generation.saturating_add(1);
                if let Some(ref mut plan) = meta.drift_recovery {
                    plan.cancel(meta.generation);
                }
                return meta.generation;
            }
        }
        0
    }

    /// Switches a channel's bound node policy, immediately incrementing `generation`, resetting
    /// the previously locked static IP, and invalidating any pending drift-recovery task.
    pub fn switch_channel_node(
        &self,
        channel_id: &str,
        new_node_id: Option<String>,
        lock_exit_ip: bool,
        new_expected_country: Option<String>,
    ) -> u64 {
        if let Ok(mut ch_map) = self.channels.write() {
            if let Some(meta) = ch_map.get_mut(channel_id) {
                meta.bound_node_id = new_node_id;
                meta.lock_exit_ip = lock_exit_ip;
                meta.locked_ip = None;
                meta.expected_country = new_expected_country;
                meta.manually_paused = false;
                meta.consecutive_probe_failures = 0;
                meta.generation = meta.generation.saturating_add(1);
                if let Some(ref mut plan) = meta.drift_recovery {
                    plan.cancel(meta.generation);
                }
                return meta.generation;
            }
        }
        0
    }

    fn allocate_ephemeral_loopback_port() -> Result<u16, EnvShieldError> {
        let listener = StdTcpListener::bind("127.0.0.1:0")
            .map_err(|e| EnvShieldError::Io(format!("分配本地控制口端口失败: {}", e)))?;
        listener
            .local_addr()
            .map(|a| a.port())
            .map_err(|e| EnvShieldError::Io(format!("读取本地控制口地址失败: {}", e)))
    }

    /// Spawns supervised `mihomo` child process bound to OS job/process-group so zero residue remains on exit.
    pub async fn start_supervised_mihomo(
        &self,
        mihomo_bin: &Path,
        runtime_dir: &Path,
        physical_iface: &str,
        enable_tun: bool,
        nodes: Vec<ProxyNodeSpec>,
        resolved_secrets: HashMap<String, String>,
        listeners: Vec<ChannelListenerSpec>,
    ) -> Result<u16, EnvShieldError> {
        self.stop().await;

        std::fs::create_dir_all(runtime_dir)
            .map_err(|e| EnvShieldError::Io(format!("创建运行时配置目录失败: {}", e)))?;
        let ctrl_port = Self::allocate_ephemeral_loopback_port()?;
        let ctrl_secret = {
            let mut buf = [0u8; 32];
            crate::crypto_util::random_bytes(&mut buf);
            crate::crypto_util::hex_encode(&buf)
        };
        let yaml = generate_mihomo_config_yaml(
            ctrl_port,
            &ctrl_secret,
            physical_iface,
            enable_tun,
            &nodes,
            &resolved_secrets,
            &listeners,
        )?;
        let yaml_path = runtime_dir.join("mihomo.yaml");
        std::fs::write(&yaml_path, yaml.as_bytes())
            .map_err(|e| EnvShieldError::Io(format!("写入受管 mihomo 配置失败: {}", e)))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&yaml_path, std::fs::Permissions::from_mode(0o600));
        }

        // Pre-flight config validation: `mihomo -t -d <dir> -f <yaml>`
        let mut secret_refs: Vec<&str> = Vec::with_capacity(resolved_secrets.len() + 1);
        secret_refs.push(&ctrl_secret);
        for val in resolved_secrets.values() {
            secret_refs.push(val.as_str());
        }

        let mut test_cmd = tokio::process::Command::new(mihomo_bin);
        test_cmd
            .arg("-t")
            .arg("-d")
            .arg(runtime_dir)
            .arg("-f")
            .arg(&yaml_path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            test_cmd.creation_flags(CREATE_NO_WINDOW_FLAG);
        }
        let test_out = tokio::time::timeout(Duration::from_secs(5), test_cmd.output())
            .await
            .map_err(|_| EnvShieldError::Io("代理内核配置校验（mihomo -t）超时".to_string()))?
            .map_err(|e| EnvShieldError::Io(format!("执行 mihomo 配置校验失败: {}", e)))?;
        if !test_out.status.success() {
            let combined = format!(
                "{}\n{}",
                String::from_utf8_lossy(&test_out.stdout),
                String::from_utf8_lossy(&test_out.stderr)
            );
            let diag = redact_mihomo_diagnostic(&combined, &secret_refs);
            return Err(EnvShieldError::Io(translate_mihomo_exit_error(
                &diag,
                &format!("{}", test_out.status),
            )));
        }

        // Redirect stderr to `<runtime_dir>/mihomo_stderr.log` for crash diagnostics
        let stderr_log_path = runtime_dir.join("mihomo_stderr.log");
        let stderr_file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&stderr_log_path)
            .map_err(|e| EnvShieldError::Io(format!("创建 mihomo 运行日志失败: {}", e)))?;

        let mut cmd = tokio::process::Command::new(mihomo_bin);
        cmd.arg("-d")
            .arg(runtime_dir)
            .arg("-f")
            .arg(&yaml_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(stderr_file))
            .kill_on_drop(true);

        #[cfg(windows)]
        let win_job = {
            let job = crate::platform::win::KillOnCloseJob::create_kill_on_close()
                .map_err(|e| EnvShieldError::Io(format!("创建 mihomo Job Object 失败: {}", e)))?;
            cmd.creation_flags(CREATE_NO_WINDOW_FLAG);
            job
        };

        #[cfg(unix)]
        {
            cmd.process_group(0);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| EnvShieldError::Io(format!("启动受管 mihomo 进程失败: {}", e)))?;

        #[cfg(windows)]
        {
            if let Some(raw_handle) = child.raw_handle() {
                if let Err(err) = win_job.assign_process(raw_handle as isize) {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    return Err(EnvShieldError::Io(format!(
                        "绑定 mihomo 到守护 Job Object 失败: {}",
                        err
                    )));
                }
            }
        }

        // Wait 300ms and check if mihomo exited immediately (e.g. port conflict or AV block)
        tokio::time::sleep(Duration::from_millis(300)).await;
        if let Ok(Some(exit_status)) = child.try_wait() {
            let raw_err = std::fs::read_to_string(&stderr_log_path).unwrap_or_default();
            let diag = redact_mihomo_diagnostic(&raw_err, &secret_refs);
            return Err(EnvShieldError::Io(translate_mihomo_exit_error(
                &diag,
                &format!("{}", exit_status),
            )));
        }

        #[cfg(unix)]
        let pgid = child.id().map(|id| id as i32);

        self.configure_controller_context(
            ctrl_port,
            &ctrl_secret,
            physical_iface,
            enable_tun,
            nodes,
            resolved_secrets,
            listeners,
            Some(yaml_path),
        );

        let mut guard = self.process.lock().await;
        *guard = Some(ManagedMihomoChild {
            child: Some(child),
            #[cfg(windows)]
            job: Some(win_job),
            #[cfg(unix)]
            pgid,
        });
        Ok(ctrl_port)
    }

    pub async fn stop(&self) {
        if let Some(handle) = self.monitor_task.lock().await.take() {
            handle.abort();
        }
        let mut guard = self.process.lock().await;
        if let Some(mut managed) = guard.take() {
            managed.kill_and_cleanup().await;
        }
        if let Ok(mut ch_map) = self.channels.write() {
            for meta in ch_map.values_mut() {
                meta.generation = meta.generation.saturating_add(1);
                meta.state = ChannelGuardState::Stopped;
                if let Some(ref mut plan) = meta.drift_recovery {
                    plan.cancel(meta.generation);
                }
            }
        }
    }

    async fn restore_channel_from_reject(&self, channel_id: &str) {
        let snapshot_opt = if let Ok(mut rt) = self.runtime.write() {
            for lsn in rt.listeners.iter_mut() {
                if lsn.channel_id == channel_id {
                    lsn.force_reject = false;
                }
            }
            if rt.ctrl_port > 0 {
                Some(rt.clone())
            } else {
                None
            }
        } else {
            None
        };

        let Some(snap) = snapshot_opt else {
            return;
        };

        if !snap.physical_iface.is_empty() {
            if let Ok(new_yaml) = generate_mihomo_config_yaml(
                snap.ctrl_port,
                &snap.ctrl_secret,
                &snap.physical_iface,
                snap.enable_tun,
                &snap.nodes,
                &snap.resolved_secrets,
                &snap.listeners,
            ) {
                if let Some(ref yaml_path) = snap.runtime_yaml_path {
                    let _ = std::fs::write(yaml_path, new_yaml.as_bytes());
                }
                let auth_val = format!("Bearer {}", snap.ctrl_secret);
                let configs_url =
                    format!("http://127.0.0.1:{}/configs?force=true", snap.ctrl_port);
                let _ = crate::crypto_util::send_json_value(
                    self.ctrl_client
                        .put(&configs_url)
                        .header(reqwest::header::AUTHORIZATION, &auth_val),
                    &json!({ "payload": new_yaml }),
                )
                .await;
            }
        }
    }

    /// Evaluates one wait-and-recover retry sample for a tripped static-residential channel.
    /// Rejects stale generations and manually paused/stopped channels, and restores `Protected`
    /// state ONLY after the original locked IP returns and passes the full `evaluate_exit_policy` gate.
    pub async fn attempt_drift_recovery_step(
        &self,
        channel_id: &str,
        expected_generation: u64,
        obs: Result<&ExitObservation, &str>,
        now_unix: u64,
    ) -> DriftRecoveryStepOutcome {
        let outcome = if let Ok(mut ch_map) = self.channels.write() {
            let Some(meta) = ch_map.get_mut(channel_id) else {
                return DriftRecoveryStepOutcome::Cancelled;
            };
            if meta.manually_paused
                || meta.generation != expected_generation
                || !matches!(meta.state, ChannelGuardState::TrippedReject { .. })
            {
                return DriftRecoveryStepOutcome::Cancelled;
            }
            let Some(ref mut plan) = meta.drift_recovery else {
                return DriftRecoveryStepOutcome::Cancelled;
            };
            let step = plan.evaluate_retry(expected_generation, obs, now_unix);
            if let DriftRecoveryStepOutcome::Recovered {
                ref exit_ip,
                ref country,
            } = step
            {
                meta.consecutive_probe_failures = 0;
                meta.state = ChannelGuardState::Protected {
                    exit_ip: exit_ip.clone(),
                    country: country.clone(),
                };
            }
            step
        } else {
            return DriftRecoveryStepOutcome::Cancelled;
        };

        if matches!(outcome, DriftRecoveryStepOutcome::Recovered { .. }) {
            self.restore_channel_from_reject(channel_id).await;
        }
        outcome
    }

    /// Immediately hot-switches `channel_id` to `REJECT` via Mihomo REST controller
    /// and invokes `DELETE /connections` to sever all existing sockets.
    pub async fn trip_channel_to_reject(&self, channel_id: &str, reason: String) {
        if let Ok(mut ch_map) = self.channels.write() {
            let entry = ch_map
                .entry(channel_id.to_string())
                .or_insert_with(|| ChannelWatchMeta {
                    channel_id: channel_id.to_string(),
                    local_port: 0,
                    lock_exit_ip: false,
                    locked_ip: None,
                    expected_country: None,
                    bound_node_id: None,
                    consecutive_probe_failures: 0,
                    state: ChannelGuardState::Stopped,
                    manually_paused: false,
                    generation: 1,
                    drift_recovery: None,
                });
            entry.consecutive_probe_failures = 0;
            entry.state = ChannelGuardState::TrippedReject {
                reason: reason.clone(),
            };
        }

        if let Some(hook) = self.trip_hook.read().ok().and_then(|g| g.clone()) {
            hook(channel_id, &reason);
        }

        let snapshot_opt = if let Ok(mut rt) = self.runtime.write() {
            for lsn in rt.listeners.iter_mut() {
                if lsn.channel_id == channel_id {
                    lsn.force_reject = true;
                }
            }
            if rt.ctrl_port > 0 {
                Some(rt.clone())
            } else {
                None
            }
        } else {
            None
        };

        let Some(snap) = snapshot_opt else {
            return;
        };

        let auth_val = format!("Bearer {}", snap.ctrl_secret);
        let safe_ch = sanitize_channel_key(channel_id);
        let selector_url = format!(
            "http://127.0.0.1:{}/proxies/ch-{}",
            snap.ctrl_port, safe_ch
        );
        let _ = crate::crypto_util::send_json_value(
            self.ctrl_client
                .put(&selector_url)
                .header(reqwest::header::AUTHORIZATION, &auth_val),
            &json!({ "name": "REJECT" }),
        )
        .await;

        if !snap.physical_iface.is_empty() {
            if let Ok(new_yaml) = generate_mihomo_config_yaml(
                snap.ctrl_port,
                &snap.ctrl_secret,
                &snap.physical_iface,
                snap.enable_tun,
                &snap.nodes,
                &snap.resolved_secrets,
                &snap.listeners,
            ) {
                if let Some(ref yaml_path) = snap.runtime_yaml_path {
                    let _ = std::fs::write(yaml_path, new_yaml.as_bytes());
                }
                let configs_url =
                    format!("http://127.0.0.1:{}/configs?force=true", snap.ctrl_port);
                let _ = crate::crypto_util::send_json_value(
                    self.ctrl_client
                        .put(&configs_url)
                        .header(reqwest::header::AUTHORIZATION, &auth_val),
                    &json!({ "payload": new_yaml }),
                )
                .await;
            }
        }

        let conns_url = format!("http://127.0.0.1:{}/connections", snap.ctrl_port);
        let _ = self
            .ctrl_client
            .delete(&conns_url)
            .header(reqwest::header::AUTHORIZATION, &auth_val)
            .send()
            .await;
    }

    /// Evaluates a fresh runtime exit observation against `channel_id`'s locked IP & expected country.
    /// - Confirmed country drift, restricted region, or residential IP drift trips IMMEDIATELY.
    /// - Transient probe timeouts/errors on an already-`Protected` channel require 2 consecutive
    ///   failures before tripping (debounce), while pre-open verification (`Verifying`) fails closed immediately.
    /// - Single-IP locking is enforced ONLY for static residential nodes (`lock_exit_ip == true`).
    pub async fn inspect_channel_observation(
        &self,
        channel_id: &str,
        obs: Result<&ExitObservation, &str>,
    ) -> ChannelGuardState {
        let (lock_exit_ip, locked_ip, expected_country, prev_state, manually_paused, observed_gen) =
            self.channels
                .read()
                .ok()
                .and_then(|m| {
                    m.get(channel_id).map(|c| {
                        (
                            c.lock_exit_ip,
                            c.locked_ip.clone(),
                            c.expected_country.clone(),
                            c.state.clone(),
                            c.manually_paused,
                            c.generation,
                        )
                    })
                })
                .unwrap_or((false, None, None, ChannelGuardState::Stopped, false, 0));

        if let Err(err_msg) = obs {
            if prev_state.is_protected() {
                let fail_count = if let Ok(mut ch_map) = self.channels.write() {
                    if let Some(meta) = ch_map.get_mut(channel_id) {
                        meta.consecutive_probe_failures =
                            meta.consecutive_probe_failures.saturating_add(1);
                        meta.consecutive_probe_failures
                    } else {
                        2
                    }
                } else {
                    2
                };
                if fail_count < 2 {
                    return prev_state;
                }
                let reason = format!(
                    "连续 {} 次出口连通探测失败（{}），已按零直连策略熔断",
                    fail_count, err_msg
                );
                self.trip_channel_to_reject(channel_id, reason.clone()).await;
                return ChannelGuardState::TrippedReject { reason };
            }
            let reason = evaluate_exit_policy(None, expected_country.as_deref(), Err(err_msg))
                .err()
                .unwrap_or_else(|| err_msg.to_string());
            self.trip_channel_to_reject(channel_id, reason.clone()).await;
            return ChannelGuardState::TrippedReject { reason };
        }

        let effective_locked_ip = if lock_exit_ip {
            locked_ip.as_deref()
        } else {
            None
        };

        match evaluate_exit_policy(effective_locked_ip, expected_country.as_deref(), obs) {
            Ok(()) => {
                let valid = obs.expect("checked Ok");
                let next_state = ChannelGuardState::Protected {
                    exit_ip: valid.ip.trim().to_string(),
                    country: valid.country_code.trim().to_ascii_uppercase(),
                };
                if let Ok(mut ch_map) = self.channels.write() {
                    if let Some(meta) = ch_map.get_mut(channel_id) {
                        meta.consecutive_probe_failures = 0;
                        if meta.lock_exit_ip && meta.locked_ip.is_none() {
                            meta.locked_ip = Some(valid.ip.trim().to_string());
                        }
                        if let Some(ref mut plan) = meta.drift_recovery {
                            plan.active = false;
                        }
                        meta.state = next_state.clone();
                    }
                }
                next_state
            }
            Err(reason) => {
                let eligibility = classify_drift_recovery_eligibility(
                    &prev_state,
                    manually_paused,
                    lock_exit_ip,
                    locked_ip.as_deref(),
                    expected_country.as_deref(),
                    obs,
                );
                self.trip_channel_to_reject(channel_id, reason.clone()).await;
                if let Ok(mut ch_map) = self.channels.write() {
                    if let Some(meta) = ch_map.get_mut(channel_id) {
                        if eligibility == DriftRecoveryEligibility::Eligible
                            && !meta.manually_paused
                            && meta.generation == observed_gen
                        {
                            if let Some(ref lock_ip) = locked_ip {
                                meta.drift_recovery = Some(DriftRecoveryPlan::start(
                                    lock_ip.clone(),
                                    expected_country.clone(),
                                    meta.generation,
                                    current_unix_secs(),
                                    reason.clone(),
                                ));
                            }
                        } else if let Some(ref mut plan) = meta.drift_recovery {
                            plan.cancel(meta.generation);
                        }
                    }
                }
                ChannelGuardState::TrippedReject { reason }
            }
        }
    }

    /// Pre-open 4-second verification gate with explicit static-residential IP lock flag.
    pub async fn verify_before_open_with_lock(
        &self,
        channel_id: &str,
        local_port: u16,
        lock_exit_ip: bool,
        locked_ip: Option<&str>,
        expected_country: Option<&str>,
        probe_url: &str,
    ) -> Result<ExitObservation, String> {
        self.register_channel_policy_with_lock(
            channel_id,
            local_port,
            lock_exit_ip,
            locked_ip.map(str::to_string),
            expected_country.map(str::to_string),
            ChannelGuardState::Verifying,
        );

        let probe_res =
            probe_exit_via_local_port(local_port, probe_url, PRE_OPEN_VERIFY_TIMEOUT).await;
        match probe_res {
            Ok(obs) => {
                let state = self
                    .inspect_channel_observation(channel_id, Ok(&obs))
                    .await;
                match state {
                    ChannelGuardState::Protected { .. } => Ok(obs),
                    ChannelGuardState::TrippedReject { reason } => Err(reason),
                    _ => Err("出口状态未就绪".to_string()),
                }
            }
            Err(err_msg) => {
                let state = self
                    .inspect_channel_observation(channel_id, Err(&err_msg))
                    .await;
                match state {
                    ChannelGuardState::TrippedReject { reason } => Err(reason),
                    _ => Err(err_msg),
                }
            }
        }
    }

    /// Pre-open 4-second verification gate: probes exit IP & country through `local_port`
    /// and blocks channel activation if unreachable, timed out, or in an unsupported/drifted region.
    pub async fn verify_before_open(
        &self,
        channel_id: &str,
        local_port: u16,
        locked_ip: Option<&str>,
        expected_country: Option<&str>,
        probe_url: &str,
    ) -> Result<ExitObservation, String> {
        self.verify_before_open_with_lock(
            channel_id,
            local_port,
            locked_ip.is_some(),
            locked_ip,
            expected_country,
            probe_url,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        extract::{Path as AxumPath, State},
        http::{HeaderMap, StatusCode},
        routing::{delete, put},
        Json, Router,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn exit_policy_rejects_unsupported_regions_ip_drift_and_probe_timeout() {
        // 1. Timeout / probe error
        let err_timeout = evaluate_exit_policy(Some("203.0.113.10"), Some("US"), Err("4s timeout"))
            .expect_err("probe timeout must fail closed");
        assert!(err_timeout.contains("4s timeout"));

        // 2. Unsupported high-risk regions (CN / HK / RU)
        for bad_region in ["CN", "HK", "MO", "RU", "KP", "IR"] {
            let obs = ExitObservation {
                ip: "203.0.113.10".into(),
                country_code: bad_region.into(),
                latency_ms: 42,
            };
            let err = evaluate_exit_policy(None, None, Ok(&obs))
                .expect_err("unsupported region must be rejected");
            assert!(err.contains(bad_region), "unexpected err: {}", err);
        }

        // 3. Country drift (expected US -> observed SG)
        let obs_sg = ExitObservation {
            ip: "203.0.113.10".into(),
            country_code: "SG".into(),
            latency_ms: 60,
        };
        let err_country = evaluate_exit_policy(Some("203.0.113.10"), Some("US"), Ok(&obs_sg))
            .expect_err("country drift US -> SG must fail");
        assert!(err_country.contains("US") && err_country.contains("SG"));

        // 4. Static residential IP drift (locked 203.0.113.10 -> observed 203.0.113.99)
        let obs_drifted_ip = ExitObservation {
            ip: "203.0.113.99".into(),
            country_code: "US".into(),
            latency_ms: 85,
        };
        let err_ip =
            evaluate_exit_policy(Some("203.0.113.10"), Some("US"), Ok(&obs_drifted_ip))
                .expect_err("locked IP drift must fail");
        assert!(err_ip.contains("203.0.113.10") && err_ip.contains("203.0.113.99"));

        // 5. Exact matching clean residential exit passes
        let obs_ok = ExitObservation {
            ip: "203.0.113.10".into(),
            country_code: "us".into(),
            latency_ms: 75,
        };
        assert!(evaluate_exit_policy(Some("203.0.113.10"), Some("US"), Ok(&obs_ok)).is_ok());
    }

    #[tokio::test]
    async fn watchdog_trips_channel_to_reject_and_closes_active_connections_on_drift() {
        #[derive(Clone)]
        struct MockCtrlState {
            expected_auth: String,
            put_proxy_rejects: Arc<AtomicUsize>,
            put_configs: Arc<AtomicUsize>,
            delete_conns: Arc<AtomicUsize>,
            last_config_payload: Arc<RwLock<String>>,
        }

        let secret = "test_ctrl_secret_32bytes_hex_value";
        let state = MockCtrlState {
            expected_auth: format!("Bearer {}", secret),
            put_proxy_rejects: Arc::new(AtomicUsize::new(0)),
            put_configs: Arc::new(AtomicUsize::new(0)),
            delete_conns: Arc::new(AtomicUsize::new(0)),
            last_config_payload: Arc::new(RwLock::new(String::new())),
        };

        let app = Router::new()
            .route(
                "/proxies/{group}",
                put(
                    |State(st): State<MockCtrlState>,
                     headers: HeaderMap,
                     AxumPath(group): AxumPath<String>,
                     Json(body): Json<Value>| async move {
                        let auth = headers
                            .get(axum::http::header::AUTHORIZATION)
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("");
                        if auth != st.expected_auth {
                            return StatusCode::UNAUTHORIZED;
                        }
                        if group == "ch-claude_slot_1"
                            && body.get("name").and_then(|v| v.as_str()) == Some("REJECT")
                        {
                            st.put_proxy_rejects.fetch_add(1, Ordering::SeqCst);
                        }
                        StatusCode::NO_CONTENT
                    },
                ),
            )
            .route(
                "/configs",
                put(
                    |State(st): State<MockCtrlState>,
                     headers: HeaderMap,
                     Json(body): Json<Value>| async move {
                        let auth = headers
                            .get(axum::http::header::AUTHORIZATION)
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("");
                        if auth != st.expected_auth {
                            return StatusCode::UNAUTHORIZED;
                        }
                        if let Some(payload) = body.get("payload").and_then(|v| v.as_str()) {
                            if let Ok(mut g) = st.last_config_payload.write() {
                                *g = payload.to_string();
                            }
                        }
                        st.put_configs.fetch_add(1, Ordering::SeqCst);
                        StatusCode::NO_CONTENT
                    },
                ),
            )
            .route(
                "/connections",
                delete(
                    |State(st): State<MockCtrlState>, headers: HeaderMap| async move {
                        let auth = headers
                            .get(axum::http::header::AUTHORIZATION)
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("");
                        if auth != st.expected_auth {
                            return StatusCode::UNAUTHORIZED;
                        }
                        st.delete_conns.fetch_add(1, Ordering::SeqCst);
                        StatusCode::NO_CONTENT
                    },
                ),
            )
            .with_state(state.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ctrl_port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let watchdog = EnvShieldWatchdog::new();
        let nodes = vec![ProxyNodeSpec {
            id: "us_static".into(),
            name: "US-Static-Res".into(),
            protocol: "socks5".into(),
            server: "203.0.113.50".into(),
            port: 1080,
            expected_country: Some("US".into()),
            is_residential: true,
            ..Default::default()
        }];
        let listeners = vec![ChannelListenerSpec {
            channel_id: "claude_slot_1".into(),
            local_port: 17901,
            bound_node_id: Some("us_static".into()),
            force_reject: false,
        }];
        watchdog.configure_controller_context(
            ctrl_port,
            secret,
            "Ethernet",
            false,
            nodes,
            HashMap::new(),
            listeners,
            None,
        );

        // Initial clean observation locks IP 203.0.113.50 and marks channel Protected
        let initial_obs = ExitObservation {
            ip: "203.0.113.50".into(),
            country_code: "US".into(),
            latency_ms: 68,
        };
        let s1 = watchdog
            .inspect_channel_observation("claude_slot_1", Ok(&initial_obs))
            .await;
        assert_eq!(
            s1,
            ChannelGuardState::Protected {
                exit_ip: "203.0.113.50".into(),
                country: "US".into()
            }
        );
        assert_eq!(state.delete_conns.load(Ordering::SeqCst), 0);

        // Runtime drift sample: residential IP suddenly changed to 198.51.100.77
        let drifted_obs = ExitObservation {
            ip: "198.51.100.77".into(),
            country_code: "US".into(),
            latency_ms: 92,
        };
        let s2 = watchdog
            .inspect_channel_observation("claude_slot_1", Ok(&drifted_obs))
            .await;
        assert!(matches!(s2, ChannelGuardState::TrippedReject { .. }));
        assert!(matches!(
            watchdog.channel_state("claude_slot_1"),
            ChannelGuardState::TrippedReject { .. }
        ));
        assert_eq!(state.put_proxy_rejects.load(Ordering::SeqCst), 1);
        assert_eq!(state.put_configs.load(Ordering::SeqCst), 1);
        assert_eq!(state.delete_conns.load(Ordering::SeqCst), 1);
        let reloaded_yaml = state.last_config_payload.read().unwrap().clone();
        assert!(reloaded_yaml.contains("IN-NAME,in-claude_slot_1,REJECT"));

        srv.abort();
    }

    #[tokio::test]
    async fn watchdog_debounces_single_probe_jitter_and_only_locks_ip_for_residential_nodes() {
        let wd = EnvShieldWatchdog::new();
        let nodes = vec![ProxyNodeSpec {
            id: "airport_us".into(),
            name: "US-Airport-Pool".into(),
            protocol: "socks5".into(),
            server: "203.0.113.10".into(),
            port: 1080,
            expected_country: Some("US".into()),
            is_residential: false,
            ..Default::default()
        }];
        let listeners = vec![ChannelListenerSpec {
            channel_id: "codex_slot".into(),
            local_port: 17903,
            bound_node_id: Some("airport_us".into()),
            force_reject: false,
        }];
        wd.configure_controller_context(
            0,
            "sec",
            "Ethernet",
            false,
            nodes,
            HashMap::new(),
            listeners,
            None,
        );

        let obs1 = ExitObservation {
            ip: "198.51.100.11".into(),
            country_code: "US".into(),
            latency_ms: 40,
        };
        let s1 = wd.inspect_channel_observation("codex_slot", Ok(&obs1)).await;
        assert!(s1.is_protected());

        // Non-residential airport node changes IP within US -> MUST stay Protected!
        let obs2 = ExitObservation {
            ip: "198.51.100.22".into(),
            country_code: "US".into(),
            latency_ms: 45,
        };
        let s2 = wd.inspect_channel_observation("codex_slot", Ok(&obs2)).await;
        assert_eq!(
            s2,
            ChannelGuardState::Protected {
                exit_ip: "198.51.100.22".into(),
                country: "US".into()
            }
        );

        // Single probe timeout jitter on Protected channel -> stays Protected (debounced)!
        let s_jitter1 = wd
            .inspect_channel_observation("codex_slot", Err("4 秒出口连通超时"))
            .await;
        assert!(s_jitter1.is_protected(), "single transient timeout must not trip");

        // Second consecutive probe failure -> trips to TrippedReject!
        let s_jitter2 = wd
            .inspect_channel_observation("codex_slot", Err("4 秒出口连通超时"))
            .await;
        assert!(matches!(s_jitter2, ChannelGuardState::TrippedReject { .. }));

        // Confirmed country drift (US -> SG) trips IMMEDIATELY without waiting for 2nd failure!
        wd.register_channel_policy_with_lock(
            "drift_slot",
            17904,
            false,
            None,
            Some("US".into()),
            ChannelGuardState::Protected {
                exit_ip: "198.51.100.11".into(),
                country: "US".into(),
            },
        );
        let obs_drift = ExitObservation {
            ip: "198.51.100.99".into(),
            country_code: "SG".into(),
            latency_ms: 50,
        };
        let s_drift = wd
            .inspect_channel_observation("drift_slot", Ok(&obs_drift))
            .await;
        assert!(matches!(s_drift, ChannelGuardState::TrippedReject { .. }));

        // Also test M4 diagnostic translator & redaction
        let diag = redact_mihomo_diagnostic("level=fatal msg=\"bind: address already in use\" secret=TOP_SEC_999", &["TOP_SEC_999"]);
        assert!(!diag.contains("TOP_SEC_999"));
        let msg = translate_mihomo_exit_error(&diag, "exit code 1");
        assert!(msg.contains("端口已被其他程序占用"));

        // R2-4: trip_hook fires synchronously on circuit-breaker trip
        let fired = Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
        let fired_clone = Arc::clone(&fired);
        wd.set_trip_hook(move |ch, rsn| {
            fired_clone.lock().unwrap().push((ch.to_string(), rsn.to_string()));
        });
        wd.trip_channel_to_reject("hook_slot", "出口漂移测试".to_string()).await;
        let events = fired.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, "hook_slot");
        assert!(events[0].1.contains("出口漂移测试"));
    }

    #[test]
    fn drift_recovery_backoff_follows_30_60_120_240_300_cap_and_retains_diagnostics() {
        let ladder: Vec<u64> = (0..=6).map(drift_recovery_backoff_for_attempt).collect();
        assert_eq!(ladder, vec![30, 60, 120, 240, 300, 300, 300]);

        let mut plan = DriftRecoveryPlan::start(
            "203.0.113.50".to_string(),
            Some("US".to_string()),
            1,
            1_000,
            "initial drift".to_string(),
        );
        assert!(plan.active);
        assert_eq!(plan.attempt, 0);
        assert_eq!(plan.next_retry_at_unix, 1_030);
        assert_eq!(plan.last_sample_error.as_deref(), Some("initial drift"));

        // 5 consecutive failed/drifted samples follow 60 -> 120 -> 240 -> 300 -> 300
        let expected_delays = [60u64, 120, 240, 300, 300];
        let mut now = 1_030u64;
        for (idx, exp_delay) in expected_delays.iter().enumerate() {
            let outcome = if idx % 2 == 0 {
                plan.evaluate_retry(1, Err("4 秒出口连通超时"), now)
            } else {
                let still_drifted = ExitObservation {
                    ip: "198.51.100.88".to_string(),
                    country_code: "US".to_string(),
                    latency_ms: 80,
                };
                plan.evaluate_retry(1, Ok(&still_drifted), now)
            };
            assert_eq!(
                outcome,
                DriftRecoveryStepOutcome::RetryScheduled {
                    attempt: (idx as u32) + 1,
                    delay_secs: *exp_delay,
                    next_retry_at_unix: now + exp_delay,
                }
            );
            assert!(plan.last_sample_error.is_some());
            now += exp_delay;
        }

        // Original IP returns, BUT country fails full `evaluate_exit_policy` (US expected, SG observed)
        let bad_country_obs = ExitObservation {
            ip: "203.0.113.50".to_string(),
            country_code: "SG".to_string(),
            latency_ms: 70,
        };
        let recheck_fail = plan.evaluate_retry(1, Ok(&bad_country_obs), now);
        assert!(matches!(
            recheck_fail,
            DriftRecoveryStepOutcome::RetryScheduled {
                delay_secs: 300,
                ..
            }
        ));
        assert!(plan
            .last_recheck_error
            .as_deref()
            .is_some_and(|e| e.contains("SG")));
        assert!(plan.active);

        // Original IP returns with compliant country -> full recheck passes -> Recovered
        let ok_obs = ExitObservation {
            ip: "203.0.113.50".to_string(),
            country_code: "US".to_string(),
            latency_ms: 55,
        };
        let recovered = plan.evaluate_retry(1, Ok(&ok_obs), now + 300);
        assert_eq!(
            recovered,
            DriftRecoveryStepOutcome::Recovered {
                exit_ip: "203.0.113.50".to_string(),
                country: "US".to_string(),
            }
        );
        assert!(!plan.active);
        assert!(plan.last_recheck_error.is_none());
    }

    #[tokio::test]
    async fn drift_recovery_eligibility_blocks_restricted_regions_drafts_and_paused_channels() {
        let protected = ChannelGuardState::Protected {
            exit_ip: "203.0.113.50".to_string(),
            country: "US".to_string(),
        };
        let drifted_us = ExitObservation {
            ip: "198.51.100.77".to_string(),
            country_code: "US".to_string(),
            latency_ms: 40,
        };
        let restricted_cn = ExitObservation {
            ip: "198.51.100.77".to_string(),
            country_code: "CN".to_string(),
            latency_ms: 40,
        };
        let country_drift_sg = ExitObservation {
            ip: "198.51.100.77".to_string(),
            country_code: "SG".to_string(),
            latency_ms: 40,
        };

        // Pure static-residential IP drift in allowed expected country -> Eligible
        assert_eq!(
            classify_drift_recovery_eligibility(
                &protected,
                false,
                true,
                Some("203.0.113.50"),
                Some("US"),
                Ok(&drifted_us),
            ),
            DriftRecoveryEligibility::Eligible
        );
        // Restricted country (CN) -> DENIED
        assert_eq!(
            classify_drift_recovery_eligibility(
                &protected,
                false,
                true,
                Some("203.0.113.50"),
                Some("US"),
                Ok(&restricted_cn),
            ),
            DriftRecoveryEligibility::RestrictedRegion
        );
        // Country drift (US -> SG) -> DENIED
        assert_eq!(
            classify_drift_recovery_eligibility(
                &protected,
                false,
                true,
                Some("203.0.113.50"),
                Some("US"),
                Ok(&country_drift_sg),
            ),
            DriftRecoveryEligibility::CountryDrift
        );
        // Unverified draft (Verifying) -> DENIED
        assert_eq!(
            classify_drift_recovery_eligibility(
                &ChannelGuardState::Verifying,
                false,
                true,
                Some("203.0.113.50"),
                Some("US"),
                Ok(&drifted_us),
            ),
            DriftRecoveryEligibility::NotVerifiedProtected
        );
        // Manually paused / Stopped -> DENIED
        assert_eq!(
            classify_drift_recovery_eligibility(
                &protected,
                true,
                true,
                Some("203.0.113.50"),
                Some("US"),
                Ok(&drifted_us),
            ),
            DriftRecoveryEligibility::ManuallyPausedOrStopped
        );
        assert_eq!(
            classify_drift_recovery_eligibility(
                &ChannelGuardState::Stopped,
                false,
                true,
                Some("203.0.113.50"),
                Some("US"),
                Ok(&drifted_us),
            ),
            DriftRecoveryEligibility::ManuallyPausedOrStopped
        );
        // Non-residential node -> DENIED
        assert_eq!(
            classify_drift_recovery_eligibility(
                &protected,
                false,
                false,
                Some("203.0.113.50"),
                Some("US"),
                Ok(&drifted_us),
            ),
            DriftRecoveryEligibility::NotStaticResidential
        );

        // Watchdog integration: restricted region trip must NOT activate auto-recovery
        let wd = EnvShieldWatchdog::new();
        wd.register_channel_policy_with_lock(
            "res_slot",
            17911,
            true,
            Some("203.0.113.50".to_string()),
            Some("US".to_string()),
            protected,
        );
        let state = wd
            .inspect_channel_observation("res_slot", Ok(&restricted_cn))
            .await;
        assert!(matches!(state, ChannelGuardState::TrippedReject { .. }));
        assert!(
            wd.drift_recovery_status("res_slot")
                .map_or(true, |st| !st.active),
            "restricted region must never enter auto-recovery"
        );
    }

    #[tokio::test]
    async fn drift_recovery_recovers_after_full_recheck_and_cancels_on_switch_pause_stop() {
        let wd = EnvShieldWatchdog::new();
        wd.register_channel_policy_with_lock(
            "claude_res",
            17912,
            true,
            Some("203.0.113.50".to_string()),
            Some("US".to_string()),
            ChannelGuardState::Protected {
                exit_ip: "203.0.113.50".to_string(),
                country: "US".to_string(),
            },
        );

        // 1. Pure static-IP drift enters auto-recovery while tripped
        let drifted = ExitObservation {
            ip: "198.51.100.77".to_string(),
            country_code: "US".to_string(),
            latency_ms: 50,
        };
        let s_trip = wd
            .inspect_channel_observation("claude_res", Ok(&drifted))
            .await;
        assert!(matches!(s_trip, ChannelGuardState::TrippedReject { .. }));
        let st1 = wd
            .drift_recovery_status("claude_res")
            .expect("pure IP drift must schedule recovery");
        assert!(st1.active);
        assert_eq!(st1.attempt, 0);
        assert_eq!(st1.expected_ip.as_deref(), Some("203.0.113.50"));
        let gen1 = st1.generation;

        // 2. Original IP returns, but restricted country CN -> aborts recovery & preserves recheck error
        let bad_cn = ExitObservation {
            ip: "203.0.113.50".to_string(),
            country_code: "CN".to_string(),
            latency_ms: 60,
        };
        let step_abort = wd
            .attempt_drift_recovery_step("claude_res", gen1, Ok(&bad_cn), 2_000)
            .await;
        assert!(matches!(
            step_abort,
            DriftRecoveryStepOutcome::AbortedNonRecoverable { .. }
        ));
        assert!(matches!(
            wd.channel_state("claude_res"),
            ChannelGuardState::TrippedReject { .. }
        ));
        let st_aborted = wd.drift_recovery_status("claude_res").unwrap();
        assert!(!st_aborted.active);
        assert!(st_aborted.last_recheck_error.is_some());

        // 3. Re-arm protected -> pure IP drift -> original IP returns & full recheck passes -> Protected!
        wd.register_channel_policy_with_lock(
            "claude_res",
            17912,
            true,
            Some("203.0.113.50".to_string()),
            Some("US".to_string()),
            ChannelGuardState::Protected {
                exit_ip: "203.0.113.50".to_string(),
                country: "US".to_string(),
            },
        );
        let _ = wd
            .inspect_channel_observation("claude_res", Ok(&drifted))
            .await;
        let gen2 = wd.channel_generation("claude_res");
        let original_ok = ExitObservation {
            ip: "203.0.113.50".to_string(),
            country_code: "US".to_string(),
            latency_ms: 48,
        };
        let step_ok = wd
            .attempt_drift_recovery_step("claude_res", gen2, Ok(&original_ok), 2_100)
            .await;
        assert_eq!(
            step_ok,
            DriftRecoveryStepOutcome::Recovered {
                exit_ip: "203.0.113.50".to_string(),
                country: "US".to_string(),
            }
        );
        assert_eq!(
            wd.channel_state("claude_res"),
            ChannelGuardState::Protected {
                exit_ip: "203.0.113.50".to_string(),
                country: "US".to_string(),
            }
        );

        // 4. Switching node increments generation, cancels pending recovery, and invalidates stale retry
        let _ = wd
            .inspect_channel_observation("claude_res", Ok(&drifted))
            .await;
        let stale_gen_switch = wd.channel_generation("claude_res");
        let new_gen_switch = wd.switch_channel_node(
            "claude_res",
            Some("jp_node_2".to_string()),
            true,
            Some("JP".to_string()),
        );
        assert!(new_gen_switch > stale_gen_switch);
        let st_switched = wd.drift_recovery_status("claude_res").unwrap();
        assert!(!st_switched.active);
        assert!(st_switched.last_sample_error.is_some());
        assert_eq!(
            wd.attempt_drift_recovery_step("claude_res", stale_gen_switch, Ok(&original_ok), 2_200)
                .await,
            DriftRecoveryStepOutcome::Cancelled
        );

        // 5. Manual pause increments generation and cancels pending recovery
        wd.register_channel_policy_with_lock(
            "claude_res",
            17912,
            true,
            Some("203.0.113.50".to_string()),
            Some("US".to_string()),
            ChannelGuardState::Protected {
                exit_ip: "203.0.113.50".to_string(),
                country: "US".to_string(),
            },
        );
        let _ = wd
            .inspect_channel_observation("claude_res", Ok(&drifted))
            .await;
        let stale_gen_pause = wd.channel_generation("claude_res");
        let new_gen_pause = wd.pause_channel("claude_res");
        assert!(new_gen_pause > stale_gen_pause);
        assert_eq!(wd.channel_state("claude_res"), ChannelGuardState::Stopped);
        assert_eq!(
            wd.attempt_drift_recovery_step("claude_res", stale_gen_pause, Ok(&original_ok), 2_300)
                .await,
            DriftRecoveryStepOutcome::Cancelled
        );

        // 6. Stop channel increments generation and cancels pending recovery
        wd.register_channel_policy_with_lock(
            "claude_res",
            17912,
            true,
            Some("203.0.113.50".to_string()),
            Some("US".to_string()),
            ChannelGuardState::Protected {
                exit_ip: "203.0.113.50".to_string(),
                country: "US".to_string(),
            },
        );
        let _ = wd
            .inspect_channel_observation("claude_res", Ok(&drifted))
            .await;
        let stale_gen_stop = wd.channel_generation("claude_res");
        wd.stop().await;
        assert!(wd.channel_generation("claude_res") > stale_gen_stop);
        assert_eq!(
            wd.attempt_drift_recovery_step("claude_res", stale_gen_stop, Ok(&original_ok), 2_400)
                .await,
            DriftRecoveryStepOutcome::Cancelled
        );
    }

    #[tokio::test]
    async fn precheck_exit_before_bind_validates_connectivity_and_region_via_local_proxy() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        // Port 0 fails fast without network I/O
        let port_err = precheck_exit_before_bind(0, Some("US"), None, "http://probe.local/trace")
            .await
            .expect_err("port 0 must be rejected");
        assert!(port_err.contains("env.proxy_unreachable"));

        // Offline local mock HTTP forward proxy serving two requests: US (pass) then CN (reject)
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move {
            let bodies = [
                "ip=203.0.113.42\nloc=US\n",
                "ip=203.0.113.42\nloc=CN\n",
            ];
            for body in bodies {
                if let Ok((mut stream, _)) = listener.accept().await {
                    let mut buf = [0u8; 2048];
                    let _ = stream.read(&mut buf).await;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                }
            }
        });

        let ok_obs = precheck_exit_before_bind(
            proxy_port,
            Some("US"),
            Some("203.0.113.42"),
            "http://probe.local/cdn-cgi/trace",
        )
        .await
        .expect("compliant US exit must pass pre-bind check");
        assert_eq!(ok_obs.ip, "203.0.113.42");
        assert_eq!(ok_obs.country_code, "US");

        let blocked_err = precheck_exit_before_bind(
            proxy_port,
            Some("US"),
            None,
            "http://probe.local/cdn-cgi/trace",
        )
        .await
        .expect_err("restricted CN exit must be rejected before bind");
        assert!(blocked_err.contains("CN"));

        // Pure helper rejects locked-IP mismatch and probe timeout offline
        let mismatch = evaluate_precheck_exit_observation(
            Some("US"),
            Some("203.0.113.42"),
            Ok(ExitObservation {
                ip: "198.51.100.9".to_string(),
                country_code: "US".to_string(),
                latency_ms: 20,
            }),
        )
        .expect_err("locked IP mismatch must fail");
        assert!(mismatch.contains("203.0.113.42"));

        srv.abort();
    }
}
