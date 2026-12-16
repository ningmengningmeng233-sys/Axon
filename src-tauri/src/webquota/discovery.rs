use crate::config::WebQuotaConfig;
use crate::webquota::relay::constant_time_str_eq;
pub use crate::webquota::StackPlan;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::time::Duration;

const DEFAULT_RELAY_HEALTH_URL: &str = "http://127.0.0.1:8084/_relay/health";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalRelayIdentity {
    pub relay_base: String,
    pub version: Option<String>,
    pub protocol: Option<u32>,
    pub instance_id: Option<String>,
    pub capabilities: Vec<String>,
    pub context_length: u64,
    pub pairing_verified: bool,
}

#[cfg(windows)]
fn ensure_winsock_initialized() -> Result<(), String> {
    use std::sync::OnceLock;
    use windows::Win32::Networking::WinSock::{WSAStartup, WSADATA};

    static INIT: OnceLock<Result<(), String>> = OnceLock::new();
    INIT.get_or_init(|| {
        let mut data = WSADATA::default();
        let rc = unsafe { WSAStartup(0x0202, &mut data) };
        if rc == 0 {
            Ok(())
        } else {
            Err(format!("WSAStartup 失败: 错误码 {}", rc))
        }
    })
    .clone()
}

/// Binds a `127.0.0.1:<port>` TCP listener with `SO_EXCLUSIVEADDRUSE` on Windows
/// (preventing port hijacking / dual-bind) and without `SO_REUSEADDR` on Unix.
pub fn bind_exclusive_loopback(port: u16) -> Result<TcpListener, String> {
    #[cfg(windows)]
    {
        use std::os::windows::io::FromRawSocket;
        use windows::Win32::Networking::WinSock::{
            bind, closesocket, getsockname, listen, setsockopt, socket, WSAGetLastError,
            AF_INET, IN_ADDR, IN_ADDR_0, IPPROTO_TCP, SOCKADDR, SOCKADDR_IN, SOCKET,
            SOCKET_ERROR, SOCK_STREAM, SOL_SOCKET, SO_EXCLUSIVEADDRUSE,
        };

        ensure_winsock_initialized()?;
        let sock: SOCKET = unsafe { socket(AF_INET.0 as i32, SOCK_STREAM, IPPROTO_TCP.0) }
            .map_err(|e| format!("创建独占回环套接字失败: {}", e))?;

        let exclusive: i32 = 1;
        let opt_bytes = exclusive.to_ne_bytes();
        let rc_opt = unsafe {
            setsockopt(
                sock,
                SOL_SOCKET,
                SO_EXCLUSIVEADDRUSE,
                Some(&opt_bytes),
            )
        };
        if rc_opt == SOCKET_ERROR {
            let err = unsafe { WSAGetLastError() };
            unsafe {
                let _ = closesocket(sock);
            }
            return Err(format!("设置 SO_EXCLUSIVEADDRUSE 失败: WSA {}", err.0));
        }

        let mut addr = SOCKADDR_IN::default();
        addr.sin_family = AF_INET;
        addr.sin_port = port.to_be();
        addr.sin_addr = IN_ADDR {
            S_un: IN_ADDR_0 {
                S_addr: u32::from_ne_bytes([127, 0, 0, 1]),
            },
        };

        let rc_bind = unsafe {
            bind(
                sock,
                (&addr as *const SOCKADDR_IN).cast::<SOCKADDR>(),
                std::mem::size_of::<SOCKADDR_IN>() as i32,
            )
        };
        if rc_bind == SOCKET_ERROR {
            let err = unsafe { WSAGetLastError() };
            unsafe {
                let _ = closesocket(sock);
            }
            return Err(format!(
                "独占绑定 127.0.0.1:{} 失败: WSA {}",
                port, err.0
            ));
        }

        let rc_listen = unsafe { listen(sock, 128) };
        if rc_listen == SOCKET_ERROR {
            let err = unsafe { WSAGetLastError() };
            unsafe {
                let _ = closesocket(sock);
            }
            return Err(format!(
                "监听 127.0.0.1:{} 失败: WSA {}",
                port, err.0
            ));
        }

        // Verify local addr is readable before handing ownership to TcpListener.
        let mut out_addr = SOCKADDR_IN::default();
        let mut out_len = std::mem::size_of::<SOCKADDR_IN>() as i32;
        let _ = unsafe {
            getsockname(
                sock,
                (&mut out_addr as *mut SOCKADDR_IN).cast::<SOCKADDR>(),
                &mut out_len,
            )
        };

        let listener = unsafe { TcpListener::from_raw_socket(sock.0 as u64) };
        Ok(listener)
    }

    #[cfg(not(windows))]
    {
        let listener = TcpListener::bind(("127.0.0.1", port))
            .map_err(|e| format!("绑定 127.0.0.1:{} 失败: {}", port, e))?;
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            let zero: libc::c_int = 0;
            unsafe {
                let _ = libc::setsockopt(
                    listener.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_REUSEADDR,
                    (&zero as *const libc::c_int).cast(),
                    std::mem::size_of::<libc::c_int>() as libc::socklen_t,
                );
            }
        }
        Ok(listener)
    }
}

pub fn bind_exclusive_tokio(port: u16) -> Result<tokio::net::TcpListener, String> {
    let std_listener = bind_exclusive_loopback(port)?;
    std_listener
        .set_nonblocking(true)
        .map_err(|e| format!("设置非阻塞监听失败: {}", e))?;
    tokio::net::TcpListener::from_std(std_listener)
        .map_err(|e| format!("转换异步监听套接字失败: {}", e))
}

pub fn port_is_free(port: u16) -> bool {
    if port == 0 {
        return false;
    }
    if bind_exclusive_loopback(port).is_err() {
        return false;
    }
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    TcpStream::connect_timeout(&addr, Duration::from_millis(60)).is_err()
}

pub fn allocate_free_port(start: u16, exclude: &[u16]) -> Option<u16> {
    if start == 0 {
        return None;
    }
    for offset in 0u16..=32 {
        let Some(port) = start.checked_add(offset) else {
            break;
        };
        if port == 8083 || port == 8084 || exclude.contains(&port) {
            continue;
        }
        if port_is_free(port) {
            return Some(port);
        }
    }
    None
}

/// Allocates a local compat relay port that explicitly avoids 8083/8084.
pub fn allocate_compat_relay_port(preferred: u16) -> u16 {
    let start = if preferred == 0 || preferred == 8083 || preferred == 8084 {
        18084
    } else {
        preferred
    };
    if let Some(port) = allocate_free_port(start, &[]) {
        return port;
    }
    if let Ok(listener) = bind_exclusive_loopback(0) {
        if let Ok(addr) = listener.local_addr() {
            let p = addr.port();
            if p != 8083 && p != 8084 {
                return p;
            }
        }
    }
    18084
}

fn relay_base_from_health_url(health_url: &str) -> String {
    if let Ok(parsed) = reqwest::Url::parse(health_url) {
        if let Some(host) = parsed.host_str() {
            return match parsed.port() {
                Some(port) => format!("{}://{}:{}", parsed.scheme(), host, port),
                None => format!("{}://{}", parsed.scheme(), host),
            };
        }
    }
    health_url
        .trim_end_matches("/_relay/health")
        .trim_end_matches('/')
        .to_string()
}

pub async fn probe_relay_identity(
    health_url: &str,
    expected_pairing_proof: Option<&str>,
    require_strict_identity: bool,
) -> Option<ExternalRelayIdentity> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_millis(800))
        .timeout(Duration::from_millis(800))
        .build()
        .ok()?;
    let resp = client.get(health_url).send().await.ok()?;
    if resp.status() != reqwest::StatusCode::OK {
        return None;
    }
    let val = crate::crypto_util::read_json_value(resp).await.ok()?;
    let obj = val.as_object()?;
    if obj.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        return None;
    }

    let protocol = obj
        .get("protocol")
        .or_else(|| obj.get("schema"))
        .and_then(|v| v.as_u64())
        .and_then(|n| u32::try_from(n).ok());
    if let Some(proto) = protocol {
        if proto != 1 {
            return None;
        }
    }

    let version = obj
        .get("version")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let instance_id = obj
        .get("instance_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let capabilities: Vec<String> = obj
        .get("capabilities")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(str::trim).filter(|s| !s.is_empty()))
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default();
    let context_length = obj
        .get("context_length")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);

    // Reject unrelated 200 {"ok": true} endpoints that carry neither webquota context_length
    // nor webquota capabilities/protocol identity.
    if context_length == 0 && (protocol.is_none() || capabilities.is_empty()) {
        return None;
    }

    if require_strict_identity {
        if version.is_none() || protocol != Some(1) || instance_id.is_none() || capabilities.is_empty() {
            return None;
        }
    }

    let pairing_verified = match expected_pairing_proof {
        Some(expected) => {
            let provided = obj
                .get("pairing_proof")
                .or_else(|| obj.get("owner_proof"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or("");
            if !constant_time_str_eq(expected.trim(), provided) {
                return None;
            }
            true
        }
        None => false,
    };

    Some(ExternalRelayIdentity {
        relay_base: relay_base_from_health_url(health_url),
        version,
        protocol,
        instance_id,
        capabilities,
        context_length,
        pairing_verified,
    })
}

async fn probe_relay_health(health_url: &str) -> bool {
    probe_relay_identity(health_url, None, false)
        .await
        .is_some()
}

pub async fn plan_attached_stack(
    cfg: &WebQuotaConfig,
    health_url: &str,
    expected_pairing_proof: &str,
) -> Option<ExternalRelayIdentity> {
    if !cfg.reuse_existing {
        return None;
    }
    probe_relay_identity(health_url, Some(expected_pairing_proof), true).await
}

pub async fn plan_stack_with_health_url(cfg: &WebQuotaConfig, health_url: &str) -> StackPlan {
    if cfg.reuse_existing && probe_relay_health(health_url).await {
        return StackPlan::ReuseExternalRelay {
            relay_base: relay_base_from_health_url(health_url),
        };
    }

    let gw_start = if cfg.gateway_port == 0 {
        18083
    } else {
        cfg.gateway_port
    };
    let gateway_port = allocate_free_port(gw_start, &[]).unwrap_or_else(|| {
        allocate_free_port(18083, &[]).unwrap_or_else(|| allocate_compat_relay_port(18083))
    });

    let relay_start = if cfg.relay_port == 0 {
        18084
    } else {
        cfg.relay_port
    };
    let relay_port = allocate_free_port(relay_start, &[gateway_port]).unwrap_or_else(|| {
        allocate_free_port(18084, &[gateway_port]).unwrap_or_else(|| {
            let p = allocate_compat_relay_port(18085);
            if p == gateway_port {
                allocate_compat_relay_port(p.saturating_add(1))
            } else {
                p
            }
        })
    });

    StackPlan::OwnGateway {
        gateway_port,
        relay_port,
    }
}

pub async fn plan_stack(cfg: &WebQuotaConfig) -> StackPlan {
    plan_stack_with_health_url(cfg, DEFAULT_RELAY_HEALTH_URL).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::WebQuotaConfig;
    use axum::{http::StatusCode, routing::get, Json, Router};

    #[tokio::test]
    async fn discovery_reuses_healthy_external_relay() {
        let app = Router::new().route(
            "/_relay/health",
            get(|| async { Json(serde_json::json!({"ok": true, "context_length": 1_000_000})) }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let cfg = WebQuotaConfig::default();
        let health_url = format!("http://{}/_relay/health", addr);
        let plan = plan_stack_with_health_url(&cfg, &health_url).await;
        assert_eq!(
            plan,
            StackPlan::ReuseExternalRelay {
                relay_base: format!("http://{}", addr),
            }
        );
        srv.abort();
    }

    #[tokio::test]
    async fn discovery_rejects_fake_200_health_and_verifies_attached_proof() {
        // Fake 200 {"ok": true} without webquota identity/context_length
        let fake_app = Router::new().route(
            "/_relay/health",
            get(|| async { Json(serde_json::json!({"ok": true})) }),
        );
        let fake_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fake_addr = fake_listener.local_addr().unwrap();
        let fake_srv = tokio::spawn(async move {
            let _ = axum::serve(fake_listener, fake_app).await;
        });

        let cfg = WebQuotaConfig::default();
        let fake_url = format!("http://{}/_relay/health", fake_addr);
        let plan = plan_stack_with_health_url(&cfg, &fake_url).await;
        assert!(
            matches!(plan, StackPlan::OwnGateway { .. }),
            "unrelated 200 {{ok:true}} must NOT be treated as external relay: {:?}",
            plan
        );
        fake_srv.abort();

        // Strict attached identity verification with pairing proof
        let attached_app = Router::new().route(
            "/_relay/health",
            get(|| async {
                Json(serde_json::json!({
                    "ok": true,
                    "protocol": 1,
                    "version": "2.2.0",
                    "instance_id": "ext-main",
                    "capabilities": ["openai_chat", "mcp"],
                    "context_length": 1_000_000,
                    "pairing_proof": "local-proof-xyz"
                }))
            }),
        );
        let att_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let att_addr = att_listener.local_addr().unwrap();
        let att_srv = tokio::spawn(async move {
            let _ = axum::serve(att_listener, attached_app).await;
        });

        let att_url = format!("http://{}/_relay/health", att_addr);
        assert!(
            plan_attached_stack(&cfg, &att_url, "wrong-proof").await.is_none(),
            "mismatched pairing proof must be rejected"
        );
        let verified = plan_attached_stack(&cfg, &att_url, "local-proof-xyz")
            .await
            .expect("valid attached proof must verify");
        assert!(verified.pairing_verified);
        assert_eq!(verified.instance_id.as_deref(), Some("ext-main"));
        assert_eq!(verified.protocol, Some(1));
        att_srv.abort();
    }

    #[test]
    fn exclusive_loopback_bind_blocks_duplicate_bind_and_supports_ephemeral() {
        let l1 = bind_exclusive_loopback(0).expect("ephemeral exclusive bind");
        let port = l1.local_addr().unwrap().port();
        assert!(port > 0);
        assert!(
            bind_exclusive_loopback(port).is_err(),
            "second exclusive bind on occupied port {} must fail",
            port
        );
        drop(l1);
        let l2 = bind_exclusive_loopback(port).expect("rebind after drop succeeds");
        drop(l2);
    }

    #[tokio::test]
    async fn discovery_does_not_reuse_unhealthy_relay() {
        let app = Router::new().route(
            "/_relay/health",
            get(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "unhealthy") }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let cfg = WebQuotaConfig::default();
        let health_url = format!("http://{}/_relay/health", addr);
        let plan = plan_stack_with_health_url(&cfg, &health_url).await;
        match plan {
            StackPlan::OwnGateway {
                gateway_port,
                relay_port,
            } => {
                assert_ne!(gateway_port, 8083);
                assert_ne!(gateway_port, 8084);
                assert_ne!(relay_port, 8083);
                assert_ne!(relay_port, 8084);
                assert_ne!(gateway_port, relay_port);
            }
            other => panic!("expected OwnGateway, got {:?}", other),
        }
        srv.abort();
    }

    #[tokio::test]
    async fn discovery_skips_occupied_ports() {
        let mut listeners = Vec::new();
        let base_port = loop {
            let l = bind_exclusive_loopback(0).unwrap();
            let p = l.local_addr().unwrap().port();
            listeners.push(l);
            if (p < 65000 && p != 8083 && p != 8084) || listeners.len() >= 8 {
                break p;
            }
        };

        let cfg = WebQuotaConfig {
            reuse_existing: false,
            gateway_port: base_port,
            relay_port: base_port,
            ..Default::default()
        };
        let plan = plan_stack(&cfg).await;
        drop(listeners);
        match plan {
            StackPlan::OwnGateway {
                gateway_port,
                relay_port,
            } => {
                assert_ne!(gateway_port, base_port);
                assert_ne!(relay_port, base_port);
                assert_ne!(gateway_port, relay_port);
                assert_ne!(gateway_port, 8083);
                assert_ne!(gateway_port, 8084);
                assert_ne!(relay_port, 8083);
                assert_ne!(relay_port, 8084);
            }
            other => panic!("expected OwnGateway, got {:?}", other),
        }

        // Also explicitly verify 8083/8084 are skipped even if requested in config.
        let reserved_cfg = WebQuotaConfig {
            reuse_existing: false,
            gateway_port: 8083,
            relay_port: 8084,
            ..Default::default()
        };
        match plan_stack(&reserved_cfg).await {
            StackPlan::OwnGateway {
                gateway_port,
                relay_port,
            } => {
                assert!(gateway_port >= 8085);
                assert!(relay_port >= 8085);
                assert_ne!(gateway_port, relay_port);
            }
            other => panic!("expected OwnGateway, got {:?}", other),
        }
    }
}
