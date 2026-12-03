use crate::AppError;
use axum::{
    body::Body,
    extract::{Request, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::any,
    Router,
};
use rand::Rng;
use ring::hmac;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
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

struct GateHandle {
    info: GateInfo,
    ct: CancellationToken,
    task: JoinHandle<()>,
}

#[derive(Clone, Default)]
pub struct LanGatekeeperManager {
    gates: Arc<AsyncMutex<HashMap<String, GateHandle>>>,
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn gen_random_pin() -> String {
    let n: u32 = rand::rngs::OsRng.gen_range(100_000..1_000_000);
    format!("{:06}", n)
}

fn gen_ticket_token() -> String {
    let mut buf = [0u8; 16];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut buf);
    hex::encode(buf)
}

fn ct_eq(a: &str, b: &str) -> bool {
    let ha = sha256_digest(a.as_bytes());
    let hb = sha256_digest(b.as_bytes());
    bool::from(ha.ct_eq(&hb))
}

fn sha256_digest(bytes: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let d = Sha256::digest(bytes);
    let mut out = [0u8; 32];
    out.copy_from_slice(&d);
    out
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
        if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0") {
            if sock.connect("192.168.0.1:80").is_ok() {
                if let Ok(SocketAddr::V4(v4)) = sock.local_addr() {
                    if is_valid_lan_ipv4(*v4.ip()) {
                        return vec![v4.ip().to_string()];
                    }
                }
            }
        }
        Vec::new()
    }
}

impl LanGatekeeperManager {
    pub async fn start_gate(
        &self,
        service_id: &str,
        target_port: u16,
        custom_pin: Option<&str>,
    ) -> Result<GateInfo, AppError> {
        if target_port == 0 {
            return Err(AppError::Config("该软件未配置本地端口，无法开启安全代理".into()));
        }
        self.stop_gate(service_id).await;

        let listener = TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0))
            .await
            .map_err(|e| AppError::Tunnel(format!("启动局域网安全网关失败: {}", e)))?;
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
        rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut key_bytes);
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
            .with_state(runtime);

        let ct = CancellationToken::new();
        let ct_bg = ct.clone();
        let task = tokio::spawn(async move {
            let server = axum::serve(listener, app).with_graceful_shutdown(async move {
                ct_bg.cancelled().await;
            });
            let _ = server.await;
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

        let mut guard = self.gates.lock().await;
        guard.insert(
            service_id.to_string(),
            GateHandle {
                info: info.clone(),
                ct,
                task,
            },
        );
        Ok(info)
    }

    pub async fn stop_gate(&self, service_id: &str) {
        let handle = {
            let mut guard = self.gates.lock().await;
            guard.remove(service_id)
        };
        if let Some(h) = handle {
            h.ct.cancel();
            let _ = tokio::time::timeout(Duration::from_secs(2), h.task).await;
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
    format!("{}.{}", payload, hex::encode(tag.as_ref()))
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
    let Ok(sig_bytes) = hex::decode(sig_hex.trim()) else {
        return false;
    };
    hmac::verify(key, exp_str.as_bytes(), &sig_bytes).is_ok()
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

fn render_login_html(err_msg: Option<&str>) -> Response {
    let err_html = err_msg
        .map(|m| format!("<p style='color:#f87171;font-size:13px;margin:8px 0'>{}</p>", m))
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
<h2>🔒 智枢安全保护</h2>
<p>当前电脑软件没有自带密码，智枢已自动上锁。<br>请输入电脑端显示的访问口令（或重扫桌面二维码）：</p>
{}<form method="POST" action="/__lingo_gate_login"><input name="pin" type="password" inputmode="numeric" placeholder="输入访问口令" autocomplete="off" required><button type="submit">验证并进入</button></form>
</div></body></html>"#,
        err_html
    );
    (StatusCode::UNAUTHORIZED, Html(html)).into_response()
}

fn issue_auth_redirect(state: &GateRuntimeState, location: &str) -> Response {
    let exp = now_unix_secs().saturating_add(8 * 3600);
    let cookie_val = sign_session_cookie(&state.hmac_key, exp);
    let set_cookie = format!(
        "lingo_gate_sess={}; HttpOnly; SameSite=Lax; Path=/; Max-Age=28800",
        cookie_val
    );
    let mut resp = Response::builder()
        .status(StatusCode::FOUND)
        .header(header::LOCATION, location)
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
        let pin = pin_raw.replace('+', " ").trim().to_string();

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

    for (name, val) in parts.headers.iter() {
        let lower = name.as_str().to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "host" | "connection" | "content-length" | "transfer-encoding"
        ) {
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
                if matches!(lower.as_str(), "transfer-encoding" | "connection") {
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
                e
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

        mgr.stop_all().await;
    }
}
