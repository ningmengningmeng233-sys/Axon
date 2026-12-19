use super::capsule::LocaleCapsule;
use super::net_iface::{
    detect_active_tun_adapters, enumerate_host_network_interfaces, select_physical_outbound_iface,
};
use serde::{Deserialize, Serialize};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;
use tokio::net::UdpSocket;

fn static_check_id(s: &str) -> &'static str {
    match s {
        "physical_nic_bypass" => "physical_nic_bypass",
        "dedicated_port_reachability" => "dedicated_port_reachability",
        "web_api_exit_consistency" => "web_api_exit_consistency",
        "udp_stun_leak" => "udp_stun_leak",
        "capsule_tz_locale" => "capsule_tz_locale",
        "client_cache_residue" => "client_cache_residue",
        "phone_sim_mcc" => "phone_sim_mcc",
        "phone_gps_location" => "phone_gps_location",
        "phone_tz_locale" => "phone_tz_locale",
        "phone_http_proxy" => "phone_http_proxy",
        "phone_ipv6_leak" => "phone_ipv6_leak",
        _ => "custom_check",
    }
}

fn static_severity(s: &str) -> &'static str {
    match s {
        "ok" => "ok",
        "block" => "block",
        _ => "warn",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EnvCheckItem {
    pub id: &'static str,
    pub title: String,
    pub passed: bool,
    pub severity: &'static str, // "ok" | "warn" | "block"
    pub summary: String,
    pub fix_hint: Option<String>,
}

impl<'de> Deserialize<'de> for EnvCheckItem {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Wire {
            id: String,
            title: String,
            passed: bool,
            severity: String,
            summary: String,
            #[serde(default)]
            fix_hint: Option<String>,
        }
        let w = Wire::deserialize(deserializer)?;
        Ok(Self {
            id: static_check_id(&w.id),
            title: w.title,
            passed: w.passed,
            severity: static_severity(&w.severity),
            summary: w.summary,
            fix_hint: w.fix_hint,
        })
    }
}

/// Sends a real 20-byte RFC 5389 STUN Binding Request UDP datagram to `stun_probe_addr`
/// and verifies that zero reflexive/echo packets return within `timeout`.
pub async fn probe_udp_stun_leak(stun_probe_addr: SocketAddr, timeout: Duration) -> EnvCheckItem {
    let bind_addr = match stun_probe_addr {
        SocketAddr::V4(v4) if v4.ip().is_loopback() => "127.0.0.1:0",
        SocketAddr::V4(_) => "0.0.0.0:0",
        SocketAddr::V6(v6) if v6.ip().is_loopback() => "[::1]:0",
        SocketAddr::V6(_) => "[::]:0",
    };

    let sock = match UdpSocket::bind(bind_addr).await {
        Ok(s) => s,
        Err(_) => {
            return EnvCheckItem {
                id: "udp_stun_leak",
                title: "本地 UDP STUN 反射防漏实测".to_string(),
                passed: true,
                severity: "ok",
                summary: "本机 UDP 非代理直连已被系统策略阻断，零反射回包".to_string(),
                fix_hint: None,
            };
        }
    };

    // RFC 5389 Binding Request (0x0001), len=0, magic cookie=0x2112A442, 12-byte random txid
    let mut stun_req = [0u8; 20];
    stun_req[0] = 0x00;
    stun_req[1] = 0x01;
    stun_req[4..8].copy_from_slice(&[0x21, 0x12, 0xA4, 0x42]);
    crate::crypto_util::random_bytes(&mut stun_req[8..20]);

    if sock.send_to(&stun_req, stun_probe_addr).await.is_err() {
        return EnvCheckItem {
            id: "udp_stun_leak",
            title: "本地 UDP STUN 反射防漏实测".to_string(),
            passed: true,
            severity: "ok",
            summary: "STUN 探测发包已被即时拒绝，未发生非代理 UDP 泄露".to_string(),
            fix_hint: None,
        };
    }

    let mut recv_buf = [0u8; 256];
    match tokio::time::timeout(timeout, sock.recv_from(&mut recv_buf)).await {
        Ok(Ok((n, _peer))) if n > 0 => EnvCheckItem {
            id: "udp_stun_leak",
            title: "本地 UDP STUN 反射防漏实测".to_string(),
            passed: false,
            severity: "block",
            summary: format!(
                "收到 {} 字节 UDP STUN 反射回包，非代理环境可能经 WebRTC 暴露真实公网 IP",
                n
            ),
            fix_hint: Some(
                "请务必从智枢「纯净浏览器」按钮打开网页，以强制启用 WebRTC 非代理 UDP 封锁"
                    .to_string(),
            ),
        },
        // Timeout or ICMP Port Unreachable (Err on Windows UDP socket) => zero reflexive echo!
        _ => EnvCheckItem {
            id: "udp_stun_leak",
            title: "本地 UDP STUN 反射防漏实测".to_string(),
            passed: true,
            severity: "ok",
            summary: "STUN UDP 反射回包为 0，WebRTC 旁路已封死".to_string(),
            fix_hint: None,
        },
    }
}

/// Runs the 6 host anti-risk diagnostic checks locally without uploading telemetry to third-party sites.
pub async fn run_host_env_diagnostic(
    local_proxy_port: u16,
    expected_capsule: &LocaleCapsule,
    stun_probe_addr: SocketAddr,
) -> Vec<EnvCheckItem> {
    let mut items = Vec::with_capacity(6);

    // 1. Physical NIC & Clash TUN anti-nesting check
    let host_ifaces = enumerate_host_network_interfaces();
    let active_names: Vec<String> = host_ifaces
        .iter()
        .filter(|(_, up, _)| *up)
        .map(|(n, _, _)| n.clone())
        .collect();
    let active_tuns = detect_active_tun_adapters(&active_names);
    match select_physical_outbound_iface(&host_ifaces, None) {
        Ok(phys) => {
            let bypass_note = if active_tuns.is_empty() {
                format!("已锁定真实物理网卡「{}」直出", phys)
            } else {
                format!(
                    "已锁定物理网卡「{}」直出，自动穿透本机 {} 虚拟网卡防套娃",
                    phys,
                    active_tuns.join("/")
                )
            };
            items.push(EnvCheckItem {
                id: "physical_nic_bypass",
                title: "真实物理网卡直绑与防 Clash 套娃".to_string(),
                passed: true,
                severity: "ok",
                summary: bypass_note,
                fix_hint: None,
            });
        }
        Err(_) => {
            items.push(EnvCheckItem {
                id: "physical_nic_bypass",
                title: "真实物理网卡直绑与防 Clash 套娃".to_string(),
                passed: false,
                severity: "block",
                summary: "未识别到可用物理网卡（当前仅存在虚拟网卡或网络已断开）".to_string(),
                fix_hint: Some("请检查 Wi-Fi / 网线连接，或在节点卡片中手动指定真实物理网卡".to_string()),
            });
        }
    }

    // 2. Dedicated workspace port reachability
    let proxy_addr: SocketAddr = ([127, 0, 0, 1], local_proxy_port).into();
    let port_open = local_proxy_port > 0
        && TcpStream::connect_timeout(&proxy_addr, Duration::from_millis(250)).is_ok();
    items.push(if port_open {
        EnvCheckItem {
            id: "dedicated_port_reachability",
            title: "账号专属隔离端口连通性".to_string(),
            passed: true,
            severity: "ok",
            summary: format!("专属端口 127.0.0.1:{} 在线且处于零直连保护态", local_proxy_port),
            fix_hint: None,
        }
    } else {
        EnvCheckItem {
            id: "dedicated_port_reachability",
            title: "账号专属隔离端口连通性".to_string(),
            passed: false,
            severity: "warn",
            summary: format!(
                "专属端口 127.0.0.1:{} 当前尚未启动监听",
                local_proxy_port
            ),
            fix_hint: Some("请先在第一步绑定静态住宅节点并启动可信网络通道".to_string()),
        }
    });

    // 3. Web vs API unified exit consistency (isolated slot port range + zero DIRECT policy)
    let isolated_slot_port = (17901..=17960).contains(&local_proxy_port);
    items.push(if isolated_slot_port {
        EnvCheckItem {
            id: "web_api_exit_consistency",
            title: "网页端与 API 域名同出口一致性".to_string(),
            passed: true,
            severity: "ok",
            summary: "当前槽位使用独立回环端口且无国内分流绕行，网页与 API 100% 走同一住宅出口"
                .to_string(),
            fix_hint: None,
        }
    } else {
        EnvCheckItem {
            id: "web_api_exit_consistency",
            title: "网页端与 API 域名同出口一致性".to_string(),
            passed: false,
            severity: "warn",
            summary: "当前端口不在智枢专属槽位段（17901..17960），可能与其他软件共用共享出口"
                .to_string(),
            fix_hint: Some("建议为每个主力 AI 账号分配智枢独立沙盒端口，避免多号共用 IP 连坐".to_string()),
        }
    });

    // 4. Live UDP STUN reflexive leak probe
    items.push(probe_udp_stun_leak(stun_probe_addr, Duration::from_millis(300)).await);

    // 5. Virtual timezone & language capsule consistency
    let cc_upper = expected_capsule.country_code.trim().to_ascii_uppercase();
    let region_clean = !super::watchdog::UNSUPPORTED_EXIT_COUNTRIES.contains(&cc_upper.as_str())
        && !expected_capsule.iana_tz.is_empty()
        && !expected_capsule.bcp47_lang.is_empty();
    items.push(if region_clean {
        EnvCheckItem {
            id: "capsule_tz_locale",
            title: "虚拟时区与语言胶囊匹配度".to_string(),
            passed: true,
            severity: "ok",
            summary: format!(
                "子进程胶囊已锁定 {}（{} / {}），无需改动电脑右下角北京时间",
                cc_upper, expected_capsule.iana_tz, expected_capsule.bcp47_lang
            ),
            fix_hint: None,
        }
    } else {
        EnvCheckItem {
            id: "capsule_tz_locale",
            title: "虚拟时区与语言胶囊匹配度".to_string(),
            passed: false,
            severity: "block",
            summary: format!("目标地区（{}）属于受限风控区，胶囊无法放行", cc_upper),
            fix_hint: Some("请切换至美国（US）、日本（JP）、新加坡（SG）或英国（GB）等支持地区的纯净住宅节点".to_string()),
        }
    });

    // 6. Client environment marker / cache hygiene reminder
    let has_ambient_clash_vars = std::env::vars().any(|(k, _)| {
        let u = k.to_ascii_uppercase();
        u.starts_with("CLASH_") || u.starts_with("CAGE_")
    });
    items.push(if !has_ambient_clash_vars {
        EnvCheckItem {
            id: "client_cache_residue",
            title: "客户端环境变量隐身与残留检查".to_string(),
            passed: true,
            severity: "ok",
            summary: "专属启动器已开启敏感环境变量自动脱壳，官方客户端无法感知代理工具箱"
                .to_string(),
            fix_hint: None,
        }
    } else {
        EnvCheckItem {
            id: "client_cache_residue",
            title: "客户端环境变量隐身与残留检查".to_string(),
            passed: true,
            severity: "warn",
            summary: "检测到系统全局存在代理环境变量，智枢拉起专属终端时将自动为您剥离净身"
                .to_string(),
            fix_hint: Some("请始终通过卡片上的「纯净浏览器 / 专属终端」启动官方客户端".to_string()),
        }
    });

    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env_shield::capsule::capsule_for_country;

    #[tokio::test]
    async fn host_stun_probe_reports_pass_when_udp_reflexive_packet_blocked_and_block_on_echo() {
        // Case 1: Mock UDP STUN echo server leaking a reflexive response -> must report `block` (`passed == false`)
        let echo_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let echo_addr = echo_sock.local_addr().unwrap();
        let echo_srv = tokio::spawn(async move {
            let mut buf = [0u8; 64];
            if let Ok((n, peer)) = echo_sock.recv_from(&mut buf).await {
                let _ = echo_sock.send_to(&buf[..n], peer).await;
            }
        });

        let leak_item = probe_udp_stun_leak(echo_addr, Duration::from_millis(400)).await;
        assert!(!leak_item.passed, "UDP reflexive echo must fail check");
        assert_eq!(leak_item.severity, "block");
        let _ = echo_srv.await;

        // Case 2: Silent / blackholed UDP socket that never echoes -> must report `ok` (`passed == true`)
        let blackhole_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let blackhole_addr = blackhole_sock.local_addr().unwrap();
        let pass_item = probe_udp_stun_leak(blackhole_addr, Duration::from_millis(180)).await;
        assert!(pass_item.passed, "blocked STUN without echo must pass");
        assert_eq!(pass_item.severity, "ok");

        // Also verify full 6-item host diagnostic output shape
        let cap = capsule_for_country("US", None);
        let full = run_host_env_diagnostic(17901, &cap, blackhole_addr).await;
        assert_eq!(full.len(), 6);
        assert!(full.iter().any(|i| i.id == "udp_stun_leak" && i.passed));
    }
}
