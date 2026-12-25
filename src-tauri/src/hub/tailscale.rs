//! Tailscale 环境体检、路由解析、无冲突端口分配与服务暴露管理。

use super::exec::{find_tailscale_bin, hidden_command, run_cmd_timeout};
use super::{HubActionResult, TailscaleEnvStatus, TailscaleRouteInfo, TAILSCALE_FUNNEL_PORTS};
use crate::config::HubServiceProfile;
use crate::AppError;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

fn parse_port_from_target(target: &str) -> Option<u16> {
    let after_colon = target.rsplit(':').next()?;
    let digits: String = after_colon
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse::<u16>().ok()
}

pub fn parse_tailscale_serve_routes(
    json_raw: &str,
    dns_name: Option<&str>,
) -> Vec<TailscaleRouteInfo> {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(json_raw.as_bytes()) else {
        return Vec::new();
    };
    let mut routes = Vec::new();
    let allow_funnel = v.get("AllowFunnel").and_then(|x| x.as_object());
    if let Some(web) = v.get("Web").and_then(|x| x.as_object()) {
        for (host_port, cfg) in web {
            let Some(port_str) = host_port.rsplit(':').next() else {
                continue;
            };
            let Ok(https_port) = port_str.parse::<u16>() else {
                continue;
            };
            let host = host_port
                .rsplit_once(':')
                .map(|(h, _)| h.trim_end_matches('.'))
                .or(dns_name)
                .unwrap_or("localhost");
            let is_funnel = allow_funnel
                .and_then(|af| af.get(host_port))
                .and_then(|b| b.as_bool())
                .unwrap_or(false);
            if let Some(handlers) = cfg.get("Handlers").and_then(|h| h.as_object()) {
                for (mount_path, handler) in handlers {
                    let target = handler
                        .get("Proxy")
                        .and_then(|p| p.as_str())
                        .unwrap_or("")
                        .to_string();
                    if target.is_empty() {
                        continue;
                    }
                    let local_port = parse_port_from_target(&target);
                    let suffix = if mount_path == "/" {
                        ""
                    } else {
                        mount_path.as_str()
                    };
                    let url = if https_port == 443 {
                        format!("https://{}{}", host, suffix)
                    } else {
                        format!("https://{}:{}{}", host, https_port, suffix)
                    };
                    routes.push(TailscaleRouteInfo {
                        https_port,
                        local_port,
                        target,
                        funnel_public: is_funnel,
                        url,
                    });
                }
            }
        }
    }
    routes
}

pub fn inspect_tailscale_env() -> TailscaleEnvStatus {
    let Some(bin) = find_tailscale_bin() else {
        return TailscaleEnvStatus {
            installed: false,
            bin_path: None,
            service_running: false,
            logged_in: false,
            backend_state: "NotInstalled".to_string(),
            dns_name: None,
            tailscale_ip: None,
            funnel_ready: false,
            hint: "还没装 Tailscale（最稳的免费固定域名线路）。点「一键安装」或去官网装完登录，智枢会自动亮绿灯。".to_string(),
            active_routes: Vec::new(),
        };
    };

    let status_res = run_cmd_timeout(&bin, &["status", "--json"], Duration::from_secs(3));
    let Ok(status_raw) = status_res else {
        let err = status_res.unwrap_err();
        let service_down = err.contains("failed to connect")
            || err.contains("pipe")
            || err.contains("tailscaled");
        return TailscaleEnvStatus {
            installed: true,
            bin_path: Some(bin.display().to_string()),
            service_running: !service_down,
            logged_in: false,
            backend_state: if service_down {
                "ServiceStopped".to_string()
            } else {
                "Error".to_string()
            },
            dns_name: None,
            tailscale_ip: None,
            funnel_ready: false,
            hint: if service_down {
                "电脑已装 Tailscale，但后台服务没启动。点一下「拉起 Tailscale」或在开始菜单打开 Tailscale 即可恢复。".to_string()
            } else {
                format!("读取 Tailscale 状态失败：{}", err)
            },
            active_routes: Vec::new(),
        };
    };

    let parsed: serde_json::Value = serde_json::from_slice(status_raw.as_bytes()).unwrap_or_default();
    let backend_state = parsed
        .get("BackendState")
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown")
        .to_string();
    let logged_in = backend_state == "Running";
    let dns_name = parsed
        .get("Self")
        .and_then(|s| s.get("DNSName"))
        .and_then(|d| d.as_str())
        .map(|s| s.trim().trim_end_matches('.').to_string())
        .filter(|s| !s.is_empty());
    let tailscale_ip = parsed
        .get("TailscaleIPs")
        .and_then(|a| a.as_array())
        .and_then(|arr| {
            arr.iter()
                .find_map(|x| x.as_str().filter(|ip| !ip.contains(':')))
        })
        .map(ToString::to_string);
    let funnel_ready = parsed
        .get("Self")
        .and_then(|s| s.get("Capabilities"))
        .and_then(|c| c.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str())
                .any(|cap| cap.contains("funnel"))
        })
        .unwrap_or(false);

    let active_routes = if logged_in {
        run_cmd_timeout(&bin, &["serve", "status", "--json"], Duration::from_secs(3))
            .map(|raw| parse_tailscale_serve_routes(&raw, dns_name.as_deref()))
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let hint = if backend_state == "Stopped" {
        "Tailscale 开关已关闭。点「打开并连接 Tailscale」后刷新状态。".to_string()
    } else if !logged_in {
        format!(
            "Tailscale 后台已跑起来，但还没完成登录（当前状态：{}）。点「打开 Tailscale 登录」后刷新即可。",
            backend_state
        )
    } else if dns_name.is_none() {
        "Tailscale 已登录，但未检测到固定域名。请去 Tailscale 后台打开 MagicDNS。".to_string()
    } else if !funnel_ready {
        "Tailscale 内网直连已就绪！如需给云电脑公网连接，点一下「开 Funnel 权限」允许公网访问。"
            .to_string()
    } else {
        format!(
            "Tailscale 已全线就绪（{}），支持内网私密直连与公网固定域名。",
            dns_name.as_deref().unwrap_or("")
        )
    };

    TailscaleEnvStatus {
        installed: true,
        bin_path: Some(bin.display().to_string()),
        service_running: true,
        logged_in,
        backend_state,
        dns_name,
        tailscale_ip,
        funnel_ready,
        hint,
        active_routes,
    }
}

pub(super) fn exact_local_root(route: &TailscaleRouteInfo, port: u16) -> bool {
    port != 0
        && route.local_port == Some(port)
        && route.url.strip_prefix("https://").is_some_and(|host| !host.trim_end_matches('/').contains('/'))
        && ["127.0.0.1", "localhost", "[::1]"].iter().any(|host| {
            route.target.strip_suffix('/').unwrap_or(&route.target) == format!("http://{host}:{port}")
        })
}

// The UI lists HTTP proxies. For allocation also reserve every static, mounted,
// foreground and raw TCP binding so an absent proxy never means "available".
fn allocation_routes(raw: &str) -> Result<Vec<TailscaleRouteInfo>, AppError> {
    let invalid = || AppError::Tunnel("无法确认现有 Tailscale 映射，已保留原配置，请刷新后重试".into());
    let value: serde_json::Value = serde_json::from_slice(raw.as_bytes()).map_err(|_| invalid())?;
    let config = value.as_object().ok_or_else(invalid)?;
    let mut routes = parse_tailscale_serve_routes(raw, None);
    let mut reserved = HashSet::new();
    let mut views = vec![config];
    if let Some(foreground) = config.get("Foreground").filter(|v| !v.is_null()) {
        for view in foreground.as_object().ok_or_else(invalid)?.values() {
            views.push(view.as_object().ok_or_else(invalid)?);
        }
    }
    for (i, view) in views.into_iter().enumerate() {
        for section in ["Web", "TCP", "AllowFunnel"] {
            let Some(map) = view.get(section).filter(|v| !v.is_null()) else { continue };
            for (addr, entry) in map.as_object().ok_or_else(invalid)? {
                let port = addr.rsplit(':').next().and_then(|p| p.parse::<u16>().ok()).ok_or_else(invalid)?;
                let backed = routes.iter().any(|r| r.https_port == port);
                let occupied = match section {
                    "Web" => {
                        let handlers = entry.get("Handlers").and_then(|v| v.as_object()).ok_or_else(invalid)?;
                        handlers.len() != 1 || !handlers.contains_key("/") || !backed
                            || entry.pointer("/Handlers/~1/Proxy").and_then(|v| v.as_str()).is_none()
                    }
                    "TCP" => !backed || entry.get("TCPForward").is_some()
                        || entry.get("HTTPS").and_then(|v| v.as_bool()) != Some(true),
                    _ => entry.as_bool().ok_or_else(invalid)? && view.get("Web").and_then(|v| v.get(addr)).is_none(),
                };
                if i > 0 || occupied { reserved.insert(port); }
            }
        }
    }
    for https_port in reserved {
        routes.push(TailscaleRouteInfo {
            https_port, local_port: None, target: String::new(), funnel_public: false, url: String::new(),
        });
    }
    Ok(routes)
}

pub fn reclaim_stale_funnel_routes<F, R>(
    active_routes: &[TailscaleRouteInfo],
    effective_port: u16,
    is_listening: F,
    mut run: R,
) -> Vec<TailscaleRouteInfo>
where
    F: Fn(u16) -> bool,
    R: FnMut(&[&str]) -> Result<String, String>,
{
    let mut stale_ports: HashSet<u16> = HashSet::new();
    for port in TAILSCALE_FUNNEL_PORTS {
        let matching: Vec<&TailscaleRouteInfo> = active_routes
            .iter()
            .filter(|r| r.https_port == port)
            .collect();
        if matching.len() != 1 {
            continue;
        }
        let all_stale_funnel = matching.iter().all(|r| {
            r.funnel_public
                && r.local_port != Some(effective_port)
                && r.local_port.is_some_and(|p| exact_local_root(r, p) && !is_listening(p))
        });
        if all_stale_funnel {
            let flag = format!("--https={}", port);
            if run(&["funnel", &flag, "off"]).is_ok() {
                stale_ports.insert(port);
            }
        }
    }
    active_routes
        .iter()
        .filter(|r| !stale_ports.contains(&r.https_port))
        .cloned()
        .collect()
}

fn is_local_port_listening(port: u16) -> bool {
    let v4 = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    if std::net::TcpStream::connect_timeout(&v4, Duration::from_millis(120)).is_ok() {
        return true;
    }
    let v6 = std::net::SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 1], port));
    std::net::TcpStream::connect_timeout(&v6, Duration::from_millis(120)).is_ok()
}

/// 智能分配 Tailscale 端口：内网 serve 自由用本机端口（不限数量），公网 funnel 从官方 443/8443/10000 自动避让冲突。
pub fn choose_tailscale_port(
    profile: &HubServiceProfile,
    effective_port: u16,
    requested_mode: &str,
    active_routes: &[TailscaleRouteInfo],
) -> Result<u16, AppError> {
    if profile.exposure == "none" {
        return Err(AppError::Config(format!(
            "「{}」仅限本机使用（exposure=none），不支持通过 Tailscale 对外暴露。",
            profile.name
        )));
    }
    if requested_mode != "funnel" {
        let p = if profile.tailscale_port > 0
            && !TAILSCALE_FUNNEL_PORTS.contains(&profile.tailscale_port)
        {
            profile.tailscale_port
        } else if effective_port > 0 {
            effective_port
        } else {
            8443
        };
        if active_routes.iter().any(|r| r.https_port == p && (r.funnel_public || !exact_local_root(r, effective_port))) {
            return Err(AppError::Tunnel(format!("Tailscale 的 {p} 端口已有其他映射，请选择空闲端口")));
        }
        return Ok(p);
    }

    if let Some(existing) = active_routes.iter().find(|r| {
        r.funnel_public && exact_local_root(r, effective_port)
            && TAILSCALE_FUNNEL_PORTS.contains(&r.https_port)
            && active_routes.iter().filter(|other| other.https_port == r.https_port).count() == 1
    }) {
        return Ok(existing.https_port);
    }

    let occupied: HashSet<u16> = active_routes
        .iter()
        .map(|r| r.https_port)
        .collect();

    if TAILSCALE_FUNNEL_PORTS.contains(&profile.tailscale_port)
        && !occupied.contains(&profile.tailscale_port)
    {
        return Ok(profile.tailscale_port);
    }

    let preferred_order = if profile.kind == "builtin_mcp" {
        [443u16, 8443, 10000]
    } else {
        [8443u16, 10000, 443]
    };

    preferred_order
        .into_iter()
        .find(|p| !occupied.contains(p))
        .ok_or_else(|| {
            AppError::Tunnel(
                "Tailscale 专属公网访问开关最多同时开放 3 个端口（443 / 8443 / 10000），目前已全占满。建议把只需要自己手机访问的软件改为「仅自己设备(内网)」模式，内网不限数量且更安全！".into(),
            )
        })
}

pub fn expose_service_tailscale(
    profile: &HubServiceProfile,
    effective_port: u16,
    requested_mode: &str,
) -> Result<HubActionResult, AppError> {
    if profile.exposure == "none" {
        return Err(AppError::Config(format!(
            "「{}」仅限本机使用（exposure=none），不支持通过 Tailscale 对外暴露。",
            profile.name
        )));
    }
    if effective_port == 0 {
        return Err(AppError::Config(
            "该工具没有监听本地端口，无需做端口映射。".into(),
        ));
    }
    let env = inspect_tailscale_env();
    let Some(bin_str) = env.bin_path else {
        return Err(AppError::Tunnel(
            "还没安装 Tailscale，请先切到「三步向导」完成安装。".into(),
        ));
    };
    if !env.service_running {
        return Err(AppError::Tunnel(
            "Tailscale 后台服务未运行，请先点「拉起 Tailscale」。".into(),
        ));
    }
    if !env.logged_in {
        return Err(AppError::Tunnel(
            "Tailscale 尚未登录，请先完成登录后重试。".into(),
        ));
    }
    let dns = env.dns_name.ok_or_else(|| {
        AppError::Tunnel("未读取到 Tailscale 域名，请先在网页后台打开 MagicDNS。".into())
    })?;

    let mode = if requested_mode == "funnel" {
        "funnel"
    } else {
        "serve"
    };
    let bin = PathBuf::from(bin_str);
    let read_routes = || {
        let raw = run_cmd_timeout(&bin, &["serve", "status", "--json"], Duration::from_secs(3))
            .map_err(|_| AppError::Tunnel("暂时读不到 Tailscale 映射，未更改端口，请稍后重试".into()))?;
        allocation_routes(&raw)
    };
    let routes = read_routes()?;
    let ts_port = match choose_tailscale_port(profile, effective_port, mode, &routes) {
        Ok(port) => port,
        // Reclaim only the selected service's previous direct binding when
        // moving it behind a gate and all public slots are already occupied.
        Err(err) if mode == "funnel" && profile.port != 0 && profile.port != effective_port => {
            let prior: Vec<_> = routes.iter().filter(|r| r.https_port == profile.tailscale_port)
                .cloned().collect();
            if prior.len() != 1 || !exact_local_root(&prior[0], profile.port) {
                return Err(err);
            }
            let remaining = reclaim_stale_funnel_routes(
                &prior, effective_port, is_local_port_listening,
                |args| run_cmd_timeout(&bin, args, Duration::from_secs(4)),
            );
            if !remaining.is_empty() { return Err(err); }
            choose_tailscale_port(profile, effective_port, mode, &read_routes()?)?
        }
        Err(err) => return Err(err),
    };
    let port_flag = format!("--https={}", ts_port);
    let target = format!("http://127.0.0.1:{}", effective_port);

    let subcmd = if mode == "funnel" { "funnel" } else { "serve" };
    run_cmd_timeout(
        &bin,
        &[subcmd, "--bg", &port_flag, &target],
        Duration::from_secs(12),
    )
    .map_err(|e| {
        if mode == "funnel" {
            AppError::Tunnel(format!(
                "开启公网访问失败，请在 Tailscale 网页后台确认已打开公网访问权限，或改选「仅自己设备」内网模式\n[技术详情] {}",
                e
            ))
        } else {
            AppError::Tunnel(format!("开启 Tailscale 内网访问失败\n[技术详情] {}", e))
        }
    })?;

    super::invalidate_hub_env_cache();
    let exposed_url = if ts_port == 443 {
        format!("https://{}", dns)
    } else {
        format!("https://{}:{}", dns, ts_port)
    };

    Ok(HubActionResult {
        ok: true,
        message: if mode == "funnel" {
            format!("已通过 Tailscale 公网暴露「{}」（端口 {}）", profile.name, ts_port)
        } else {
            format!("已通过 Tailscale 私有内网暴露「{}」（仅自己设备可连）", profile.name)
        },
        url: Some(exposed_url),
        detail: Some(format!("https_port={}", ts_port)),
    })
}

pub fn collect_tailscale_ports_to_close(
    _profile: &HubServiceProfile,
    effective_port: u16,
    gate_port: Option<u16>,
    active_routes: &[TailscaleRouteInfo],
) -> HashSet<u16> {
    active_routes.iter().filter(|route| {
        [Some(effective_port), gate_port].into_iter().flatten().any(|port| {
            port != 0 && route.local_port == Some(port) && ["127.0.0.1", "localhost", "[::1]"].iter().any(|host| {
                route.target.strip_suffix('/').unwrap_or(&route.target) == format!("http://{host}:{port}")
            })
        })
    }).map(|route| route.https_port).collect()
}

pub fn unexpose_service_tailscale(
    profile: &HubServiceProfile,
    effective_port: u16,
) -> Result<HubActionResult, AppError> {
    unexpose_service_tailscale_with_gate(profile, effective_port, None)
}

pub fn unexpose_service_tailscale_with_gate(
    profile: &HubServiceProfile,
    effective_port: u16,
    gate_port: Option<u16>,
) -> Result<HubActionResult, AppError> {
    let bin = find_tailscale_bin();
    let result = revoke_routes(profile, effective_port, gate_port, |args| {
        let bin = bin.as_deref().ok_or_else(|| "找不到 Tailscale，无法确认路由状态".to_string())?;
        run_cmd_timeout(bin, args, Duration::from_secs(4))
    });
    super::invalidate_hub_env_cache();
    Ok(result)
}

fn revoke_routes(
    profile: &HubServiceProfile,
    effective_port: u16,
    gate_port: Option<u16>,
    mut run: impl FnMut(&[&str]) -> Result<String, String>,
) -> HubActionResult {
    let result = (|| -> Result<(), String> {
        let mut attempted = HashSet::new();
        loop {
            let raw = run(&["serve", "status", "--json"])?;
            let config: serde_json::Value = serde_json::from_slice(raw.as_bytes()).map_err(|e| format!("路由状态无效：{e}"))?;
            let config = config.as_object().ok_or("无效的 Tailscale 配置")?;
            let routes = parse_tailscale_serve_routes(&raw, None);
            let ports = collect_tailscale_ports_to_close(profile, effective_port, gate_port, &routes);
            let mut counts = std::collections::HashMap::new();
            if let Some(web) = config.get("Web").filter(|web| !web.is_null()) {
                for (host, entry) in web.as_object().ok_or("无效的 Web 路由")? {
                    let port = host.rsplit_once(':').and_then(|(_, port)| port.parse::<u16>().ok()).ok_or("无效的路由端口")?;
                    let handlers = entry.get("Handlers").and_then(|h| h.as_object()).ok_or("无法核对路由处理程序")?;
                    *counts.entry(port).or_insert(0) += handlers.len();
                }
            }
            let Some(port) = ports.into_iter().min() else { return Ok(()) };
            if !attempted.insert(port) { return Err(format!("撤销后端口 {port} 的路由仍然存在")); }
            if counts.get(&port) != Some(&1) { return Err(format!("端口 {port} 包含共享路由，无法独立撤销")); }
            let route = routes.iter().find(|route| route.https_port == port).ok_or("路由状态不一致")?;
            let mode = if route.funnel_public { "funnel" } else { "serve" };
            run(&[mode, &format!("--https={port}"), "off"]).map_err(|e| format!("关闭 {mode} 端口 {port} 失败：{e}"))?;
        }
    })();
    HubActionResult {
        ok: result.is_ok(),
        message: result.err().unwrap_or_else(|| format!("已停止暴露「{}」", profile.name)),
        url: None,
        detail: None,
    }
}

#[cfg(test)]
mod revoke_tests {
    use super::*;

    #[test]
    fn reclaims_zombie_funnel_routes_pointing_to_unlistening_local_ports() {
        let live_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let live_port = live_listener.local_addr().unwrap().port();
        let dead_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let dead_port = dead_listener.local_addr().unwrap().port();
        drop(dead_listener);

        let routes = vec![
            TailscaleRouteInfo {
                https_port: 443,
                local_port: Some(live_port),
                target: format!("http://127.0.0.1:{}", live_port),
                funnel_public: true,
                url: "https://pc.tail123.ts.net".to_string(),
            },
            TailscaleRouteInfo {
                https_port: 8443,
                local_port: Some(dead_port),
                target: format!("http://127.0.0.1:{}", dead_port),
                funnel_public: true,
                url: "https://pc.tail123.ts.net:8443".to_string(),
            },
            TailscaleRouteInfo {
                https_port: 10000,
                local_port: Some(live_port),
                target: format!("http://127.0.0.1:{}", live_port),
                funnel_public: true,
                url: "https://pc.tail123.ts.net:10000".to_string(),
            },
        ];

        let mut off_calls: Vec<Vec<String>> = Vec::new();
        let remaining = reclaim_stale_funnel_routes(&routes, 19999, is_local_port_listening, |args| {
            off_calls.push(args.iter().map(|s| (*s).to_string()).collect());
            Ok(String::new())
        });

        assert_eq!(off_calls, vec![vec!["funnel", "--https=8443", "off"]]);
        assert_eq!(remaining.len(), 2);
        assert!(!remaining.iter().any(|r| r.https_port == 8443));

        let sample_svc = HubServiceProfile {
            id: "sample-gateway".to_string(),
            name: "测试网关".to_string(),
            kind: "local_http".to_string(),
            port: 8791,
            launch_path: None,
            launch_args: Vec::new(),
            exposure: "serve".to_string(),
            tailscale_port: 10000,
            description: String::new(),
            guide_url: None,
            pinned_in_menu: false,
        };
        let chosen = choose_tailscale_port(&sample_svc, 19999, "funnel", &remaining)
            .expect("reclaimed 8443 should be available");
        assert_eq!(chosen, 8443);
    }

    #[test]
    fn allocation_avoids_shared_static_private_tcp_and_foreground_bindings() {
        let profile = crate::config::default_hub_services().remove(0);
        let raw = r#"{"Web":{
            "host:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:3010"}}},
            "host:8443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:3010"},"/docs":{"Path":"docs"}}}
        },"AllowFunnel":{"host:8443":true},"TCP":{"3010":{"TCPForward":"localhost:9000"}}}"#;
        let routes = allocation_routes(raw).unwrap();
        assert_eq!(choose_tailscale_port(&profile, 3010, "funnel", &routes).unwrap(), 10000);
        assert!(choose_tailscale_port(&profile, 3010, "serve", &routes).is_err());
        let mut busy = routes.clone();
        busy.extend(allocation_routes(r#"{"Foreground":{"app":{"TCP":{"10000":{"HTTPS":true}}}}}"#).unwrap());
        assert!(choose_tailscale_port(&profile, 3010, "funnel", &busy).is_err());
        let remaining = reclaim_stale_funnel_routes(&busy, 4000, |_| false, |_| panic!("shared or private"));
        assert_eq!(remaining.len(), busy.len());
        assert!(allocation_routes(r#"{"Web":[]}"#).is_err());
        assert!(allocation_routes("not json").is_err());
        assert!(allocation_routes("{}").unwrap().is_empty());
    }

    #[test]
    fn confirms_removal_and_preserves_foreign_backends() {
        let profile = crate::config::default_hub_services().remove(0);
        for scenario in ["failure", "residual", "foreign", "removed"] {
            let mut closes = 0;
            let result = revoke_routes(&profile, 8080, None, |args| {
                if args == ["serve", "status", "--json"] {
                    if scenario == "removed" && closes > 0 { return Ok("{}".into()); }
                    let host = if scenario == "foreign" { "192.0.2.1" } else { "127.0.0.1" };
                    return Ok(serde_json::json!({"Web":{"node:443":{"Handlers":{"/":{"Proxy":format!("http://{host}:8080")}}}}}).to_string());
                }
                assert_eq!(args, ["serve", "--https=443", "off"]);
                closes += 1;
                if scenario == "failure" { Err("denied".into()) } else { Ok(String::new()) }
            });
            assert_eq!(result.ok, matches!(scenario, "foreign" | "removed"));
            assert_eq!(closes, usize::from(scenario != "foreign"));
        }
    }
}

/// 查找 Windows Tailscale 托盘程序 `tailscale-ipn.exe`（支持 ProgramFiles / ProgramFiles(x86) 与 CLI 同级目录回退）。
pub fn find_tailscale_ipn_exe(cli_bin: Option<&Path>) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(cli) = cli_bin {
            if let Some(dir) = cli.parent() {
                candidates.push(dir.join("tailscale-ipn.exe"));
            }
        }
        if let Ok(pf) = std::env::var("ProgramFiles") {
            let trimmed = pf.trim();
            if !trimmed.is_empty() {
                candidates.push(PathBuf::from(trimmed).join(r"Tailscale\tailscale-ipn.exe"));
            }
        }
        if let Ok(pf86) = std::env::var("ProgramFiles(x86)") {
            let trimmed = pf86.trim();
            if !trimmed.is_empty() {
                candidates.push(PathBuf::from(trimmed).join(r"Tailscale\tailscale-ipn.exe"));
            }
        }
        candidates.push(PathBuf::from(r"C:\Program Files\Tailscale\tailscale-ipn.exe"));
        candidates.push(PathBuf::from(r"C:\Program Files (x86)\Tailscale\tailscale-ipn.exe"));
        candidates.into_iter().find(|p| p.is_file())
    }
    #[cfg(not(windows))]
    {
        let _ = cli_bin;
        None
    }
}

// Called only from an explicit user action, never during a health check.
// No preferences or `--reset` flags are supplied. A rejected reconnect retains its
// diagnostic detail and guides the user to the tray UI.
pub fn resume_stopped_client_detailed(
    mut run: impl FnMut(&[&str]) -> Result<String, String>,
) -> (String, Option<String>) {
    let state = |text: String| {
        serde_json::from_slice::<serde_json::Value>(text.as_bytes())
            .ok()
            .and_then(|v| v["BackendState"].as_str().map(str::to_owned))
            .unwrap_or_default()
    };
    let before = run(&["status", "--json"]).map(state).unwrap_or_default();
    if before != "Stopped" {
        return (before, None);
    }
    if let Err(err) = run(&["up"]) {
        let detail = err.trim().to_string();
        return (
            before,
            if detail.is_empty() {
                Some("tailscale up 返回非零退出码".to_string())
            } else {
                Some(detail)
            },
        );
    }
    (run(&["status", "--json"]).map(state).unwrap_or_default(), None)
}

#[cfg(test)]
fn resume_stopped_client(run: impl FnMut(&[&str]) -> Result<String, String>) -> String {
    resume_stopped_client_detailed(run).0
}

#[test]
fn resume_only_stopped_and_verify_after_up() {
    for before in ["Stopped", "Running", "NeedsLogin", "Starting", "Unknown"] {
        let mut attempts = 0;
        let result = resume_stopped_client(|args| {
            if args == ["up"] {
                attempts += 1;
                return Ok(String::new());
            }
            assert_eq!(args, ["status", "--json"]);
            let status = if attempts == 0 { before } else { "Running" };
            Ok(serde_json::json!({"BackendState":status}).to_string())
        });
        assert_eq!(attempts, usize::from(before == "Stopped"));
        assert_eq!(result, if before == "Stopped" { "Running" } else { before });
    }
    let stayed_off = resume_stopped_client(|args| match args {
        ["status", "--json"] => Ok(r#"{"BackendState":"Stopped"}"#.to_owned()),
        ["up"] => Err("not allowed".into()),
        _ => panic!("unexpected parameters"),
    });
    assert_eq!(stayed_off, "Stopped");
}

pub fn launch_tailscale_gui_or_install(action: &str) -> Result<HubActionResult, AppError> {
    super::invalidate_hub_env_cache();
    #[cfg(windows)]
    match action {
        "tailscale_winget" => {
            let ps_cmd = "winget install --id Tailscale.Tailscale -e --accept-source-agreements --accept-package-agreements; Write-Host ''; Write-Host '安装完成后请登录 Tailscale，然后回到智枢点「重新体检」即可。' -ForegroundColor Green; pause";
            Command::new("powershell")
                .args(["-NoProfile", "-NoExit", "-Command", ps_cmd])
                .spawn()
                .map_err(|e| AppError::Io(format!("无法启动安装窗口：{}", e)))?;
            Ok(HubActionResult {
                ok: true,
                message: "已打开 Tailscale 一键安装窗口，装完登录回来点「重新体检」即可。"
                    .to_string(),
                url: None,
                detail: None,
            })
        }
        "tailscale_launch_gui" => {
            let svc_stopped = run_cmd_timeout(
                Path::new("sc"),
                &["query", "Tailscale"],
                Duration::from_secs(3),
            )
            .map(|out| !out.to_ascii_uppercase().contains("RUNNING"))
            .unwrap_or(false);

            if svc_stopped {
                let start_svc_ps = "Start-Process powershell -Verb RunAs -ArgumentList '-NoProfile -WindowStyle Hidden -Command \"Set-Service Tailscale -StartupType Automatic; Start-Service Tailscale\"' -Wait";
                let _ = run_cmd_timeout(
                    Path::new("powershell"),
                    &["-NoProfile", "-WindowStyle", "Hidden", "-Command", start_svc_ps],
                    Duration::from_secs(20),
                );
            }

            let ts_opt = find_tailscale_bin();
            let opened = find_tailscale_ipn_exe(ts_opt.as_deref())
                .is_some_and(|ipn| Command::new(ipn).spawn().is_ok());
            if let Some(ts) = ts_opt {
                let (status, up_err) = resume_stopped_client_detailed(|args| {
                    run_cmd_timeout(&ts, args, Duration::from_secs(5))
                });
                super::invalidate_hub_env_cache();
                let mut detail: Option<String> = None;
                let message = match status.as_str() {
                    "Running" => "Tailscale 已连接，右下角托盘可查看状态。请返回智枢刷新。",
                    "Stopped" => {
                        if let Some(ref err) = up_err {
                            detail = Some(format!(
                                "tailscale up 未能直接拉起（{}）。请点右下角系统托盘（含 ^ 隐藏图标）里的 Tailscale 图标打开连接开关。",
                                err
                            ));
                        } else if opened {
                            detail = Some(
                                "已打开 Tailscale 托盘程序，请在右下角托盘菜单中手动打开连接开关。"
                                    .to_string(),
                            );
                        }
                        "开关仍关闭。请点击右下角系统托盘（含 ^ 隐藏图标）里的 Tailscale，打开连接后再回智枢刷新。"
                    }
                    "NeedsLogin" if opened => "请从右下角托盘打开 Tailscale，完成登录后刷新。",
                    "NeedsLogin" => {
                        hidden_command(&ts).arg("up").spawn()
                            .map_err(|_| AppError::Io("无法打开登录，请从开始菜单启动 Tailscale。".into()))?;
                        "请在浏览器登录 Tailscale，完成后回智枢刷新。"
                    }
                    "Starting" => "Tailscale 正在连接，请稍后在右下角托盘查看状态。",
                    _ if opened => "请查看右下角托盘中的 Tailscale 图标，确认服务和连接开关后刷新。",
                    _ => return Err(AppError::Config("未能启动 Tailscale，请从开始菜单打开并检查后台服务。".into())),
                };
                return Ok(HubActionResult {
                    ok: status != "Stopped",
                    message: message.into(),
                    url: None,
                    detail,
                });
            }
            if opened {
                return Ok(HubActionResult {
                    ok: true,
                    message: "请在右下角托盘（含隐藏图标）打开 Tailscale，登录并连接后刷新。".into(),
                    url: None,
                    detail: None,
                });
            }
            Err(AppError::Config(
                "未找到 Tailscale 程序，请先点「一键安装 Tailscale」。".into(),
            ))
        }
        _ => Err(AppError::Config("不支持的辅助动作".into())),
    }
    #[cfg(target_os = "macos")]
    {
        match action {
            "tailscale_launch_gui" => {
                if Path::new("/Applications/Tailscale.app").exists() {
                    let _ = Command::new("/usr/bin/open").args(["-a", "Tailscale"]).spawn();
                    return Ok(HubActionResult {
                        ok: true,
                        message: "已打开 Tailscale 客户端（请在顶部状态栏图标里登录并连接，完成后点「刷新」）。".to_string(),
                        url: None,
                        detail: None,
                    });
                }
                if let Some(ts) = find_tailscale_bin() {
                    let _ = hidden_command(&ts).arg("up").spawn();
                    return Ok(HubActionResult {
                        ok: true,
                        message: "已发送 Tailscale 启动指令，请留意弹出的登录页面。".to_string(),
                        url: None,
                        detail: None,
                    });
                }
                Err(AppError::Config(
                    "未在「应用程序」中找到 Tailscale，请在 Mac App Store 或官网安装 Tailscale 后重试。".into(),
                ))
            }
            "tailscale_winget" => {
                let _ = Command::new("/usr/bin/open")
                    .arg("https://tailscale.com/download/mac")
                    .spawn();
                Ok(HubActionResult {
                    ok: true,
                    message: "已在浏览器打开 Tailscale macOS 官方下载页，安装登录完成后点「刷新」即可。".to_string(),
                    url: Some("https://tailscale.com/download/mac".to_string()),
                    detail: None,
                })
            }
            _ => Err(AppError::Config("不支持的辅助动作".into())),
        }
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        let _ = action;
        Err(AppError::Config("请通过官方网页安装并打开 Tailscale。".into()))
    }
}
