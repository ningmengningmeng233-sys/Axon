mod middleware;
mod routes_files;
mod routes_mcp;
mod routes_oauth;
mod routes_pinky;
#[cfg(test)]
mod tests;

use crate::mcp::auth::{is_loopback_host, AuthContext};
use crate::mcp::tools::LingoMcpService;
use crate::AppError;
use axum::Router;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

// Re-exported for `webquota/relay.rs` when remote relay extension is enabled; allow unused in public builds.
#[allow(unused_imports)]
pub(crate) use middleware::{
    apply_cors_headers, extract_client_ip, has_tunnel_forward_headers, header_str,
};

pub struct PinkyProxyRuntime {
    enabled: AtomicBool,
    agent_token: RwLock<Option<String>>,
    upstream_port: AtomicU16,
    allowed_tunnel_host: RwLock<Option<String>>,
}

impl Default for PinkyProxyRuntime {
    fn default() -> Self {
        Self::new(false, None, crate::hub::PINKY_DEFAULT_HTTP_PORT)
    }
}

impl PinkyProxyRuntime {
    pub fn new(enabled: bool, agent_token: Option<String>, upstream_port: u16) -> Self {
        let clean_tok = agent_token
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        Self {
            enabled: AtomicBool::new(enabled),
            agent_token: RwLock::new(clean_tok),
            upstream_port: AtomicU16::new(upstream_port),
            allowed_tunnel_host: RwLock::new(None),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::SeqCst);
    }

    pub fn agent_token(&self) -> Option<String> {
        self.agent_token
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn set_agent_token(&self, token: Option<String>) {
        let clean = token
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        *self.agent_token.write().unwrap_or_else(|p| p.into_inner()) = clean;
    }

    pub fn upstream_port(&self) -> u16 {
        self.upstream_port.load(Ordering::SeqCst)
    }

    pub fn set_allowed_tunnel_host(&self, host_or_url: Option<&str>) {
        let parsed = host_or_url.and_then(normalize_tunnel_host_authority);
        *self
            .allowed_tunnel_host
            .write()
            .unwrap_or_else(|p| p.into_inner()) = parsed;
    }

    pub fn allowed_tunnel_host(&self) -> Option<String> {
        self.allowed_tunnel_host
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

pub(super) fn normalize_tunnel_host_authority(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("https://{}", trimmed)
    };
    let parsed = reqwest::Url::parse(&with_scheme).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    if is_loopback_host(&host) {
        return None;
    }
    Some(match parsed.port() {
        Some(p) => format!("{}:{}", host, p),
        None => host,
    })
}

pub trait HttpExtension: Send + Sync {
    fn mount(&self, router: Router) -> Router;
}

pub struct McpServerHandle {
    pub bound_addr: SocketAddr,
    shutdown_tx: Option<oneshot::Sender<()>>,
    ct: CancellationToken,
    task: JoinHandle<()>,
}

impl McpServerHandle {
    pub async fn shutdown(mut self) {
        self.ct.cancel();
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        let _ = tokio::time::timeout(Duration::from_secs(5), self.task).await;
    }
}

#[derive(Clone)]
pub(super) struct ServerState {
    pub(super) auth: Arc<AuthContext>,
    pub(super) service: Arc<LingoMcpService>,
    pub(super) sse_keepalive: Option<Duration>,
    pub(super) ct: CancellationToken,
    pub(super) pinky_proxy: Arc<PinkyProxyRuntime>,
    pub(super) http_client: reqwest::Client,
}

pub(super) fn build_app_router(state: ServerState) -> Router {
    Router::new()
        .merge(routes_mcp::router())
        .merge(routes_pinky::router())
        .merge(routes_files::router())
        .merge(routes_oauth::router())
        .with_state(state)
}

#[cfg(test)]
pub(super) fn registered_routes() -> Vec<&'static str> {
    let mut routes = Vec::new();
    routes.extend_from_slice(routes_mcp::ROUTES);
    routes.extend_from_slice(routes_pinky::ROUTES);
    routes.extend_from_slice(routes_files::ROUTES);
    routes.extend_from_slice(routes_oauth::ROUTES);
    routes
}

pub async fn start_mcp_http_server(
    preferred_port: u16,
    service: Arc<LingoMcpService>,
    auth: Arc<AuthContext>,
    sse_keepalive_secs: u64,
) -> Result<McpServerHandle, AppError> {
    start_mcp_http_server_with_pinky(
        preferred_port,
        service,
        auth,
        sse_keepalive_secs,
        Arc::new(PinkyProxyRuntime::default()),
    )
    .await
}

pub async fn start_mcp_http_server_with_pinky(
    preferred_port: u16,
    service: Arc<LingoMcpService>,
    auth: Arc<AuthContext>,
    sse_keepalive_secs: u64,
    pinky_proxy: Arc<PinkyProxyRuntime>,
) -> Result<McpServerHandle, AppError> {
    start_mcp_http_server_with_runtimes(
        preferred_port,
        service,
        auth,
        sse_keepalive_secs,
        pinky_proxy,
        None,
    )
    .await
}

pub async fn start_mcp_http_server_with_runtimes(
    preferred_port: u16,
    service: Arc<LingoMcpService>,
    auth: Arc<AuthContext>,
    sse_keepalive_secs: u64,
    pinky_proxy: Arc<PinkyProxyRuntime>,
    http_extension: Option<Arc<dyn HttpExtension>>,
) -> Result<McpServerHandle, AppError> {
    let listener = bind_with_fallback(preferred_port).await?;
    let bound_addr = listener
        .local_addr()
        .map_err(|e| AppError::Mcp(format!("local_addr failed: {}", e)))?;

    let ct = CancellationToken::new();
    let keep_alive = if sse_keepalive_secs == 0 {
        None
    } else {
        Some(Duration::from_secs(sse_keepalive_secs))
    };

    let http_client = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| AppError::Mcp(format!("build proxy http client failed: {}", e)))?;

    let state = ServerState {
        auth,
        service,
        sse_keepalive: keep_alive,
        ct: ct.clone(),
        pinky_proxy,
        http_client,
    };

    let app = build_app_router(state);
    let app = if let Some(ext) = http_extension {
        ext.mount(app)
    } else {
        app
    };

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let ct_bg = ct.clone();
    let task = tokio::spawn(async move {
        let server = axum::serve(listener, app).with_graceful_shutdown(async move {
            tokio::select! {
                _ = shutdown_rx => {}
                _ = ct_bg.cancelled() => {}
            }
        });
        let _ = server.await;
    });

    Ok(McpServerHandle {
        bound_addr,
        shutdown_tx: Some(shutdown_tx),
        ct,
        task,
    })
}

fn bind_exclusive_tokio_loopback(port: u16) -> std::io::Result<TcpListener> {
    let std_listener = lingo_core::net_hygiene::bind_exclusive_v4([127, 0, 0, 1], port)?;
    std_listener.set_nonblocking(true)?;
    TcpListener::from_std(std_listener)
}

async fn bind_with_fallback(preferred_port: u16) -> Result<TcpListener, AppError> {
    if preferred_port == 0 {
        return bind_exclusive_tokio_loopback(0)
            .map_err(|e| AppError::Mcp(format!("bind ephemeral port failed: {}", e)));
    }
    for offset in 0..=32u16 {
        let port = preferred_port.saturating_add(offset);
        if port == 0 {
            continue;
        }
        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
        match bind_exclusive_tokio_loopback(port) {
            Ok(listener) => return Ok(listener),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => continue,
            Err(e) => return Err(AppError::Mcp(format!("bind {} failed: {}", addr, e))),
        }
    }
    bind_exclusive_tokio_loopback(0)
        .map_err(|e| AppError::Mcp(format!("bind fallback :0 failed: {}", e)))
}
