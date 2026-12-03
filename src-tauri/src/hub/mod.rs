//! 智枢多服务连接中枢（解耦为 exec / tailscale / phone / services / probe 五个小模块）。
//! 采样链路采用三路并行 + 2 秒短时环境缓存，防止反复拉起外部 CLI 造成界面卡顿。

pub mod exec;
pub mod phone;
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
pub use probe::{generate_qr_svg, probe_hub_url};
pub use proxy_gate::{detect_lan_ipv4_addrs, GateInfo, LanGatekeeperManager};
pub use services::{
    auto_detect_service_path, beginner_service_presets, build_fast_service_lights,
    is_local_port_open, run_cmdc_quick_action, start_local_service,
};
pub use tailscale::{
    choose_tailscale_port, expose_service_tailscale, inspect_tailscale_env,
    launch_tailscale_gui_or_install, parse_tailscale_serve_routes, unexpose_service_tailscale,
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
    pub onboarding_steps: [bool; 3],
    pub onboarding_dismissed: bool,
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

/// 三路并行采样（Tailscale + 手机 ADB + 本机服务端口），消除串行阻塞卡顿。
pub fn inspect_hub_snapshot(
    profiles: &[HubServiceProfile],
    mcp_port: u16,
    mcp_token: &str,
    active_mcp_public_url: Option<String>,
    data_bin_dir: Option<&Path>,
    onboarding_dismissed: bool,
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

    let mut route_by_local: HashMap<u16, &TailscaleRouteInfo> = HashMap::new();
    for r in &tailscale.active_routes {
        if let Some(lp) = r.local_port {
            route_by_local.insert(lp, r);
        }
    }

    let mut services = Vec::with_capacity(profiles.len());
    for (idx, prof) in profiles.iter().enumerate() {
        let (effective_port, detected, local_online) = local_probes
            .get(idx)
            .cloned()
            .unwrap_or((prof.port, None, false));

        let route = if effective_port > 0 {
            route_by_local.get(&effective_port).copied()
        } else {
            None
        };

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
                (true, "funnel".to_string(), 443, active_mcp_endpoint.clone())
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

    let step1_channel = (tailscale.installed && tailscale.logged_in) || cloudflared_installed;
    let step2_remote_or_phone = active_mcp_public_url.is_some()
        || phone.devices.iter().any(|d| d.state == "device")
        || services.iter().any(|s| s.tailscale_exposed);
    let step3_tools = services
        .iter()
        .any(|s| s.profile.kind != "builtin_mcp" && (s.local_online || s.detected_path.is_some()));

    HubSnapshot {
        tailscale,
        cloudflared_installed,
        active_mcp_public_url,
        active_mcp_endpoint,
        phone,
        services,
        onboarding_steps: [step1_channel, step2_remote_or_phone, step3_tools],
        onboarding_dismissed,
        lan_ips: detect_lan_ipv4_addrs(),
        active_gates: Vec::new(),
        presets: beginner_service_presets(),
    }
}

/// 一键全自动：检查并拉起本机软件 → 自动用 Tailscale 暴露（默认仅自己设备安全内网）→ 离线生成二维码 SVG。
pub fn one_click_connect_service(
    profile: &HubServiceProfile,
    effective_port: u16,
    prefer_public: bool,
) -> HubOneClickConnectResult {
    if effective_port == 0 {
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

    let local_url = format!("http://127.0.0.1:{}", effective_port);

    if profile.kind == "local_http" && !is_local_port_open(effective_port) {
        if auto_detect_service_path(profile).is_none() {
            return HubOneClickConnectResult {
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
            };
        }
        if let Err(e) = start_local_service(profile) {
            return HubOneClickConnectResult {
                ok: false,
                step: "error".to_string(),
                message: format!("自动启动「{}」没成功：{}", profile.name, e),
                url: None,
                local_url: Some(local_url),
                qr_svg: None,
                is_public: false,
            };
        }
    }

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

    let mode = if prefer_public { "funnel" } else { "serve" };
    match expose_service_tailscale(profile, effective_port, mode) {
        Ok(res) => {
            let url = res.url.clone();
            let qr_svg = url.as_deref().and_then(|u| generate_qr_svg(u).ok());
            HubOneClickConnectResult {
                ok: true,
                step: "ready".to_string(),
                message: if prefer_public {
                    format!("✅ 「{}」已开启公网连接，扫码或复制链接即可打开！", profile.name)
                } else {
                    format!(
                        "✅ 「{}」已就绪！用登了同一个 Tailscale 的手机扫一下就能直接打开。",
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::default_hub_services;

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

        let defaults = default_hub_services();
        let hark = defaults.iter().find(|s| s.id == "hark-gateway").unwrap();
        let assigned = choose_tailscale_port(hark, 8791, "funnel", &routes).expect("port 10000");
        assert_eq!(assigned, 10000);
        let serve_p = choose_tailscale_port(hark, 8791, "serve", &routes).expect("serve 8791");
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
}
