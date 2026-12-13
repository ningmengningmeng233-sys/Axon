use crate::config::ProxyMode;
use crate::tunnel::net_diag::{derive_mixed_socks5_fallback, resolve_proxy_url_async};
use crate::tunnel::TunnelProvider;
use crate::AppError;
use async_trait::async_trait;
use base64::Engine;
use futures_rustls::{pki_types, rustls, TlsConnector};
use ngrok::prelude::*;
use ngrok::session::{ConnectError, Connector, IoStream};
use ngrok::tunnel::AcceptError;
use reqwest::Url;
use std::error::Error as StdError;
use std::io;
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::task::JoinSet;
use tokio_socks::tcp::Socks5Stream;
use tokio_util::compat::{FuturesAsyncReadCompatExt, TokioAsyncReadCompatExt};

const ROUTE_DIAL_TIMEOUT: Duration = Duration::from_secs(10);
const STAGGER_SECOND_ROUTE: Duration = Duration::from_millis(1800);
const STAGGER_NEXT_ROUTE: Duration = Duration::from_millis(1200);
const SESSION_CONNECT_TIMEOUT: Duration = Duration::from_secs(24);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NgrokConfigOptions {
    pub crl_noverify: bool,
    pub heartbeat_interval_secs: u64,
    pub heartbeat_tolerance_secs: u64,
}

impl Default for NgrokConfigOptions {
    fn default() -> Self {
        Self {
            crl_noverify: true,
            heartbeat_interval_secs: 10,
            heartbeat_tolerance_secs: 15,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectRoute {
    Direct,
    HttpProxy(String),
    Socks5Proxy(String),
}

impl ConnectRoute {
    fn from_proxy_url(raw: &str) -> Self {
        let lower = raw.trim().to_ascii_lowercase();
        if lower.starts_with("socks5://") || lower.starts_with("socks5h://") {
            Self::Socks5Proxy(raw.trim().to_string())
        } else {
            Self::HttpProxy(raw.trim().to_string())
        }
    }
}

/// Builds an ordered list of candidate transport routes for connecting to ngrok.
/// In `Auto` / `System` modes, automatically cascades across system HTTP proxy,
/// direct/TUN (bypassing broken/stale proxies), and local mixed-port SOCKS5,
/// prioritizing the most recently successful route.
pub fn build_connect_routes(
    proxy_mode: &ProxyMode,
    system_proxy: Option<&str>,
    last_winner: Option<&ConnectRoute>,
) -> Vec<ConnectRoute> {
    let mut routes = match proxy_mode {
        ProxyMode::Direct => vec![ConnectRoute::Direct],
        ProxyMode::Custom(raw) => {
            if let Some(norm) = crate::tunnel::net_diag::normalize_proxy_entry(raw) {
                vec![ConnectRoute::from_proxy_url(&norm)]
            } else {
                vec![ConnectRoute::Direct]
            }
        }
        ProxyMode::Auto | ProxyMode::System => {
            let mut list = Vec::with_capacity(3);
            if let Some(px) = system_proxy.map(str::trim).filter(|s| !s.is_empty()) {
                list.push(ConnectRoute::from_proxy_url(px));
                list.push(ConnectRoute::Direct);
                if let Some(s5) = derive_mixed_socks5_fallback(px) {
                    let s5_route = ConnectRoute::Socks5Proxy(s5);
                    if !list.contains(&s5_route) {
                        list.push(s5_route);
                    }
                }
            } else {
                list.push(ConnectRoute::Direct);
            }
            list
        }
    };

    if let Some(winner) = last_winner {
        if let Some(pos) = routes.iter().position(|r| r == winner) {
            if pos > 0 {
                let w = routes.remove(pos);
                routes.insert(0, w);
            }
        }
    }
    routes
}

#[derive(Clone)]
struct AdaptiveNgrokConnector {
    proxy_mode: ProxyMode,
    last_winner: Arc<RwLock<Option<ConnectRoute>>>,
}

impl AdaptiveNgrokConnector {
    fn new(proxy_mode: ProxyMode) -> Self {
        Self {
            proxy_mode,
            last_winner: Arc::new(RwLock::new(None)),
        }
    }
}

#[async_trait]
impl Connector for AdaptiveNgrokConnector {
    async fn connect(
        &self,
        host: String,
        port: u16,
        tls_config: Arc<rustls::ClientConfig>,
        _err: Option<AcceptError>,
    ) -> Result<Box<dyn IoStream>, ConnectError> {
        let sys_proxy = resolve_proxy_url_async(&self.proxy_mode).await;
        let last_winner = self
            .last_winner
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let routes = build_connect_routes(
            &self.proxy_mode,
            sys_proxy.as_deref(),
            last_winner.as_ref(),
        );

        let result = race_tls_routes(&host, port, tls_config.clone(), &routes).await;
        match result {
            Ok((winner, stream)) => {
                *self.last_winner.write().unwrap_or_else(|p| p.into_inner()) = Some(winner);
                Ok(stream)
            }
            Err(first_err) if routes.len() == 1 => {
                // Single-route mode (Direct / Custom / no system proxy): 1 brief retry absorbs transient TLS resets
                tokio::time::sleep(Duration::from_millis(800)).await;
                match race_tls_routes(&host, port, tls_config, &routes).await {
                    Ok((winner, stream)) => {
                        *self.last_winner.write().unwrap_or_else(|p| p.into_inner()) = Some(winner);
                        Ok(stream)
                    }
                    Err(_) => Err(first_err),
                }
            }
            Err(err) => Err(err),
        }
    }
}

/// Happy-Eyeballs staggered race across candidate routes.
/// Starts Route 0 immediately; launches fallback routes right away if Route 0 fails fast,
/// or after a short stagger delay if Route 0 stalls. Only the winning TLS stream is returned
/// (before ngrok authentication), so simultaneous session limits (ERR_NGROK_108) are never triggered.
async fn race_tls_routes(
    host: &str,
    port: u16,
    tls_config: Arc<rustls::ClientConfig>,
    routes: &[ConnectRoute],
) -> Result<(ConnectRoute, Box<dyn IoStream>), ConnectError> {
    if routes.is_empty() {
        return Err(ConnectError::Tcp(io::Error::new(
            io::ErrorKind::InvalidInput,
            "no ngrok connect routes available",
        )));
    }

    let mut set: JoinSet<(ConnectRoute, Result<Box<dyn IoStream>, ConnectError>)> = JoinSet::new();
    let mut next_idx = 0usize;
    let mut last_err: Option<ConnectError> = None;

    let spawn_next = |idx: usize,
                      set: &mut JoinSet<(ConnectRoute, Result<Box<dyn IoStream>, ConnectError>)>| {
        let route = routes[idx].clone();
        let h = host.to_string();
        let tls = Arc::clone(&tls_config);
        set.spawn(async move {
            let res = connect_via_route(&route, &h, port, tls).await;
            (route, res)
        });
    };

    spawn_next(next_idx, &mut set);
    next_idx += 1;

    while !set.is_empty() || next_idx < routes.len() {
        if set.is_empty() && next_idx < routes.len() {
            spawn_next(next_idx, &mut set);
            next_idx += 1;
        }

        if next_idx < routes.len() {
            let stagger = if next_idx == 1 {
                STAGGER_SECOND_ROUTE
            } else {
                STAGGER_NEXT_ROUTE
            };
            tokio::select! {
                joined = set.join_next() => {
                    match joined {
                        Some(Ok((winner, Ok(stream)))) => {
                            set.abort_all();
                            return Ok((winner, stream));
                        }
                        Some(Ok((_route, Err(e)))) => {
                            last_err = Some(e);
                            // Previous route failed fast (e.g. dead local proxy port): launch next immediately
                            if next_idx < routes.len() {
                                spawn_next(next_idx, &mut set);
                                next_idx += 1;
                            }
                        }
                        Some(Err(join_err)) => {
                            last_err = Some(ConnectError::Tcp(io::Error::other(join_err.to_string())));
                        }
                        None => {}
                    }
                }
                _ = tokio::time::sleep(stagger) => {
                    spawn_next(next_idx, &mut set);
                    next_idx += 1;
                }
            }
        } else {
            match set.join_next().await {
                Some(Ok((winner, Ok(stream)))) => {
                    set.abort_all();
                    return Ok((winner, stream));
                }
                Some(Ok((_route, Err(e)))) => {
                    last_err = Some(e);
                }
                Some(Err(join_err)) => {
                    last_err = Some(ConnectError::Tcp(io::Error::other(join_err.to_string())));
                }
                None => break,
            }
        }
    }

    Err(last_err.unwrap_or_else(|| {
        ConnectError::Tcp(io::Error::new(
            io::ErrorKind::TimedOut,
            "all ngrok connect routes failed",
        ))
    }))
}

async fn connect_via_route(
    route: &ConnectRoute,
    host: &str,
    port: u16,
    tls_config: Arc<rustls::ClientConfig>,
) -> Result<Box<dyn IoStream>, ConnectError> {
    let tcp = tokio::time::timeout(ROUTE_DIAL_TIMEOUT, dial_route_tcp(route, host, port))
        .await
        .map_err(|_| {
            ConnectError::Tcp(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("dial timed out via {:?}", route),
            ))
        })??;

    let _ = tcp.set_nodelay(true);
    let domain = pki_types::ServerName::try_from(host.to_string()).map_err(|e| {
        ConnectError::Tls(io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))
    })?;

    let tls_conn = tokio::time::timeout(
        ROUTE_DIAL_TIMEOUT,
        TlsConnector::from(tls_config).connect(domain, tcp.compat()),
    )
    .await
    .map_err(|_| {
        ConnectError::Tls(io::Error::new(
            io::ErrorKind::TimedOut,
            format!("tls handshake timed out via {:?}", route),
        ))
    })?
    .map_err(ConnectError::Tls)?;

    Ok(Box::new(tls_conn.compat()) as Box<dyn IoStream>)
}

async fn dial_route_tcp(
    route: &ConnectRoute,
    target_host: &str,
    target_port: u16,
) -> Result<TcpStream, ConnectError> {
    match route {
        ConnectRoute::Direct => TcpStream::connect((target_host, target_port))
            .await
            .map_err(ConnectError::Tcp),
        ConnectRoute::HttpProxy(proxy_str) => {
            dial_http_connect_proxy(proxy_str, target_host, target_port)
                .await
                .map_err(|e| ConnectError::ProxyConnect(Box::new(e)))
        }
        ConnectRoute::Socks5Proxy(proxy_str) => {
            dial_socks5_proxy(proxy_str, target_host, target_port)
                .await
                .map_err(|e| ConnectError::ProxyConnect(Box::new(e)))
        }
    }
}

async fn dial_http_connect_proxy(
    proxy_url: &str,
    target_host: &str,
    target_port: u16,
) -> Result<TcpStream, io::Error> {
    let parsed = Url::parse(proxy_url)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, format!("invalid proxy url: {}", e)))?;
    let px_host = parsed
        .host_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "proxy url missing host"))?;
    let px_port = parsed.port_or_known_default().unwrap_or(8080);

    let mut stream = TcpStream::connect((px_host, px_port)).await?;
    let _ = stream.set_nodelay(true);

    let mut req = format!(
        "CONNECT {target_host}:{target_port} HTTP/1.1\r\nHost: {target_host}:{target_port}\r\nProxy-Connection: Keep-Alive\r\n"
    );
    if !parsed.username().is_empty() || parsed.password().is_some() {
        let user = reqwest::Url::parse(&format!("http://{}", parsed.username()))
            .ok()
            .and(Some(percent_decode_lossy(parsed.username())))
            .unwrap_or_default();
        let pass = percent_decode_lossy(parsed.password().unwrap_or(""));
        let cred = format!("{}:{}", user, pass);
        let b64 = base64::engine::general_purpose::STANDARD.encode(cred.as_bytes());
        req.push_str(&format!("Proxy-Authorization: Basic {}\r\n", b64));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).await?;
    stream.flush().await?;

    // Read response header byte-by-byte until CRLFCRLF so we NEVER over-read TLS bytes
    let mut header = Vec::with_capacity(128);
    let mut byte = [0u8; 1];
    while header.len() < 8192 {
        let n = stream.read(&mut byte).await?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "proxy closed connection during HTTP CONNECT",
            ));
        }
        header.push(byte[0]);
        if header.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    if !header.ends_with(b"\r\n\r\n") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "HTTP CONNECT proxy header incomplete or oversized",
        ));
    }

    let header_str = String::from_utf8_lossy(&header);
    let status_line = header_str.lines().next().unwrap_or("").trim();
    let status_code = status_line.split_whitespace().nth(1).unwrap_or("");
    if !status_code.starts_with("200") {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            format!("HTTP proxy rejected CONNECT: {}", status_line),
        ));
    }
    Ok(stream)
}

async fn dial_socks5_proxy(
    proxy_url: &str,
    target_host: &str,
    target_port: u16,
) -> Result<TcpStream, io::Error> {
    let parsed = Url::parse(proxy_url)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, format!("invalid socks5 url: {}", e)))?;
    let px_host = parsed
        .host_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "socks5 url missing host"))?;
    let px_port = parsed.port().unwrap_or(1080);
    let px_addr = format!("{}:{}", px_host, px_port);
    let target = (target_host.to_string(), target_port);

    let s5 = if !parsed.username().is_empty() || parsed.password().is_some() {
        Socks5Stream::connect_with_password(
            px_addr.as_str(),
            target,
            parsed.username(),
            parsed.password().unwrap_or(""),
        )
        .await
    } else {
        Socks5Stream::connect(px_addr.as_str(), target).await
    }
    .map_err(|e| io::Error::other(format!("socks5 connect failed: {}", e)))?;

    Ok(s5.into_inner())
}

fn percent_decode_lossy(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                out.push(((hi << 4) | lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn format_error_chain(err: &dyn StdError) -> String {
    let mut parts = vec![err.to_string()];
    let mut cur = err.source();
    while let Some(src) = cur {
        let s = src.to_string();
        if !s.is_empty() && !parts.iter().any(|p| p == &s) {
            parts.push(s);
        }
        cur = src.source();
    }
    parts.join(": ")
}

pub struct NgrokNativeProvider {
    authtoken: String,
    custom_domain: Option<String>,
    connector: AdaptiveNgrokConnector,
    options: NgrokConfigOptions,
    active_session: Option<ngrok::Session>,
    active_forwarder: Option<ngrok::forwarder::Forwarder<ngrok::tunnel::HttpTunnel>>,
}

impl NgrokNativeProvider {
    pub fn new(
        authtoken: String,
        custom_domain: Option<String>,
        proxy_mode: ProxyMode,
        options: NgrokConfigOptions,
    ) -> Self {
        Self {
            authtoken,
            custom_domain,
            connector: AdaptiveNgrokConnector::new(proxy_mode),
            options,
            active_session: None,
            active_forwarder: None,
        }
    }

    pub fn options(&self) -> &NgrokConfigOptions {
        &self.options
    }
}

#[async_trait]
impl TunnelProvider for NgrokNativeProvider {
    async fn connect(&mut self, local_port: u16) -> Result<String, AppError> {
        if self.authtoken.trim().is_empty() {
            return Err(AppError::Tunnel(
                "ngrok Authtoken is missing; configure it in Settings or switch to Cloudflare Quick Tunnel"
                    .into(),
            ));
        }

        // Ensure any prior local session is cleanly torn down before opening a new one
        let _ = self.disconnect().await;

        // Official ngrok Rust crate uses embedded rustls CA certs (no HTTP 80 CRL fetch => crl_noverify invariant).
        let _ = self.options.crl_noverify;
        let local_url = Url::parse(&format!("http://127.0.0.1:{}", local_port))
            .map_err(|e| AppError::Tunnel(e.to_string()))?;

        for attempt in 0..2 {
            let mut builder = ngrok::Session::builder();
            builder.authtoken(self.authtoken.trim());
            builder
                .heartbeat_interval(Duration::from_secs(self.options.heartbeat_interval_secs))
                .map_err(|e| AppError::Tunnel(e.to_string()))?;
            builder
                .heartbeat_tolerance(Duration::from_secs(self.options.heartbeat_tolerance_secs))
                .map_err(|e| AppError::Tunnel(e.to_string()))?;
            builder.connector(self.connector.clone());

            let session = tokio::time::timeout(SESSION_CONNECT_TIMEOUT, builder.connect())
                .await
                .map_err(|_| {
                    AppError::Tunnel("ngrok session connect timed out across all routes".into())
                })?
                .map_err(|e| {
                    AppError::Tunnel(format!(
                        "ngrok session connect failed: {}",
                        format_error_chain(&e)
                    ))
                })?;

            // Register active_session BEFORE listen_and_forward so any select! cancellation or drop cleans it up.
            self.active_session = Some(session);

            let mut ep = self
                .active_session
                .as_ref()
                .expect("active_session just initialized")
                .http_endpoint();
            if let Some(dom) = self
                .custom_domain
                .as_deref()
                .and_then(normalize_ngrok_domain)
            {
                ep.domain(dom);
            }

            let bind_res =
                tokio::time::timeout(Duration::from_secs(18), ep.listen_and_forward(local_url.clone()))
                    .await
                    .map_err(|_| AppError::Tunnel("ngrok endpoint bind timed out".into()));
            match bind_res {
                Err(e) => {
                    if let Some(mut sess) = self.active_session.take() {
                        let _ = tokio::time::timeout(Duration::from_secs(2), sess.close()).await;
                    }
                    return Err(e);
                }
                Ok(Ok(forwarder)) => {
                    let public_url = forwarder.url().to_string();
                    self.active_forwarder = Some(forwarder);
                    return Ok(public_url);
                }
                Ok(Err(e)) => {
                    let msg = e.to_string();
                    // Always close session (bounded) on bind failure so v2 never leaks ghost endpoints
                    if let Some(mut sess) = self.active_session.take() {
                        let _ = tokio::time::timeout(Duration::from_secs(2), sess.close()).await;
                    }
                    let is_334 = msg.to_ascii_lowercase().contains("err_ngrok_334")
                        || msg.to_ascii_lowercase().contains("already online");
                    if is_334 && attempt == 0 {
                        tokio::time::sleep(Duration::from_secs(3)).await;
                        continue;
                    }
                    return Err(AppError::Tunnel(format!(
                        "ngrok listen_and_forward failed: {}",
                        msg
                    )));
                }
            }
        }
        Err(AppError::Tunnel("ngrok connect retries exhausted".into()))
    }

    async fn disconnect(&mut self) -> Result<(), AppError> {
        if let Some(mut fwd) = self.active_forwarder.take() {
            let _ = tokio::time::timeout(Duration::from_secs(2), fwd.close()).await;
            fwd.join().abort();
        }
        if let Some(mut sess) = self.active_session.take() {
            let _ = tokio::time::timeout(Duration::from_secs(2), sess.close()).await;
        }
        Ok(())
    }
}

impl Drop for NgrokNativeProvider {
    fn drop(&mut self) {
        let fwd = self.active_forwarder.take();
        let sess = self.active_session.take();
        if fwd.is_none() && sess.is_none() {
            return;
        }
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                if let Some(mut f) = fwd {
                    let _ = tokio::time::timeout(Duration::from_secs(2), f.close()).await;
                    f.join().abort();
                }
                if let Some(mut s) = sess {
                    let _ = tokio::time::timeout(Duration::from_secs(2), s.close()).await;
                }
            });
        }
    }
}

/// Normalizes user-pasted ngrok domains (strips `https://`, path suffixes, ports, and trailing dots).
pub fn normalize_ngrok_domain(raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    let without_scheme = if let Some(idx) = t.find("://") {
        &t[idx + 3..]
    } else {
        t
    };
    let host_port = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .trim();
    let host = host_port
        .split(':')
        .next()
        .unwrap_or("")
        .trim()
        .trim_end_matches('.');
    if host.is_empty() {
        None
    } else {
        Some(host.to_ascii_lowercase())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn normalizes_pasted_ngrok_urls_to_bare_hostname() {
        assert_eq!(
            normalize_ngrok_domain("  https://Demo-Host.ngrok-free.dev/mcp/secret/  "),
            Some("demo-host.ngrok-free.dev".to_string())
        );
        assert_eq!(
            normalize_ngrok_domain("http://sub.ngrok.app:443/"),
            Some("sub.ngrok.app".to_string())
        );
        assert_eq!(
            normalize_ngrok_domain("plain.ngrok-free.app."),
            Some("plain.ngrok-free.app".to_string())
        );
        assert_eq!(normalize_ngrok_domain("   "), None);
    }

    #[test]
    fn builds_adaptive_routes_and_promotes_last_winner() {
        let auto_routes =
            build_connect_routes(&ProxyMode::Auto, Some("http://127.0.0.1:7897"), None);
        assert_eq!(
            auto_routes,
            vec![
                ConnectRoute::HttpProxy("http://127.0.0.1:7897".into()),
                ConnectRoute::Direct,
                ConnectRoute::Socks5Proxy("socks5://127.0.0.1:7897".into()),
            ]
        );

        let promoted = build_connect_routes(
            &ProxyMode::Auto,
            Some("http://127.0.0.1:7897"),
            Some(&ConnectRoute::Direct),
        );
        assert_eq!(promoted[0], ConnectRoute::Direct);
        assert_eq!(promoted.len(), 3);

        assert_eq!(
            build_connect_routes(&ProxyMode::Direct, Some("http://127.0.0.1:7897"), None),
            vec![ConnectRoute::Direct]
        );
        assert_eq!(
            build_connect_routes(
                &ProxyMode::Custom("socks5://127.0.0.1:10808".into()),
                Some("http://127.0.0.1:7897"),
                None
            ),
            vec![ConnectRoute::Socks5Proxy("socks5://127.0.0.1:10808".into())]
        );
    }

    #[tokio::test]
    async fn http_connect_proxy_dial_does_not_overread_payload_bytes() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 512];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.starts_with("CONNECT example.com:443 HTTP/1.1\r\n"));
            // Send 200 header immediately followed by first bytes of inner protocol (simulating TLS ServerHello)
            sock.write_all(b"HTTP/1.1 200 Connection established\r\n\r\nTLS_HELLO")
                .await
                .unwrap();
        });

        let mut client =
            dial_http_connect_proxy(&format!("http://{}", addr), "example.com", 443)
                .await
                .unwrap();
        let mut inner = [0u8; 9];
        client.read_exact(&mut inner).await.unwrap();
        assert_eq!(&inner, b"TLS_HELLO");
        server.await.unwrap();
    }
}
