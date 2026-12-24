//! 零业务依赖的网卡名称与局域网 IPv4 纯判定函数。

use std::net::Ipv4Addr;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_virtual_adapters_and_invalid_lan_ipv4() {
        assert!(!is_valid_lan_ipv4(Ipv4Addr::new(198, 18, 0, 1)));
        assert!(!is_valid_lan_ipv4(Ipv4Addr::new(100, 64, 1, 2)));
        assert!(!is_valid_lan_ipv4(Ipv4Addr::new(169, 254, 10, 5)));
        assert!(!is_valid_lan_ipv4(Ipv4Addr::new(127, 0, 0, 1)));
        assert!(is_valid_lan_ipv4(Ipv4Addr::new(192, 168, 1, 10)));
        assert!(is_valid_lan_ipv4(Ipv4Addr::new(10, 0, 0, 8)));
        assert!(is_valid_lan_ipv4(Ipv4Addr::new(172, 16, 0, 2)));

        assert!(is_virtual_adapter_name("Clash Meta Tunnel"));
        assert!(is_virtual_adapter_name("Tailscale Tunnel"));
        assert!(is_virtual_adapter_name("VMware Network Adapter VMnet8"));
        assert!(!is_virtual_adapter_name("WLAN"));
    }
}
