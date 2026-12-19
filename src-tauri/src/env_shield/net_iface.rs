use super::EnvShieldError;
use crate::hub::proxy_gate::is_virtual_adapter_name;

fn is_meta_token_match(lower: &str) -> bool {
    lower == "meta"
        || lower.starts_with("meta ")
        || lower.starts_with("meta-")
        || lower.starts_with("meta_")
        || lower.ends_with(" meta")
        || lower.contains("clash meta")
}

/// Returns true if `name` matches any virtual/tunnel/VPN/hypervisor adapter signature,
/// combining `proxy_gate::is_virtual_adapter_name` with Clash Meta (`Meta`) and macOS/Linux virtual prefixes.
pub fn is_virtual_or_tun_interface_name(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return true;
    }
    if is_virtual_adapter_name(trimmed) {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    if is_meta_token_match(&lower) {
        return true;
    }
    [
        "utun",
        "awdl",
        "llw",
        "gif",
        "stf",
        "bridge",
        "virbr",
        "veth",
        "flannel",
        "cni",
        "podman",
        "teredo",
        "isatap",
    ]
    .iter()
    .any(|kw| lower.starts_with(kw) || lower.contains(kw))
}

/// Detects active TUN / proxy virtual adapters (Clash, Meta, Mihomo, Sing-box, Wintun, utun, WireGuard, etc.)
/// that would conflict with opening a second system-wide TUN adapter.
pub fn detect_active_tun_adapters(adapter_names: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for raw in adapter_names {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        let is_tun = is_meta_token_match(&lower)
            || [
                "clash",
                "mihomo",
                "sing-box",
                "wintun",
                "utun",
                "wireguard",
                "tailscale",
                "zerotier",
                "tun",
                "tap-",
            ]
            .iter()
            .any(|kw| lower.contains(kw));
        if is_tun && !out.iter().any(|existing: &String| existing == trimmed) {
            out.push(trimmed.to_string());
        }
    }
    out
}

fn physical_nic_priority(name: &str, has_gateway: bool) -> u8 {
    let lower = name.to_ascii_lowercase();
    let media_rank = if lower.contains("ethernet")
        || lower.contains("以太网")
        || lower == "en0"
        || lower.starts_with("eth")
    {
        0u8
    } else if lower.contains("wi-fi")
        || lower.contains("wlan")
        || lower.contains("wireless")
        || lower == "en1"
    {
        1u8
    } else {
        2u8
    };
    if has_gateway {
        media_rank
    } else {
        10u8 + media_rank
    }
}

/// Selects a genuine physical outbound network interface from `(name, is_up, has_gateway)` candidates.
/// Never falls back to virtual/TUN adapters: returns `Err(EnvShieldError::NoPhysicalInterface)` if all
/// active interfaces are virtual or offline.
pub fn select_physical_outbound_iface(
    candidates: &[(String, bool, bool)],
    preferred: Option<&str>,
) -> Result<String, EnvShieldError> {
    if let Some(pref) = preferred.map(str::trim).filter(|s| !s.is_empty()) {
        if !is_virtual_or_tun_interface_name(pref) {
            if let Some((matched, _, _)) = candidates.iter().find(|(name, is_up, _)| {
                *is_up
                    && !is_virtual_or_tun_interface_name(name)
                    && name.trim().eq_ignore_ascii_case(pref)
            }) {
                return Ok(matched.trim().to_string());
            }
        }
    }

    let mut valid: Vec<(u8, String)> = candidates
        .iter()
        .filter(|(name, is_up, _)| *is_up && !is_virtual_or_tun_interface_name(name))
        .map(|(name, _, has_gw)| {
            let clean = name.trim().to_string();
            (physical_nic_priority(&clean, *has_gw), clean)
        })
        .collect();

    if valid.is_empty() {
        return Err(EnvShieldError::NoPhysicalInterface);
    }

    valid.sort_by_key(|(prio, _)| *prio);
    Ok(valid.remove(0).1)
}

/// Enumerates host network interfaces as `(iface_name, is_up, has_gateway_or_lan_ip)`.
/// If an adapter's underlying hardware description reveals a virtual driver (e.g., Wintun) despite
/// a custom friendly name, it is omitted from physical candidates.
pub fn enumerate_host_network_interfaces() -> Vec<(String, bool, bool)> {
    #[cfg(windows)]
    {
        use crate::hub::proxy_gate::is_valid_lan_ipv4;
        use std::net::Ipv4Addr;
        use windows::Win32::Foundation::ERROR_BUFFER_OVERFLOW;
        use windows::Win32::NetworkManagement::IpHelper::{
            GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST,
            GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH,
        };
        use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

        unsafe {
            let flags = GAA_FLAG_SKIP_ANYCAST
                | GAA_FLAG_SKIP_MULTICAST
                | GAA_FLAG_SKIP_DNS_SERVER
                | GAA_FLAG_INCLUDE_GATEWAYS;
            let mut size: u32 = 32 * 1024;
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

            let mut out = Vec::new();
            let mut cur = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
            while !cur.is_null() {
                let ad = &*cur;
                let is_up = ad.OperStatus.0 == 1;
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
                if !fname.trim().is_empty() {
                    let has_gw_ptr = !ad.FirstGatewayAddress.is_null();
                    let mut has_lan_ip = false;
                    let mut ua = ad.FirstUnicastAddress;
                    while !ua.is_null() {
                        let u = &*ua;
                        let sa = u.Address.lpSockaddr;
                        if !sa.is_null() && (*sa).sa_family == AF_INET {
                            let sin = &*(sa as *const SOCKADDR_IN);
                            let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.S_un.S_addr));
                            if is_valid_lan_ipv4(ip) {
                                has_lan_ip = true;
                                break;
                            }
                        }
                        ua = u.Next;
                    }
                    // If Description exposes a virtual driver (e.g., Wintun) while FriendlyName was customized,
                    // expose the combined virtual hint so virtual filtering reliably catches it.
                    let effective_name = if !is_virtual_or_tun_interface_name(&fname)
                        && is_virtual_or_tun_interface_name(&combined)
                    {
                        format!("{} ({})", fname.trim(), desc.trim())
                    } else {
                        fname.trim().to_string()
                    };
                    out.push((effective_name, is_up, has_gw_ptr && has_lan_ip));
                }
                cur = ad.Next;
            }
            out
        }
    }

    #[cfg(not(windows))]
    {
        let mut default_route_iface = String::new();
        #[cfg(target_os = "macos")]
        {
            if let Ok(out) = crate::hub::exec::run_cmd_timeout(
                std::path::Path::new("/sbin/route"),
                &["-n", "get", "default"],
                std::time::Duration::from_secs(2),
            ) {
                for line in out.lines() {
                    if let Some(rest) = line.trim().strip_prefix("interface:") {
                        default_route_iface = rest.trim().to_string();
                        break;
                    }
                }
            }
        }

        let mut out: Vec<(String, bool, bool)> = Vec::new();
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
                    if !is_loopback && !ifa.ifa_name.is_null() && !ifa.ifa_addr.is_null() {
                        if (*ifa.ifa_addr).sa_family as i32 == libc::AF_INET {
                            let if_name = std::ffi::CStr::from_ptr(ifa.ifa_name)
                                .to_string_lossy()
                                .into_owned();
                            if !out.iter().any(|(n, _, _)| n == &if_name) {
                                let has_gw = if !default_route_iface.is_empty() {
                                    if_name == default_route_iface
                                } else {
                                    if_name.starts_with("en") || if_name.starts_with("eth")
                                };
                                out.push((if_name, is_up, has_gw));
                            }
                        }
                    }
                    cur = ifa.ifa_next;
                }
                libc::freeifaddrs(ifap);
            }
        }
        out
    }
}

/// Lists all active (`is_up == true`) interface names on the host (including virtual/TUN adapters).
pub fn list_active_host_adapter_names() -> Vec<String> {
    enumerate_host_network_interfaces()
        .into_iter()
        .filter(|(_, is_up, _)| *is_up)
        .map(|(name, _, _)| name)
        .collect()
}
