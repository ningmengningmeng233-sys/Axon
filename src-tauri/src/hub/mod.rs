//! 智枢多服务连接中枢（解耦为 exec / tailscale / phone / services / probe 五个小模块）。
//! 采样链路采用三路并行 + 2 秒短时环境缓存，防止反复拉起外部 CLI 造成界面卡顿。

pub mod exec;
pub mod phone;
pub mod pinky;
pub mod probe;
pub mod proxy_gate;
pub mod services;
pub mod tailscale;

use crate::config::HubServiceProfile;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub use exec::{find_adb_bin, find_cloudflared_bin, find_in_path, find_tailscale_bin};
pub use phone::{
    adb_connect_wireless, check_sensitive_phone_screen, download_official_adb, inspect_phone_adb,
    parse_adb_devices_output, phone_execute_action, phone_inspect_screen, usb_to_wireless_adb,
    PhoneScreenState, PhoneUiElement,
};
pub use pinky::{
    fetch_pinky_token_via_cli, inspect_pinky_status, launch_pinky_app,
    validate_pinky_one_time_token, PinkyStatus, PINKY_DEFAULT_HTTP_PORT,
};
pub use probe::{generate_qr_svg, probe_hub_url};
pub use proxy_gate::{detect_lan_ipv4_addrs, GateInfo, LanGatekeeperManager};
pub use services::{
    auto_detect_service_path, beginner_service_presets, build_fast_service_lights,
    detect_service_executable, is_local_port_open, service_process_hints, start_local_service,
};
pub use tailscale::{
    choose_tailscale_port, collect_tailscale_ports_to_close, expose_service_tailscale,
    inspect_tailscale_env, launch_tailscale_gui_or_install, parse_tailscale_serve_routes,
    unexpose_service_tailscale, unexpose_service_tailscale_with_gate,
};

pub const TAILSCALE_FUNNEL_PORTS: [u16; 3] = [443, 8443, 10000];

const ENV_CACHE_TTL: Duration = Duration::from_secs(2);

struct CachedHubEnv {
    captured_at: Instant,
    tailscale: TailscaleEnvStatus,
    phone: PhoneAdbStatus,
    cloudflared_installed: bool,
}

fn env_cache_slot() -> &'static Mutex<Option<CachedHubEnv>> {
    static CACHE: OnceLock<Mutex<Option<CachedHubEnv>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

/// 主动清空 2 秒环境探测缓存（在启停服务、登录 Tailscale、无线连手机或用户显式点刷新时调用）。
pub fn invalidate_hub_env_cache() {
    if let Ok(mut guard) = env_cache_slot().lock() {
        *guard = None;
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TailscaleRouteInfo {
    pub https_port: u16,
    pub local_port: Option<u16>,
    pub target: String,
    pub funnel_public: bool,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TailscaleEnvStatus {
    pub installed: bool,
    pub bin_path: Option<String>,
    pub service_running: bool,
    pub logged_in: bool,
    pub backend_state: String,
    pub dns_name: Option<String>,
    pub tailscale_ip: Option<String>,
    pub funnel_ready: bool,
    pub hint: String,
    pub active_routes: Vec<TailscaleRouteInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdbDeviceInfo {
    pub serial: String,
    pub state: String,
    pub model: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhoneAdbStatus {
    pub adb_installed: bool,
    pub adb_path: Option<String>,
    pub scrcpy_installed: bool,
    pub devices: Vec<AdbDeviceInfo>,
    pub hint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HubServiceStatus {
    pub profile: HubServiceProfile,
    pub effective_port: u16,
    pub local_online: bool,
    pub detected_path: Option<String>,
    pub tailscale_exposed: bool,
    pub tailscale_mode: String,
    pub tailscale_port: u16,
    pub tailscale_url: Option<String>,
    pub local_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HubSnapshot {
    pub tailscale: TailscaleEnvStatus,
    pub cloudflared_installed: bool,
    pub active_mcp_public_url: Option<String>,
    pub active_mcp_endpoint: Option<String>,
    pub phone: PhoneAdbStatus,
    pub services: Vec<HubServiceStatus>,
    #[serde(default)]
    pub lan_ips: Vec<String>,
    #[serde(default)]
    pub active_gates: Vec<GateInfo>,
    #[serde(default)]
    pub presets: Vec<HubServiceProfile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HubActionResult {
    pub ok: bool,
    pub message: String,
    pub url: Option<String>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HubProbeResult {
    pub ok: bool,
    pub status_code: Option<u16>,
    pub latency_ms: u64,
    pub diagnosis: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DroppedFileItem {
    pub path: String,
    pub name: String,
    pub is_image: bool,
    pub size_bytes: u64,
    pub dropped_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BallServiceLight {
    pub id: String,
    pub short_name: String,
    pub state: String, // "online" | "exposed" | "offline" | "warn"
    pub title: String,
    pub copy_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HubOneClickConnectResult {
    pub ok: bool,
    pub step: String, // "ready" | "need_path" | "need_tailscale_install" | "need_tailscale_login" | "error"
    pub message: String,
    pub url: Option<String>,
    pub local_url: Option<String>,
    pub qr_svg: Option<String>,
    pub is_public: bool,
}

fn inspect_env_parallel_cached(
    data_bin_dir: Option<&Path>,
) -> (TailscaleEnvStatus, PhoneAdbStatus, bool) {
    if let Ok(guard) = env_cache_slot().lock() {
        if let Some(ref c) = *guard {
            if c.captured_at.elapsed() < ENV_CACHE_TTL {
                return (c.tailscale.clone(), c.phone.clone(), c.cloudflared_installed);
            }
        }
    }

    let (tailscale, phone, cloudflared_installed) = std::thread::scope(|s| {
        let ts_h = s.spawn(inspect_tailscale_env);
        let ph_h = s.spawn(move || inspect_phone_adb(data_bin_dir));
        let cf_h = s.spawn(move || find_cloudflared_bin(data_bin_dir).is_some());
        (
            ts_h.join().unwrap_or_else(|_| inspect_tailscale_env()),
            ph_h.join().unwrap_or_else(|_| inspect_phone_adb(data_bin_dir)),
            cf_h.join().unwrap_or(false),
        )
    });

    if let Ok(mut guard) = env_cache_slot().lock() {
        *guard = Some(CachedHubEnv {
            captured_at: Instant::now(),
            tailscale: tailscale.clone(),
            phone: phone.clone(),
            cloudflared_installed,
        });
    }
    (tailscale, phone, cloudflared_installed)
}

pub fn resolve_service_tailscale_route<'a>(
    route_by_local: &HashMap<u16, &'a TailscaleRouteInfo>,
    effective_port: u16,
    gate_port: Option<u16>,
) -> Option<&'a TailscaleRouteInfo> {
    if let Some(gp) = gate_port.filter(|&p| p > 0) {
        if let Some(r) = route_by_local.get(&gp).copied() {
            return Some(r);
        }
    }
    if effective_port > 0 {
        route_by_local.get(&effective_port).copied()
    } else {
        None
    }
}

pub fn build_hub_service_statuses(
    profiles: &[HubServiceProfile],
    local_probes: &[(u16, Option<std::path::PathBuf>, bool)],
    mcp_token: &str,
    active_mcp_endpoint: Option<&str>,
    active_routes: &[TailscaleRouteInfo],
    active_gates: &[GateInfo],
) -> Vec<HubServiceStatus> {
    let mut route_by_local: HashMap<u16, &TailscaleRouteInfo> = HashMap::new();
    for r in active_routes {
        if let Some(lp) = r.local_port {
            route_by_local.insert(lp, r);
        }
    }
    let gate_port_by_id: HashMap<&str, u16> = active_gates
        .iter()
        .map(|g| (g.service_id.as_str(), g.gate_port))
        .collect();

    let mut services = Vec::with_capacity(profiles.len());
    for (idx, prof) in profiles.iter().enumerate() {
        let (effective_port, detected, local_online) = local_probes
            .get(idx)
            .cloned()
            .unwrap_or((prof.port, None, false));
        let gate_port = gate_port_by_id.get(prof.id.as_str()).copied();
        let route = resolve_service_tailscale_route(&route_by_local, effective_port, gate_port);

        let (tailscale_exposed, tailscale_mode, tailscale_port, tailscale_url) =
            if let Some(r) = route {
                let full_url = if prof.kind == "builtin_mcp" {
                    format!("{}/mcp/{}", r.url.trim_end_matches('/'), mcp_token)
                } else {
                    r.url.clone()
                };
                (
                    true,
                    if r.funnel_public {
                        "funnel".to_string()
                    } else {
                        "serve".to_string()
                    },
                    r.https_port,
                    Some(full_url),
                )
            } else if prof.kind == "builtin_mcp" && active_mcp_endpoint.is_some() {
                (
                    true,
                    "funnel".to_string(),
                    443,
                    active_mcp_endpoint.map(ToString::to_string),
                )
            } else {
                (false, prof.exposure.clone(), prof.tailscale_port, None)
            };

        let local_url = if effective_port > 0 {
            if prof.kind == "builtin_mcp" {
                Some(format!(
                    "http://127.0.0.1:{}/mcp/{}",
                    effective_port, mcp_token
                ))
            } else {
                Some(format!("http://127.0.0.1:{}", effective_port))
            }
        } else {
            None
        };

        services.push(HubServiceStatus {
            profile: prof.clone(),
            effective_port,
            local_online,
            detected_path: detected.map(|p| p.display().to_string()),
            tailscale_exposed,
            tailscale_mode,
            tailscale_port,
            tailscale_url,
            local_url,
        });
    }
    services
}

/// 三路并行采样（Tailscale + 手机 ADB + 本机服务端口），消除串行阻塞卡顿。
pub fn inspect_hub_snapshot(
    profiles: &[HubServiceProfile],
    mcp_port: u16,
    mcp_token: &str,
    active_mcp_public_url: Option<String>,
    data_bin_dir: Option<&Path>,
) -> HubSnapshot {
    inspect_hub_snapshot_with_gates(
        profiles,
        mcp_port,
        mcp_token,
        active_mcp_public_url,
        data_bin_dir,
        Vec::new(),
    )
}

pub fn inspect_hub_snapshot_with_gates(
    profiles: &[HubServiceProfile],
    mcp_port: u16,
    mcp_token: &str,
    active_mcp_public_url: Option<String>,
    data_bin_dir: Option<&Path>,
    active_gates: Vec<GateInfo>,
) -> HubSnapshot {
    let ((tailscale, phone, cloudflared_installed), local_probes) = std::thread::scope(|s| {
        let env_h = s.spawn(move || inspect_env_parallel_cached(data_bin_dir));
        let svc_h = s.spawn(move || {
            profiles
                .iter()
                .map(|prof| {
                    let effective_port = if prof.kind == "builtin_mcp" {
                        mcp_port
                    } else {
                        prof.port
                    };
                    let detected = auto_detect_service_path(prof);
                    let local_online = if prof.kind == "builtin_mcp" {
                        mcp_port > 0
                    } else if prof.kind == "cli_tool" {
                        detected.is_some()
                    } else {
                        is_local_port_open(effective_port)
                    };
                    (effective_port, detected, local_online)
                })
                .collect::<Vec<_>>()
        });
        let env_res = env_h
            .join()
            .unwrap_or_else(|_| inspect_env_parallel_cached(data_bin_dir));
        let svc_res = svc_h.join().unwrap_or_default();
        (env_res, svc_res)
    });

    let active_mcp_endpoint = active_mcp_public_url
        .as_deref()
        .map(|u| format!("{}/mcp/{}", u.trim_end_matches('/'), mcp_token));

    let services = build_hub_service_statuses(
        profiles,
        &local_probes,
        mcp_token,
        active_mcp_endpoint.as_deref(),
        &tailscale.active_routes,
        &active_gates,
    );

    HubSnapshot {
        tailscale,
        cloudflared_installed,
        active_mcp_public_url,
        active_mcp_endpoint,
        phone,
        services,
        lan_ips: detect_lan_ipv4_addrs(),
        active_gates,
        presets: beginner_service_presets(),
    }
}

/// 在启动前置访问门锁（`lan_gate`）之前先检查 `local_http` 真实端口与可执行路径并按需自动拉起，
/// 防止 `lan_gate` 占住 `gate_port` 后掩盖目标端口未监听，从而跳过 `need_path` 或自动启动逻辑。
pub fn ensure_local_http_service_ready(
    profile: &HubServiceProfile,
    target_port: u16,
) -> Result<(), HubOneClickConnectResult> {
    if target_port == 0 {
        return Err(HubOneClickConnectResult {
            ok: false,
            step: "error".to_string(),
            message: "这个工具不需要端口，直接在卡片里点按钮用就行。".to_string(),
            url: None,
            local_url: None,
            qr_svg: None,
            is_public: false,
        });
    }

    let local_url = format!("http://127.0.0.1:{}", target_port);
    if profile.kind == "local_http" && !is_local_port_open(target_port) {
        if auto_detect_service_path(profile).is_none() {
            return Err(HubOneClickConnectResult {
                ok: false,
                step: "need_path".to_string(),
                message: format!(
                    "还没找到「{}」装在电脑哪里，点一下「选一下程序文件」选中它就行。",
                    profile.name
                ),
                url: None,
                local_url: Some(local_url),
                qr_svg: None,
                is_public: false,
            });
        }
        if let Err(e) = start_local_service(profile) {
            return Err(HubOneClickConnectResult {
                ok: false,
                step: "error".to_string(),
                message: format!("自动启动「{}」没成功：{}", profile.name, e),
                url: None,
                local_url: Some(local_url),
                qr_svg: None,
                is_public: false,
            });
        }
    }

    Ok(())
}

fn match_existing_tailscale_route_result(
    profile: &HubServiceProfile,
    target_port: u16,
    expose_port: u16,
    prefer_public: bool,
    active_routes: &[TailscaleRouteInfo],
) -> Option<HubOneClickConnectResult> {
    let existing = active_routes
        .iter()
        .find(|r| tailscale::exact_local_root(r, expose_port) && r.funnel_public == prefer_public)?;
    let url = existing.url.clone();
    let qr_svg = generate_qr_svg(&url).ok();
    Some(HubOneClickConnectResult {
        ok: true,
        step: "ready".to_string(),
        message: if prefer_public {
            format!("[OK] 「{}」已开启公网连接，扫码或复制链接即可打开！", profile.name)
        } else {
            format!(
                "[OK] 「{}」已就绪！用登了同一个 Tailscale 的手机扫一下就能直接打开。",
                profile.name
            )
        },
        url: Some(url),
        local_url: Some(format!("http://127.0.0.1:{}", target_port)),
        qr_svg,
        is_public: prefer_public,
    })
}

pub fn connect_service_tailscale_stage(
    profile: &HubServiceProfile,
    target_port: u16,
    expose_port: u16,
    prefer_public: bool,
) -> HubOneClickConnectResult {
    if profile.exposure == "none" {
        let local_url = (target_port > 0).then(|| format!("http://127.0.0.1:{}", target_port));
        return HubOneClickConnectResult {
            ok: false,
            step: "error".to_string(),
            message: format!(
                "「{}」仅限本机使用，不支持通过 Tailscale 对外暴露。",
                profile.name
            ),
            url: None,
            local_url,
            qr_svg: None,
            is_public: false,
        };
    }
    if target_port == 0 || expose_port == 0 {
        return HubOneClickConnectResult {
            ok: false,
            step: "error".to_string(),
            message: "这个工具不需要端口，直接在卡片里点按钮用就行。".to_string(),
            url: None,
            local_url: None,
            qr_svg: None,
            is_public: false,
        };
    }

    let local_url = format!("http://127.0.0.1:{}", target_port);
    let ts = inspect_tailscale_env();
    if !ts.installed {
        return HubOneClickConnectResult {
            ok: false,
            step: "need_tailscale_install".to_string(),
            message: format!(
                "「{}」已经在本机启动好了！要让手机远程打开它，请先装一下免费的 Tailscale。",
                profile.name
            ),
            url: None,
            local_url: Some(local_url),
            qr_svg: None,
            is_public: false,
        };
    }
    if !ts.service_running || !ts.logged_in {
        return HubOneClickConnectResult {
            ok: false,
            step: "need_tailscale_login".to_string(),
            message: format!(
                "「{}」已经启动好了！只需要把电脑里的 Tailscale 打开并登录，就能立刻生成手机访问二维码。",
                profile.name
            ),
            url: None,
            local_url: Some(local_url),
            qr_svg: None,
            is_public: false,
        };
    }

    if let Some(ready) = match_existing_tailscale_route_result(
        profile,
        target_port,
        expose_port,
        prefer_public,
        &ts.active_routes,
    ) {
        return ready;
    }

    let mode = if prefer_public { "funnel" } else { "serve" };
    match expose_service_tailscale(profile, expose_port, mode) {
        Ok(res) => {
            let url = res.url.clone();
            let qr_svg = url.as_deref().and_then(|u| generate_qr_svg(u).ok());
            HubOneClickConnectResult {
                ok: true,
                step: "ready".to_string(),
                message: if prefer_public {
                    format!("[OK] 「{}」已开启公网连接，扫码或复制链接即可打开！", profile.name)
                } else {
                    format!(
                        "[OK] 「{}」已就绪！用登了同一个 Tailscale 的手机扫一下就能直接打开。",
                        profile.name
                    )
                },
                url,
                local_url: Some(local_url),
                qr_svg,
                is_public: prefer_public,
            }
        }
        Err(e) => HubOneClickConnectResult {
            ok: false,
            step: "error".to_string(),
            message: e.to_string(),
            url: None,
            local_url: Some(local_url),
            qr_svg: None,
            is_public: prefer_public,
        },
    }
}

pub fn one_click_connect_service_with_ports(
    profile: &HubServiceProfile,
    target_port: u16,
    expose_port: u16,
    prefer_public: bool,
) -> HubOneClickConnectResult {
    if let Err(early) = ensure_local_http_service_ready(profile, target_port) {
        return early;
    }
    connect_service_tailscale_stage(profile, target_port, expose_port, prefer_public)
}

/// 一键全自动：检查并拉起本机软件 → 自动用 Tailscale 暴露（默认仅自己设备安全内网）→ 离线生成二维码 SVG。
pub fn one_click_connect_service(
    profile: &HubServiceProfile,
    effective_port: u16,
    prefer_public: bool,
) -> HubOneClickConnectResult {
    one_click_connect_service_with_ports(profile, effective_port, effective_port, prefer_public)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_local_http_service() -> HubServiceProfile {
        HubServiceProfile {
            id: "sample-local-gateway".to_string(),
            name: "测试本地网关".to_string(),
            kind: "local_http".to_string(),
            port: 8791,
            launch_path: None,
            launch_args: Vec::new(),
            exposure: "serve".to_string(),
            tailscale_port: 10000,
            description: String::new(),
            guide_url: None,
            pinned_in_menu: false,
        }
    }

    #[test]
    fn generates_valid_offline_qr_svg() {
        let svg = generate_qr_svg("https://demo.tail1234.ts.net/mcp/tok123").expect("qr svg");
        assert!(svg.starts_with("<svg "));
        assert!(svg.contains("viewBox=\"0 0 "));
        assert!(svg.contains("<path fill=\"#0b0e16\" d=\"M"));
        assert!(generate_qr_svg("   ").is_err());
    }

    #[test]
    fn parses_adb_devices_cleanly() {
        let sample = "List of devices attached\n\
            R5CX1234567\tdevice product:dm1q model:SM_S9110 device:dm1q transport_id:1\n\
            192.168.1.50:5555\tunauthorized transport_id:2\n";
        let list = parse_adb_devices_output(sample);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].serial, "R5CX1234567");
        assert_eq!(list[0].state, "device");
        assert_eq!(list[0].model, "SM S9110");
        assert_eq!(list[1].state, "unauthorized");
    }

    #[test]
    fn parses_tailscale_serve_routes_and_allocates_funnel_ports_without_collision() {
        let json = r#"{
            "Web": {
                "pc.tail123.ts.net:443": {
                    "Handlers": { "/": { "Proxy": "http://127.0.0.1:3927" } }
                },
                "pc.tail123.ts.net:8443": {
                    "Handlers": { "/": { "Proxy": "http://127.0.0.1:8787" } }
                }
            },
            "AllowFunnel": {
                "pc.tail123.ts.net:443": true,
                "pc.tail123.ts.net:8443": false
            }
        }"#;
        let routes = parse_tailscale_serve_routes(json, Some("pc.tail123.ts.net"));
        assert_eq!(routes.len(), 2);
        assert!(routes
            .iter()
            .any(|r| r.https_port == 443 && r.local_port == Some(3927) && r.funnel_public));
        assert!(routes
            .iter()
            .any(|r| r.https_port == 8443 && r.local_port == Some(8787) && !r.funnel_public));

        let sample = sample_local_http_service();
        let assigned = choose_tailscale_port(&sample, 8791, "funnel", &routes).expect("port 10000");
        assert_eq!(assigned, 10000);
        let serve_p = choose_tailscale_port(&sample, 8791, "serve", &routes).expect("serve 8791");
        assert_eq!(serve_p, 8791);
    }

    #[test]
    fn rejects_invalid_wireless_adb_addresses() {
        assert!(phone::sanitize_host_port("192.168.1.9:5555").is_ok());
        assert!(phone::sanitize_host_port("192.168.1.9:5555 && calc").is_err());
        assert!(phone::sanitize_host_port("not-a-port").is_err());
    }

    #[test]
    fn one_click_connect_reports_need_path_when_program_not_configured() {
        let missing = HubServiceProfile {
            id: "custom-missing-app".to_string(),
            name: "测试未配置软件".to_string(),
            kind: "local_http".to_string(),
            port: 19991,
            launch_path: None,
            launch_args: Vec::new(),
            exposure: "serve".to_string(),
            tailscale_port: 19991,
            description: String::new(),
            guide_url: None,
            pinned_in_menu: false,
        };
        let res = one_click_connect_service(&missing, 19991, false);
        assert!(!res.ok);
        assert_eq!(res.step, "need_path");
    }

    #[test]
    fn gate_port_mismatch_resolves_tailscale_route_and_unexpose_ports() {
        let svc = sample_local_http_service();
        let gate_port: u16 = 54321;
        assert_ne!(svc.port, gate_port);

        let routes = vec![TailscaleRouteInfo {
            https_port: 8791,
            local_port: Some(gate_port),
            target: format!("http://127.0.0.1:{}", gate_port),
            funnel_public: false,
            url: "https://pc.tail123.ts.net:8791".to_string(),
        }];
        let gates = vec![GateInfo {
            service_id: svc.id.clone(),
            gate_port,
            target_port: svc.port,
            pin: "246810".to_string(),
            ticket: "tok123".to_string(),
            lan_urls: Vec::new(),
            local_gate_url: format!("http://127.0.0.1:{}", gate_port),
        }];

        let statuses = build_hub_service_statuses(
            std::slice::from_ref(&svc),
            &[(svc.port, None, true)],
            "mcp_tok",
            None,
            &routes,
            &gates,
        );
        assert_eq!(statuses.len(), 1);
        assert!(statuses[0].tailscale_exposed);
        assert_eq!(
            statuses[0].tailscale_url.as_deref(),
            Some("https://pc.tail123.ts.net:8791")
        );
        assert_eq!(statuses[0].tailscale_port, 8791);

        let close_ports =
            collect_tailscale_ports_to_close(&svc, svc.port, Some(gate_port), &routes);
        assert!(close_ports.contains(&8791));
    }

    #[test]
    fn one_click_connect_with_ports_reports_need_path_even_when_expose_port_is_open() {
        let gate_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let gate_port = gate_listener.local_addr().unwrap().port();
        let closed_target_port = {
            let tmp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            tmp.local_addr().unwrap().port()
        };
        let missing = HubServiceProfile {
            id: "custom-missing-gate-masked".to_string(),
            name: "测试门锁不掩盖缺失路径".to_string(),
            kind: "local_http".to_string(),
            port: closed_target_port,
            launch_path: None,
            launch_args: Vec::new(),
            exposure: "serve".to_string(),
            tailscale_port: 0,
            description: String::new(),
            guide_url: None,
            pinned_in_menu: false,
        };
        let res = one_click_connect_service_with_ports(&missing, closed_target_port, gate_port, false);
        drop(gate_listener);
        assert!(!res.ok);
        assert_eq!(res.step, "need_path");
        assert_eq!(
            res.local_url.as_deref(),
            Some(format!("http://127.0.0.1:{}", closed_target_port).as_str())
        );
    }

    #[test]
    fn existing_tailscale_route_matches_expose_gate_port_while_preserving_target_local_url() {
        let svc = sample_local_http_service();
        let gate_port: u16 = 54322;
        let routes = vec![TailscaleRouteInfo {
            https_port: 8791,
            local_port: Some(gate_port),
            target: format!("http://127.0.0.1:{}", gate_port),
            funnel_public: false,
            url: "https://pc.tail123.ts.net:8791".to_string(),
        }];
        let matched = match_existing_tailscale_route_result(&svc, svc.port, gate_port, false, &routes)
            .expect("existing route mapped to gate_port must match");
        assert!(matched.ok);
        assert_eq!(matched.step, "ready");
        assert_eq!(matched.url.as_deref(), Some("https://pc.tail123.ts.net:8791"));
        assert_eq!(
            matched.local_url.as_deref(),
            Some(format!("http://127.0.0.1:{}", svc.port).as_str())
        );
    }

    #[test]
    fn exposure_none_blocks_tailscale_connect_and_port_allocation() {
        let mut targets = vec!["antigravity-usage-monitor", "dreamskin-prism"];
        if crate::ext::IS_PERSONAL_CHANNEL {
            targets.push("c1-proxy");
        }
        let presets = beginner_service_presets();
        for target in targets {
            let svc = presets
                .iter()
                .find(|p| p.id == target)
                .unwrap_or_else(|| panic!("missing preset: {}", target));
            assert_eq!(svc.exposure, "none", "preset {} must be exposure=none", target);
            assert!(choose_tailscale_port(svc, svc.port, "serve", &[]).is_err());
            assert!(choose_tailscale_port(svc, svc.port, "funnel", &[]).is_err());
            assert!(expose_service_tailscale(svc, svc.port, "serve").is_err());
            let connect_res = connect_service_tailscale_stage(svc, svc.port, svc.port, true);
            assert!(!connect_res.ok);
            assert_eq!(connect_res.step, "error");
            assert_eq!(
                connect_res.local_url.as_deref(),
                Some(format!("http://127.0.0.1:{}", svc.port).as_str())
            );
        }
    }
}
