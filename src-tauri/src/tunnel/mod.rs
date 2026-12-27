pub mod cloudflare;
pub mod custom;
pub mod net_diag;
pub mod ngrok_native;
pub mod tailscale;

use crate::config::{ProxyMode, TunnelKind};
use crate::AppError;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex as AsyncMutex, Notify};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "phase")]
pub enum TunnelState {
    Off,
    Starting,
    Probing { public_url: String },
    Online { public_url: String, latency_ms: u64 },
    DegradedReconnecting { attempt: u32, reason: String },
    Error { message: String, suggestion: String },
}

impl TunnelState {
    pub fn phase_name(&self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Starting => "Starting",
            Self::Probing { .. } => "Probing",
            Self::Online { .. } => "Online",
            Self::DegradedReconnecting { .. } => "DegradedReconnecting",
            Self::Error { .. } => "Error",
        }
    }

    pub fn public_url(&self) -> Option<&str> {
        match self {
            Self::Probing { public_url } | Self::Online { public_url, .. } => Some(public_url),
            _ => None,
        }
    }
}

#[async_trait]
pub trait TunnelProvider: Send + Sync {
    async fn connect(&mut self, local_port: u16) -> Result<String, AppError>;
    async fn disconnect(&mut self) -> Result<(), AppError>;
}

pub const RETRY_AFTER_MIN_SECS: u64 = 5;
pub const RETRY_AFTER_MAX_SECS: u64 = 300;
pub const MAX_RECONNECT_ATTEMPTS: u32 = 8;
pub const MAX_RECONNECT_ELAPSED_SECS: u64 = 600;

pub fn backoff_delay_secs(attempt: u32) -> u64 {
    match attempt {
        0 => 2,
        1 => 5,
        2 => 10,
        _ => 30,
    }
}

/// Returns true for transient HTTP 429 / Quick Tunnel rate-limit errors that should back off
/// with jitter and bounded retries rather than immediately aborting as a fatal error.
pub fn is_rate_limited_tunnel_error(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    lower.contains("status 429")
        || lower.contains("http 429")
        || lower.contains("429 too many requests")
        || lower.contains("too many requests")
        || lower.contains("quick tunnel rate limit")
        || lower.contains("tunnelstore rate limited")
        || lower.contains("retry-after")
}

/// Parses an integer `Retry-After` seconds hint from an error message and clamps it to
/// `RETRY_AFTER_MIN_SECS..=RETRY_AFTER_MAX_SECS` (5..=300s).
pub fn parse_retry_after_secs(raw: &str) -> Option<u64> {
    let lower = raw.to_ascii_lowercase();
    for needle in ["retry-after", "retry_after"] {
        if let Some(pos) = lower.find(needle) {
            let rest = &lower[pos + needle.len()..];
            let trimmed = rest.trim_start_matches([':', '=', ' ', '\t']);
            let digits: String = trimmed
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if !digits.is_empty() {
                if let Ok(secs) = digits.parse::<u64>() {
                    return Some(secs.clamp(RETRY_AFTER_MIN_SECS, RETRY_AFTER_MAX_SECS));
                }
            }
        }
    }
    None
}

pub fn rate_limit_backoff_base_secs(attempt: u32, raw_err: &str) -> u64 {
    if let Some(secs) = parse_retry_after_secs(raw_err) {
        return secs;
    }
    match attempt {
        0 => 10,
        1 => 20,
        2 => 40,
        3 => 80,
        _ => 120,
    }
}

/// Applies deterministic ±20% jitter to a base delay in seconds (floored at 1000ms).
pub fn apply_jitter_ms(base_secs: u64, seed: u64) -> Duration {
    let base_ms = base_secs.saturating_mul(1000);
    if base_ms == 0 {
        return Duration::ZERO;
    }
    let mixed = seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    let span_pct: i64 = ((mixed >> 33) % 41) as i64 - 20; // -20..=+20
    let delta_ms = (base_ms as i128 * span_pct as i128) / 100;
    let final_ms = (base_ms as i128 + delta_ms).max(1000) as u64;
    Duration::from_millis(final_ms)
}

pub fn reconnect_jitter_seed(gen: u64, attempt: u32) -> u64 {
    gen.wrapping_mul(31).wrapping_add(attempt as u64)
}

pub fn reconnect_wait_duration(attempt: u32, raw_err: &str, seed: u64) -> Duration {
    let base_secs = if is_rate_limited_tunnel_error(raw_err) {
        rate_limit_backoff_base_secs(attempt, raw_err)
    } else {
        backoff_delay_secs(attempt)
    };
    apply_jitter_ms(base_secs, seed)
}

/// Maps raw provider errors into accurate plain-Chinese diagnosis + actionable next step
/// (avoids raw English errors, nested parentheses, and misleading generic Clash advice).
pub fn classify_tunnel_error(raw: &str) -> (String, String) {
    let cleaned = raw.trim().strip_prefix("tunnel error: ").unwrap_or(raw.trim());
    let lower = cleaned.to_ascii_lowercase();
    if lower.contains("err_ngrok_334") || lower.contains("already online") {
        return (
            "固定域名正被另一处连接占用\n[技术详情] ERR_NGROK_334".into(),
            "若刚关掉旧版软件，请稍等 15~30 秒再点「开始连接」，或先切换免费备用线路 / Tailscale".into(),
        );
    }
    if lower.contains("err_ngrok_108") || lower.contains("simultaneous ngrok agent sessions") {
        return (
            "免费账号同时只能连 1 条外网线路\n[技术详情] ERR_NGROK_108".into(),
            "请先关闭其他设备上的连接，或切换免费备用线路 / Tailscale".into(),
        );
    }
    if lower.contains("err_ngrok_105")
        || lower.contains("err_ngrok_107")
        || lower.contains("authentication fail")
        || lower.contains("authtoken is missing")
    {
        return (
            "连接密钥缺失、无效或已过期\n[技术详情] Authtoken invalid or missing".into(),
            "请点右下角设置重新粘贴正确的连接密钥，或先切换免注册线路".into(),
        );
    }
    if lower.contains("tailscale") || lower.contains("tailscaled") {
        if lower.contains("tailscale 443") {
            return (
                cleaned.to_owned(),
                "请在 Tailscale 核对 443 端口的原服务，或改用其他线路。智枢没有覆盖它。".into(),
            );
        }
        if lower.contains("开关已关闭") || lower.contains("状态：stopped") {
            return (
                "Tailscale 开关已关闭".into(),
                "点击「打开并连接 Tailscale」，连接后再试。".into(),
            );
        }
        if lower.contains("后台服务未启动")
            || lower.contains("failed to connect to local tailscaled")
            || lower.contains("tailscaled")
            || lower.contains("is the tailscale service running")
        {
            return (
                "Tailscale 后台服务未启动\n[技术详情] tailscaled service is not running".into(),
                "请点右侧「打开 Tailscale」启动服务，或直接点「改用免注册线路」".into(),
            );
        }
        if lower.contains("未检测到 tailscale") {
            return (
                "电脑尚未安装 Tailscale".into(),
                "请先安装并登录 Tailscale，或点右侧直接改用「免注册线路」".into(),
            );
        }
        if lower.contains("未登录运行") || lower.contains("needslogin") || lower.contains("not logged in") {
            return (
                "Tailscale 尚未登录".into(),
                "请点右侧「打开 Tailscale」完成登录，或直接改用「免注册线路」".into(),
            );
        }
        if lower.contains("funnel 未开启") || lower.contains("funnel 权限") || lower.contains("funnel is not enabled") {
            return (
                format!("Tailscale 尚未开启公网 Funnel 权限\n[技术详情] {}", cleaned),
                "请到 Tailscale 控制台开启 Funnel，或先改用「免注册线路」".into(),
            );
        }
        return (
            format!("Tailscale 连接异常，请检查登录状态后重试\n[技术详情] {}", cleaned),
            "也可在设置里一键切换免注册线路".into(),
        );
    }
    if lower.contains("named tunnel exited immediately") {
        let detail = cleaned
            .split_once("[技术详情]")
            .map(|(_, d)| d.trim())
            .unwrap_or(cleaned);
        return (
            format!(
                "固定域名模式启动失败，请检查备用线路连接密码是否正确\n[技术详情] {}",
                detail
            ),
            "请核对 Cloudflare Named Tunnel Token 是否正确有效，或先切换免注册线路 / Tailscale"
                .into(),
        );
    }
    if lower.contains("status 429") || lower.contains("429 too many requests") {
        return (
            "免费备用线路当前出口 IP 触发了临时限流\n[技术详情] HTTP 429 Tunnelstore rate limited".into(),
            "若开着代理（如 Clash），换个冷门节点或把 trycloudflare.com 设为直连即可秒通；也可等 1~2 分钟或改用 Tailscale / 固定域名".into(),
        );
    }
    if lower.contains("tunnelstore request failed") {
        return (
            format!(
                "免费备用线路网络请求失败，请检查网络或代理\n[技术详情] {}",
                cleaned
            ),
            "请检查网络连接或切换代理后重试，也可改用 Tailscale".into(),
        );
    }
    if lower.contains("download cloudflared")
        || lower.contains("cloudflared")
        || lower.contains("trycloudflare")
    {
        return (
            "免费备用线路暂时连不上，请检查网络或代理".into(),
            "请检查网络连接或切换代理后重试，也可改用 Tailscale".into(),
        );
    }
    if lower.contains("tls")
        || lower.contains("handshake")
        || lower.contains("certificate")
        || lower.contains("connection reset")
        || lower.contains("econnreset")
        || lower.contains("unexpected eof")
        || lower.contains("10054")
    {
        return (
            "无法完成加密连接，网络或代理中途断开了".into(),
            "已尝试代理与直连均未连通；请切换代理，或在设置里改用免注册线路".into(),
        );
    }
    if lower.contains("timed out") || lower.contains("timeout") {
        return (
            "连接超时，当前网络响应太慢".into(),
            "请检查网络或更换低延迟代理，或在设置里点「网络自诊」排查".into(),
        );
    }
    if lower.contains("proxy") || lower.contains("connection refused") || lower.contains("10061") {
        return (
            "本机代理端口没有响应，且直连也未能连上".into(),
            "请确认代理软件已打开，或在设置中改用直连 / 切换免注册线路".into(),
        );
    }
    if lower.contains("dns")
        || lower.contains("failed to lookup")
        || lower.contains("no such host")
        || lower.contains("11001")
    {
        return (
            "域名解析失败，暂时连不上外网线路".into(),
            "请检查本地网络与 DNS 设置，可在设置里运行「网络自诊」".into(),
        );
    }
    (
        format!("连接线路遇到异常，请重试或换条线路\n[技术详情] {}", cleaned),
        "请检查网络或代理设置，可在设置里点「网络自诊」或切换免注册线路".into(),
    )
}

/// Returns true for permanent/configuration/conflict errors where automatic reconnect would only spin.
/// Transient HTTP 429 / Quick Tunnel rate limits are intentionally excluded so they use bounded
/// Retry-After + jitter backoff instead of failing immediately.
pub fn is_fatal_tunnel_error(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    lower.contains("err_ngrok_334")
        || lower.contains("already online")
        || lower.contains("err_ngrok_108")
        || lower.contains("simultaneous ngrok agent sessions")
        || lower.contains("named tunnel exited immediately")
        || lower.contains("invalid tunnel token")
        || lower.contains("provided tunnel token is not valid")
        || lower.contains("err_ngrok_105")
        || lower.contains("err_ngrok_107")
        || lower.contains("authentication fail")
        || lower.contains("authtoken is missing")
        || lower.contains("requires a configured public url")
        || lower.contains("requires a public_url")
        || lower.contains("config not found")
        || lower.contains("binary '")
        || lower.contains("tailscale 443")
        || lower.contains("tailscale 开关已关闭")
        || lower.contains("未检测到 tailscale")
        || lower.contains("tailscale 后台服务未启动")
        || lower.contains("failed to connect to local tailscaled")
        || lower.contains("is the tailscale service running")
        || lower.contains("tailscaled service is not running")
        || lower.contains("未登录运行")
        || lower.contains("needslogin")
        || lower.contains("not logged in")
        || lower.contains("funnel 未开启")
        || lower.contains("funnel 权限")
        || lower.contains("funnel is not enabled")
        || lower.contains("magicdns")
}

fn is_loopback_url(url: &str) -> bool {
    net_diag::is_loopback_url(url)
}

fn build_probe_client_explicit(proxy_url: Option<&str>) -> Result<reqwest::Client, AppError> {
    net_diag::build_http_client(proxy_url, Duration::from_secs(4), Duration::from_secs(5))
}

async fn probe_once_with_client(
    client: &reqwest::Client,
    public_url: &str,
) -> Result<u64, AppError> {
    let trimmed = public_url.trim().trim_end_matches('/');
    let url = format!("{}/health", trimmed);
    let start = Instant::now();
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| AppError::Tunnel(format!("health probe {} failed: {}", url, e)))?;

    let status = resp.status();
    let body = resp
        .text()
        .await
        .map_err(|e| AppError::Tunnel(format!("health probe body read failed: {}", e)))?;

    if status.as_u16() == 200 && body.trim() == "ok" {
        Ok(start.elapsed().as_millis() as u64)
    } else {
        Err(AppError::Tunnel(format!(
            "health probe {} returned HTTP {} body='{}' (expected 200 ok)",
            url,
            status,
            body.trim().chars().take(64).collect::<String>()
        )))
    }
}

/// Probes `{public_url}/health`, automatically falling back from system proxy to direct
/// in `Auto`/`System` mode so a sluggish/broken HTTP proxy never kills a healthy tunnel.
async fn probe_once_resilient(
    public_url: &str,
    proxy_mode: &ProxyMode,
) -> Result<(u64, reqwest::Client), AppError> {
    let candidates = net_diag::proxy_candidates_for_url(public_url, proxy_mode).await;
    let mut last_err = AppError::Tunnel(format!("health probe {} failed", public_url));
    for px_opt in candidates {
        match build_probe_client_explicit(px_opt.as_deref()) {
            Ok(cli) => match probe_once_with_client(&cli, public_url).await {
                Ok(ms) => return Ok((ms, cli)),
                Err(e) => last_err = e,
            },
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

/// Strictly verifies GET {public_url}/health returns HTTP 200 and body trim == "ok".
pub async fn probe_public_health(public_url: &str) -> Result<u64, AppError> {
    probe_public_health_with_proxy(public_url, &ProxyMode::Auto).await
}

pub async fn probe_public_health_with_proxy(
    public_url: &str,
    proxy_mode: &ProxyMode,
) -> Result<u64, AppError> {
    let (ms, _cli) = probe_once_resilient(public_url, proxy_mode).await?;
    Ok(ms)
}

async fn probe_with_retries(
    public_url: &str,
    proxy_mode: &ProxyMode,
    ct: &CancellationToken,
    max_attempts: u32,
) -> Result<(u64, reqwest::Client), AppError> {
    let mut last_err = AppError::Tunnel("health probe cancelled".into());
    for retry in 0..max_attempts.max(1) {
        let res = tokio::select! {
            _ = ct.cancelled() => return Err(AppError::Tunnel("cancelled".into())),
            r = probe_once_resilient(public_url, proxy_mode) => r,
        };
        match res {
            Ok((cold_ms, client)) => {
                // On non-loopback tunnels, run 1 immediate follow-up on the warmed keep-alive
                // connection so reported latency reflects steady-state RTT instead of cold TLS setup.
                let latency_ms = if is_loopback_url(public_url) {
                    cold_ms
                } else {
                    match tokio::select! {
                        _ = ct.cancelled() => return Err(AppError::Tunnel("cancelled".into())),
                        r = probe_once_with_client(&client, public_url) => r,
                    } {
                        Ok(warm_ms) => warm_ms.min(cold_ms),
                        Err(_) => cold_ms,
                    }
                };
                return Ok((latency_ms, client));
            }
            Err(e) => {
                last_err = e;
                if retry + 1 < max_attempts {
                    let err_low = last_err.to_string().to_ascii_lowercase();
                    let wait = if err_low.contains("http 530") {
                        Duration::from_millis(1800)
                    } else if err_low.contains("dns")
                        || err_low.contains("lookup")
                        || err_low.contains("no such host")
                    {
                        Duration::from_millis(2500)
                    } else {
                        Duration::from_secs(2)
                    };
                    tokio::select! {
                        _ = ct.cancelled() => return Err(AppError::Tunnel("cancelled".into())),
                        _ = tokio::time::sleep(wait) => {}
                    }
                }
            }
        }
    }
    Err(last_err)
}

type StateCallback = Arc<dyn Fn(&TunnelState) + Send + Sync>;

struct GenerationHandle {
    gen: u64,
    ct: CancellationToken,
    resume_notify: Arc<Notify>,
    provider: Arc<AsyncMutex<Option<Box<dyn TunnelProvider>>>>,
    task: Option<JoinHandle<()>>,
}

#[derive(Clone)]
pub struct TunnelManager {
    state: Arc<RwLock<TunnelState>>,
    active_kind: Arc<RwLock<Option<TunnelKind>>>,
    proxy_mode: Arc<RwLock<ProxyMode>>,
    generation: Arc<AtomicU64>,
    stop_epoch: Arc<AtomicU64>,
    auto_reconnect: Arc<AtomicBool>,
    op_lock: Arc<AsyncMutex<()>>,
    cb_lock: Arc<std::sync::Mutex<()>>,
    active_gen: Arc<AsyncMutex<Option<GenerationHandle>>>,
}

impl Default for TunnelManager {
    fn default() -> Self {
        Self::new()
    }
}

impl TunnelManager {
    pub fn new() -> Self {
        Self {
            state: Arc::new(RwLock::new(TunnelState::Off)),
            active_kind: Arc::new(RwLock::new(None)),
            proxy_mode: Arc::new(RwLock::new(ProxyMode::Auto)),
            generation: Arc::new(AtomicU64::new(0)),
            stop_epoch: Arc::new(AtomicU64::new(0)),
            auto_reconnect: Arc::new(AtomicBool::new(true)),
            op_lock: Arc::new(AsyncMutex::new(())),
            cb_lock: Arc::new(std::sync::Mutex::new(())),
            active_gen: Arc::new(AsyncMutex::new(None)),
        }
    }

    pub fn set_proxy_mode(&self, mode: ProxyMode) {
        *self.proxy_mode.write().unwrap_or_else(|p| p.into_inner()) = mode;
    }

    pub fn current_proxy_mode(&self) -> ProxyMode {
        self.proxy_mode
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn set_auto_reconnect(&self, enabled: bool) {
        self.auto_reconnect.store(enabled, Ordering::SeqCst);
    }

    pub fn auto_reconnect_enabled(&self) -> bool {
        self.auto_reconnect.load(Ordering::SeqCst)
    }

    pub fn state(&self) -> TunnelState {
        self.state
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn active_kind(&self) -> Option<TunnelKind> {
        *self.active_kind.read().unwrap_or_else(|p| p.into_inner())
    }

    fn is_current_gen(&self, gen: u64) -> bool {
        self.generation.load(Ordering::SeqCst) == gen
    }

    #[cfg(test)]
    fn current_generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    fn set_active_kind_if_gen(&self, gen: u64, kind: Option<TunnelKind>) {
        let mut kind_guard = self.active_kind.write().unwrap_or_else(|p| p.into_inner());
        if self.is_current_gen(gen) {
            *kind_guard = kind;
        }
    }

    fn set_state(&self, next: TunnelState, cb: &Option<StateCallback>) {
        let _cb_guard = self.cb_lock.lock().unwrap_or_else(|p| p.into_inner());
        *self.state.write().unwrap_or_else(|p| p.into_inner()) = next.clone();
        if let Some(ref f) = cb {
            f(&next);
        }
    }

    fn set_state_if_gen(&self, gen: u64, next: TunnelState, cb: &Option<StateCallback>) -> bool {
        let _cb_guard = self.cb_lock.lock().unwrap_or_else(|p| p.into_inner());
        {
            let mut state_guard = self.state.write().unwrap_or_else(|p| p.into_inner());
            if !self.is_current_gen(gen) {
                return false;
            }
            *state_guard = next.clone();
        }
        if let Some(ref f) = cb {
            f(&next);
        }
        true
    }

    pub fn clear_error_state(&self, on_change: Option<StateCallback>) {
        let is_err = matches!(self.state(), TunnelState::Error { .. });
        if is_err {
            *self.active_kind.write().unwrap_or_else(|p| p.into_inner()) = None;
            self.set_state(TunnelState::Off, &on_change);
        }
    }

    /// Cleans up a single generation's owned provider without blocking on any shared manager lock.
    async fn cleanup_gen_provider(provider: &Arc<AsyncMutex<Option<Box<dyn TunnelProvider>>>>) {
        if let Ok(mut guard) =
            tokio::time::timeout(Duration::from_millis(150), provider.lock()).await
        {
            if let Some(mut prov) = guard.take() {
                drop(guard);
                tokio::spawn(async move {
                    let _ = tokio::time::timeout(Duration::from_secs(3), prov.disconnect()).await;
                });
            }
        }
    }

    pub async fn start_with_provider(
        &self,
        kind: TunnelKind,
        local_port: u16,
        proxy_mode: ProxyMode,
        provider_box: Box<dyn TunnelProvider>,
        on_change: Option<StateCallback>,
    ) -> TunnelState {
        let enter_epoch = self.stop_epoch.load(Ordering::SeqCst);
        let _op_guard = self.op_lock.lock().await;
        if self.stop_epoch.load(Ordering::SeqCst) != enter_epoch {
            return TunnelState::Off;
        }
        self.stop_inner(on_change.clone()).await;
        if self.stop_epoch.load(Ordering::SeqCst) != enter_epoch {
            return TunnelState::Off;
        }
        self.set_proxy_mode(proxy_mode.clone());

        let gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let ct = CancellationToken::new();
        let resume_notify = Arc::new(Notify::new());
        let gen_provider: Arc<AsyncMutex<Option<Box<dyn TunnelProvider>>>> =
            Arc::new(AsyncMutex::new(Some(provider_box)));
        {
            let mut slot = self.active_gen.lock().await;
            *slot = Some(GenerationHandle {
                gen,
                ct: ct.clone(),
                resume_notify: Arc::clone(&resume_notify),
                provider: Arc::clone(&gen_provider),
                task: None,
            });
        }
        if self.stop_epoch.load(Ordering::SeqCst) != enter_epoch {
            ct.cancel();
            let mut slot = self.active_gen.lock().await;
            if slot.as_ref().is_some_and(|h| h.gen == gen) {
                slot.take();
            }
            drop(slot);
            Self::cleanup_gen_provider(&gen_provider).await;
            return TunnelState::Off;
        }
        self.set_active_kind_if_gen(gen, Some(kind));
        self.set_state_if_gen(gen, TunnelState::Starting, &on_change);
        if ct.is_cancelled() || !self.is_current_gen(gen) {
            Self::cleanup_gen_provider(&gen_provider).await;
            return self.state();
        }

        let mgr = self.clone();
        let ct_loop = ct.clone();
        let notify_loop = Arc::clone(&resume_notify);
        let cb_loop = on_change.clone();
        let gen_provider_loop = Arc::clone(&gen_provider);

        // Cancellable initial connect on this generation's private provider handle (never holds shared manager locks)
        let initial_url_res = {
            let mut prov = gen_provider.lock().await;
            match prov.as_mut() {
                Some(p) => tokio::select! {
                    biased;
                    _ = ct.cancelled() => Err(AppError::Tunnel("cancelled".into())),
                    res = p.connect(local_port) => res,
                },
                None => Err(AppError::Tunnel("tunnel provider missing".into())),
            }
        };

        if ct.is_cancelled() || !self.is_current_gen(gen) {
            Self::cleanup_gen_provider(&gen_provider).await;
            return self.state();
        }

        let mut initial_online_url: Option<String> = None;
        let mut initial_probe_client: Option<reqwest::Client> = None;
        let mut initial_error_raw = String::new();
        let last_known_url: Option<String>;
        match initial_url_res {
            Ok(public_url) => {
                last_known_url = Some(public_url.clone());
                if !self.set_state_if_gen(
                    gen,
                    TunnelState::Probing {
                        public_url: public_url.clone(),
                    },
                    &on_change,
                ) {
                    Self::cleanup_gen_provider(&gen_provider).await;
                    return self.state();
                }
                let probe_tries = if kind == TunnelKind::Cloudflare { 10 } else { 5 };
                match probe_with_retries(&public_url, &proxy_mode, &ct, probe_tries).await {
                    Ok((latency_ms, warm_client)) => {
                        if ct.is_cancelled() || !self.is_current_gen(gen) {
                            Self::cleanup_gen_provider(&gen_provider).await;
                            return self.state();
                        }
                        initial_online_url = Some(public_url.clone());
                        initial_probe_client = Some(warm_client);
                        self.set_state_if_gen(
                            gen,
                            TunnelState::Online {
                                public_url,
                                latency_ms,
                            },
                            &on_change,
                        );
                    }
                    Err(e) => {
                        if ct.is_cancelled() || !self.is_current_gen(gen) {
                            Self::cleanup_gen_provider(&gen_provider).await;
                            return self.state();
                        }
                        let raw = e.to_string();
                        initial_error_raw = raw.clone();
                        let (short_reason, suggestion) = classify_tunnel_error(&raw);
                        if !self.auto_reconnect_enabled() {
                            self.set_active_kind_if_gen(gen, None);
                            self.set_state_if_gen(
                                gen,
                                TunnelState::Error {
                                    message: short_reason,
                                    suggestion,
                                },
                                &on_change,
                            );
                            Self::cleanup_gen_provider(&gen_provider).await;
                            return self.state();
                        }
                        self.set_state_if_gen(
                            gen,
                            TunnelState::DegradedReconnecting {
                                attempt: 1,
                                reason: short_reason,
                            },
                            &on_change,
                        );
                    }
                }
            }
            Err(err) => {
                if ct.is_cancelled() || !self.is_current_gen(gen) {
                    Self::cleanup_gen_provider(&gen_provider).await;
                    return self.state();
                }
                let raw = err.to_string();
                initial_error_raw = raw.clone();
                let (message, suggestion) = classify_tunnel_error(&raw);
                if is_fatal_tunnel_error(&raw) || !self.auto_reconnect_enabled() {
                    self.set_active_kind_if_gen(gen, None);
                    self.set_state_if_gen(
                        gen,
                        TunnelState::Error {
                            message,
                            suggestion,
                        },
                        &on_change,
                    );
                    if let Some(mut p) = gen_provider.lock().await.take() {
                        let _ = tokio::time::timeout(Duration::from_secs(3), p.disconnect()).await;
                    }
                    return self.state();
                }
                // Transient network/TLS/proxy/429 error: enter bounded self-healing auto-reconnect
                last_known_url = None;
                self.set_state_if_gen(
                    gen,
                    TunnelState::DegradedReconnecting {
                        attempt: 1,
                        reason: format!("{}（{}）", message, suggestion),
                    },
                    &on_change,
                );
            }
        }

        if ct.is_cancelled() || !self.is_current_gen(gen) {
            Self::cleanup_gen_provider(&gen_provider).await;
            return self.state();
        }

        // Background health watchdog & bounded auto-reconnect loop (owns only this generation's provider)
        let task = tokio::spawn(async move {
            let mut current_url = initial_online_url;
            let mut warm_client = initial_probe_client;
            let mut fallback_url = last_known_url;
            let mut last_error_raw = initial_error_raw;
            let mut reconnect_started_at: Option<tokio::time::Instant> =
                if current_url.is_none() {
                    Some(tokio::time::Instant::now())
                } else {
                    None
                };
            // Count completed retries only, whether the failure is at startup or during a heartbeat.
            let mut attempt: u32 = 0;

            loop {
                if ct_loop.is_cancelled() || !mgr.is_current_gen(gen) {
                    break;
                }
                if let Some(ref url) = current_url {
                    let mut woke_from_sleep = false;
                    tokio::select! {
                        _ = ct_loop.cancelled() => break,
                        _ = tokio::time::sleep(Duration::from_secs(30)) => {}
                        _ = notify_loop.notified() => { woke_from_sleep = true; }
                    }
                    if woke_from_sleep {
                        tokio::select! {
                            _ = ct_loop.cancelled() => break,
                            _ = tokio::time::sleep(Duration::from_secs(3)) => {}
                        }
                    }
                    if ct_loop.is_cancelled() || !mgr.is_current_gen(gen) {
                        break;
                    }
                    let cur_proxy = mgr.current_proxy_mode();
                    let probe_res = tokio::select! {
                        _ = ct_loop.cancelled() => break,
                        r = async {
                            if let Some(ref cli) = warm_client {
                                match probe_once_with_client(cli, url).await {
                                    Ok(ms) => Ok((ms, None)),
                                    Err(_) => {
                                        // Quietly retry once on a fresh resilient client (proxy + direct fallback)
                                        // so idle NAT/Clash keep-alive closes never cause false disconnect flickers.
                                        tokio::time::sleep(Duration::from_millis(400)).await;
                                        probe_once_resilient(url, &cur_proxy)
                                            .await
                                            .map(|(ms, fresh)| (ms, Some(fresh)))
                                    }
                                }
                            } else {
                                probe_once_resilient(url, &cur_proxy)
                                    .await
                                    .map(|(ms, fresh)| (ms, Some(fresh)))
                            }
                        } => r,
                    };
                    match probe_res {
                        Ok((latency_ms, fresh_opt)) => {
                            if let Some(fresh) = fresh_opt {
                                warm_client = Some(fresh);
                            }
                            attempt = 0;
                            reconnect_started_at = None;
                            last_error_raw.clear();
                            mgr.set_state_if_gen(
                                gen,
                                TunnelState::Online {
                                    public_url: url.clone(),
                                    latency_ms,
                                },
                                &cb_loop,
                            );
                            continue;
                        }
                        Err(err) => {
                            warm_client = None;
                            fallback_url = Some(url.clone());
                            current_url = None;
                            last_error_raw = err.to_string();
                            if reconnect_started_at.is_none() {
                                reconnect_started_at = Some(tokio::time::Instant::now());
                            }
                            let (short_reason, suggestion) = classify_tunnel_error(&last_error_raw);
                            if !mgr.auto_reconnect_enabled() {
                                mgr.set_active_kind_if_gen(gen, None);
                                mgr.set_state_if_gen(
                                    gen,
                                    TunnelState::Error {
                                        message: short_reason,
                                        suggestion,
                                    },
                                    &cb_loop,
                                );
                                Self::cleanup_gen_provider(&gen_provider_loop).await;
                                break;
                            }
                            if !mgr.set_state_if_gen(
                                gen,
                                TunnelState::DegradedReconnecting {
                                    attempt: attempt.saturating_add(1),
                                    reason: short_reason,
                                },
                                &cb_loop,
                            ) {
                                break;
                            }
                        }
                    }
                }

                let elapsed_exceeded = reconnect_started_at.is_some_and(|started| {
                    started.elapsed() >= Duration::from_secs(MAX_RECONNECT_ELAPSED_SECS)
                });
                if attempt >= MAX_RECONNECT_ATTEMPTS || elapsed_exceeded {
                    let (base_msg, base_sug) = classify_tunnel_error(&last_error_raw);
                    let cap_msg = format!("{}（已自动重试 {} 次仍未恢复）", base_msg, attempt);
                    let cap_sug = format!("{}；请排查后点击「开始连接」重新连接", base_sug);
                    mgr.set_active_kind_if_gen(gen, None);
                    mgr.set_state_if_gen(
                        gen,
                        TunnelState::Error {
                            message: cap_msg,
                            suggestion: cap_sug,
                        },
                        &cb_loop,
                    );
                    Self::cleanup_gen_provider(&gen_provider_loop).await;
                    break;
                }

                let seed = reconnect_jitter_seed(gen, attempt);
                let wait_dur = reconnect_wait_duration(attempt, &last_error_raw, seed);
                attempt = attempt.saturating_add(1);
                let mut woke_from_sleep = false;
                tokio::select! {
                    _ = ct_loop.cancelled() => break,
                    _ = tokio::time::sleep(wait_dur) => {}
                    _ = notify_loop.notified() => { woke_from_sleep = true; }
                }
                if woke_from_sleep {
                    tokio::select! {
                        _ = ct_loop.cancelled() => break,
                        _ = tokio::time::sleep(Duration::from_secs(3)) => {}
                    }
                }
                if ct_loop.is_cancelled() || !mgr.is_current_gen(gen) {
                    break;
                }

                // The preference can change during the wait. Do not launch another provider.
                if !mgr.auto_reconnect_enabled() {
                    mgr.set_active_kind_if_gen(gen, None);
                    mgr.set_state_if_gen(
                        gen,
                        TunnelState::Error {
                            message: "连接已中断，自动重连已关闭".into(),
                            suggestion: "需要时请手动连接。".into(),
                        },
                        &cb_loop,
                    );
                    Self::cleanup_gen_provider(&gen_provider_loop).await;
                    break;
                }
                let cur_proxy = mgr.current_proxy_mode();
                // Re-probe existing URL once before tearing down a healthy tunnel after a brief network blip
                if let Some(ref existing_url) = fallback_url {
                    let reprobe = tokio::select! {
                        _ = ct_loop.cancelled() => break,
                        r = probe_once_resilient(existing_url, &cur_proxy) => r,
                    };
                    if let Ok((latency_ms, fresh_cli)) = reprobe {
                        attempt = 0;
                        reconnect_started_at = None;
                        last_error_raw.clear();
                        let url = existing_url.clone();
                        current_url = Some(url.clone());
                        warm_client = Some(fresh_cli);
                        mgr.set_state_if_gen(
                            gen,
                            TunnelState::Online {
                                public_url: url,
                                latency_ms,
                            },
                            &cb_loop,
                        );
                        continue;
                    }
                }

                if !mgr.set_state_if_gen(gen, TunnelState::Starting, &cb_loop) {
                    break;
                }
                let connect_res = {
                    let mut prov = gen_provider_loop.lock().await;
                    match prov.as_mut() {
                        Some(p) => {
                            let _ = tokio::time::timeout(Duration::from_secs(3), p.disconnect()).await;
                            tokio::select! {
                                biased;
                                _ = ct_loop.cancelled() => break,
                                res = p.connect(local_port) => res,
                            }
                        }
                        None => break,
                    }
                };
                if ct_loop.is_cancelled() || !mgr.is_current_gen(gen) {
                    break;
                }
                match connect_res {
                    Ok(url) => {
                        fallback_url = Some(url.clone());
                        if !mgr.set_state_if_gen(
                            gen,
                            TunnelState::Probing {
                                public_url: url.clone(),
                            },
                            &cb_loop,
                        ) {
                            break;
                        }
                        let probe_tries = if kind == TunnelKind::Cloudflare { 10 } else { 5 };
                        let cur_proxy_after = mgr.current_proxy_mode();
                        match probe_with_retries(&url, &cur_proxy_after, &ct_loop, probe_tries).await {
                            Ok((latency_ms, next_client)) => {
                                attempt = 0;
                                reconnect_started_at = None;
                                last_error_raw.clear();
                                current_url = Some(url.clone());
                                warm_client = Some(next_client);
                                mgr.set_state_if_gen(
                                    gen,
                                    TunnelState::Online {
                                        public_url: url,
                                        latency_ms,
                                    },
                                    &cb_loop,
                                );
                            }
                            Err(err) => {
                                if ct_loop.is_cancelled() || !mgr.is_current_gen(gen) {
                                    break;
                                }
                                last_error_raw = err.to_string();
                                let (short_reason, _) = classify_tunnel_error(&last_error_raw);
                                mgr.set_state_if_gen(
                                    gen,
                                    TunnelState::DegradedReconnecting {
                                        attempt: attempt.saturating_add(1),
                                        reason: short_reason,
                                    },
                                    &cb_loop,
                                );
                            }
                        }
                    }
                    Err(err) => {
                        let raw = err.to_string();
                        last_error_raw = raw.clone();
                        let (message, suggestion) = classify_tunnel_error(&raw);
                        if is_fatal_tunnel_error(&raw) {
                            mgr.set_active_kind_if_gen(gen, None);
                            mgr.set_state_if_gen(
                                gen,
                                TunnelState::Error {
                                    message,
                                    suggestion,
                                },
                                &cb_loop,
                            );
                            Self::cleanup_gen_provider(&gen_provider_loop).await;
                            break;
                        }
                        if attempt < MAX_RECONNECT_ATTEMPTS {
                            mgr.set_state_if_gen(
                                gen,
                                TunnelState::DegradedReconnecting {
                                    attempt: attempt.saturating_add(1),
                                    reason: format!("{}（{}）", message, suggestion),
                                },
                                &cb_loop,
                            );
                        }
                    }
                }
            }
            // Stale or cancelled generation always cleans up only its own provider.
            if ct_loop.is_cancelled() || !mgr.is_current_gen(gen) {
                Self::cleanup_gen_provider(&gen_provider_loop).await;
            }
        });

        let mut slot = self.active_gen.lock().await;
        if self.is_current_gen(gen)
            && !ct.is_cancelled()
            && slot.as_ref().is_some_and(|h| h.gen == gen)
        {
            if let Some(ref mut h) = *slot {
                h.task = Some(task);
            }
        } else {
            drop(slot);
            task.abort();
            Self::cleanup_gen_provider(&gen_provider).await;
        }

        self.state()
    }

    pub async fn trigger_power_resume_check(&self) {
        let guard = self.active_gen.lock().await;
        if let Some(ref h) = *guard {
            h.resume_notify.notify_one();
        }
    }

    pub async fn stop(&self, on_change: Option<StateCallback>) -> TunnelState {
        self.stop_epoch.fetch_add(1, Ordering::SeqCst);
        self.stop_inner(on_change).await
    }

    async fn stop_inner(&self, on_change: Option<StateCallback>) -> TunnelState {
        self.generation.fetch_add(1, Ordering::SeqCst);
        let old = self.active_gen.lock().await.take();
        if let Some(mut handle) = old {
            handle.ct.cancel();
            handle.resume_notify.notify_one();
            if let Some(mut task) = handle.task.take() {
                if tokio::time::timeout(Duration::from_millis(200), &mut task)
                    .await
                    .is_err()
                {
                    task.abort();
                }
            }
            *self.active_kind.write().unwrap_or_else(|p| p.into_inner()) = None;
            self.set_state(TunnelState::Off, &on_change);
            if let Ok(mut guard) =
                tokio::time::timeout(Duration::from_millis(150), handle.provider.lock()).await
            {
                if let Some(mut prov) = guard.take() {
                    drop(guard);
                    let disconnect_task = tokio::spawn(async move {
                        let _ =
                            tokio::time::timeout(Duration::from_secs(3), prov.disconnect()).await;
                    });
                    let _ = tokio::time::timeout(Duration::from_millis(500), disconnect_task).await;
                }
            }
        } else {
            *self.active_kind.write().unwrap_or_else(|p| p.into_inner()) = None;
            self.set_state(TunnelState::Off, &on_change);
        }
        TunnelState::Off
    }
}

#[cfg(test)]
mod error_hint_tests {
    use super::*;

    #[test]
    fn retry_schedule_and_actionable_tailscale_failures() {
        assert_eq!([0, 1, 2, 3, 30].map(backoff_delay_secs), [2, 5, 10, 30, 30]);
        for text in ["Tailscale 开关已关闭", "Tailscale 443 端口已有其他服务"] {
            assert!(is_fatal_tunnel_error(text));
            assert!(classify_tunnel_error(text).0.contains(text));
        }
    }

    struct SlowCancelProvider;

    #[async_trait]
    impl TunnelProvider for SlowCancelProvider {
        async fn connect(&mut self, _local_port: u16) -> Result<String, AppError> {
            tokio::time::sleep(Duration::from_secs(30)).await;
            Ok("http://127.0.0.1:9".into())
        }

        async fn disconnect(&mut self) -> Result<(), AppError> {
            Ok(())
        }
    }

    #[test]
    fn classifies_ngrok_334_and_auth_without_misleading_clash_hint() {
        let (msg, sug) = classify_tunnel_error(
            "ngrok listen_and_forward failed: The endpoint 'https://x.ngrok-free.dev' is already online. err_ngrok_334",
        );
        assert!(msg.contains("ERR_NGROK_334"));
        assert!(!sug.contains("Clash"));
        assert!(is_fatal_tunnel_error("err_ngrok_334"));

        let (msg2, sug2) = classify_tunnel_error("ngrok session connect failed: authentication failed err_ngrok_105");
        assert!(msg2.contains("Authtoken"));
        assert!(!sug2.contains("Clash"));
        assert!(is_fatal_tunnel_error("err_ngrok_105"));

        let (msg3, sug3) = classify_tunnel_error("tunnel error: ngrok session connect failed: tls handshake error");
        assert!(msg3.contains("加密连接"));
        assert!(!msg3.contains("tunnel error:"));
        assert!(!sug3.contains('（'));
        assert!(!is_fatal_tunnel_error("ngrok session connect failed: tls handshake error"));

        let (msg4, sug4) = classify_tunnel_error("connection timed out");
        assert!(msg4.contains("超时"));
        assert!(sug4.contains("网络自诊"));
        assert!(!is_fatal_tunnel_error("connection timed out"));
    }

    #[tokio::test]
    async fn transient_initial_failure_auto_recovers_to_online_while_fatal_stops() {
        use std::sync::atomic::AtomicUsize;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        // Spin up a tiny local /health server returning HTTP 200 ok
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let health_srv = tokio::spawn(async move {
            for _ in 0..8 {
                if let Ok((mut sock, _)) = listener.accept().await {
                    let mut buf = [0u8; 512];
                    let _ = sock.read(&mut buf).await;
                    let _ = sock
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                        .await;
                }
            }
        });

        struct FlakyOnceProvider {
            calls: Arc<AtomicUsize>,
            url: String,
        }
        #[async_trait]
        impl TunnelProvider for FlakyOnceProvider {
            async fn connect(&mut self, _local_port: u16) -> Result<String, AppError> {
                let n = self.calls.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    Err(AppError::Tunnel("ngrok session connect failed: tls handshake error".into()))
                } else {
                    Ok(self.url.clone())
                }
            }
            async fn disconnect(&mut self) -> Result<(), AppError> {
                Ok(())
            }
        }

        let mgr = TunnelManager::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let st = mgr
            .start_with_provider(
                TunnelKind::Ngrok,
                addr.port(),
                ProxyMode::Direct,
                Box::new(FlakyOnceProvider {
                    calls: Arc::clone(&calls),
                    url: format!("http://{}", addr),
                }),
                None,
            )
            .await;
        assert!(
            matches!(st, TunnelState::DegradedReconnecting { attempt: 1, .. }),
            "transient TLS failure must enter DegradedReconnecting, got {:?}",
            st
        );
        // Simulate resume while a reconnect is pending
        mgr.trigger_power_resume_check().await;
        let deadline = Instant::now() + Duration::from_secs(12);
        while Instant::now() < deadline {
            if matches!(mgr.state(), TunnelState::Online { .. }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            matches!(mgr.state(), TunnelState::Online { .. }),
            "transient failure must auto-recover to Online, got {:?}",
            mgr.state()
        );
        assert!(calls.load(Ordering::SeqCst) >= 2);
        mgr.stop(None).await;
        health_srv.abort();

        // Fatal auth error must stop immediately in Error (no spinning)
        struct FatalAuthProvider;
        #[async_trait]
        impl TunnelProvider for FatalAuthProvider {
            async fn connect(&mut self, _local_port: u16) -> Result<String, AppError> {
                Err(AppError::Tunnel("ngrok session connect failed: authentication failure err_ngrok_105".into()))
            }
            async fn disconnect(&mut self) -> Result<(), AppError> {
                Ok(())
            }
        }
        let st_fatal = mgr
            .start_with_provider(
                TunnelKind::Ngrok,
                3928,
                ProxyMode::Direct,
                Box::new(FatalAuthProvider),
                None,
            )
            .await;
        assert!(
            matches!(st_fatal, TunnelState::Error { .. }),
            "fatal auth error must stop cleanly in Error, got {:?}",
            st_fatal
        );
    }

    #[test]
    fn classifies_tunnelstore_separately_from_429_and_named_tunnel_is_fatal() {
        let (msg, sug) = classify_tunnel_error("tunnelstore request failed: dial tcp timeout");
        assert!(
            !msg.contains("429"),
            "non-429 tunnelstore error must not be mislabeled as 429, got: {}",
            msg
        );
        assert!(
            msg.contains("tunnelstore request failed: dial tcp timeout"),
            "must preserve raw technical detail, got: {}",
            msg
        );
        assert!(
            !sug.is_empty(),
            "suggestion should be non-empty"
        );
        assert!(
            !is_fatal_tunnel_error("tunnelstore request failed: dial tcp timeout"),
            "transient tunnelstore network failure must not be fatal"
        );

        let (named_msg, _) = classify_tunnel_error("cloudflared Named Tunnel exited immediately (1)");
        assert!(
            named_msg.contains("固定域名模式启动失败"),
            "Named Tunnel exit must hit fixed-domain token diagnosis, got: {}",
            named_msg
        );
        assert!(
            is_fatal_tunnel_error("cloudflared Named Tunnel exited immediately (1)"),
            "Named Tunnel immediate exit must be fatal"
        );

        let (rate_msg, _) = classify_tunnel_error("failed to request quick Tunnel: status 429 Too Many Requests");
        assert!(rate_msg.contains("429"));
        assert!(
            !is_fatal_tunnel_error("status 429 Too Many Requests"),
            "transient 429 rate limit must use bounded backoff rather than immediate fatal abort"
        );
        assert!(is_rate_limited_tunnel_error("status 429 Too Many Requests"));
        assert!(is_fatal_tunnel_error("invalid tunnel token"));
        assert_eq!(parse_retry_after_secs("HTTP 429 Retry-After: 45"), Some(45));
        assert_eq!(parse_retry_after_secs("retry-after=1"), Some(RETRY_AFTER_MIN_SECS));
        assert_eq!(parse_retry_after_secs("Retry-After: 9999"), Some(RETRY_AFTER_MAX_SECS));
    }

    #[tokio::test]
    async fn reqwest_supports_socks5_proxy_on_current_platform() {
        use tokio::io::AsyncReadExt;
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let saw_socks5_greeting = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&saw_socks5_greeting);

        let srv = tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 8];
                if let Ok(n) = sock.read(&mut buf).await {
                    if n >= 1 && buf[0] == 0x05 {
                        flag.store(true, Ordering::SeqCst);
                    }
                }
            }
        });

        let px = reqwest::Proxy::all(format!("socks5://127.0.0.1:{}", addr.port()))
            .expect("parse socks5 proxy");
        let client = reqwest::Client::builder()
            .proxy(px)
            .timeout(Duration::from_secs(2))
            .build()
            .expect("build reqwest client");
        // This test checks the local SOCKS handshake only. A hostname makes it
        // depend on external DNS before reqwest even reaches the test listener.
        let _ = client.get("http://192.0.2.1/health").send().await;
        let _ = tokio::time::timeout(Duration::from_secs(1), srv).await;

        assert!(
            saw_socks5_greeting.load(Ordering::SeqCst),
            "reqwest must dial SOCKS5 greeting (requires reqwest 'socks' feature in Cargo.toml)"
        );
    }

    #[tokio::test]
    async fn stop_during_inflight_connect_cancels_cleanly_to_off() {
        let mgr = TunnelManager::new();
        let observed: Arc<std::sync::Mutex<Vec<TunnelState>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let observed_cb = Arc::clone(&observed);
        let cb: StateCallback = Arc::new(move |st| {
            observed_cb.lock().unwrap().push(st.clone());
        });

        let mgr_start = mgr.clone();
        let cb_start = Arc::clone(&cb);
        let start_task = tokio::spawn(async move {
            mgr_start
                .start_with_provider(
                    TunnelKind::Ngrok,
                    3928,
                    ProxyMode::Direct,
                    Box::new(SlowCancelProvider),
                    Some(cb_start),
                )
                .await
        });
        tokio::time::sleep(Duration::from_millis(80)).await;
        let stop_started = Instant::now();
        let stopped = tokio::time::timeout(Duration::from_secs(2), mgr.stop(Some(cb)))
            .await
            .expect("mgr.stop() must not block on op_lock (< 2s)");
        assert!(
            stop_started.elapsed() < Duration::from_secs(1),
            "stop() took {:?}, expected < 1s",
            stop_started.elapsed()
        );
        assert_eq!(stopped, TunnelState::Off);
        assert_eq!(mgr.active_kind(), None);
        let _ = tokio::time::timeout(Duration::from_secs(2), start_task)
            .await
            .expect("start_with_provider must exit promptly on stop");
        assert_eq!(mgr.state(), TunnelState::Off);
        let states = observed.lock().unwrap();
        assert!(
            !states.iter().any(|s| matches!(s, TunnelState::Online { .. } | TunnelState::Probing { .. })),
            "cancelled connect must never flash Probing/Online, observed: {:?}",
            *states
        );
    }

    #[tokio::test]
    async fn stop_with_slow_disconnect_returns_under_1s_and_runs_disconnect() {
        let disconnect_started = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&disconnect_started);

        struct SlowDisconnectProvider {
            flag: Arc<AtomicBool>,
        }
        #[async_trait]
        impl TunnelProvider for SlowDisconnectProvider {
            async fn connect(&mut self, _local_port: u16) -> Result<String, AppError> {
                tokio::time::sleep(Duration::from_secs(30)).await;
                Ok("http://127.0.0.1:9".into())
            }
            async fn disconnect(&mut self) -> Result<(), AppError> {
                self.flag.store(true, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_secs(2)).await;
                Ok(())
            }
        }

        let mgr = TunnelManager::new();
        let mgr_start = mgr.clone();
        let start_task = tokio::spawn(async move {
            mgr_start
                .start_with_provider(
                    TunnelKind::Tailscale,
                    3928,
                    ProxyMode::Direct,
                    Box::new(SlowDisconnectProvider { flag }),
                    None,
                )
                .await
        });
        tokio::time::sleep(Duration::from_millis(80)).await;
        let stop_started = Instant::now();
        let stopped = tokio::time::timeout(Duration::from_secs(1), mgr.stop(None))
            .await
            .expect("stop() must return in < 1s even when disconnect() is slow");
        assert_eq!(stopped, TunnelState::Off);
        assert!(stop_started.elapsed() < Duration::from_secs(1));
        assert!(disconnect_started.load(Ordering::SeqCst));
        let _ = tokio::time::timeout(Duration::from_secs(2), start_task)
            .await
            .expect("start_with_provider must exit promptly");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stop_cancels_pre_op_lock_queued_start_and_600_iter_race_never_flashes_online() {
        use std::sync::atomic::AtomicUsize;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let health_url = format!("http://{}", addr);
        let health_srv = tokio::spawn(async move {
            loop {
                if let Ok((mut sock, _)) = listener.accept().await {
                    tokio::spawn(async move {
                        let mut buf = [0u8; 512];
                        let _ = sock.read(&mut buf).await;
                        let _ = sock
                            .write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                            )
                            .await;
                    });
                }
            }
        });

        struct YieldHealthProvider {
            url: String,
            delay: Duration,
            disconnects: Arc<AtomicUsize>,
        }
        #[async_trait]
        impl TunnelProvider for YieldHealthProvider {
            async fn connect(&mut self, _local_port: u16) -> Result<String, AppError> {
                if self.delay.is_zero() {
                    tokio::task::yield_now().await;
                } else {
                    tokio::time::sleep(self.delay).await;
                }
                Ok(self.url.clone())
            }
            async fn disconnect(&mut self) -> Result<(), AppError> {
                self.disconnects.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        }

        // Part 1: Deterministic pre-op_lock window race (start_2 parked on op_lock before in_flight_ct)
        {
            let mgr = TunnelManager::new();
            let disconnects = Arc::new(AtomicUsize::new(0));
            let post_stop = Arc::new(AtomicBool::new(false));
            let cb_after_stop: Arc<std::sync::Mutex<Vec<String>>> =
                Arc::new(std::sync::Mutex::new(Vec::new()));

            let post_stop_cb = Arc::clone(&post_stop);
            let cb_vec = Arc::clone(&cb_after_stop);
            let cb: StateCallback = Arc::new(move |st| {
                if post_stop_cb.load(Ordering::SeqCst) {
                    cb_vec.lock().unwrap().push(st.phase_name().to_string());
                }
            });

            let mgr1 = mgr.clone();
            let url1 = health_url.clone();
            let d1 = Arc::clone(&disconnects);
            let cb1 = Arc::clone(&cb);
            let start_1 = tokio::spawn(async move {
                mgr1.start_with_provider(
                    TunnelKind::Ngrok,
                    addr.port(),
                    ProxyMode::Direct,
                    Box::new(YieldHealthProvider {
                        url: url1,
                        delay: Duration::from_millis(40),
                        disconnects: d1,
                    }),
                    Some(cb1),
                )
                .await
            });
            tokio::time::sleep(Duration::from_millis(10)).await;

            let mgr2 = mgr.clone();
            let url2 = health_url.clone();
            let d2 = Arc::clone(&disconnects);
            let cb2 = Arc::clone(&cb);
            let start_2 = tokio::spawn(async move {
                mgr2.start_with_provider(
                    TunnelKind::Ngrok,
                    addr.port(),
                    ProxyMode::Direct,
                    Box::new(YieldHealthProvider {
                        url: url2,
                        delay: Duration::ZERO,
                        disconnects: d2,
                    }),
                    Some(cb2),
                )
                .await
            });
            tokio::time::sleep(Duration::from_millis(10)).await;

            let stopped = mgr.stop(Some(Arc::clone(&cb))).await;
            post_stop.store(true, Ordering::SeqCst);
            assert_eq!(stopped, TunnelState::Off);

            let res1 = tokio::time::timeout(Duration::from_secs(2), start_1)
                .await
                .expect("start_1 must exit promptly")
                .unwrap();
            let res2 = tokio::time::timeout(Duration::from_secs(2), start_2)
                .await
                .expect("start_2 must exit promptly")
                .unwrap();
            assert_eq!(res1, TunnelState::Off);
            assert_eq!(res2, TunnelState::Off);
            assert_eq!(
                mgr.state(),
                TunnelState::Off,
                "queued pre-op_lock start_2 must not bounce back from Off"
            );
            assert_eq!(mgr.active_kind(), None);
            let flashes = cb_after_stop.lock().unwrap().clone();
            assert!(
                flashes.is_empty(),
                "no state callbacks may flash after stop(), got: {:?}",
                flashes
            );
        }

        // Part 2: 600-iteration concurrent start + stop stress race across multiple interleavings
        for iter in 0..600usize {
            let mgr = TunnelManager::new();
            let disconnects = Arc::new(AtomicUsize::new(0));
            let post_stop = Arc::new(AtomicBool::new(false));
            let cb_after_stop: Arc<std::sync::Mutex<Vec<String>>> =
                Arc::new(std::sync::Mutex::new(Vec::new()));

            let post_stop_cb = Arc::clone(&post_stop);
            let cb_vec = Arc::clone(&cb_after_stop);
            let cb: StateCallback = Arc::new(move |st| {
                if post_stop_cb.load(Ordering::SeqCst) {
                    cb_vec.lock().unwrap().push(st.phase_name().to_string());
                }
            });

            match iter % 3 {
                0 => {
                    let s1 = mgr.start_with_provider(
                        TunnelKind::Ngrok,
                        addr.port(),
                        ProxyMode::Direct,
                        Box::new(YieldHealthProvider {
                            url: health_url.clone(),
                            delay: Duration::ZERO,
                            disconnects: Arc::clone(&disconnects),
                        }),
                        Some(Arc::clone(&cb)),
                    );
                    let stopper = async {
                        tokio::task::yield_now().await;
                        let st = mgr.stop(Some(Arc::clone(&cb))).await;
                        post_stop.store(true, Ordering::SeqCst);
                        st
                    };
                    let (_, stopped) = tokio::join!(s1, stopper);
                    assert_eq!(stopped, TunnelState::Off, "iter {} stop must return Off", iter);
                }
                1 => {
                    let s1 = mgr.start_with_provider(
                        TunnelKind::Ngrok,
                        addr.port(),
                        ProxyMode::Direct,
                        Box::new(YieldHealthProvider {
                            url: health_url.clone(),
                            delay: Duration::from_millis(2),
                            disconnects: Arc::clone(&disconnects),
                        }),
                        Some(Arc::clone(&cb)),
                    );
                    let s2 = mgr.start_with_provider(
                        TunnelKind::Ngrok,
                        addr.port(),
                        ProxyMode::Direct,
                        Box::new(YieldHealthProvider {
                            url: health_url.clone(),
                            delay: Duration::ZERO,
                            disconnects: Arc::clone(&disconnects),
                        }),
                        Some(Arc::clone(&cb)),
                    );
                    let stopper = async {
                        tokio::task::yield_now().await;
                        let st = mgr.stop(Some(Arc::clone(&cb))).await;
                        post_stop.store(true, Ordering::SeqCst);
                        st
                    };
                    let (_, _, stopped) = tokio::join!(s1, s2, stopper);
                    assert_eq!(stopped, TunnelState::Off, "iter {} stop must return Off", iter);
                }
                _ => {
                    let mgr_bg = mgr.clone();
                    let url_bg = health_url.clone();
                    let cb_bg = Arc::clone(&cb);
                    let entered = Arc::new(AtomicBool::new(false));
                    let entered_srv = Arc::clone(&entered);

                    struct SignalProvider {
                        url: String,
                        entered: Arc<AtomicBool>,
                    }
                    #[async_trait]
                    impl TunnelProvider for SignalProvider {
                        async fn connect(&mut self, _local_port: u16) -> Result<String, AppError> {
                            self.entered.store(true, Ordering::SeqCst);
                            tokio::time::sleep(Duration::from_millis(10)).await;
                            Ok(self.url.clone())
                        }
                        async fn disconnect(&mut self) -> Result<(), AppError> {
                            Ok(())
                        }
                    }

                    let t1 = tokio::spawn(async move {
                        mgr_bg
                            .start_with_provider(
                                TunnelKind::Ngrok,
                                addr.port(),
                                ProxyMode::Direct,
                                Box::new(SignalProvider {
                                    url: url_bg,
                                    entered: entered_srv,
                                }),
                                Some(cb_bg),
                            )
                            .await
                    });
                    while !entered.load(Ordering::SeqCst) {
                        tokio::task::yield_now().await;
                    }
                    let mgr_q = mgr.clone();
                    let url_q = health_url.clone();
                    let d_q = Arc::clone(&disconnects);
                    let cb_q = Arc::clone(&cb);
                    let t2_entered = Arc::new(AtomicBool::new(false));
                    let t2_flag = Arc::clone(&t2_entered);
                    let t2 = tokio::spawn(async move {
                        t2_flag.store(true, Ordering::SeqCst);
                        mgr_q
                            .start_with_provider(
                                TunnelKind::Ngrok,
                                addr.port(),
                                ProxyMode::Direct,
                                Box::new(YieldHealthProvider {
                                    url: url_q,
                                    delay: Duration::ZERO,
                                    disconnects: d_q,
                                }),
                                Some(cb_q),
                            )
                            .await
                    });
                    while !t2_entered.load(Ordering::SeqCst) {
                        tokio::task::yield_now().await;
                    }
                    tokio::time::sleep(Duration::from_millis(1)).await;
                    let stopped = mgr.stop(Some(Arc::clone(&cb))).await;
                    post_stop.store(true, Ordering::SeqCst);
                    assert_eq!(stopped, TunnelState::Off, "iter {} stop must return Off", iter);
                    let _ = t1.await.unwrap();
                    let _ = t2.await.unwrap();
                }
            }

            assert_eq!(
                mgr.state(),
                TunnelState::Off,
                "iter {} final state must be Off",
                iter
            );
            assert_eq!(mgr.active_kind(), None, "iter {} active_kind must be None", iter);
            let flashes = cb_after_stop.lock().unwrap().clone();
            assert!(
                flashes.is_empty(),
                "iter {} callback flashed after stop(): {:?}",
                iter,
                flashes
            );
        }

        health_srv.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn rate_limit_429_backoff_respects_retry_after_jitter_and_caps_gracefully_with_virtual_clock() {
        let err_text = "failed to request quick Tunnel: status 429 Too Many Requests; Retry-After: 25";
        let timestamps: Arc<std::sync::Mutex<Vec<Duration>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let observed_attempts: Arc<std::sync::Mutex<Vec<u32>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let start_ts = tokio::time::Instant::now();

        struct RateLimitProvider {
            err_text: String,
            start_ts: tokio::time::Instant,
            timestamps: Arc<std::sync::Mutex<Vec<Duration>>>,
        }
        #[async_trait]
        impl TunnelProvider for RateLimitProvider {
            async fn connect(&mut self, _local_port: u16) -> Result<String, AppError> {
                self.timestamps
                    .lock()
                    .unwrap()
                    .push(self.start_ts.elapsed());
                Err(AppError::Tunnel(self.err_text.clone()))
            }
            async fn disconnect(&mut self) -> Result<(), AppError> {
                Ok(())
            }
        }

        let mgr = TunnelManager::new();
        let attempts_cb = Arc::clone(&observed_attempts);
        let cb: StateCallback = Arc::new(move |st| {
            if let TunnelState::DegradedReconnecting { attempt, .. } = st {
                attempts_cb.lock().unwrap().push(*attempt);
            }
        });

        let init_state = mgr
            .start_with_provider(
                TunnelKind::Cloudflare,
                3927,
                ProxyMode::Direct,
                Box::new(RateLimitProvider {
                    err_text: err_text.to_string(),
                    start_ts,
                    timestamps: Arc::clone(&timestamps),
                }),
                Some(cb),
            )
            .await;
        assert!(matches!(
            init_state,
            TunnelState::DegradedReconnecting { attempt: 1, .. }
        ));
        let gen = mgr.current_generation();

        // Let the virtual clock advance through all bounded retries until graceful Error cap.
        for _ in 0..40 {
            if matches!(mgr.state(), TunnelState::Error { .. }) {
                break;
            }
            tokio::time::sleep(Duration::from_secs(30)).await;
        }

        match mgr.state() {
            TunnelState::Error { message, suggestion } => {
                assert!(
                    message.contains(&MAX_RECONNECT_ATTEMPTS.to_string()),
                    "capped Error message should report retry count, got: {}",
                    message
                );
                assert!(
                    suggestion.contains("重新连接"),
                    "capped Error suggestion should guide manual reconnect, got: {}",
                    suggestion
                );
            }
            other => panic!("expected graceful Error after retry cap, got {:?}", other),
        }
        assert_eq!(mgr.active_kind(), None);

        let ts = timestamps.lock().unwrap().clone();
        assert_eq!(
            ts.len(),
            (MAX_RECONNECT_ATTEMPTS + 1) as usize,
            "initial attempt + MAX_RECONNECT_ATTEMPTS retries expected, got {:?}",
            ts
        );

        // Verify first and second reconnect wait intervals match deterministic Retry-After + ±20% jitter.
        let expected_wait_0 = reconnect_wait_duration(0, err_text, reconnect_jitter_seed(gen, 0));
        let expected_wait_1 = reconnect_wait_duration(1, err_text, reconnect_jitter_seed(gen, 1));
        assert!(expected_wait_0 >= Duration::from_secs(20) && expected_wait_0 <= Duration::from_secs(30));
        assert!(expected_wait_1 >= Duration::from_secs(20) && expected_wait_1 <= Duration::from_secs(30));

        let actual_wait_0 = ts[1].saturating_sub(ts[0]);
        let actual_wait_1 = ts[2].saturating_sub(ts[1]);
        assert!(
            actual_wait_0.abs_diff(expected_wait_0) < Duration::from_millis(50),
            "first reconnect wait {:?} did not match expected {:?}",
            actual_wait_0,
            expected_wait_0
        );
        assert!(
            actual_wait_1.abs_diff(expected_wait_1) < Duration::from_millis(50),
            "second reconnect wait {:?} did not match expected {:?}",
            actual_wait_1,
            expected_wait_1
        );

        let seen = observed_attempts.lock().unwrap().clone();
        assert_eq!(&seen[..2], &[1, 2]);
    }

    #[tokio::test]
    async fn stale_generation_late_events_never_overwrite_new_generation_state() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let health_url = format!("http://{}", addr);
        let health_srv = tokio::spawn(async move {
            loop {
                if let Ok((mut sock, _)) = listener.accept().await {
                    tokio::spawn(async move {
                        let mut buf = [0u8; 256];
                        let _ = sock.read(&mut buf).await;
                        let _ = sock
                            .write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                            )
                            .await;
                    });
                }
            }
        });

        let gen1_disconnected = Arc::new(AtomicBool::new(false));
        let gen1_flag = Arc::clone(&gen1_disconnected);

        struct StaleGenProvider {
            disconnected: Arc<AtomicBool>,
        }
        #[async_trait]
        impl TunnelProvider for StaleGenProvider {
            async fn connect(&mut self, _local_port: u16) -> Result<String, AppError> {
                tokio::time::sleep(Duration::from_secs(10)).await;
                Err(AppError::Tunnel("stale generation late failure".into()))
            }
            async fn disconnect(&mut self) -> Result<(), AppError> {
                self.disconnected.store(true, Ordering::SeqCst);
                Ok(())
            }
        }

        struct HealthyGenProvider {
            url: String,
        }
        #[async_trait]
        impl TunnelProvider for HealthyGenProvider {
            async fn connect(&mut self, _local_port: u16) -> Result<String, AppError> {
                Ok(self.url.clone())
            }
            async fn disconnect(&mut self) -> Result<(), AppError> {
                Ok(())
            }
        }

        let mgr = TunnelManager::new();
        let mgr1 = mgr.clone();
        let t1 = tokio::spawn(async move {
            mgr1.start_with_provider(
                TunnelKind::Cloudflare,
                addr.port(),
                ProxyMode::Direct,
                Box::new(StaleGenProvider {
                    disconnected: gen1_flag,
                }),
                None,
            )
            .await
        });
        tokio::time::sleep(Duration::from_millis(60)).await;

        // Preempt generation 1 with generation 2; stale generation events must be ignored.
        let _ = mgr.stop(None).await;
        let st2 = mgr
            .start_with_provider(
                TunnelKind::Ngrok,
                addr.port(),
                ProxyMode::Direct,
                Box::new(HealthyGenProvider {
                    url: health_url.clone(),
                }),
                None,
            )
            .await;
        assert!(
            matches!(st2, TunnelState::Online { .. }),
            "new generation must reach Online, got {:?}",
            st2
        );

        let _ = tokio::time::timeout(Duration::from_secs(2), t1)
            .await
            .expect("stale generation task must exit promptly");

        // Late write attempt from stale generation id 1 must be rejected cleanly.
        assert!(!mgr.set_state_if_gen(
            1,
            TunnelState::Error {
                message: "stale".into(),
                suggestion: "stale".into(),
            },
            &None,
        ));
        mgr.set_active_kind_if_gen(1, None);

        assert!(matches!(mgr.state(), TunnelState::Online { .. }));
        assert_eq!(mgr.active_kind(), Some(TunnelKind::Ngrok));
        assert!(
            gen1_disconnected.load(Ordering::SeqCst),
            "stale generation must clean up its own provider"
        );

        mgr.stop(None).await;
        health_srv.abort();
    }
}
