use super::config_gen::{generate_mihomo_config_yaml, ChannelListenerSpec, ProxyNodeSpec};
use super::EnvShieldError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::{IpAddr, TcpListener as StdTcpListener};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tokio::process::Child;
use tokio::sync::Mutex as AsyncMutex;

pub const PRE_OPEN_VERIFY_TIMEOUT: Duration = Duration::from_secs(4);

pub const UNSUPPORTED_EXIT_COUNTRIES: &[&str] = &[
    "CN", "HK", "MO", "RU", "BY", "KP", "IR", "CU", "SY", "VE",
];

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

#[derive(Debug, Clone)]
pub struct ChannelWatchMeta {
    pub channel_id: String,
    pub local_port: u16,
    pub locked_ip: Option<String>,
    pub expected_country: Option<String>,
    pub state: ChannelGuardState,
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

/// Supervises the isolated external `mihomo` process (zero orphan residue on exit),
/// enforces pre-open 4s exit verification, and trips any drifted channel to `REJECT`
/// while immediately severing active connections via `DELETE /connections`.
pub struct EnvShieldWatchdog {
    ctrl_client: reqwest::Client,
    runtime: Arc<RwLock<ControllerRuntimeSnapshot>>,
    channels: Arc<RwLock<HashMap<String, ChannelWatchMeta>>>,
    process: Arc<AsyncMutex<Option<ManagedMihomoChild>>>,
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
        }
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
                let exp_country = lsn
                    .bound_node_id
                    .as_ref()
                    .and_then(|nid| nodes.iter().find(|n| &n.id == nid))
                    .and_then(|n| n.expected_country.clone());
                ch_map
                    .entry(lsn.channel_id.clone())
                    .and_modify(|m| {
                        m.local_port = lsn.local_port;
                        m.expected_country = exp_country.clone();
                    })
                    .or_insert_with(|| ChannelWatchMeta {
                        channel_id: lsn.channel_id.clone(),
                        local_port: lsn.local_port,
                        locked_ip: None,
                        expected_country: exp_country,
                        state: if lsn.force_reject {
                            ChannelGuardState::TrippedReject {
                                reason: "通道处于熔断拒绝保护态".to_string(),
                            }
                        } else {
                            ChannelGuardState::Stopped
                        },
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

    pub fn register_channel_policy(
        &self,
        channel_id: &str,
        local_port: u16,
        locked_ip: Option<String>,
        expected_country: Option<String>,
        initial_state: ChannelGuardState,
    ) {
        if let Ok(mut map) = self.channels.write() {
            map.insert(
                channel_id.to_string(),
                ChannelWatchMeta {
                    channel_id: channel_id.to_string(),
                    local_port,
                    locked_ip,
                    expected_country,
                    state: initial_state,
                },
            );
        }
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

        let mut cmd = tokio::process::Command::new(mihomo_bin);
        cmd.arg("-d")
            .arg(runtime_dir)
            .arg("-f")
            .arg(&yaml_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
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
        let mut guard = self.process.lock().await;
        if let Some(mut managed) = guard.take() {
            managed.kill_and_cleanup().await;
        }
        if let Ok(mut ch_map) = self.channels.write() {
            for meta in ch_map.values_mut() {
                meta.state = ChannelGuardState::Stopped;
            }
        }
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
                    locked_ip: None,
                    expected_country: None,
                    state: ChannelGuardState::Stopped,
                });
            entry.state = ChannelGuardState::TrippedReject {
                reason: reason.clone(),
            };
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
    /// Automatically trips to `REJECT` and severs connections on any drift or failure.
    pub async fn inspect_channel_observation(
        &self,
        channel_id: &str,
        obs: Result<&ExitObservation, &str>,
    ) -> ChannelGuardState {
        let (locked_ip, expected_country) = self
            .channels
            .read()
            .ok()
            .and_then(|m| {
                m.get(channel_id)
                    .map(|c| (c.locked_ip.clone(), c.expected_country.clone()))
            })
            .unwrap_or((None, None));

        match evaluate_exit_policy(locked_ip.as_deref(), expected_country.as_deref(), obs) {
            Ok(()) => {
                let valid = obs.expect("checked Ok");
                let next_state = ChannelGuardState::Protected {
                    exit_ip: valid.ip.trim().to_string(),
                    country: valid.country_code.trim().to_ascii_uppercase(),
                };
                if let Ok(mut ch_map) = self.channels.write() {
                    if let Some(meta) = ch_map.get_mut(channel_id) {
                        if meta.locked_ip.is_none() {
                            meta.locked_ip = Some(valid.ip.trim().to_string());
                        }
                        meta.state = next_state.clone();
                    }
                }
                next_state
            }
            Err(reason) => {
                self.trip_channel_to_reject(channel_id, reason.clone()).await;
                ChannelGuardState::TrippedReject { reason }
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
        self.register_channel_policy(
            channel_id,
            local_port,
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
            username: None,
            secret_ref: None,
            dialer_proxy_id: None,
            expected_country: Some("US".into()),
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
}
