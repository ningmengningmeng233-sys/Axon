use crate::config::WebQuotaConfig;
pub use crate::webquota::StackPlan;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::time::Duration;

const DEFAULT_RELAY_HEALTH_URL: &str = "http://127.0.0.1:8084/_relay/health";

pub fn port_is_free(port: u16) -> bool {
    if port == 0 {
        return false;
    }
    if TcpListener::bind(("127.0.0.1", port)).is_err() {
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
    if let Ok(listener) = TcpListener::bind(("127.0.0.1", 0)) {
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

async fn probe_relay_health(health_url: &str) -> bool {
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_millis(800))
        .timeout(Duration::from_millis(800))
        .build()
    else {
        return false;
    };
    let Ok(resp) = client.get(health_url).send().await else {
        return false;
    };
    if resp.status() != reqwest::StatusCode::OK {
        return false;
    }
    let Ok(val) = resp.json::<serde_json::Value>().await else {
        return false;
    };
    val.get("ok").and_then(|v| v.as_bool()) == Some(true)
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
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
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
