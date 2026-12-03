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

pub fn backoff_delay_secs(attempt: u32) -> u64 {
    match attempt {
        0 => 2,
        1 => 5,
        2 => 10,
        _ => 30,
    }
}

/// Maps raw provider errors into accurate plain-Chinese diagnosis + actionable next step
/// (avoids raw English errors, nested parentheses, and misleading generic Clash advice).
pub fn classify_tunnel_error(raw: &str) -> (String, String) {
    let cleaned = raw.trim().strip_prefix("tunnel error: ").unwrap_or(raw.trim());
    let lower = cleaned.to_ascii_lowercase();
    if lower.contains("err_ngrok_334") || lower.contains("already online") {
        return (
            "ngrok 固定域名当前正被另一处连接占用（ERR_NGROK_334）".into(),
            "若刚关掉旧版小球 1，ngrok 云端约需 15~30 秒释放旧会话，请稍等几秒再点「启动」；或切到「通道与自诊」改用 Cloudflare / Tailscale".into(),
        );
    }
    if lower.contains("err_ngrok_108") || lower.contains("simultaneous ngrok agent sessions") {
        return (
            "ngrok 免费账号同时只能在线 1 条隧道（ERR_NGROK_108）".into(),
            "请先关闭其他设备或旧版客户端上的 ngrok，或在「通道与自诊」切换 Cloudflare / Tailscale".into(),
        );
    }
    if lower.contains("err_ngrok_105")
        || lower.contains("err_ngrok_107")
        || lower.contains("authentication fail")
        || lower.contains("authtoken is missing")
    {
        return (
            "ngrok 凭证（Authtoken）缺失、无效或已过期".into(),
            "请点右下角 ⚙ 设置重新粘贴正确的 ngrok Authtoken，或先切 Cloudflare 免注册通道".into(),
        );
    }
    if lower.contains("tailscale") {
        return (
            cleaned.to_string(),
            "也可在「通道与自诊」一键切换 ngrok / Cloudflare".into(),
        );
    }
    if lower.contains("status 429") || lower.contains("tunnelstore request failed") {
        return (
            "Cloudflare 免费通道短时申请过多，触发了临时限流（429）".into(),
            "已自动暂停重连避免继续受限；请稍等 1~2 分钟再点「启动」，或先切 Tailscale / ngrok".into(),
        );
    }
    if lower.contains("download cloudflared")
        || lower.contains("cloudflared")
        || lower.contains("trycloudflare")
    {
        return (
            "Cloudflare 通道启动失败，暂时无法连接 Cloudflare 服务".into(),
            "请检查网络连接或切换代理节点后重试，也可改用 ngrok / Tailscale 通道".into(),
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
            "无法与通道服务器完成加密连接（网络或代理中途断开）".into(),
            "已自动尝试代理与直连均未连通；请切换代理节点，或在「通道与自诊」改用 Cloudflare 通道".into(),
        );
    }
    if lower.contains("timed out") || lower.contains("timeout") {
        return (
            "连接通道服务器超时".into(),
            "当前网络或代理节点延迟过高；请更换低延迟节点，或在「通道与自诊」跑网络自诊 / 切 Cloudflare".into(),
        );
    }
    if lower.contains("proxy") || lower.contains("connection refused") || lower.contains("10061") {
        return (
            "代理端口无响应，且直连未能连通服务器".into(),
            "请确认代理软件已启动，或在设置中切换代理模式 / 改用 Cloudflare 通道".into(),
        );
    }
    if lower.contains("dns")
        || lower.contains("failed to lookup")
        || lower.contains("no such host")
        || lower.contains("11001")
    {
        return (
            "域名解析失败，暂时无法访问外网通道".into(),
            "请检查本地网络与 DNS 设置，可在「通道与自诊」运行网络自诊".into(),
        );
    }
    (
        cleaned.to_string(),
        "请检查网络或代理设置，可在「通道与自诊」跑网络自诊或切换 Cloudflare 通道".into(),
    )
}

/// Returns true for permanent/configuration/conflict errors where automatic reconnect would only spin.
pub fn is_fatal_tunnel_error(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    lower.contains("err_ngrok_334")
        || lower.contains("already online")
        || lower.contains("err_ngrok_108")
        || lower.contains("simultaneous ngrok agent sessions")
        || lower.contains("status 429")
        || lower.contains("tunnelstore request failed")
        || lower.contains("err_ngrok_105")
        || lower.contains("err_ngrok_107")
        || lower.contains("authentication fail")
        || lower.contains("authtoken is missing")
        || lower.contains("requires a configured public url")
        || lower.contains("requires a public_url")
        || lower.contains("config not found")
        || lower.contains("binary '")
        || lower.contains("未检测到 tailscale")
        || lower.contains("未登录运行")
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
                    let wait = if last_err.to_string().contains("HTTP 530") {
                        Duration::from_millis(1500)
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

struct ActiveLoop {
    ct: CancellationToken,
    resume_notify: Arc<Notify>,
    task: JoinHandle<()>,
}

#[derive(Clone)]
pub struct TunnelManager {
    state: Arc<RwLock<TunnelState>>,
    active_kind: Arc<RwLock<Option<TunnelKind>>>,
    proxy_mode: Arc<RwLock<ProxyMode>>,
    generation: Arc<AtomicU64>,
    auto_reconnect: Arc<AtomicBool>,
    op_lock: Arc<AsyncMutex<()>>,
    in_flight_ct: Arc<AsyncMutex<Option<CancellationToken>>>,
    active_loop: Arc<AsyncMutex<Option<ActiveLoop>>>,
    provider: Arc<AsyncMutex<Option<Box<dyn TunnelProvider>>>>,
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
            auto_reconnect: Arc::new(AtomicBool::new(true)),
            op_lock: Arc::new(AsyncMutex::new(())),
            in_flight_ct: Arc::new(AsyncMutex::new(None)),
            active_loop: Arc::new(AsyncMutex::new(None)),
            provider: Arc::new(AsyncMutex::new(None)),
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

    fn set_state(&self, next: TunnelState, cb: &Option<StateCallback>) {
        *self.state.write().unwrap_or_else(|p| p.into_inner()) = next.clone();
        if let Some(ref f) = cb {
            f(&next);
        }
    }

    fn set_state_if_gen(&self, gen: u64, next: TunnelState, cb: &Option<StateCallback>) -> bool {
        if !self.is_current_gen(gen) {
            return false;
        }
        *self.state.write().unwrap_or_else(|p| p.into_inner()) = next.clone();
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

    pub async fn start_with_provider(
        &self,
        kind: TunnelKind,
        local_port: u16,
        proxy_mode: ProxyMode,
        provider_box: Box<dyn TunnelProvider>,
        on_change: Option<StateCallback>,
    ) -> TunnelState {
        let _op_guard = self.op_lock.lock().await;
        self.stop_inner(on_change.clone()).await;
        self.set_proxy_mode(proxy_mode.clone());

        let gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let ct = CancellationToken::new();
        {
            let mut slot = self.in_flight_ct.lock().await;
            *slot = Some(ct.clone());
        }
        *self.active_kind.write().unwrap_or_else(|p| p.into_inner()) = Some(kind);
        self.set_state_if_gen(gen, TunnelState::Starting, &on_change);
        {
            let mut prov = self.provider.lock().await;
            *prov = Some(provider_box);
        }

        let resume_notify = Arc::new(Notify::new());
        let mgr = self.clone();
        let ct_loop = ct.clone();
        let notify_loop = Arc::clone(&resume_notify);
        let cb_loop = on_change.clone();

        // Cancellable initial connect so stop() or a competing start immediately interrupts it
        let initial_url_res = {
            let mut prov = self.provider.lock().await;
            match prov.as_mut() {
                Some(p) => tokio::select! {
                    _ = ct.cancelled() => Err(AppError::Tunnel("cancelled".into())),
                    res = p.connect(local_port) => res,
                },
                None => Err(AppError::Tunnel("tunnel provider missing".into())),
            }
        };

        if ct.is_cancelled() || !self.is_current_gen(gen) {
            return self.state();
        }

        let mut initial_online_url: Option<String> = None;
        let mut initial_probe_client: Option<reqwest::Client> = None;
        let mut initial_attempt: u32 = 0;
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
                    return self.state();
                }
                let probe_tries = if kind == TunnelKind::Cloudflare { 7 } else { 5 };
                match probe_with_retries(&public_url, &proxy_mode, &ct, probe_tries).await {
                    Ok((latency_ms, warm_client)) => {
                        if ct.is_cancelled() || !self.is_current_gen(gen) {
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
                            return self.state();
                        }
                        initial_attempt = 1;
                        let (short_reason, _) = classify_tunnel_error(&e.to_string());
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
                    return self.state();
                }
                let raw = err.to_string();
                let (message, suggestion) = classify_tunnel_error(&raw);
                if is_fatal_tunnel_error(&raw) || !self.auto_reconnect_enabled() {
                    *self.active_kind.write().unwrap_or_else(|p| p.into_inner()) = None;
                    self.set_state_if_gen(
                        gen,
                        TunnelState::Error {
                            message,
                            suggestion,
                        },
                        &on_change,
                    );
                    let mut prov = self.provider.lock().await;
                    if let Some(mut p) = prov.take() {
                        let _ = tokio::time::timeout(Duration::from_secs(3), p.disconnect()).await;
                    }
                    return self.state();
                }
                // Transient network/TLS/proxy error: enter self-healing auto-reconnect instead of dead-end Error
                last_known_url = None;
                initial_attempt = 1;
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
            return self.state();
        }

        // Background health watchdog & auto-reconnect loop
        let task = tokio::spawn(async move {
            let mut current_url = initial_online_url;
            let mut warm_client = initial_probe_client;
            let mut fallback_url = last_known_url;
            let mut attempt: u32 = initial_attempt;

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
                            let (short_reason, suggestion) = classify_tunnel_error(&err.to_string());
                            if !mgr.auto_reconnect_enabled() {
                                *mgr.active_kind.write().unwrap_or_else(|p| p.into_inner()) = None;
                                mgr.set_state_if_gen(
                                    gen,
                                    TunnelState::Error {
                                        message: short_reason,
                                        suggestion,
                                    },
                                    &cb_loop,
                                );
                                if let Some(mut p) = mgr.provider.lock().await.take() {
                                    let _ = tokio::time::timeout(
                                        Duration::from_secs(3),
                                        p.disconnect(),
                                    )
                                    .await;
                                }
                                break;
                            }
                            if !mgr.set_state_if_gen(
                                gen,
                                TunnelState::DegradedReconnecting {
                                    attempt: attempt + 1,
                                    reason: short_reason,
                                },
                                &cb_loop,
                            ) {
                                break;
                            }
                        }
                    }
                }

                let wait_secs = backoff_delay_secs(attempt);
                attempt = attempt.saturating_add(1);
                let mut woke_from_sleep = false;
                tokio::select! {
                    _ = ct_loop.cancelled() => break,
                    _ = tokio::time::sleep(Duration::from_secs(wait_secs)) => {}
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
                // Re-probe existing URL once before tearing down a healthy tunnel after a brief network blip
                if let Some(ref existing_url) = fallback_url {
                    let reprobe = tokio::select! {
                        _ = ct_loop.cancelled() => break,
                        r = probe_once_resilient(existing_url, &cur_proxy) => r,
                    };
                    if let Ok((latency_ms, fresh_cli)) = reprobe {
                        attempt = 0;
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
                    let mut prov = mgr.provider.lock().await;
                    match prov.as_mut() {
                        Some(p) => {
                            let _ = tokio::time::timeout(Duration::from_secs(3), p.disconnect()).await;
                            tokio::select! {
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
                        let probe_tries = if kind == TunnelKind::Cloudflare { 7 } else { 5 };
                        let cur_proxy_after = mgr.current_proxy_mode();
                        match probe_with_retries(&url, &cur_proxy_after, &ct_loop, probe_tries).await {
                            Ok((latency_ms, next_client)) => {
                                attempt = 0;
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
                                let (short_reason, _) = classify_tunnel_error(&err.to_string());
                                mgr.set_state_if_gen(
                                    gen,
                                    TunnelState::DegradedReconnecting {
                                        attempt,
                                        reason: short_reason,
                                    },
                                    &cb_loop,
                                );
                            }
                        }
                    }
                    Err(err) => {
                        let raw = err.to_string();
                        let (message, suggestion) = classify_tunnel_error(&raw);
                        if is_fatal_tunnel_error(&raw) {
                            *mgr.active_kind.write().unwrap_or_else(|p| p.into_inner()) = None;
                            mgr.set_state_if_gen(
                                gen,
                                TunnelState::Error {
                                    message,
                                    suggestion,
                                },
                                &cb_loop,
                            );
                            if let Some(mut p) = mgr.provider.lock().await.take() {
                                let _ =
                                    tokio::time::timeout(Duration::from_secs(3), p.disconnect())
                                        .await;
                            }
                            break;
                        }
                        mgr.set_state_if_gen(
                            gen,
                            TunnelState::DegradedReconnecting {
                                attempt,
                                reason: format!("{}（{}）", message, suggestion),
                            },
                            &cb_loop,
                        );
                    }
                }
            }
        });

        let mut loop_guard = self.active_loop.lock().await;
        if self.is_current_gen(gen) && !ct.is_cancelled() {
            *loop_guard = Some(ActiveLoop {
                ct,
                resume_notify,
                task,
            });
        } else {
            task.abort();
        }

        self.state()
    }

    pub async fn trigger_power_resume_check(&self) {
        let guard = self.active_loop.lock().await;
        if let Some(ref lp) = *guard {
            lp.resume_notify.notify_one();
        }
    }

    pub async fn stop(&self, on_change: Option<StateCallback>) -> TunnelState {
        let _op_guard = self.op_lock.lock().await;
        self.stop_inner(on_change).await
    }

    async fn stop_inner(&self, on_change: Option<StateCallback>) -> TunnelState {
        self.generation.fetch_add(1, Ordering::SeqCst);
        if let Some(in_flight) = self.in_flight_ct.lock().await.take() {
            in_flight.cancel();
        }
        if let Some(mut active) = self.active_loop.lock().await.take() {
            active.ct.cancel();
            active.resume_notify.notify_one();
            if tokio::time::timeout(Duration::from_secs(3), &mut active.task)
                .await
                .is_err()
            {
                active.task.abort();
            }
        }
        if let Some(mut prov) = self.provider.lock().await.take() {
            let _ = tokio::time::timeout(Duration::from_secs(3), prov.disconnect()).await;
        }
        *self.active_kind.write().unwrap_or_else(|p| p.into_inner()) = None;
        self.set_state(TunnelState::Off, &on_change);
        TunnelState::Off
    }
}

#[cfg(test)]
mod error_hint_tests {
    use super::*;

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
        // Trigger immediate retry without waiting full 5s backoff
        mgr.trigger_power_resume_check().await;
        let deadline = Instant::now() + Duration::from_secs(4);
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

    #[tokio::test]
    async fn stop_during_inflight_connect_cancels_cleanly_to_off() {
        let mgr = TunnelManager::new();
        let mgr_start = mgr.clone();
        let start_task = tokio::spawn(async move {
            mgr_start
                .start_with_provider(
                    TunnelKind::Ngrok,
                    3928,
                    ProxyMode::Direct,
                    Box::new(SlowCancelProvider),
                    None,
                )
                .await
        });
        tokio::time::sleep(Duration::from_millis(80)).await;
        let stopped = mgr.stop(None).await;
        assert_eq!(stopped, TunnelState::Off);
        assert_eq!(mgr.active_kind(), None);
        let _ = tokio::time::timeout(Duration::from_secs(2), start_task)
            .await
            .expect("start_with_provider must exit promptly on stop");
        assert_eq!(mgr.state(), TunnelState::Off);
    }
}
