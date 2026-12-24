use crate::AppError;
use axum::{
    body::Body,
    extract::{Request, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::any,
    Router,
};
use ring::hmac;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;
use tokio::net::TcpListener;
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GateInfo {
    pub service_id: String,
    pub gate_port: u16,
    pub target_port: u16,
    pub pin: String,
    pub ticket: String,
    pub lan_urls: Vec<String>,
    pub local_gate_url: String,
}

#[derive(Clone)]
struct GateRuntimeState {
    target_port: u16,
    hmac_key: hmac::Key,
    pin: String,
    active_tickets: Arc<Mutex<HashMap<String, u64>>>,
    pin_failures: Arc<Mutex<HashMap<String, Vec<u64>>>>,
    upstream_client: reqwest::Client,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GateConsumer {
    Lan,
    Tunnel,
}

struct GateHandle {
    consumers: HashSet<GateConsumer>,
    active_tickets: Arc<Mutex<HashMap<String, u64>>>,
    info: GateInfo,
    ct: CancellationToken,
    task: JoinHandle<()>,
}

#[derive(Clone, Default)]
pub struct LanGatekeeperManager {
    tunnel_operations: Arc<Mutex<HashMap<String, std::sync::Weak<AsyncMutex<()>>>>>,
    gates: Arc<AsyncMutex<HashMap<String, GateHandle>>>,
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn gen_random_pin() -> String {
    let n: u32 = crate::crypto_util::random_u32_range(100_000, 1_000_000);
    format!("{:06}", n)
}

fn gen_ticket_token() -> String {
    let mut buf = [0u8; 16];
    crate::crypto_util::random_bytes(&mut buf);
    crate::crypto_util::hex_encode(&buf)
}

fn ct_eq(a: &str, b: &str) -> bool {
    let ha = crate::crypto_util::sha256_bytes(a.as_bytes());
    let hb = crate::crypto_util::sha256_bytes(b.as_bytes());
    bool::from(ha.ct_eq(&hb))
}

pub fn is_virtual_adapter_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "clash",
        "mihomo",
        "sing-box",
        "wintun",
        "tailscale",
        "zerotier",
        "wireguard",
        "vmware",
        "virtualbox",
        "vbox",
        "vethernet",
        "hyper-v",
        "wsl",
        "docker",
        "npcap",
        "loopback",
        "bluetooth",
        "pseudo",
        "tun",
        "tap-",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

pub fn is_valid_lan_ipv4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    if ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() {
        return false;
    }
    // Reject CGNAT / Clash Fake-IP (198.18.0.0/15, 100.64.0.0/10)
    if (o[0] == 198 && (o[1] == 18 || o[1] == 19))
        || (o[0] == 100 && (64..=127).contains(&o[1]))
    {
        return false;
    }
    o[0] == 192 && o[1] == 168 || o[0] == 10 || (o[0] == 172 && (16..=31).contains(&o[1]))
}

/// Detects physical LAN IPv4 addresses on Windows while skipping Clash TUN (198.18.x.x),
/// Tailscale CGNAT (100.64.x.x), VMware, Hyper-V, WSL, and Loopback virtual adapters.
pub fn detect_lan_ipv4_addrs() -> Vec<String> {
    #[cfg(windows)]
    {
        use std::ffi::CStr;
        use windows::Win32::Foundation::ERROR_BUFFER_OVERFLOW;
        use windows::Win32::NetworkManagement::IpHelper::{
            GetAdaptersAddresses, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
            GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH,
        };
        use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

        unsafe {
            let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
            let mut size: u32 = 16 * 1024;
            let mut buf = vec![0u8; size as usize];
            let mut res = GetAdaptersAddresses(
                AF_INET.0 as u32,
                flags,
                None,
                Some(buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH),
                &mut size,
            );
            if res == ERROR_BUFFER_OVERFLOW.0 && size > 0 && size <= 1024 * 1024 {
                buf.resize(size as usize, 0);
                res = GetAdaptersAddresses(
                    AF_INET.0 as u32,
                    flags,
                    None,
                    Some(buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH),
                    &mut size,
                );
            }
            if res != 0 {
                return Vec::new();
            }

            let mut preferred: Vec<(u8, String)> = Vec::new();
            let mut cur = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
            while !cur.is_null() {
                let ad = &*cur;
                // IfOperStatusUp == 1
                if ad.OperStatus.0 == 1 {
                    let fname = if !ad.FriendlyName.0.is_null() {
                        ad.FriendlyName.to_string().unwrap_or_default()
                    } else {
                        String::new()
                    };
                    let desc = if !ad.Description.0.is_null() {
                        ad.Description.to_string().unwrap_or_default()
                    } else {
                        String::new()
                    };
                    let combined = format!("{} {}", fname, desc);
                    if !is_virtual_adapter_name(&combined) {
                        let lower_name = combined.to_ascii_lowercase();
                        let prio = if lower_name.contains("wi-fi")
                            || lower_name.contains("wlan")
                            || lower_name.contains("wireless")
                        {
                            0u8
                        } else if lower_name.contains("ethernet") || lower_name.contains("以太网") {
                            1u8
                        } else {
                            2u8
                        };
                        let mut ua = ad.FirstUnicastAddress;
                        while !ua.is_null() {
                            let u = &*ua;
                            let sa = u.Address.lpSockaddr;
                            if !sa.is_null() && (*sa).sa_family == AF_INET {
                                let sin = &*(sa as *const SOCKADDR_IN);
                                let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.S_un.S_addr));
                                if is_valid_lan_ipv4(ip) {
                                    let _ = CStr::from_ptr;
                                    preferred.push((prio, ip.to_string()));
                                }
                            }
                            ua = u.Next;
                        }
                    }
                }
                cur = ad.Next;
            }
            preferred.sort_by_key(|(p, _)| *p);
            let mut out = Vec::new();
            for (_, ip) in preferred {
                if !out.contains(&ip) {
                    out.push(ip);
                }
            }
            out
        }
    }
    #[cfg(not(windows))]
    {
        let mut preferred: Vec<(u8, String)> = Vec::new();
        #[cfg(unix)]
        unsafe {
            let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
            if libc::getifaddrs(&mut ifap) == 0 && !ifap.is_null() {
                let mut cur = ifap;
                while !cur.is_null() {
                    let ifa = &*cur;
                    let flags = ifa.ifa_flags as i32;
                    let is_up = (flags & libc::IFF_UP) != 0;
                    let is_loopback = (flags & libc::IFF_LOOPBACK) != 0;
                    if is_up && !is_loopback && !ifa.ifa_addr.is_null() {
                        if (*ifa.ifa_addr).sa_family as i32 == libc::AF_INET {
                            let if_name = if !ifa.ifa_name.is_null() {
                                std::ffi::CStr::from_ptr(ifa.ifa_name)
                                    .to_string_lossy()
                                    .into_owned()
                            } else {
                                String::new()
                            };
                            let lower = if_name.to_ascii_lowercase();
                            let skip_macos_virtual = lower.starts_with("awdl")
                                || lower.starts_with("llw")
                                || lower.starts_with("gif")
                                || lower.starts_with("stf")
                                || lower.starts_with("bridge");
                            if !skip_macos_virtual && !is_virtual_adapter_name(&lower) {
                                let sin = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                                let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                                if is_valid_lan_ipv4(ip) {
                                    let prio = if lower.starts_with("en0")
                                        || lower.contains("wlan")
                                        || lower.contains("wi-fi")
                                    {
                                        0u8
                                    } else if lower.starts_with("en") || lower.starts_with("eth") {
                                        1u8
                                    } else {
                                        2u8
                                    };
                                    preferred.push((prio, ip.to_string()));
                                }
                            }
                        }
                    }
                    cur = ifa.ifa_next;
                }
                libc::freeifaddrs(ifap);
            }
        }
        preferred.sort_by_key(|(p, _)| *p);
        let mut out = Vec::new();
        for (_, ip) in preferred {
            if !out.contains(&ip) {
                out.push(ip);
            }
        }
        if out.is_empty() {
            if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0") {
                if sock.connect("192.168.0.1:80").is_ok() {
                    if let Ok(SocketAddr::V4(v4)) = sock.local_addr() {
                        if is_valid_lan_ipv4(*v4.ip()) {
                            out.push(v4.ip().to_string());
                        }
                    }
                }
            }
        }
        out
    }
}

impl LanGatekeeperManager {
    pub async fn start_gate(
        &self,
        service_id: &str,
        target_port: u16,
        custom_pin: Option<&str>,
    ) -> Result<GateInfo, AppError> {
        self.acquire_gate(service_id, GateConsumer::Lan, target_port, custom_pin).await
    }

    pub(crate) async fn lock_tunnel(&self, service_id: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut locks = self.tunnel_operations.lock().unwrap_or_else(|p| p.into_inner());
            locks.retain(|_, lock| lock.strong_count() > 0);
            let slot = locks.entry(service_id.to_owned()).or_default();
            slot.upgrade().unwrap_or_else(|| {
                let lock = Arc::new(AsyncMutex::new(()));
                *slot = Arc::downgrade(&lock);
                lock
            })
        };
        lock.lock_owned().await
    }

    pub async fn acquire_gate(
        &self,
        service_id: &str,
        consumer: GateConsumer,
        target_port: u16,
        custom_pin: Option<&str>,
    ) -> Result<GateInfo, AppError> {
        self.acquire_with_ownership(service_id, consumer, target_port, custom_pin)
            .await.map(|(info, _)| info)
    }

    pub(crate) async fn acquire_with_ownership(
        &self,
        service_id: &str,
        consumer: GateConsumer,
        target_port: u16,
        custom_pin: Option<&str>,
    ) -> Result<(GateInfo, bool), AppError> {
        if target_port == 0 {
            return Err(AppError::Config("该软件未配置本地端口，无法开启安全代理".into()));
        }
        let mut guard = self.gates.lock().await;
        let custom_pin = custom_pin.map(str::trim).filter(|pin| (4..=12).contains(&pin.len()));
        if let Some(existing) = guard.get_mut(service_id) {
            if !existing.task.is_finished() {
                if existing.info.target_port != target_port || custom_pin.is_some_and(|pin| pin != existing.info.pin) {
                    return Err(AppError::Config("请先停止现有网关再更换目标端口或 PIN".into()));
                }
                let ticket = gen_ticket_token();
                let now = now_unix_secs();
                let mut tickets = existing.active_tickets.lock().unwrap_or_else(|p| p.into_inner());
                tickets.retain(|_, expiry| *expiry > now);
                tickets.insert(ticket.clone(), now + 1800);
                for url in &mut existing.info.lan_urls {
                    if let Some((base, _)) = url.split_once("?ticket=") {
                        *url = format!("{base}?ticket={ticket}");
                    }
                }
                existing.info.ticket = ticket;
                return Ok((existing.info.clone(), existing.consumers.insert(consumer)));
            }
        }

        let std_listener = lingo_core::net_hygiene::bind_exclusive_v4([0, 0, 0, 0], 0)
            .map_err(|e| AppError::Tunnel(format!("启动局域网安全网关失败: {}", e)))?;
        std_listener
            .set_nonblocking(true)
            .map_err(|e| AppError::Tunnel(format!("设置局域网安全网关非阻塞失败: {}", e)))?;
        let listener = TcpListener::from_std(std_listener)
            .map_err(|e| AppError::Tunnel(format!("初始化局域网安全网关监听失败: {}", e)))?;
        let gate_port = listener
            .local_addr()
            .map_err(|e| AppError::Tunnel(e.to_string()))?
            .port();

        let pin = custom_pin
            .map(str::trim)
            .filter(|s| s.len() >= 4 && s.len() <= 12)
            .map(ToString::to_string)
            .unwrap_or_else(gen_random_pin);
        let ticket = gen_ticket_token();
        let mut key_bytes = [0u8; 32];
        crate::crypto_util::random_bytes(&mut key_bytes);
        let hmac_key = hmac::Key::new(hmac::HMAC_SHA256, &key_bytes);

        let mut tickets = HashMap::new();
        tickets.insert(ticket.clone(), now_unix_secs().saturating_add(1800));

        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .build()
            .map_err(|e| AppError::Tunnel(e.to_string()))?;

        let runtime = Arc::new(GateRuntimeState {
            target_port,
            hmac_key,
            pin: pin.clone(),
            active_tickets: Arc::new(Mutex::new(tickets)),
            pin_failures: Arc::new(Mutex::new(HashMap::new())),
            upstream_client: client,
        });

        let app = Router::new()
            .fallback(any(gate_proxy_handler))
            .with_state(runtime.clone());

        let ct = CancellationToken::new();
        let ct_bg = ct.clone();
        let ct_accept = ct.clone();
        let runtime_ws = runtime.clone();
        let local_addr = listener
            .local_addr()
            .unwrap_or_else(|_| SocketAddr::from(([127, 0, 0, 1], gate_port)));
        let (conn_tx, conn_rx) = tokio::sync::mpsc::unbounded_channel();
        let gate_listener = GateListener {
            local_addr,
            rx: conn_rx,
        };
        let task = tokio::spawn(async move {
            let accept_task = tokio::spawn(async move {
                loop {
                    tokio::select! {
                        _ = ct_accept.cancelled() => break,
                        res = listener.accept() => {
                            let Ok((stream, addr)) = res else {
                                break;
                            };
                            let tx = conn_tx.clone();
                            let rt = runtime_ws.clone();
                            let ct_conn = ct_accept.clone();
                            tokio::spawn(async move {
                                handle_accepted_gate_connection(stream, addr, rt, tx, ct_conn).await;
                            });
                        }
                    }
                }
            });
            let server = axum::serve(gate_listener, app).with_graceful_shutdown(async move {
                ct_bg.cancelled().await;
            });
            let _ = server.await;
            accept_task.abort();
        });

        let lan_ips = detect_lan_ipv4_addrs();
        let lan_urls: Vec<String> = lan_ips
            .iter()
            .map(|ip| format!("http://{}:{}/?ticket={}", ip, gate_port, ticket))
            .collect();
        let local_gate_url = format!("http://127.0.0.1:{}", gate_port);

        let info = GateInfo {
            service_id: service_id.to_string(),
            gate_port,
            target_port,
            pin,
            ticket,
            lan_urls,
            local_gate_url,
        };

        guard.insert(
            service_id.to_string(),
            GateHandle {
                consumers: HashSet::from([consumer]),
                active_tickets: runtime.active_tickets.clone(),
                info: info.clone(),
                ct,
                task,
            },
        );
        Ok((info, true))
    }

    pub async fn stop_gate(&self, service_id: &str) {
        self.release_gate(service_id, GateConsumer::Lan).await;
    }

    pub async fn release_gate(&self, service_id: &str, consumer: GateConsumer) {
        let removed = {
            let mut guard = self.gates.lock().await;
            if let Some(handle) = guard.get_mut(service_id) {
                handle.consumers.remove(&consumer);
                if handle.consumers.is_empty() {
                    guard.remove(service_id)
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let Some(handle) = removed {
            handle.ct.cancel();
            let _ = tokio::time::timeout(Duration::from_secs(2), handle.task).await;
        }
    }

    pub async fn stop_all(&self) {
        let items: Vec<GateHandle> = {
            let mut guard = self.gates.lock().await;
            guard.drain().map(|(_, v)| v).collect()
        };
        for h in items {
            h.ct.cancel();
            let _ = tokio::time::timeout(Duration::from_secs(1), h.task).await;
        }
    }

    pub async fn list_gates(&self) -> Vec<GateInfo> {
        let guard = self.gates.lock().await;
        guard.values().map(|h| h.info.clone()).collect()
    }

    pub async fn get_gate_port(&self, service_id: &str) -> Option<u16> {
        let guard = self.gates.lock().await;
        guard.get(service_id).map(|h| h.info.gate_port)
    }

    pub async fn ensure_gate(
        &self,
        service_id: &str,
        target_port: u16,
        custom_pin: Option<&str>,
    ) -> Result<GateInfo, AppError> {
        self.start_gate(service_id, target_port, custom_pin).await
    }
}

fn extract_cookie_session(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    for part in raw.split(';') {
        let trimmed = part.trim();
        if let Some(val) = trimmed.strip_prefix("lingo_gate_sess=") {
            return Some(val.trim().to_string());
        }
    }
    None
}

fn sign_session_cookie(key: &hmac::Key, exp_secs: u64) -> String {
    let payload = format!("{}", exp_secs);
    let tag = hmac::sign(key, payload.as_bytes());
    format!("{}.{}", payload, crate::crypto_util::hex_encode(tag.as_ref()))
}

fn verify_session_cookie(key: &hmac::Key, cookie: &str) -> bool {
    let Some((exp_str, sig_hex)) = cookie.split_once('.') else {
        return false;
    };
    let Ok(exp) = exp_str.parse::<u64>() else {
        return false;
    };
    if now_unix_secs() >= exp {
        return false;
    }
    let Ok(sig_bytes) = crate::crypto_util::hex_decode(sig_hex.trim()) else {
        return false;
    };
    hmac::verify(key, exp_str.as_bytes(), &sig_bytes).is_ok()
}

pub(crate) fn decode_form_urlencoded(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len()
                && bytes[i + 1].is_ascii_hexdigit()
                && bytes[i + 2].is_ascii_hexdigit() =>
            {
                if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                    if let Ok(val) = u8::from_str_radix(hex_str, 16) {
                        out.push(val);
                        i += 3;
                        continue;
                    }
                }
                out.push(b'%');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

struct GateListener {
    local_addr: SocketAddr,
    rx: tokio::sync::mpsc::UnboundedReceiver<(tokio::net::TcpStream, SocketAddr)>,
}

impl axum::serve::Listener for GateListener {
    type Io = tokio::net::TcpStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        match self.rx.recv().await {
            Some(pair) => pair,
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        Ok(self.local_addr)
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn is_websocket_upgrade_head(head: &str) -> bool {
    let mut has_upgrade_ws = false;
    let mut has_conn_upgrade = false;
    let mut has_ws_key = false;
    for line in head.split("\r\n").skip(1) {
        if let Some((name, val)) = line.split_once(':') {
            let n = name.trim().to_ascii_lowercase();
            let v = val.trim().to_ascii_lowercase();
            if n == "upgrade" && v.split(',').any(|tok| tok.trim() == "websocket") {
                has_upgrade_ws = true;
            } else if n == "connection" && v.split(',').any(|tok| tok.trim() == "upgrade") {
                has_conn_upgrade = true;
            } else if n == "sec-websocket-key" && !v.is_empty() {
                has_ws_key = true;
            }
        }
    }
    has_upgrade_ws && (has_conn_upgrade || has_ws_key)
}

fn extract_cookie_session_from_str(raw: &str) -> Option<String> {
    for part in raw.split(';') {
        let trimmed = part.trim();
        if let Some(val) = trimmed.strip_prefix("lingo_gate_sess=") {
            return Some(val.trim().to_string());
        }
    }
    None
}

async fn handle_accepted_gate_connection(
    mut stream: tokio::net::TcpStream,
    addr: SocketAddr,
    runtime: Arc<GateRuntimeState>,
    tx: tokio::sync::mpsc::UnboundedSender<(tokio::net::TcpStream, SocketAddr)>,
    ct: CancellationToken,
) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let mut peek_buf = vec![0u8; 8192];
    let mut head_end_opt: Option<usize> = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            break;
        }
        let Ok(Ok(n)) = tokio::time::timeout(deadline - now, stream.peek(&mut peek_buf)).await else {
            break;
        };
        if n == 0 {
            break;
        }
        if let Some(end) = find_header_end(&peek_buf[..n]) {
            head_end_opt = Some(end);
            break;
        }
        if n >= peek_buf.len() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    let Some(head_end) = head_end_opt else {
        let _ = tx.send((stream, addr));
        return;
    };
    let peek_head = String::from_utf8_lossy(&peek_buf[..head_end]);
    if !is_websocket_upgrade_head(&peek_head) {
        let _ = tx.send((stream, addr));
        return;
    }

    let mut raw_head = vec![0u8; head_end + 4];
    if stream.read_exact(&mut raw_head).await.is_err() {
        return;
    }
    let head_str = String::from_utf8_lossy(&raw_head[..head_end]);
    let mut lines = head_str.split("\r\n");
    let Some(req_line) = lines.next() else {
        return;
    };

    let mut authed = false;
    if let Some(target_uri) = req_line.split_whitespace().nth(1) {
        if let Some((_, query)) = target_uri.split_once('?') {
            if let Some(ticket) = query_param(Some(query), "ticket") {
                let now = now_unix_secs();
                if let Ok(mut map) = runtime.active_tickets.lock() {
                    map.retain(|_, exp| *exp > now);
                    if map.get(&ticket).is_some_and(|exp| *exp > now) {
                        authed = true;
                    }
                }
            }
        }
    }

    let mut rebuilt = String::with_capacity(raw_head.len() + 64);
    rebuilt.push_str(req_line);
    rebuilt.push_str("\r\n");
    rebuilt.push_str(&format!("Host: 127.0.0.1:{}\r\n", runtime.target_port));

    for line in lines {
        if line.is_empty() {
            continue;
        }
        let Some((name, val)) = line.split_once(':') else {
            continue;
        };
        let lower = name.trim().to_ascii_lowercase();
        if lower == "host" {
            continue;
        }
        if lower == "cookie" {
            if !authed {
                if let Some(sess) = extract_cookie_session_from_str(val) {
                    if verify_session_cookie(&runtime.hmac_key, &sess) {
                        authed = true;
                    }
                }
            }
            let kept: Vec<&str> = val
                .split(';')
                .map(str::trim)
                .filter(|p| !p.is_empty() && !p.starts_with("lingo_gate_sess="))
                .collect();
            if !kept.is_empty() {
                rebuilt.push_str("Cookie: ");
                rebuilt.push_str(&kept.join("; "));
                rebuilt.push_str("\r\n");
            }
            continue;
        }
        rebuilt.push_str(line);
        rebuilt.push_str("\r\n");
    }
    rebuilt.push_str("\r\n");

    if !authed {
        let _ = stream
            .write_all(b"HTTP/1.1 401 Unauthorized\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
            .await;
        return;
    }

    let Ok(Ok(mut upstream)) = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::net::TcpStream::connect(("127.0.0.1", runtime.target_port)),
    )
    .await
    else {
        let _ = stream
            .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
            .await;
        return;
    };

    if upstream.write_all(rebuilt.as_bytes()).await.is_err() {
        return;
    }

    tokio::select! {
        _ = ct.cancelled() => {}
        _ = tokio::io::copy_bidirectional(&mut stream, &mut upstream) => {}
    }
}

fn query_param(query: Option<&str>, key: &str) -> Option<String> {
    let q = query?;
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key && !v.is_empty() {
                return Some(v.to_string());
            }
        }
    }
    None
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn sanitize_gate_redirect_path(raw_path: &str) -> String {
    let trimmed = raw_path.trim();
    if !trimmed.starts_with('/')
        || trimmed.starts_with("//")
        || trimmed.starts_with("/\\")
        || trimmed.contains('\\')
        || trimmed.chars().any(|c| c.is_control())
    {
        "/".to_string()
    } else {
        trimmed.to_string()
    }
}

fn render_login_html(err_msg: Option<&str>) -> Response {
    let err_html = err_msg
        .map(|m| {
            format!(
                "<p style='color:#f87171;font-size:13px;margin:8px 0'>{}</p>",
                escape_html(m)
            )
        })
        .unwrap_or_default();
    let html = format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>智枢安全访问验证</title>
<style>
body{{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;background:#0f141d;color:#f1f5f9;font-family:system-ui,-apple-system,sans-serif;padding:20px}}
.card{{width:100%;max-width:340px;background:#171e2b;border:1px solid #2b3549;border-radius:16px;padding:24px;box-sizing:border-box;text-align:center}}
h2{{margin:0 0 8px;font-size:18px}}
p{{margin:0 0 16px;font-size:13px;color:#94a3b8;line-height:1.5}}
input{{width:100%;box-sizing:border-box;padding:12px;border-radius:10px;border:1px solid #334155;background:#0f141d;color:#fff;font-size:18px;text-align:center;letter-spacing:4px;margin-bottom:12px}}
button{{width:100%;padding:12px;border:none;border-radius:10px;background:#38bdf8;color:#082f49;font-weight:700;font-size:15px;cursor:pointer}}
</style></head><body><div class="card">
<h2><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" style="vertical-align:-3px;margin-right:6px"><rect x="4" y="11" width="16" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/></svg>智枢安全保护</h2>
<p>当前电脑软件没有自带密码，智枢已自动上锁。<br>请输入电脑端显示的访问口令（或重扫桌面二维码）：</p>
{}<form method="POST" action="/__lingo_gate_login"><input name="pin" type="password" inputmode="numeric" placeholder="输入访问口令" autocomplete="off" required><button type="submit">验证并进入</button></form>
</div></body></html>"#,
        err_html
    );
    (StatusCode::UNAUTHORIZED, Html(html)).into_response()
}

fn issue_auth_redirect(state: &GateRuntimeState, location: &str) -> Response {
    let safe_location = sanitize_gate_redirect_path(location);
    let exp = now_unix_secs().saturating_add(8 * 3600);
    let cookie_val = sign_session_cookie(&state.hmac_key, exp);
    let set_cookie = format!(
        "lingo_gate_sess={}; HttpOnly; SameSite=Lax; Path=/; Max-Age=28800",
        cookie_val
    );
    let mut resp = Response::builder()
        .status(StatusCode::FOUND)
        .header(header::LOCATION, safe_location)
        .body(Body::empty())
        .unwrap_or_else(|_| StatusCode::FOUND.into_response());
    if let Ok(hv) = HeaderValue::from_str(&set_cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, hv);
    }
    resp
}

async fn gate_proxy_handler(State(state): State<Arc<GateRuntimeState>>, req: Request) -> Response {
    let method = req.method().clone();
    let uri = req.uri().clone();
    let path = uri.path().to_string();

    if method == axum::http::Method::POST && path == "/__lingo_gate_login" {
        let Ok(bytes) = axum::body::to_bytes(req.into_body(), 4096).await else {
            return render_login_html(Some("输入无效，请重试"));
        };
        let body_str = String::from_utf8_lossy(&bytes);
        let pin_raw = query_param(Some(&body_str), "pin").unwrap_or_default();
        let pin = decode_form_urlencoded(&pin_raw).trim().to_string();

        let now = now_unix_secs();
        {
            let mut fails = state.pin_failures.lock().unwrap_or_else(|p| p.into_inner());
            let list = fails.entry("global".to_string()).or_default();
            list.retain(|t| now.saturating_sub(*t) < 60);
            if list.len() >= 6 {
                return render_login_html(Some("口令连续输错次数过多，请 1 分钟后再试"));
            }
            if !ct_eq(&pin, &state.pin) {
                list.push(now);
                return render_login_html(Some("口令不对，请对照电脑屏幕重新输入"));
            }
            list.clear();
        }
        return issue_auth_redirect(&state, "/");
    }

    if let Some(ticket) = query_param(uri.query(), "ticket") {
        let valid = {
            let now = now_unix_secs();
            let mut map = state.active_tickets.lock().unwrap_or_else(|p| p.into_inner());
            map.retain(|_, exp| *exp > now);
            map.get(&ticket).is_some_and(|exp| *exp > now)
        };
        if valid {
            return issue_auth_redirect(&state, &path);
        }
    }

    let authed = extract_cookie_session(req.headers())
        .is_some_and(|c| verify_session_cookie(&state.hmac_key, &c));
    if !authed {
        return render_login_html(None);
    }

    let path_q = uri.path_and_query().map(|pq| pq.as_str()).unwrap_or("/");
    let upstream_url = format!("http://127.0.0.1:{}{}", state.target_port, path_q);
    let req_method = reqwest::Method::from_bytes(method.as_str().as_bytes())
        .unwrap_or(reqwest::Method::GET);

    let (parts, body) = req.into_parts();
    let body_bytes = match axum::body::to_bytes(body, 16 * 1024 * 1024).await {
        Ok(b) => b,
        Err(_) => return (StatusCode::PAYLOAD_TOO_LARGE, "request too large").into_response(),
    };

    let mut builder = state
        .upstream_client
        .request(req_method, &upstream_url)
        .body(body_bytes);

    let conn_tokens: Vec<String> = parts
        .headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(','))
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();

    for (name, val) in parts.headers.iter() {
        let lower = name.as_str().to_ascii_lowercase();
        if lingo_core::net_hygiene::should_strip_gatekeeper_request_header(&lower, &conn_tokens) {
            continue;
        }
        if lower == "cookie" {
            if let Ok(raw) = val.to_str() {
                let kept: Vec<&str> = raw
                    .split(';')
                    .map(str::trim)
                    .filter(|p| !p.is_empty() && !p.starts_with("lingo_gate_sess="))
                    .collect();
                if !kept.is_empty() {
                    builder = builder.header("cookie", kept.join("; "));
                }
            }
            continue;
        }
        if let Ok(rname) = reqwest::header::HeaderName::from_bytes(name.as_str().as_bytes()) {
            if let Ok(rval) = reqwest::header::HeaderValue::from_bytes(val.as_bytes()) {
                builder = builder.header(rname, rval);
            }
        }
    }

    match builder.send().await {
        Ok(up) => {
            let status = StatusCode::from_u16(up.status().as_u16())
                .unwrap_or(StatusCode::BAD_GATEWAY);
            let mut out = Response::builder().status(status);
            for (k, v) in up.headers().iter() {
                let lower = k.as_str().to_ascii_lowercase();
                if matches!(
                    lower.as_str(),
                    "transfer-encoding"
                        | "connection"
                        | "keep-alive"
                        | "proxy-connection"
                        | "te"
                        | "trailer"
                        | "trailers"
                        | "upgrade"
                ) {
                    continue;
                }
                if let (Ok(hn), Ok(hv)) = (
                    HeaderName::from_bytes(k.as_str().as_bytes()),
                    HeaderValue::from_bytes(v.as_bytes()),
                ) {
                    out = out.header(hn, hv);
                }
            }
            let stream = up.bytes_stream();
            out.body(Body::from_stream(stream))
                .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
        }
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            Html(format!(
                "<h3>本地软件暂时未响应</h3><p style='color:#64748b'>{}（请检查电脑上该软件是否已启动）</p>",
                escape_html(&e.to_string())
            )),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_clash_fake_ip_and_virtual_adapters() {
        assert!(!is_valid_lan_ipv4(Ipv4Addr::new(198, 18, 0, 1)));
        assert!(!is_valid_lan_ipv4(Ipv4Addr::new(100, 64, 1, 2)));
        assert!(!is_valid_lan_ipv4(Ipv4Addr::new(169, 254, 10, 5)));
        assert!(!is_valid_lan_ipv4(Ipv4Addr::new(127, 0, 0, 1)));
        assert!(is_valid_lan_ipv4(Ipv4Addr::new(192, 168, 1, 10)));
        assert!(is_valid_lan_ipv4(Ipv4Addr::new(10, 0, 0, 8)));

        assert!(is_virtual_adapter_name("Clash Meta Tunnel"));
        assert!(is_virtual_adapter_name("Tailscale Tunnel"));
        assert!(is_virtual_adapter_name("VMware Network Adapter VMnet8"));
        assert!(!is_virtual_adapter_name("WLAN"));
    }

    #[tokio::test]
    async fn gatekeeper_blocks_unauthed_and_proxies_after_ticket_cookie() {
        let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_port = up_listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let app = Router::new().route(
                "/hello",
                axum::routing::get(|| async { "secret_upstream_ok" }),
            );
            let _ = axum::serve(up_listener, app).await;
        });

        let mgr = LanGatekeeperManager::default();
        let info = mgr
            .start_gate("test-app", up_port, Some("246810"))
            .await
            .unwrap();

        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();

        // 1. Direct unauthenticated hit gets 401 login page instead of upstream
        let unauth = client
            .get(format!("{}/hello", info.local_gate_url))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);
        assert!(unauth.text().await.unwrap().contains("智枢安全保护"));

        // 2. Scan ticket issues 302 + HttpOnly cookie session
        let ticket_res = client
            .get(format!("{}/hello?ticket={}", info.local_gate_url, info.ticket))
            .send()
            .await
            .unwrap();
        assert_eq!(ticket_res.status(), reqwest::StatusCode::FOUND);
        let cookie_kv = ticket_res
            .headers()
            .get(reqwest::header::SET_COOKIE)
            .expect("missing Set-Cookie header")
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();

        // 3. Follow-up request with session cookie reaches upstream
        let authed = client
            .get(format!("{}/hello", info.local_gate_url))
            .header(reqwest::header::COOKIE, &cookie_kv)
            .send()
            .await
            .unwrap();
        assert_eq!(authed.status(), reqwest::StatusCode::OK);
        assert_eq!(authed.text().await.unwrap(), "secret_upstream_ok");

        // 4. Open-redirect defense: //evil.com and /\evil.com collapse to "/" while /hello stays "/hello"
        let open_redir = client
            .get(format!("{}//evil.com/?ticket={}", info.local_gate_url, info.ticket))
            .send()
            .await
            .unwrap();
        assert_eq!(open_redir.status(), reqwest::StatusCode::FOUND);
        assert_eq!(
            open_redir
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok()),
            Some("/")
        );
        assert_eq!(sanitize_gate_redirect_path("//evil.com"), "/");
        assert_eq!(sanitize_gate_redirect_path("/\\evil.com"), "/");
        assert_eq!(sanitize_gate_redirect_path("/chat/room"), "/chat/room");
        assert_eq!(
            escape_html("<script>\"a\"&'b'</script>"),
            "&lt;script&gt;&quot;a&quot;&amp;&#39;b&#39;&lt;/script&gt;"
        );

        // 5. ensure_gate reuses existing gate_port & stop_gate clears it
        let reused = mgr
            .ensure_gate("test-app", up_port, Some("246810"))
            .await
            .unwrap();
        assert_eq!(reused.gate_port, info.gate_port);
        assert_eq!(mgr.get_gate_port("test-app").await, Some(info.gate_port));
        mgr.stop_gate("test-app").await;
        assert_eq!(mgr.get_gate_port("test-app").await, None);

        mgr.stop_all().await;
    }

    #[tokio::test]
    async fn shared_gate_preserves_port_across_tunnel_and_lan_with_fresh_ticket_and_refcount() {
        let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_port = up_listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let app = Router::new().route("/ping", axum::routing::get(|| async { "pong" }));
            let _ = axum::serve(up_listener, app).await;
        });

        let mgr = LanGatekeeperManager::default();
        let tunnel_info = mgr
            .acquire_gate("svc-shared", GateConsumer::Tunnel, up_port, Some("135790"))
            .await
            .unwrap();
        let lan_info = mgr
            .acquire_gate("svc-shared", GateConsumer::Lan, up_port, Some("135790"))
            .await
            .unwrap();
        assert_eq!(lan_info.gate_port, tunnel_info.gate_port);
        assert_ne!(lan_info.ticket, tunnel_info.ticket);

        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let resp = client
            .get(format!("{}/ping?ticket={}", lan_info.local_gate_url, lan_info.ticket))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::FOUND);

        // Releasing Lan keeps Tunnel consumer alive on the same port
        mgr.release_gate("svc-shared", GateConsumer::Lan).await;
        assert_eq!(mgr.get_gate_port("svc-shared").await, Some(tunnel_info.gate_port));

        // Releasing final Tunnel consumer shuts down the gate cleanly
        mgr.release_gate("svc-shared", GateConsumer::Tunnel).await;
        assert_eq!(mgr.get_gate_port("svc-shared").await, None);
    }

    #[tokio::test]
    async fn concurrent_acquire_gate_shares_single_port_without_orphan() {
        let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_port = up_listener.local_addr().unwrap().port();
        let mgr = LanGatekeeperManager::default();

        let (a, b, c) = tokio::join!(
            mgr.acquire_gate("svc-race", GateConsumer::Tunnel, up_port, Some("246810")),
            mgr.acquire_gate("svc-race", GateConsumer::Lan, up_port, Some("246810")),
            mgr.acquire_gate("svc-race", GateConsumer::Lan, up_port, Some("246810")),
        );
        let p_a = a.unwrap().gate_port;
        let p_b = b.unwrap().gate_port;
        let p_c = c.unwrap().gate_port;
        assert_eq!(p_a, p_b);
        assert_eq!(p_b, p_c);
        assert_eq!(mgr.list_gates().await.len(), 1);
        mgr.stop_all().await;
        drop(up_listener);
    }

    #[tokio::test]
    async fn login_form_decodes_percent_encoded_special_chars_and_authenticates() {
        let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_port = up_listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let app = Router::new().route("/ok", axum::routing::get(|| async { "ok" }));
            let _ = axum::serve(up_listener, app).await;
        });

        let mgr = LanGatekeeperManager::default();
        let info = mgr
            .start_gate("test-percent-pin", up_port, Some("a+b&c%12"))
            .await
            .unwrap();

        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();

        let login_res = client
            .post(format!("{}/__lingo_gate_login", info.local_gate_url))
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body("pin=a%2Bb%26c%2512")
            .send()
            .await
            .unwrap();
        assert_eq!(login_res.status(), reqwest::StatusCode::FOUND);
        assert!(login_res.headers().contains_key(reqwest::header::SET_COOKIE));

        assert_eq!(decode_form_urlencoded("a%2Bb%26c%2512+ok"), "a+b&c%12 ok");
        mgr.stop_all().await;
    }

    #[tokio::test]
    async fn gatekeeper_proxies_websocket_upgrade_bidirectionally_when_authenticated() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let up_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_port = up_listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = up_listener.accept().await {
                let mut buf = vec![0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req_str = String::from_utf8_lossy(&buf[..n]);
                assert!(req_str.contains(&format!("127.0.0.1:{}", up_port)));
                assert!(!req_str.contains("lingo_gate_sess="));
                assert!(req_str.contains("other=keep"));
                let _ = sock
                    .write_all(
                        b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
                    )
                    .await;
                let mut echo = [0u8; 64];
                if let Ok(m) = sock.read(&mut echo).await {
                    let _ = sock.write_all(&echo[..m]).await;
                }
            }
        });

        let mgr = LanGatekeeperManager::default();
        let info = mgr
            .start_gate("test-ws", up_port, Some("246810"))
            .await
            .unwrap();

        // 1. Unauthenticated WebSocket upgrade must be rejected with 401
        let mut unauth_ws = tokio::net::TcpStream::connect(("127.0.0.1", info.gate_port))
            .await
            .unwrap();
        unauth_ws
            .write_all(
                b"GET /ws HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
            )
            .await
            .unwrap();
        let mut unauth_resp = vec![0u8; 512];
        let n = unauth_ws.read(&mut unauth_resp).await.unwrap();
        assert!(String::from_utf8_lossy(&unauth_resp[..n]).starts_with("HTTP/1.1 401"));

        // 2. Obtain valid session cookie via ticket
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let ticket_res = client
            .get(format!("{}/?ticket={}", info.local_gate_url, info.ticket))
            .send()
            .await
            .unwrap();
        let cookie_kv = ticket_res
            .headers()
            .get(reqwest::header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();

        // 3. Authenticated WebSocket upgrade tunnels bidirectionally
        let mut ws = tokio::net::TcpStream::connect(("127.0.0.1", info.gate_port))
            .await
            .unwrap();
        let handshake = format!(
            "GET /ws HTTP/1.1\r\nHost: lan.local:{}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nCookie: {}; other=keep\r\n\r\n",
            info.gate_port, cookie_kv
        );
        ws.write_all(handshake.as_bytes()).await.unwrap();
        let mut resp_buf = vec![0u8; 512];
        let n = ws.read(&mut resp_buf).await.unwrap();
        let resp_head = String::from_utf8_lossy(&resp_buf[..n]);
        assert!(resp_head.starts_with("HTTP/1.1 101"), "unexpected ws response: {}", resp_head);

        ws.write_all(b"ping_ws_payload").await.unwrap();
        let mut echo_buf = vec![0u8; 64];
        let m = ws.read(&mut echo_buf).await.unwrap();
        assert_eq!(&echo_buf[..m], b"ping_ws_payload");

        mgr.stop_all().await;
    }
}
