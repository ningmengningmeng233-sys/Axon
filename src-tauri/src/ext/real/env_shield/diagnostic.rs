use super::capsule::{discover_local_chromium_binary, LocaleCapsule};
use super::net_iface::{
    detect_active_tun_adapters, enumerate_host_network_interfaces, select_physical_outbound_iface,
};
use super::watchdog::ChannelGuardState;
use serde::{Deserialize, Serialize};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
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
        Err(e) => {
            return EnvCheckItem {
                id: "udp_stun_leak",
                title: "宿主机 UDP STUN 反射实测".to_string(),
                passed: false,
                severity: "warn",
                summary: format!("未能初始化本地 UDP 探测套接字，无法完成 STUN 实测（{}）", e),
                fix_hint: Some("请检查防火墙或本地网络权限后重试体检".to_string()),
            };
        }
    };

    // RFC 5389 Binding Request (0x0001), len=0, magic cookie=0x2112A442, 12-byte random txid
    let mut stun_req = [0u8; 20];
    stun_req[0] = 0x00;
    stun_req[1] = 0x01;
    stun_req[4..8].copy_from_slice(&[0x21, 0x12, 0xA4, 0x42]);
    crate::crypto_util::random_bytes(&mut stun_req[8..20]);

    if let Err(e) = sock.send_to(&stun_req, stun_probe_addr).await {
        return EnvCheckItem {
            id: "udp_stun_leak",
            title: "宿主机 UDP STUN 反射实测".to_string(),
            passed: false,
            severity: "warn",
            summary: format!(
                "向 {} 发送 UDP STUN 探测包失败，未能完成实测（{}）",
                stun_probe_addr, e
            ),
            fix_hint: Some("请确认当前宿主机网络畅通后重试；日常访问网页请通过智枢「纯净浏览器」打开".to_string()),
        };
    }

    let mut recv_buf = [0u8; 256];
    match tokio::time::timeout(timeout, sock.recv_from(&mut recv_buf)).await {
        Ok(Ok((n, _peer))) if n > 0 => EnvCheckItem {
            id: "udp_stun_leak",
            title: "宿主机 UDP STUN 反射实测".to_string(),
            passed: false,
            severity: "block",
            summary: format!(
                "宿主机直连收到 {} 字节 UDP STUN 反射回包（目标 {}）：说明常规浏览器直连时 WebRTC 可能暴露真实 IP",
                n, stun_probe_addr
            ),
            fix_hint: Some(
                "本项检测的是宿主机常规 UDP 路径；请务必从智枢「纯净浏览器」打开 AI 网页，自动启用非代理 UDP 封锁"
                    .to_string(),
            ),
        },
        // R2-6: Timeout or ICMP unreachable cannot prove leak-free under domestic/firewalled networks.
        // Emit honest amber warning instead of misleading green.
        _ => EnvCheckItem {
            id: "udp_stun_leak",
            title: "宿主机 UDP STUN 反射实测".to_string(),
            passed: false,
            severity: "warn",
            summary: format!(
                "向 {} 发出宿主机 UDP STUN 探测后未收到回包（无法判断：国内网络或防火墙本就可能拦截该地址，不能仅凭此断定无泄露）",
                stun_probe_addr
            ),
            fix_hint: Some(
                "网页端请始终通过智枢「纯净浏览器」打开 AI 网站，自动开启非代理 UDP 封锁"
                    .to_string(),
            ),
        },
    }
}

/// Runs the 4 real, falsifiable host anti-risk diagnostic probes (zero always-true filler checks).
pub async fn run_host_env_diagnostic(
    local_proxy_port: u16,
    guard_state: &ChannelGuardState,
    expected_capsule: &LocaleCapsule,
    stun_probe_addr: SocketAddr,
) -> Vec<EnvCheckItem> {
    let browser_bin = discover_local_chromium_binary();
    run_host_env_diagnostic_with_browser(
        local_proxy_port,
        guard_state,
        expected_capsule,
        stun_probe_addr,
        browser_bin,
    )
    .await
}

pub async fn run_host_env_diagnostic_with_browser(
    local_proxy_port: u16,
    guard_state: &ChannelGuardState,
    expected_capsule: &LocaleCapsule,
    stun_probe_addr: SocketAddr,
    browser_bin: Option<PathBuf>,
) -> Vec<EnvCheckItem> {
    let mut items = Vec::with_capacity(4);

    // 1. Physical NIC & Clash TUN anti-nesting check (falsifiable: fails if no physical NIC)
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
                    "已锁定物理网卡「{}」直出，自动绕过本机 {} 虚拟网卡代理循环",
                    phys,
                    active_tuns.join("/")
                )
            };
            items.push(EnvCheckItem {
                id: "physical_nic_bypass",
                title: "物理网卡直连与代理隔离".to_string(),
                passed: true,
                severity: "ok",
                summary: bypass_note,
                fix_hint: None,
            });
        }
        Err(_) => {
            items.push(EnvCheckItem {
                id: "physical_nic_bypass",
                title: "物理网卡直连与代理隔离".to_string(),
                passed: false,
                severity: "block",
                summary: "未识别到可用物理网卡（当前仅存在虚拟网卡或网络已断开）".to_string(),
                fix_hint: Some("请检查 Wi-Fi / 网线连接，或在节点卡片中手动指定真实物理网卡；若 Cloudflare 免注册隧道不通，请在代理规则中放行 cftunnel.com 与 argotunnel.com".to_string()),
            });
        }
    }

    // 2. Real slot channel protection status (requires BOTH watchdog Protected state AND live TCP port)
    let proxy_addr: SocketAddr = ([127, 0, 0, 1], local_proxy_port).into();
    let port_open = local_proxy_port > 0
        && TcpStream::connect_timeout(&proxy_addr, Duration::from_millis(250)).is_ok();
    items.push(match guard_state {
        ChannelGuardState::Protected { exit_ip, country } if port_open => EnvCheckItem {
            id: "dedicated_port_reachability",
            title: "专属槽位通道真实保护态".to_string(),
            passed: true,
            severity: "ok",
            summary: format!(
                "专属端口 127.0.0.1:{} 在线且已通过零直连出口核验（实测出口 {} · {}）",
                local_proxy_port, country, exit_ip
            ),
            fix_hint: None,
        },
        ChannelGuardState::Protected { .. } => EnvCheckItem {
            id: "dedicated_port_reachability",
            title: "专属槽位通道真实保护态".to_string(),
            passed: false,
            severity: "block",
            summary: format!(
                "看门狗记录为保护态，但专属端口 127.0.0.1:{} 当前无法建立 TCP 连接（代码 env.proxy_unreachable）",
                local_proxy_port
            ),
            fix_hint: Some("请点击「启动通道」重新拉起隔离代理内核".to_string()),
        },
        ChannelGuardState::TrippedReject { reason } => EnvCheckItem {
            id: "dedicated_port_reachability",
            title: "专属槽位通道真实保护态".to_string(),
            passed: false,
            severity: "block",
            summary: format!(
                "专属通道处于断网熔断拒绝态（代码 env.drift_tripped）：{}",
                crate::diagnostics::sanitize_diagnostic_text(reason)
            ),
            fix_hint: Some("请检查节点出口地区或更换节点后重新点击「启动通道」".to_string()),
        },
        ChannelGuardState::Verifying => EnvCheckItem {
            id: "dedicated_port_reachability",
            title: "专属槽位通道真实保护态".to_string(),
            passed: false,
            severity: "warn",
            summary: format!(
                "专属端口 127.0.0.1:{} 正在进行 4 秒出口核验，尚未放行",
                local_proxy_port
            ),
            fix_hint: Some("请等待几秒核验绿灯就绪后再打开隔离窗口".to_string()),
        },
        ChannelGuardState::Stopped => EnvCheckItem {
            id: "dedicated_port_reachability",
            title: "专属槽位通道真实保护态".to_string(),
            passed: false,
            severity: if port_open { "block" } else { "warn" },
            summary: if port_open {
                format!(
                    "端口 127.0.0.1:{} 虽可连接但并非智枢已验证的保护通道（可能被其他进程占用）",
                    local_proxy_port
                )
            } else {
                format!("专属通道尚未启动（端口 127.0.0.1:{} 未监听）", local_proxy_port)
            },
            fix_hint: Some("请先给账号槽位绑定节点，并点击「启动通道」通过出口核验；如独立安装第三方扩展 MCP-SuperAssistant-G v0.3.7，请使用专属可撤销 /mcp 凭据直连，勿混用 WebQuota 8084 端口".to_string()),
        },
    });

    // 3. Live host UDP STUN reflexive probe
    items.push(probe_udp_stun_leak(stun_probe_addr, Duration::from_millis(450)).await);

    // 4. Isolated client & timezone capsule readiness (checks real browser presence & honest OS differences)
    let cc_upper = expected_capsule.country_code.trim().to_ascii_uppercase();
    let region_clean = !super::watchdog::UNSUPPORTED_EXIT_COUNTRIES.contains(&cc_upper.as_str())
        && !expected_capsule.iana_tz.is_empty()
        && !expected_capsule.bcp47_lang.is_empty();
    items.push(if !region_clean {
        EnvCheckItem {
            id: "capsule_tz_locale",
            title: "隔离客户端与时区胶囊就绪度".to_string(),
            passed: false,
            severity: "block",
            summary: format!(
                "目标地区（{}）属于受限风控区，胶囊无法放行（代码 env.region_blocked）",
                cc_upper
            ),
            fix_hint: Some(
                "请切换至美国（US）、日本（JP）、新加坡（SG）或英国（GB）等支持地区的节点"
                    .to_string(),
            ),
        }
    } else if let Some(bin) = browser_bin {
        let bin_name = bin
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Chromium");
        #[cfg(windows)]
        let (passed, severity, summary, fix_hint) = (
            false,
            "warn",
            format!(
                "已检测到本机浏览器（{}）；专属终端已注入虚拟时区 {} 与独立配置目录，Windows 浏览器会锁定专属代理与语言 {}（注意：Windows 浏览器不读取 TZ 环境变量，网页时区仍跟随电脑系统）",
                bin_name, expected_capsule.iana_tz, expected_capsule.bcp47_lang
            ),
            Some("若网页端需要严格时区对齐，请配合系统时区或浏览器时区扩展保持与出口国一致；Edge 中文版如需英文界面排障，可在启动参数可选追加 --lang=en-US".to_string()),
        );
        #[cfg(not(windows))]
        let (passed, severity, summary, fix_hint) = (
            true,
            "ok",
            format!(
                "已检测到本机浏览器（{}），子进程胶囊已就绪（{} / {} / {}）",
                bin_name, cc_upper, expected_capsule.iana_tz, expected_capsule.bcp47_lang
            ),
            None,
        );
        EnvCheckItem {
            id: "capsule_tz_locale",
            title: "隔离客户端与时区胶囊就绪度".to_string(),
            passed,
            severity,
            summary,
            fix_hint,
        }
    } else {
        EnvCheckItem {
            id: "capsule_tz_locale",
            title: "隔离客户端与时区胶囊就绪度".to_string(),
            passed: false,
            severity: "warn",
            summary: format!(
                "未在本机找到 Chrome / Edge / Brave 浏览器（专属终端胶囊仍可注入 {}，但无法拉起隔离浏览器）",
                expected_capsule.iana_tz
            ),
            fix_hint: Some("请安装 Chrome 或 Microsoft Edge 后即可一键拉起隔离纯净浏览器".to_string()),
        }
    });

    items
}

/// Sanitizes diagnostic check items for export, preserving whitelisted structured error codes
/// inside `（代码 <known_code>）` / `(code <known_code>)` while redacting URLs, private hosts, and tokens.
pub fn sanitize_env_diagnostic_items(items: &[EnvCheckItem]) -> Vec<EnvCheckItem> {
    items
        .iter()
        .map(|item| EnvCheckItem {
            id: item.id,
            title: item.title.clone(),
            passed: item.passed,
            severity: item.severity,
            summary: crate::diagnostics::sanitize_diagnostic_text(&item.summary),
            fix_hint: item
                .fix_hint
                .as_deref()
                .map(crate::diagnostics::sanitize_diagnostic_text),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env_shield::capsule::capsule_for_country;
    use std::net::TcpListener;

    #[tokio::test]
    async fn host_diagnostic_probes_are_all_falsifiable_and_verify_real_state() {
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

        // Case 2: Silent / blackholed UDP socket -> honest amber warning ("cannot prove leak-free")
        let blackhole_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let blackhole_addr = blackhole_sock.local_addr().unwrap();
        let silent_item = probe_udp_stun_leak(blackhole_addr, Duration::from_millis(180)).await;
        assert!(!silent_item.passed, "silent STUN timeout must not show false-green");
        assert_eq!(silent_item.severity, "warn");
        assert!(silent_item.summary.contains("无法判断"));

        // Case 3: Open TCP port WITHOUT watchdog Protected state MUST FAIL check #2 (not fake-green!)
        let tcp_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let open_port = tcp_listener.local_addr().unwrap().port();
        let cap_us = capsule_for_country("US", None);
        let stopped_checks = run_host_env_diagnostic_with_browser(
            open_port,
            &ChannelGuardState::Stopped,
            &cap_us,
            blackhole_addr,
            Some(PathBuf::from("chrome.exe")),
        )
        .await;
        assert_eq!(stopped_checks.len(), 4, "must only contain 4 real falsifiable checks");
        let ch_stopped = stopped_checks
            .iter()
            .find(|i| i.id == "dedicated_port_reachability")
            .unwrap();
        assert!(!ch_stopped.passed, "unverified open TCP port must not pass");
        assert_eq!(ch_stopped.severity, "block");

        // Case 4: Protected state + open TCP port passes check #2; missing browser fails check #4
        let prot_state = ChannelGuardState::Protected {
            exit_ip: "203.0.113.10".into(),
            country: "US".into(),
        };
        let no_browser_checks = run_host_env_diagnostic_with_browser(
            open_port,
            &prot_state,
            &cap_us,
            blackhole_addr,
            None,
        )
        .await;
        assert!(no_browser_checks
            .iter()
            .any(|i| i.id == "dedicated_port_reachability" && i.passed));
        assert!(no_browser_checks
            .iter()
            .any(|i| i.id == "capsule_tz_locale" && !i.passed));

        // Case 4b (R2-5): On Windows, present browser MUST show amber warn (not false-green) because Windows Chrome ignores TZ
        #[cfg(windows)]
        {
            let win_browser_checks = run_host_env_diagnostic_with_browser(
                open_port,
                &prot_state,
                &cap_us,
                blackhole_addr,
                Some(PathBuf::from("chrome.exe")),
            )
            .await;
            let tz_item = win_browser_checks
                .iter()
                .find(|i| i.id == "capsule_tz_locale")
                .unwrap();
            assert!(!tz_item.passed, "Windows browser TZ limitation must not render green");
            assert_eq!(tz_item.severity, "warn");
        }

        // Case 5: Restricted region (CN) fails check #4 even if browser exists
        let cap_cn = capsule_for_country("CN", None);
        let cn_checks = run_host_env_diagnostic_with_browser(
            open_port,
            &prot_state,
            &cap_cn,
            blackhole_addr,
            Some(PathBuf::from("chrome.exe")),
        )
        .await;
        assert!(cn_checks
            .iter()
            .any(|i| i.id == "capsule_tz_locale" && !i.passed && i.severity == "block"));

        drop(tcp_listener);
    }

    #[tokio::test]
    async fn env_diagnostic_preserves_structured_codes_while_redacting_urls_and_tokens() {
        let blackhole_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let blackhole_addr = blackhole_sock.local_addr().unwrap();
        let cap_cn = capsule_for_country("CN", None);
        let tripped = ChannelGuardState::TrippedReject {
            reason: "上游 https://share.unmounted.internal:8443/path 异常（代码 share.unmounted） Bearer tok_secret_leak_999".to_string(),
        };
        let checks = run_host_env_diagnostic_with_browser(
            17999,
            &tripped,
            &cap_cn,
            blackhole_addr,
            Some(PathBuf::from("chrome.exe")),
        )
        .await;
        let sanitized = sanitize_env_diagnostic_items(&checks);

        let port_item = sanitized
            .iter()
            .find(|i| i.id == "dedicated_port_reachability")
            .unwrap();
        assert!(port_item.summary.contains("（代码 env.drift_tripped）"));
        assert!(port_item.summary.contains("（代码 share.unmounted）"));
        assert!(!port_item.summary.contains("share.unmounted.internal"));
        assert!(!port_item.summary.contains("tok_secret_leak_999"));

        let tz_item = sanitized
            .iter()
            .find(|i| i.id == "capsule_tz_locale")
            .unwrap();
        assert!(tz_item.summary.contains("（代码 env.region_blocked）"));
    }
}
