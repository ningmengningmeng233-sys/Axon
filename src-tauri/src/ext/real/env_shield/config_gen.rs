use super::net_iface::{detect_active_tun_adapters, is_virtual_or_tun_interface_name};
use super::EnvShieldError;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::net::IpAddr;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyNodeSpec {
    pub id: String,
    pub name: String,
    pub protocol: String,
    pub server: String,
    pub port: u16,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub secret_ref: Option<String>,
    #[serde(default)]
    pub dialer_proxy_id: Option<String>,
    #[serde(default)]
    pub expected_country: Option<String>,
    #[serde(default)]
    pub is_residential: bool,
    #[serde(default)]
    pub tls: Option<bool>,
    #[serde(default)]
    pub sni: Option<String>,
    #[serde(default)]
    pub network: Option<String>,
    #[serde(default)]
    pub ws_path: Option<String>,
    #[serde(default)]
    pub ws_host: Option<String>,
    #[serde(default)]
    pub flow: Option<String>,
    #[serde(default)]
    pub skip_cert_verify: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelListenerSpec {
    pub channel_id: String,
    pub local_port: u16,
    #[serde(default)]
    pub bound_node_id: Option<String>,
    #[serde(default)]
    pub force_reject: bool,
}

/// Blocks enabling `EnhancedTun` whenever another TUN/Clash virtual adapter is already active on the host.
pub fn ensure_no_active_tun_conflict(
    enable_tun: bool,
    active_adapter_names: &[String],
) -> Result<(), EnvShieldError> {
    if !enable_tun {
        return Ok(());
    }
    let conflicts = detect_active_tun_adapters(active_adapter_names);
    if !conflicts.is_empty() {
        return Err(EnvShieldError::ActiveTunConflict(conflicts.join(", ")));
    }
    Ok(())
}

fn yaml_double_quote(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('"');
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn sanitize_identifier(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "slot".to_string()
    } else {
        cleaned
    }
}

pub(crate) fn is_loopback_or_unspecified_server(server: &str) -> bool {
    let clean = server
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.');
    if clean.eq_ignore_ascii_case("localhost")
        || clean.to_ascii_lowercase().ends_with(".localhost")
    {
        return true;
    }
    if let Ok(ip) = clean.parse::<IpAddr>() {
        return ip.is_loopback() || ip.is_unspecified();
    }
    false
}

fn validate_nodes_and_dialer_topology<'a>(
    nodes: &'a [ProxyNodeSpec],
    physical_iface: &str,
) -> Result<HashMap<String, &'a ProxyNodeSpec>, EnvShieldError> {
    let mut by_id: HashMap<String, &'a ProxyNodeSpec> = HashMap::with_capacity(nodes.len());
    let mut seen_names: HashSet<String> = HashSet::with_capacity(nodes.len());

    for node in nodes {
        let id = node.id.trim();
        let name = node.name.trim();
        let server = node.server.trim();
        if id.is_empty() || name.is_empty() || server.is_empty() || node.port == 0 {
            return Err(EnvShieldError::Io(
                "代理节点缺少必填的标识、名称、服务器地址或有效端口".to_string(),
            ));
        }
        if is_loopback_or_unspecified_server(server) {
            return Err(EnvShieldError::Io(format!(
                "节点「{}」的服务器地址（{}）是本机回环地址，无法绑定真实物理网卡直出；请填写远端代理服务器公网 IP 或域名，不要填本机 Clash/V2Ray 地址",
                name, server
            )));
        }
        if name.eq_ignore_ascii_case("DIRECT") || name.eq_ignore_ascii_case("REJECT") {
            return Err(EnvShieldError::Io(format!(
                "节点名称「{}」与保留策略关键字冲突",
                name
            )));
        }
        if name.eq_ignore_ascii_case(physical_iface) {
            return Err(EnvShieldError::Io(format!(
                "节点名称「{}」不能与宿主机物理网卡名称相同，请更换节点名称以免干扰 DoH 直绑",
                name
            )));
        }
        if by_id.insert(id.to_string(), node).is_some() {
            return Err(EnvShieldError::Io(format!("存在重复的节点 ID：{}", id)));
        }
        if !seen_names.insert(name.to_string()) {
            return Err(EnvShieldError::Io(format!("存在重复的节点名称：{}", name)));
        }
    }

    // Validate dangling hops and cycles across all dialer_proxy chains
    for node in nodes {
        let mut chain_ids: Vec<&str> = vec![node.id.trim()];
        let mut cur_hop = node
            .dialer_proxy_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        while let Some(hop_id) = cur_hop {
            let Some(target) = by_id.get(hop_id) else {
                return Err(EnvShieldError::DanglingDialerHop(format!(
                    "节点「{}」绑定的前置加速节点（{}）不存在或已被删除",
                    node.name.trim(),
                    hop_id
                )));
            };
            if chain_ids.contains(&hop_id) {
                chain_ids.push(hop_id);
                let readable_cycle = chain_ids
                    .iter()
                    .map(|cid| {
                        by_id
                            .get(*cid)
                            .map(|n| n.name.trim())
                            .unwrap_or(*cid)
                    })
                    .collect::<Vec<_>>()
                    .join(" -> ");
                return Err(EnvShieldError::DialerCycle(readable_cycle));
            }
            chain_ids.push(hop_id);
            cur_hop = target
                .dialer_proxy_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
        }
    }

    Ok(by_id)
}

/// Generates a multi-listener Mihomo YAML configuration that:
/// - Rejects empty or virtual outbound interfaces (`NoPhysicalInterface`)
/// - Rejects dangling or cyclic `dialer-proxy` chains (`DanglingDialerHop` / `DialerCycle`)
/// - Sets top-level `ipv6: false` and binds every outbound + pure-IP bootstrap DoH to `physical_iface`
/// - Blocks STUN (`3478/5349/19302-19309`) and QUIC (`UDP/443`) across all channels
/// - Contains ZERO `DIRECT` fallback rules anywhere in the generated configuration.
pub fn generate_mihomo_config_yaml(
    ctrl_port: u16,
    ctrl_secret: &str,
    physical_iface: &str,
    enable_tun: bool,
    nodes: &[ProxyNodeSpec],
    resolved_secrets: &HashMap<String, String>,
    listeners: &[ChannelListenerSpec],
) -> Result<String, EnvShieldError> {
    let iface = physical_iface.trim();
    if iface.is_empty() || is_virtual_or_tun_interface_name(iface) {
        return Err(EnvShieldError::NoPhysicalInterface);
    }

    let nodes_by_id = validate_nodes_and_dialer_topology(nodes, iface)?;
    let quoted_iface = yaml_double_quote(iface);
    let ctrl_addr = yaml_double_quote(&format!("127.0.0.1:{}", ctrl_port));
    let quoted_ctrl_secret = yaml_double_quote(ctrl_secret);
    let doh_ali = yaml_double_quote(&format!("https://223.5.5.5/dns-query#{}", iface));
    let doh_dnspod = yaml_double_quote(&format!("https://1.12.12.12/dns-query#{}", iface));

    let mut yaml = String::with_capacity(2048);
    yaml.push_str("# Auto-generated by LingoHub EnvShield (Fail-Closed / Zero-DIRECT)\n");
    yaml.push_str("allow-lan: false\n");
    yaml.push_str("bind-address: \"127.0.0.1\"\n");
    yaml.push_str("mode: rule\n");
    yaml.push_str("log-level: warning\n");
    yaml.push_str("ipv6: false\n");
    yaml.push_str("unified-delay: true\n");
    yaml.push_str("tcp-concurrent: false\n");
    yaml.push_str(&format!("interface-name: {}\n", quoted_iface));
    yaml.push_str(&format!("external-controller: {}\n", ctrl_addr));
    yaml.push_str(&format!("secret: {}\n", quoted_ctrl_secret));

    yaml.push_str("dns:\n");
    yaml.push_str("  enable: true\n");
    yaml.push_str("  ipv6: false\n");
    yaml.push_str("  enhanced-mode: normal\n");
    yaml.push_str("  respect-rules: true\n");
    yaml.push_str("  proxy-server-nameserver:\n");
    yaml.push_str(&format!("    - {}\n", doh_ali));
    yaml.push_str(&format!("    - {}\n", doh_dnspod));
    yaml.push_str("  nameserver:\n");
    yaml.push_str("    - \"https://1.1.1.1/dns-query\"\n");
    yaml.push_str("    - \"https://8.8.8.8/dns-query\"\n");

    yaml.push_str("tun:\n");
    if enable_tun {
        yaml.push_str("  enable: true\n");
        yaml.push_str("  stack: system\n");
        yaml.push_str("  auto-route: true\n");
        yaml.push_str("  auto-detect-interface: false\n");
        yaml.push_str("  dns-hijack:\n");
        yaml.push_str("    - \"any:53\"\n");
    } else {
        yaml.push_str("  enable: false\n");
    }

    if nodes.is_empty() {
        yaml.push_str("proxies: []\n");
    } else {
        yaml.push_str("proxies:\n");
        for node in nodes {
            let proto_lower = node.protocol.trim().to_ascii_lowercase();
            let mihomo_type = match proto_lower.as_str() {
                "socks5" | "socks" => "socks5",
                "http" | "https" => "http",
                "trojan" => "trojan",
                "ss" | "shadowsocks" => "ss",
                "vmess" => "vmess",
                "vless" => "vless",
                other => {
                    return Err(EnvShieldError::Io(format!(
                        "不支持的代理节点协议类型：{}",
                        other
                    )));
                }
            };
            yaml.push_str(&format!("  - name: {}\n", yaml_double_quote(node.name.trim())));
            yaml.push_str(&format!("    type: {}\n", mihomo_type));
            yaml.push_str(&format!(
                "    server: {}\n",
                yaml_double_quote(node.server.trim())
            ));
            yaml.push_str(&format!("    port: {}\n", node.port));
            yaml.push_str("    udp: true\n");
            yaml.push_str(&format!("    interface-name: {}\n", quoted_iface));

            let secret_val_opt = node
                .secret_ref
                .as_ref()
                .and_then(|k| resolved_secrets.get(k))
                .map(|s| s.trim())
                .filter(|s| !s.is_empty());

            match mihomo_type {
                "trojan" | "ss" => {
                    let Some(pw) = secret_val_opt else {
                        return Err(EnvShieldError::Io(format!(
                            "节点「{}」（{}）缺少必填密码，已拒绝生成配置",
                            node.name.trim(),
                            mihomo_type
                        )));
                    };
                    yaml.push_str(&format!("    password: {}\n", yaml_double_quote(pw)));
                }
                "vmess" | "vless" => {
                    let Some(uid) = secret_val_opt else {
                        return Err(EnvShieldError::Io(format!(
                            "节点「{}」（{}）缺少必填 UUID，已拒绝生成配置",
                            node.name.trim(),
                            mihomo_type
                        )));
                    };
                    yaml.push_str(&format!("    uuid: {}\n", yaml_double_quote(uid)));
                    if mihomo_type == "vmess" {
                        yaml.push_str("    alterId: 0\n");
                        yaml.push_str("    cipher: \"auto\"\n");
                    }
                }
                "socks5" | "http" => {
                    if let Some(pw) = secret_val_opt {
                        yaml.push_str(&format!("    password: {}\n", yaml_double_quote(pw)));
                    }
                }
                _ => {}
            }

            if proto_lower == "https" || node.tls == Some(true) {
                yaml.push_str("    tls: true\n");
            } else if node.tls == Some(false) && matches!(mihomo_type, "vmess" | "vless") {
                yaml.push_str("    tls: false\n");
            }

            if let Some(sni) = node.sni.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                if mihomo_type == "trojan" {
                    yaml.push_str(&format!("    sni: {}\n", yaml_double_quote(sni)));
                } else {
                    yaml.push_str(&format!("    servername: {}\n", yaml_double_quote(sni)));
                }
            }

            if let Some(skip) = node.skip_cert_verify {
                yaml.push_str(&format!("    skip-cert-verify: {}\n", skip));
            }

            if mihomo_type == "vless" {
                if let Some(flow) = node.flow.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    yaml.push_str(&format!("    flow: {}\n", yaml_double_quote(flow)));
                }
            }

            if let Some(net) = node
                .network
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let net_lower = net.to_ascii_lowercase();
                yaml.push_str(&format!("    network: {}\n", yaml_double_quote(&net_lower)));
                if net_lower == "ws" {
                    let ws_path = node
                        .ws_path
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let ws_host = node
                        .ws_host
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    if ws_path.is_some() || ws_host.is_some() {
                        yaml.push_str("    ws-opts:\n");
                        if let Some(p) = ws_path {
                            yaml.push_str(&format!("      path: {}\n", yaml_double_quote(p)));
                        }
                        if let Some(h) = ws_host {
                            yaml.push_str("      headers:\n");
                            yaml.push_str(&format!("        Host: {}\n", yaml_double_quote(h)));
                        }
                    }
                }
            }

            if let Some(ref user) = node.username.as_ref().map(|s| s.trim()).filter(|s| !s.is_empty())
            {
                if matches!(mihomo_type, "socks5" | "http") {
                    yaml.push_str(&format!("    username: {}\n", yaml_double_quote(user)));
                } else if mihomo_type == "ss" {
                    yaml.push_str(&format!("    cipher: {}\n", yaml_double_quote(user)));
                }
            } else if mihomo_type == "ss" {
                yaml.push_str("    cipher: \"aes-256-gcm\"\n");
            }

            if let Some(hop_id) = node
                .dialer_proxy_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if let Some(hop_node) = nodes_by_id.get(hop_id) {
                    yaml.push_str(&format!(
                        "    dialer-proxy: {}\n",
                        yaml_double_quote(hop_node.name.trim())
                    ));
                }
            }
        }
    }

    let mut resolved_listener_slugs: Vec<String> = Vec::with_capacity(listeners.len());
    if listeners.is_empty() {
        yaml.push_str("listeners: []\n");
        yaml.push_str("proxy-groups: []\n");
    } else {
        let mut seen_ports = HashSet::with_capacity(listeners.len());
        let mut seen_slugs = HashSet::with_capacity(listeners.len());
        yaml.push_str("listeners:\n");
        for lsn in listeners {
            if lsn.local_port == 0 || !seen_ports.insert(lsn.local_port) {
                return Err(EnvShieldError::Io(format!(
                    "专属监听端口配置无效或存在冲突：{}",
                    lsn.local_port
                )));
            }
            let base_slug = sanitize_identifier(&lsn.channel_id);
            let safe_ch = if seen_slugs.insert(base_slug.clone()) {
                base_slug
            } else {
                let disambiguated = format!("{}_{}", base_slug, lsn.local_port);
                seen_slugs.insert(disambiguated.clone());
                disambiguated
            };
            resolved_listener_slugs.push(safe_ch.clone());
            yaml.push_str(&format!(
                "  - name: {}\n",
                yaml_double_quote(&format!("in-{}", safe_ch))
            ));
            yaml.push_str("    type: mixed\n");
            yaml.push_str(&format!("    port: {}\n", lsn.local_port));
            yaml.push_str("    listen: \"127.0.0.1\"\n");
        }

        let mut active_groups = Vec::new();
        for (lsn, safe_ch) in listeners.iter().zip(resolved_listener_slugs.iter()) {
            if lsn.force_reject {
                continue;
            }
            if let Some(bound_id) = lsn
                .bound_node_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if let Some(bound_node) = nodes_by_id.get(bound_id) {
                    active_groups.push((format!("ch-{}", safe_ch), bound_node.name.trim()));
                }
            }
        }

        if active_groups.is_empty() {
            yaml.push_str("proxy-groups: []\n");
        } else {
            yaml.push_str("proxy-groups:\n");
            for (grp_name, node_name) in &active_groups {
                yaml.push_str(&format!("  - name: {}\n", yaml_double_quote(grp_name)));
                yaml.push_str("    type: select\n");
                yaml.push_str("    proxies:\n");
                yaml.push_str(&format!("      - {}\n", yaml_double_quote(node_name)));
                yaml.push_str("      - \"REJECT\"\n");
            }
        }
    }

    yaml.push_str("rules:\n");
    yaml.push_str("  - DST-PORT,3478/5349/19302-19309,REJECT\n");
    yaml.push_str("  - AND,((NETWORK,UDP),(DST-PORT,443)),REJECT\n");
    for (lsn, safe_ch) in listeners.iter().zip(resolved_listener_slugs.iter()) {
        let in_name = format!("in-{}", safe_ch);
        let target = if lsn.force_reject {
            "REJECT".to_string()
        } else if let Some(bound_id) = lsn
            .bound_node_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if nodes_by_id.contains_key(bound_id) {
                format!("ch-{}", safe_ch)
            } else {
                "REJECT".to_string()
            }
        } else {
            "REJECT".to_string()
        };
        yaml.push_str(&format!("  - IN-NAME,{},{}\n", in_name, target));
    }
    yaml.push_str("  - MATCH,REJECT\n");

    Ok(yaml)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env_shield::net_iface::{detect_active_tun_adapters, select_physical_outbound_iface};

    #[test]
    fn config_gen_refuses_virtual_only_interfaces_without_silent_tun_loop() {
        let virtual_only = vec![
            ("Meta".to_string(), true, true),
            ("Clash".to_string(), true, true),
            ("wintun0".to_string(), true, true),
            ("Tailscale".to_string(), true, false),
        ];
        let err = select_physical_outbound_iface(&virtual_only, None)
            .expect_err("all virtual interfaces must be rejected");
        assert_eq!(err, EnvShieldError::NoPhysicalInterface);

        // Even if someone passes a virtual interface directly to config_gen, it must refuse.
        let direct_err = generate_mihomo_config_yaml(
            19090,
            "secret123",
            "Meta",
            false,
            &[],
            &HashMap::new(),
            &[],
        )
        .expect_err("virtual physical_iface must be rejected");
        assert_eq!(direct_err, EnvShieldError::NoPhysicalInterface);
    }

    #[test]
    fn config_gen_rejects_dialer_proxy_cycle_and_dangling_hop() {
        let cycle_nodes = vec![
            ProxyNodeSpec {
                id: "node_a".into(),
                name: "HK-Relay".into(),
                protocol: "socks5".into(),
                server: "198.51.100.10".into(),
                port: 1080,
                dialer_proxy_id: Some("node_b".into()),
                expected_country: Some("US".into()),
                ..Default::default()
            },
            ProxyNodeSpec {
                id: "node_b".into(),
                name: "US-Residential".into(),
                protocol: "socks5".into(),
                server: "203.0.113.20".into(),
                port: 1080,
                dialer_proxy_id: Some("node_a".into()),
                expected_country: Some("US".into()),
                ..Default::default()
            },
        ];

        let err = generate_mihomo_config_yaml(
            19090,
            "sec",
            "Ethernet",
            false,
            &cycle_nodes,
            &HashMap::new(),
            &[],
        )
        .expect_err("A -> B -> A cycle must fail");
        assert!(matches!(err, EnvShieldError::DialerCycle(_)));

        let dangling_nodes = vec![ProxyNodeSpec {
            id: "res_us".into(),
            name: "US-Static".into(),
            protocol: "http".into(),
            server: "203.0.113.55".into(),
            port: 8080,
            dialer_proxy_id: Some("deleted_relay".into()),
            expected_country: Some("US".into()),
            ..Default::default()
        }];
        let err2 = generate_mihomo_config_yaml(
            19090,
            "sec",
            "Ethernet",
            false,
            &dangling_nodes,
            &HashMap::new(),
            &[],
        )
        .expect_err("dangling hop must fail");
        assert!(matches!(err2, EnvShieldError::DanglingDialerHop(_)));
    }

    #[test]
    fn config_gen_binds_physical_iface_chains_dialer_proxy_and_has_zero_business_direct() {
        let nodes = vec![
            ProxyNodeSpec {
                id: "hk_fast".into(),
                name: "香港高速专线".into(),
                protocol: "trojan".into(),
                server: "hk-relay.example.net".into(),
                port: 443,
                secret_ref: Some("sec_hk".into()),
                ..Default::default()
            },
            ProxyNodeSpec {
                id: "us_res".into(),
                name: "美西静态住宅".into(),
                protocol: "socks5".into(),
                server: "203.0.113.88".into(),
                port: 10800,
                username: Some("res_user".into()),
                secret_ref: Some("sec_us".into()),
                dialer_proxy_id: Some("hk_fast".into()),
                expected_country: Some("US".into()),
                is_residential: true,
                ..Default::default()
            },
        ];
        let mut secrets = HashMap::new();
        secrets.insert("sec_hk".to_string(), "trojan_pw_123".to_string());
        secrets.insert("sec_us".to_string(), "socks_pw_456".to_string());

        let listeners = vec![
            ChannelListenerSpec {
                channel_id: "claude_main".into(),
                local_port: 17901,
                bound_node_id: Some("us_res".into()),
                force_reject: false,
            },
            ChannelListenerSpec {
                channel_id: "tripped_slot".into(),
                local_port: 17902,
                bound_node_id: Some("us_res".into()),
                force_reject: true,
            },
            ChannelListenerSpec {
                channel_id: "unbound_slot".into(),
                local_port: 17903,
                bound_node_id: None,
                force_reject: false,
            },
        ];

        let yaml = generate_mihomo_config_yaml(
            19191,
            "ctrl_secret_xyz",
            "Ethernet",
            false,
            &nodes,
            &secrets,
            &listeners,
        )
        .expect("valid chained config must succeed");

        assert!(yaml.contains("ipv6: false"), "top-level ipv6: false missing");
        assert!(
            yaml.matches("interface-name: \"Ethernet\"").count() >= 3,
            "top-level and all outbound nodes must bind physical interface-name: {}",
            yaml
        );
        assert!(
            yaml.contains("dialer-proxy: \"香港高速专线\""),
            "residential node must chain dialer-proxy: {}",
            yaml
        );
        assert!(
            yaml.contains("https://223.5.5.5/dns-query#Ethernet"),
            "encrypted pure-IP DoH bound to physical NIC missing"
        );
        assert!(
            yaml.contains("DST-PORT,3478/5349/19302-19309,REJECT"),
            "STUN port block rule missing"
        );
        assert!(
            yaml.contains("AND,((NETWORK,UDP),(DST-PORT,443)),REJECT"),
            "QUIC UDP/443 block rule missing"
        );
        assert!(
            yaml.contains("IN-NAME,in-tripped_slot,REJECT"),
            "force_reject listener must route straight to REJECT"
        );
        assert!(
            yaml.contains("IN-NAME,in-unbound_slot,REJECT"),
            "unbound listener must route straight to REJECT"
        );
        assert!(
            yaml.contains("MATCH,REJECT"),
            "final catch-all rule must be MATCH,REJECT"
        );
        let non_comment_body: String = yaml
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !non_comment_body.contains("DIRECT"),
            "zero DIRECT fallback allowed anywhere in generated YAML: {}",
            yaml
        );
    }

    #[test]
    fn enhanced_tun_blocked_when_existing_clash_tun_active() {
        let adapters = vec![
            "WLAN".to_string(),
            "Meta".to_string(),
            "Clash Tunnel (wintun)".to_string(),
        ];
        let active_tuns = detect_active_tun_adapters(&adapters);
        assert_eq!(active_tuns.len(), 2);

        let err = ensure_no_active_tun_conflict(true, &adapters)
            .expect_err("enable_tun must be blocked when existing TUN is active");
        assert!(matches!(err, EnvShieldError::ActiveTunConflict(_)));

        // WorkspacePorts mode (enable_tun == false) coexists peacefully with existing Clash TUN!
        assert!(ensure_no_active_tun_conflict(false, &adapters).is_ok());
    }

    #[test]
    fn config_gen_rejects_loopback_iface_collision_missing_secrets_and_dedups_listeners() {
        // 1. Loopback addresses rejected
        for bad_host in ["127.0.0.1", "localhost", "::1", "[::1]", "127.0.0.2"] {
            let n = vec![ProxyNodeSpec {
                id: "n1".into(),
                name: "LocalClash".into(),
                protocol: "socks5".into(),
                server: bad_host.into(),
                port: 7890,
                ..Default::default()
            }];
            let err = generate_mihomo_config_yaml(19090, "sec", "WLAN", false, &n, &HashMap::new(), &[])
                .expect_err("loopback server must be rejected");
            assert!(err.to_string().contains("回环地址"), "unexpected err: {}", err);
        }

        // 2. Node name matching physical_iface rejected
        let same_iface = vec![ProxyNodeSpec {
            id: "n_wlan".into(),
            name: "WLAN".into(),
            protocol: "socks5".into(),
            server: "203.0.113.10".into(),
            port: 1080,
            ..Default::default()
        }];
        let err_iface = generate_mihomo_config_yaml(19090, "sec", "WLAN", false, &same_iface, &HashMap::new(), &[])
            .expect_err("node named same as physical iface must fail");
        assert!(err_iface.to_string().contains("物理网卡名称相同"));

        // 3. Missing required password/uuid rejected
        let missing_uuid = vec![ProxyNodeSpec {
            id: "n_vless".into(),
            name: "VLESS-NoUUID".into(),
            protocol: "vless".into(),
            server: "vless.example.com".into(),
            port: 443,
            ..Default::default()
        }];
        let err_uuid = generate_mihomo_config_yaml(19090, "sec", "Ethernet", false, &missing_uuid, &HashMap::new(), &[])
            .expect_err("vless without uuid must fail");
        assert!(err_uuid.to_string().contains("缺少必填 UUID"));

        let missing_tr_pw = vec![ProxyNodeSpec {
            id: "n_tr".into(),
            name: "Trojan-NoPW".into(),
            protocol: "trojan".into(),
            server: "tr.example.com".into(),
            port: 443,
            ..Default::default()
        }];
        let err_pw = generate_mihomo_config_yaml(19090, "sec", "Ethernet", false, &missing_tr_pw, &HashMap::new(), &[])
            .expect_err("trojan without password must fail");
        assert!(err_pw.to_string().contains("缺少必填密码"));

        // 4. Full TLS/SNI/WS/flow/skip-cert-verify passthrough + listener name dedup ("a b" vs "a_b")
        let full_nodes = vec![ProxyNodeSpec {
            id: "vless_ws".into(),
            name: "US-VLESS-WS".into(),
            protocol: "vless".into(),
            server: "edge.example.com".into(),
            port: 443,
            secret_ref: Some("sec_vless".into()),
            expected_country: Some("US".into()),
            tls: Some(true),
            sni: Some("sni.example.com".into()),
            network: Some("ws".into()),
            ws_path: Some("/ws-path".into()),
            ws_host: Some("host.example.com".into()),
            flow: Some("xtls-rprx-vision".into()),
            skip_cert_verify: Some(true),
            ..Default::default()
        }];
        let mut secs = HashMap::new();
        secs.insert("sec_vless".to_string(), "11111111-2222-3333-4444-555555555555".to_string());
        let lsns = vec![
            ChannelListenerSpec {
                channel_id: "a b".into(),
                local_port: 17901,
                bound_node_id: Some("vless_ws".into()),
                force_reject: false,
            },
            ChannelListenerSpec {
                channel_id: "a_b".into(),
                local_port: 17902,
                bound_node_id: Some("vless_ws".into()),
                force_reject: false,
            },
        ];
        let yaml = generate_mihomo_config_yaml(19090, "sec", "Ethernet", false, &full_nodes, &secs, &lsns)
            .expect("full vless ws config must succeed");
        assert!(yaml.contains("tls: true"));
        assert!(yaml.contains("servername: \"sni.example.com\""));
        assert!(yaml.contains("skip-cert-verify: true"));
        assert!(yaml.contains("flow: \"xtls-rprx-vision\""));
        assert!(yaml.contains("network: \"ws\""));
        assert!(yaml.contains("path: \"/ws-path\""));
        assert!(yaml.contains("Host: \"host.example.com\""));
        assert!(yaml.contains("name: \"in-a_b\""));
        assert!(yaml.contains("name: \"in-a_b_17902\""));
        assert!(yaml.contains("IN-NAME,in-a_b,ch-a_b"));
        assert!(yaml.contains("IN-NAME,in-a_b_17902,ch-a_b_17902"));
    }
}
