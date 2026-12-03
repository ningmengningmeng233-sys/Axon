//! 智枢多服务连接中枢（Tailscale 多网关编排、小白环境体检、手机 ADB 引导、离线二维码与 cmdc 快捷运维）。

use crate::config::{HubServiceProfile, ProxyMode};
use crate::AppError;
use qrcode::{Color, EcLevel, QrCode};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub const TAILSCALE_FUNNEL_PORTS: [u16; 3] = [443, 8443, 10000];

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

fn hidden_command(bin: &Path) -> Command {
    let mut cmd = Command::new(bin);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

fn hidden_command_str(bin: &str) -> Command {
    let mut cmd = Command::new(bin);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

fn run_cmd_timeout(bin: &Path, args: &[&str], timeout: Duration) -> Result<String, String> {
    let mut child = hidden_command(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("无法启动 {}: {}", bin.display(), e))?;

    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                let out = child
                    .wait_with_output()
                    .map_err(|e| format!("读取命令输出失败: {}", e))?;
                let stdout = String::from_utf8_lossy(&out.stdout).to_string();
                let stderr = String::from_utf8_lossy(&out.stderr).to_string();
                if out.status.success() {
                    return Ok(stdout);
                }
                let msg = if !stderr.trim().is_empty() {
                    stderr.trim().to_string()
                } else {
                    stdout.trim().to_string()
                };
                return Err(if msg.is_empty() {
                    format!("命令退出码 {:?}", out.status.code())
                } else {
                    msg
                });
            }
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("命令执行超时".to_string());
                }
                std::thread::sleep(Duration::from_millis(40));
            }
            Err(e) => return Err(format!("等待命令失败: {}", e)),
        }
    }
}

pub fn find_in_path(names: &[&str]) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        for name in names {
            let p = dir.join(name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

pub fn find_tailscale_bin() -> Option<PathBuf> {
    if let Some(p) = find_in_path(&["tailscale.exe", "tailscale"]) {
        return Some(p);
    }
    #[cfg(windows)]
    {
        for p in [
            PathBuf::from(r"C:\Program Files\Tailscale\tailscale.exe"),
            PathBuf::from(r"C:\Program Files (x86)\Tailscale\tailscale.exe"),
        ] {
            if p.is_file() {
                return Some(p);
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        let p = PathBuf::from("/Applications/Tailscale.app/Contents/MacOS/Tailscale");
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

pub fn find_adb_bin(data_bin_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = data_bin_dir {
        for rel in ["platform-tools/adb.exe", "platform-tools/adb", "adb.exe", "adb"] {
            let p = dir.join(rel);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    if let Some(p) = find_in_path(&["adb.exe", "adb"]) {
        return Some(p);
    }
    #[cfg(windows)]
    {
        let mut candidates = vec![
            PathBuf::from(r"C:\platform-tools\adb.exe"),
            PathBuf::from(r"D:\platform-tools\adb.exe"),
            PathBuf::from(r"F:\AI\tools\platform-tools\adb.exe"),
        ];
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            candidates.push(PathBuf::from(local).join(r"Android\Sdk\platform-tools\adb.exe"));
        }
        for p in candidates {
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

pub fn find_cloudflared_bin(data_bin_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = data_bin_dir {
        for name in ["cloudflared.exe", "cloudflared"] {
            let p = dir.join(name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    if let Some(p) = find_in_path(&["cloudflared.exe", "cloudflared"]) {
        return Some(p);
    }
    #[cfg(windows)]
    {
        for p in [
            PathBuf::from(r"F:\AI\tools\cloudflared\cloudflared.exe"),
            PathBuf::from(r"C:\Program Files\cloudflared\cloudflared.exe"),
        ] {
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

pub fn is_local_port_open(port: u16) -> bool {
    if port == 0 {
        return false;
    }
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&addr, Duration::from_millis(140)).is_ok()
}

pub fn auto_detect_service_path(profile: &HubServiceProfile) -> Option<PathBuf> {
    if let Some(raw) = profile.launch_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let p = PathBuf::from(raw);
        if p.exists() {
            return Some(p);
        }
    }
    match profile.id.as_str() {
        "cmdc-pak" => {
            let mut candidates: Vec<PathBuf> = Vec::new();
            if let Some(desk) = dirs::desktop_dir() {
                candidates.push(desk.join("cmdc").join("cmdc-pak.exe"));
                candidates.push(desk.join("cmdc-pak").join("cmdc-pak.exe"));
            }
            #[cfg(windows)]
            {
                candidates.push(PathBuf::from(r"D:\cmdc-pak\cmdc-pak.exe"));
                candidates.push(PathBuf::from(r"C:\cmdc-pak\cmdc-pak.exe"));
                if let Ok(local) = std::env::var("LOCALAPPDATA") {
                    candidates.push(PathBuf::from(local).join(r"cmdc-pak\cmdc-pak.exe"));
                }
            }
            candidates.into_iter().find(|p| p.is_file())
        }
        "hark-gateway" => {
            let mut candidates: Vec<PathBuf> = Vec::new();
            if let Some(desk) = dirs::desktop_dir() {
                candidates.push(
                    desk.join("codex项目")
                        .join("自研项目")
                        .join("新仓库")
                        .join("hark_pool")
                        .join("release")
                        .join("Hark账号指挥台_绿色版")
                        .join("Hark账号指挥台.exe"),
                );
                candidates.push(
                    desk.join("codex项目")
                        .join("自研项目")
                        .join("新仓库")
                        .join("hark_pool")
                        .join("app")
                        .join("gateway.py"),
                );
                candidates.push(
                    desk.join("codex项目")
                        .join("自研项目")
                        .join("新仓库")
                        .join("hark_pool")
                        .join("release")
                        .join("hark.exe"),
                );
                candidates.push(desk.join("hark_pool").join("app").join("gateway.py"));
            }
            candidates.into_iter().find(|p| p.is_file())
        }
        "cmdc-pool" => find_in_path(&["cmdc-pool.cmd", "cmdc-pool.exe", "cmdc-pool", "cmdc.cmd", "cmdc.exe", "cmdc"]),
        _ => None,
    }
}

/// 离线生成单路径矢量二维码 SVG（0 外部网络请求、绝不泄露密钥/链接）。
pub fn generate_qr_svg(content: &str) -> Result<String, AppError> {
    let text = content.trim();
    if text.is_empty() {
        return Err(AppError::Config("二维码内容不能为空".into()));
    }
    if text.len() > 2048 {
        return Err(AppError::Config("二维码内容过长（最多 2048 字符）".into()));
    }
    let code = QrCode::with_error_correction_level(text.as_bytes(), EcLevel::M)
        .map_err(|e| AppError::Config(format!("生成二维码失败: {}", e)))?;
    let width = code.width();
    let quiet = 3usize;
    let total = width + quiet * 2;
    let mut path_data = String::with_capacity(width * width * 6);
    for y in 0..width {
        let mut x = 0;
        while x < width {
            if code[(x, y)] == Color::Dark {
                let run_start = x;
                while x < width && code[(x, y)] == Color::Dark {
                    x += 1;
                }
                let run_len = x - run_start;
                path_data.push_str(&format!(
                    "M{},{}h{}v1h-{}z",
                    run_start + quiet,
                    y + quiet,
                    run_len,
                    run_len
                ));
            } else {
                x += 1;
            }
        }
    }
    Ok(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {t} {t}" shape-rendering="crispEdges" role="img" aria-label="扫码连接二维码"><rect width="100%" height="100%" fill="#ffffff" rx="2"/><path fill="#0b0e16" d="{d}"/></svg>"##,
        t = total,
        d = path_data
    ))
}

pub fn parse_adb_devices_output(stdout: &str) -> Vec<AdbDeviceInfo> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("List of devices")
            || trimmed.starts_with('*')
        {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(serial) = parts.next() else {
            continue;
        };
        let Some(state) = parts.next() else {
            continue;
        };
        if !matches!(state, "device" | "unauthorized" | "offline" | "recovery") {
            continue;
        }
        let mut model = String::new();
        for token in parts {
            if let Some(m) = token.strip_prefix("model:") {
                model = m.replace('_', " ");
                break;
            }
        }
        if model.is_empty() {
            model = serial.to_string();
        }
        out.push(AdbDeviceInfo {
            serial: serial.to_string(),
            state: state.to_string(),
            model,
        });
    }
    out
}

pub fn inspect_phone_adb(data_bin_dir: Option<&Path>) -> PhoneAdbStatus {
    let adb_path = find_adb_bin(data_bin_dir);
    let scrcpy_installed = find_in_path(&["scrcpy.exe", "scrcpy"]).is_some();
    let Some(adb) = adb_path else {
        return PhoneAdbStatus {
            adb_installed: false,
            adb_path: None,
            scrcpy_installed,
            devices: Vec::new(),
            hint: "本机尚未安装手机调试组件（ADB），点右侧「按需下载官方 ADB」即可，不会撑大智枢安装包。".to_string(),
        };
    };

    let devices = match run_cmd_timeout(&adb, &["devices", "-l"], Duration::from_secs(3)) {
        Ok(stdout) => parse_adb_devices_output(&stdout),
        Err(_) => Vec::new(),
    };
    let online_cnt = devices.iter().filter(|d| d.state == "device").count();
    let unauth_cnt = devices.iter().filter(|d| d.state == "unauthorized").count();
    let hint = if online_cnt > 0 {
        format!("已连接 {} 台手机，Muse / 云电脑现在可以直接联动操控手机。", online_cnt)
    } else if unauth_cnt > 0 {
        "手机已插上，但屏幕弹出的「允许 USB 调试」还没点确定，请解锁手机点一下允许。".to_string()
    } else {
        "ADB 已就绪！用数据线插上手机（打开开发者选项 → USB 调试），或在下方输入无线调试 IP:端口即可连上。".to_string()
    };

    PhoneAdbStatus {
        adb_installed: true,
        adb_path: Some(adb.display().to_string()),
        scrcpy_installed,
        devices,
        hint,
    }
}

fn parse_port_from_target(target: &str) -> Option<u16> {
    let after_colon = target.rsplit(':').next()?;
    let digits: String = after_colon.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<u16>().ok()
}

pub fn parse_tailscale_serve_routes(json_raw: &str, dns_name: Option<&str>) -> Vec<TailscaleRouteInfo> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json_raw) else {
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
                    let suffix = if mount_path == "/" { "" } else { mount_path.as_str() };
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
            hint: "还没装 Tailscale（最稳的免费固定域名通道）。点「一键安装」或去官网装完登录，智枢会自动亮绿灯。".to_string(),
            active_routes: Vec::new(),
        };
    };

    let status_res = run_cmd_timeout(&bin, &["status", "--json"], Duration::from_secs(3));
    let Ok(status_raw) = status_res else {
        let err = status_res.unwrap_err();
        let service_down = err.contains("failed to connect") || err.contains("pipe") || err.contains("tailscaled");
        return TailscaleEnvStatus {
            installed: true,
            bin_path: Some(bin.display().to_string()),
            service_running: !service_down,
            logged_in: false,
            backend_state: if service_down { "ServiceStopped".to_string() } else { "Error".to_string() },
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

    let parsed: serde_json::Value = serde_json::from_str(&status_raw).unwrap_or_default();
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
        .and_then(|arr| arr.iter().find_map(|x| x.as_str().filter(|ip| !ip.contains(':'))))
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

    let hint = if !logged_in {
        format!(
            "Tailscale 后台已跑起来，但还没完成登录（当前状态：{}）。点「打开 Tailscale 登录」后刷新即可。",
            backend_state
        )
    } else if dns_name.is_none() {
        "Tailscale 已登录，但未检测到固定域名。请去 Tailscale 后台打开 MagicDNS。".to_string()
    } else if !funnel_ready {
        "Tailscale 内网直连已就绪！如需给云电脑公网连接，点一下「开 Funnel 权限」允许公网访问。".to_string()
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

/// 智能分配 Tailscale 端口：内网 serve 自由用本机端口（不限数量），公网 funnel 从官方 443/8443/10000 中自动避让冲突。
pub fn choose_tailscale_port(
    profile: &HubServiceProfile,
    effective_port: u16,
    requested_mode: &str,
    active_routes: &[TailscaleRouteInfo],
) -> Result<u16, AppError> {
    if requested_mode != "funnel" {
        let p = if profile.tailscale_port > 0 && !TAILSCALE_FUNNEL_PORTS.contains(&profile.tailscale_port) {
            profile.tailscale_port
        } else if effective_port > 0 {
            effective_port
        } else {
            8443
        };
        return Ok(p);
    }

    // Already exposed on a funnel port for this exact local port? Reuse it cleanly!
    if let Some(existing) = active_routes
        .iter()
        .find(|r| r.local_port == Some(effective_port) && TAILSCALE_FUNNEL_PORTS.contains(&r.https_port))
    {
        return Ok(existing.https_port);
    }

    let occupied: HashSet<u16> = active_routes
        .iter()
        .filter(|r| r.local_port != Some(effective_port))
        .map(|r| r.https_port)
        .collect();

    if TAILSCALE_FUNNEL_PORTS.contains(&profile.tailscale_port) && !occupied.contains(&profile.tailscale_port) {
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
                "Tailscale 公网通道（Funnel）最多同时开放 3 个端口（443 / 8443 / 10000），目前已全占满。建议把只需要自己手机访问的网关改为「仅自己设备(内网)」模式，内网不限数量且更安全！".into(),
            )
        })
}

pub fn inspect_hub_snapshot(
    profiles: &[HubServiceProfile],
    mcp_port: u16,
    mcp_token: &str,
    active_mcp_public_url: Option<String>,
    data_bin_dir: Option<&Path>,
    onboarding_dismissed: bool,
) -> HubSnapshot {
    let tailscale = inspect_tailscale_env();
    let cloudflared_installed = find_cloudflared_bin(data_bin_dir).is_some();
    let phone = inspect_phone_adb(data_bin_dir);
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
    for prof in profiles {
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

        let route = if effective_port > 0 {
            route_by_local.get(&effective_port).copied()
        } else {
            None
        };

        let (tailscale_exposed, tailscale_mode, tailscale_port, tailscale_url) = if let Some(r) = route {
            let full_url = if prof.kind == "builtin_mcp" {
                format!("{}/mcp/{}", r.url.trim_end_matches('/'), mcp_token)
            } else {
                r.url.clone()
            };
            (
                true,
                if r.funnel_public { "funnel".to_string() } else { "serve".to_string() },
                r.https_port,
                Some(full_url),
            )
        } else if prof.kind == "builtin_mcp" && active_mcp_endpoint.is_some() {
            (
                true,
                "funnel".to_string(),
                443,
                active_mcp_endpoint.clone(),
            )
        } else {
            (false, prof.exposure.clone(), prof.tailscale_port, None)
        };

        let local_url = if effective_port > 0 {
            if prof.kind == "builtin_mcp" {
                Some(format!("http://127.0.0.1:{}/mcp/{}", effective_port, mcp_token))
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
    }
}

/// 快速采集右键菜单底部 1 排服务红绿灯（纯轻量 TCP 探活 + 路径检查，不阻塞右键弹出）。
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

    // 1. Ensure local service is running
    if profile.kind == "local_http" && !is_local_port_open(effective_port) {
        if auto_detect_service_path(profile).is_none() {
            return HubOneClickConnectResult {
                ok: false,
                step: "need_path".to_string(),
                message: format!("还没找到「{}」装在电脑哪里，点一下「选一下程序文件」选中它就行。", profile.name),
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

    // 2. Check Tailscale readiness
    let ts = inspect_tailscale_env();
    if !ts.installed {
        return HubOneClickConnectResult {
            ok: false,
            step: "need_tailscale_install".to_string(),
            message: format!("「{}」已经在本机启动好了！要让手机远程打开它，请先装一下免费的 Tailscale。", profile.name),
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
            message: format!("「{}」已经启动好了！只需要把电脑里的 Tailscale 打开并登录，就能立刻生成手机访问二维码。", profile.name),
            url: None,
            local_url: Some(local_url),
            qr_svg: None,
            is_public: false,
        };
    }

    // 3. Expose via Tailscale (reuse existing route if already matching)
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
                    format!("✅ 「{}」已就绪！用登了同一个 Tailscale 的手机扫一下就能直接打开。", profile.name)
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

pub fn build_fast_service_lights(
    profiles: &[HubServiceProfile],
    tunnel_running: bool,
    mcp_port: u16,
    active_mcp_endpoint: Option<&str>,
) -> Vec<BallServiceLight> {
    let ts_installed = find_tailscale_bin().is_some();
    let mut lights = Vec::with_capacity(4);
    lights.push(BallServiceLight {
        id: "tailscale".to_string(),
        short_name: "TS".to_string(),
        state: if ts_installed {
            if tunnel_running { "exposed".to_string() } else { "online".to_string() }
        } else {
            "offline".to_string()
        },
        title: if ts_installed {
            "Tailscale 已安装（点此打开连接向导与体检）".to_string()
        } else {
            "尚未安装 Tailscale（点此进入三步安装引导）".to_string()
        },
        copy_url: None,
    });

    for prof in profiles.iter().filter(|p| p.pinned_in_menu).take(3) {
        let short_name = match prof.id.as_str() {
            "muse-mcp" => "桥接".to_string(),
            "cmdc-pak" => "pak".to_string(),
            "hark-gateway" => "hark".to_string(),
            "cmdc-pool" => "cmdc".to_string(),
            _ => prof.name.chars().take(4).collect(),
        };
        if prof.kind == "builtin_mcp" {
            lights.push(BallServiceLight {
                id: prof.id.clone(),
                short_name,
                state: if tunnel_running { "exposed".to_string() } else { "offline".to_string() },
                title: if tunnel_running {
                    "云电脑桥接在线（点此打开连接向导或复制地址）".to_string()
                } else {
                    format!("云电脑桥接未开启（本机 MCP 端口 {}，点此一键启动）", mcp_port)
                },
                copy_url: active_mcp_endpoint.map(ToString::to_string),
            });
        } else if prof.kind == "cli_tool" {
            let ok = auto_detect_service_path(prof).is_some();
            lights.push(BallServiceLight {
                id: prof.id.clone(),
                short_name,
                state: if ok { "online".to_string() } else { "offline".to_string() },
                title: if ok {
                    format!("{} 已就绪（点此打开快捷管理）", prof.name)
                } else {
                    format!("未检测到 {}（点此查看安装引导）", prof.name)
                },
                copy_url: None,
            });
        } else {
            let alive = is_local_port_open(prof.port);
            lights.push(BallServiceLight {
                id: prof.id.clone(),
                short_name,
                state: if alive { "online".to_string() } else { "offline".to_string() },
                title: if alive {
                    format!("{} 运行中 (127.0.0.1:{}) · 点此管理/暴露到 Tailscale", prof.name, prof.port)
                } else {
                    format!("{} 未启动 (端口 {}) · 点此一键启动", prof.name, prof.port)
                },
                copy_url: if alive {
                    Some(format!("http://127.0.0.1:{}", prof.port))
                } else {
                    None
                },
            });
        }
    }
    lights
}

pub fn start_local_service(profile: &HubServiceProfile) -> Result<HubActionResult, AppError> {
    if profile.port > 0 && is_local_port_open(profile.port) {
        return Ok(HubActionResult {
            ok: true,
            message: format!("{} 已经在运行中（端口 {}）", profile.name, profile.port),
            url: Some(format!("http://127.0.0.1:{}", profile.port)),
            detail: None,
        });
    }
    let Some(path) = auto_detect_service_path(profile) else {
        return Err(AppError::Config(format!(
            "还没找到「{}」的程序位置，请先点右侧「指定程序」选中它的 .exe 或 .py 文件。",
            profile.name
        )));
    };
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let parent = path.parent().map(Path::to_path_buf);

    let mut cmd = if ext == "py" {
        // 优先用 python.exe（配合 CREATE_NO_WINDOW + Stdio::null 同样零黑框，且避免 pythonw 下 print(flush=True) 报 NoneType 错误）
        let py = find_in_path(&["python.exe", "py.exe", "python3", "python", "pythonw.exe"])
            .ok_or_else(|| AppError::Config("未检测到 Python，请先安装 Python 或改选 .exe 版本".into()))?;
        let mut c = hidden_command(&py);
        c.arg(&path);
        c
    } else if ext == "cmd" || ext == "bat" {
        let mut c = hidden_command_str("cmd");
        c.arg("/C").arg(&path);
        c
    } else {
        hidden_command(&path)
    };

    if !profile.launch_args.is_empty() {
        cmd.args(&profile.launch_args);
    }
    if let Some(dir) = parent {
        cmd.current_dir(dir);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| AppError::Io(format!("启动 {} 失败：{}", profile.name, e)))?;

    // Wait briefly up to 2.5s for port to open so UI turns green immediately
    if profile.port > 0 {
        for _ in 0..10 {
            if is_local_port_open(profile.port) {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    Ok(HubActionResult {
        ok: true,
        message: format!("已拉起「{}」", profile.name),
        url: if profile.port > 0 {
            Some(format!("http://127.0.0.1:{}", profile.port))
        } else {
            None
        },
        detail: Some(path.display().to_string()),
    })
}

pub fn expose_service_tailscale(
    profile: &HubServiceProfile,
    effective_port: u16,
    requested_mode: &str,
) -> Result<HubActionResult, AppError> {
    if effective_port == 0 {
        return Err(AppError::Config("该工具没有监听本地端口，无需做端口映射。".into()));
    }
    let env = inspect_tailscale_env();
    let Some(bin_str) = env.bin_path else {
        return Err(AppError::Tunnel("还没安装 Tailscale，请先切到「三步向导」完成安装。".into()));
    };
    if !env.service_running {
        return Err(AppError::Tunnel("Tailscale 后台服务未运行，请先点「拉起 Tailscale」。".into()));
    }
    if !env.logged_in {
        return Err(AppError::Tunnel("Tailscale 尚未登录，请先完成登录后重试。".into()));
    }
    let dns = env
        .dns_name
        .ok_or_else(|| AppError::Tunnel("未读取到 Tailscale 域名，请先在网页后台打开 MagicDNS。".into()))?;

    let mode = if requested_mode == "funnel" { "funnel" } else { "serve" };
    let ts_port = choose_tailscale_port(profile, effective_port, mode, &env.active_routes)?;
    let bin = PathBuf::from(bin_str);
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
                "开启公网 Funnel 失败：{}（请在 Tailscale 网页后台确认已打开 Funnel 权限，或改选「仅自己设备」内网模式）",
                e
            ))
        } else {
            AppError::Tunnel(format!("开启 Tailscale 内网暴露失败：{}", e))
        }
    })?;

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

pub fn unexpose_service_tailscale(
    profile: &HubServiceProfile,
    effective_port: u16,
) -> Result<HubActionResult, AppError> {
    let env = inspect_tailscale_env();
    let Some(bin_str) = env.bin_path else {
        return Ok(HubActionResult {
            ok: true,
            message: "Tailscale 未安装，无需关闭。".to_string(),
            url: None,
            detail: None,
        });
    };
    if !env.service_running || !env.logged_in {
        return Ok(HubActionResult {
            ok: true,
            message: format!("已停止暴露「{}」", profile.name),
            url: None,
            detail: None,
        });
    }
    let bin = PathBuf::from(bin_str);
    let mut ports_to_close: HashSet<u16> = env
        .active_routes
        .iter()
        .filter(|r| r.local_port == Some(effective_port))
        .map(|r| r.https_port)
        .collect();
    if ports_to_close.is_empty() && profile.tailscale_port > 0 {
        ports_to_close.insert(profile.tailscale_port);
    }
    if ports_to_close.is_empty() && effective_port > 0 {
        ports_to_close.insert(effective_port);
    }
    for p in ports_to_close {
        let flag = format!("--https={}", p);
        let _ = run_cmd_timeout(&bin, &["funnel", &flag, "off"], Duration::from_secs(4));
        let _ = run_cmd_timeout(&bin, &["serve", &flag, "off"], Duration::from_secs(4));
    }
    Ok(HubActionResult {
        ok: true,
        message: format!("已停止暴露「{}」", profile.name),
        url: None,
        detail: None,
    })
}

fn sanitize_host_port(raw: &str) -> Result<String, AppError> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 80 {
        return Err(AppError::Config("请输入正确的手机无线调试地址，例如 192.168.1.8:5555".into()));
    }
    if !s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '-'))
        || !s.contains(':')
    {
        return Err(AppError::Config("地址格式不对，应为「IP:端口」，例如 192.168.1.8:5555".into()));
    }
    Ok(s.to_string())
}

pub fn adb_connect_wireless(
    data_bin_dir: Option<&Path>,
    addr: &str,
    pair_code: Option<&str>,
) -> Result<HubActionResult, AppError> {
    let clean_addr = sanitize_host_port(addr)?;
    let adb = find_adb_bin(data_bin_dir)
        .ok_or_else(|| AppError::Config("未找到 ADB，请先点「按需下载官方 ADB」。".into()))?;

    if let Some(code) = pair_code.map(str::trim).filter(|c| !c.is_empty()) {
        if !code.chars().all(|c| c.is_ascii_digit()) || code.len() != 6 {
            return Err(AppError::Config("无线配对码应为 6 位数字".into()));
        }
        let out = run_cmd_timeout(&adb, &["pair", &clean_addr, code], Duration::from_secs(10))
            .map_err(|e| AppError::Config(format!("无线配对失败：{}", e)))?;
        return Ok(HubActionResult {
            ok: true,
            message: format!("无线配对已执行：{}", out.trim()),
            url: None,
            detail: Some(out),
        });
    }

    let out = run_cmd_timeout(&adb, &["connect", &clean_addr], Duration::from_secs(10))
        .map_err(|e| AppError::Config(format!("连接手机失败：{}", e)))?;
    let ok = out.to_ascii_lowercase().contains("connected to");
    Ok(HubActionResult {
        ok,
        message: if ok {
            format!("✅ 手机已无线连通（{}）", clean_addr)
        } else {
            format!("未能连上 {}：{}", clean_addr, out.trim())
        },
        url: None,
        detail: Some(out),
    })
}

pub async fn download_official_adb(
    data_bin_dir: &Path,
    proxy_mode: &ProxyMode,
) -> Result<HubActionResult, AppError> {
    if let Some(existing) = find_adb_bin(Some(data_bin_dir)) {
        return Ok(HubActionResult {
            ok: true,
            message: "本机已就绪 ADB，无需重复下载。".to_string(),
            url: None,
            detail: Some(existing.display().to_string()),
        });
    }
    #[cfg(not(windows))]
    {
        let _ = (data_bin_dir, proxy_mode);
        return Err(AppError::Config(
            "当前系统请通过官方链接手动下载 Android Platform-Tools。".into(),
        ));
    }
    #[cfg(windows)]
    {
        std::fs::create_dir_all(data_bin_dir)?;
        let url = "https://dl.google.com/android/repository/platform-tools-latest-windows.zip";
        let mut proxy_candidates: Vec<Option<String>> = Vec::new();
        if let Some(px) = crate::tunnel::net_diag::resolve_proxy_url_async(proxy_mode).await {
            proxy_candidates.push(Some(px));
        }
        proxy_candidates.push(None);

        let mut zip_bytes: Option<Vec<u8>> = None;
        let mut last_err = String::from("下载超时");
        for px_opt in proxy_candidates {
            let mut builder = reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(90));
            if let Some(ref px) = px_opt {
                if let Ok(p) = reqwest::Proxy::all(px) {
                    builder = builder.proxy(p);
                }
            } else {
                builder = builder.no_proxy();
            }
            let Ok(client) = builder.build() else { continue };
            match client.get(url).send().await {
                Ok(resp) if resp.status().is_success() => match resp.bytes().await {
                    Ok(b) if b.len() > 500_000 => {
                        zip_bytes = Some(b.to_vec());
                        break;
                    }
                    Ok(b) => last_err = format!("下载内容异常（仅 {} 字节）", b.len()),
                    Err(e) => last_err = e.to_string(),
                },
                Ok(resp) => last_err = format!("HTTP {}", resp.status()),
                Err(e) => last_err = e.to_string(),
            }
        }
        let bytes = zip_bytes.ok_or_else(|| {
            AppError::Tunnel(format!(
                "下载官方 ADB 失败（{}），可先点「去官网下载」手动解压到 data/bin/platform-tools。",
                last_err
            ))
        })?;

        let zip_path = data_bin_dir.join("platform-tools-latest-windows.zip");
        std::fs::write(&zip_path, &bytes)?;
        let dest_str = data_bin_dir.display().to_string().replace('\'', "''");
        let zip_str = zip_path.display().to_string().replace('\'', "''");
        let ps_script = format!(
            "Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force",
            zip_str, dest_str
        );
        let extract = tokio::task::spawn_blocking(move || {
            run_cmd_timeout(
                Path::new("powershell"),
                &["-NoProfile", "-Command", &ps_script],
                Duration::from_secs(30),
            )
        })
        .await
        .map_err(|e| AppError::Io(e.to_string()))?;
        let _ = std::fs::remove_file(&zip_path);
        extract.map_err(|e| AppError::Io(format!("解压 ADB 失败：{}", e)))?;

        let adb_exe = data_bin_dir.join("platform-tools").join("adb.exe");
        if !adb_exe.is_file() {
            return Err(AppError::Io("解压完成但未找到 adb.exe".into()));
        }
        Ok(HubActionResult {
            ok: true,
            message: "✅ 官方 ADB 已按需装入数据目录，插上手机即可检测！".to_string(),
            url: None,
            detail: Some(adb_exe.display().to_string()),
        })
    }
}

pub fn launch_tailscale_gui_or_install(action: &str) -> Result<HubActionResult, AppError> {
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
                message: "已打开 Tailscale 一键安装窗口，装完登录回来点「重新体检」即可。".to_string(),
                url: None,
                detail: None,
            })
        }
        "tailscale_launch_gui" => {
            // 若 Windows 的 Tailscale 后台服务被停掉了，仅开托盘图标无法连上——先提权拉起服务并设为自动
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

            let ipn = PathBuf::from(r"C:\Program Files\Tailscale\tailscale-ipn.exe");
            if ipn.is_file() {
                let _ = Command::new(&ipn).spawn();
                return Ok(HubActionResult {
                    ok: true,
                    message: if svc_stopped {
                        "已拉起 Tailscale 后台服务与客户端（若弹出系统授权请点「是」），登录好回来点「刷新」即可。".to_string()
                    } else {
                        "已打开 Tailscale 客户端（看右下角托盘图标登录/连接即可）。".to_string()
                    },
                    url: None,
                    detail: None,
                });
            }
            if let Some(ts) = find_tailscale_bin() {
                let _ = hidden_command(&ts).arg("up").spawn();
                return Ok(HubActionResult {
                    ok: true,
                    message: "已发送 Tailscale 启动指令，请留意弹出的登录页。".to_string(),
                    url: None,
                    detail: None,
                });
            }
            Err(AppError::Config("未找到 Tailscale 程序，请先点「一键安装 Tailscale」。".into()))
        }
        _ => Err(AppError::Config("不支持的辅助动作".into())),
    }
    #[cfg(not(windows))]
    {
        let _ = action;
        Err(AppError::Config("请通过官方网页安装并打开 Tailscale。".into()))
    }
}

pub fn run_cmdc_quick_action(action: &str, workspace_dir: Option<&Path>) -> Result<HubActionResult, AppError> {
    let bin = find_in_path(&["cmdc-pool.cmd", "cmdc-pool.exe", "cmdc-pool", "cmdc.cmd", "cmdc.exe", "cmdc"]);
    match action {
        "status" => {
            let Some(b) = bin else {
                return Err(AppError::Config(
                    "未检测到 cmdc-pool，请先安装 Command Code 并配置 cmdc-pool 到环境变量。".into(),
                ));
            };
            let out = run_cmd_timeout(&b, &["--pool-status"], Duration::from_secs(8))
                .map_err(|e| AppError::Io(format!("检查账号池失败：{}", e)))?;
            // Defensive scrub: never leak accidental API keys
            let safe: String = out
                .lines()
                .filter(|l| !l.contains("sk-") && !l.contains("API_KEY"))
                .take(18)
                .collect::<Vec<_>>()
                .join("\n");
            Ok(HubActionResult {
                ok: true,
                message: "已获取 cmdc 账号池最新状态".to_string(),
                url: None,
                detail: Some(safe),
            })
        }
        "reset" => {
            let Some(b) = bin else {
                return Err(AppError::Config("未检测到 cmdc-pool。".into()));
            };
            let out = run_cmd_timeout(&b, &["--reset-cooldowns"], Duration::from_secs(8))
                .map_err(|e| AppError::Io(format!("重置冷却失败：{}", e)))?;
            Ok(HubActionResult {
                ok: true,
                message: "✅ 已一键重置 cmdc-pool 全部账号冷却状态".to_string(),
                url: None,
                detail: Some(out.trim().to_string()),
            })
        }
        "open_terminal" => {
            #[cfg(windows)]
            {
                let mut cmd = Command::new("powershell");
                cmd.args(["-NoExit", "-Command", "Write-Host '智枢已为你定位当前工作区，直接输入 cmdc-pool -p \"你的任务\" 即可开始。' -ForegroundColor Cyan"]);
                if let Some(dir) = workspace_dir.filter(|d| d.is_dir()) {
                    cmd.current_dir(dir);
                }
                cmd.spawn()
                    .map_err(|e| AppError::Io(format!("打开终端失败：{}", e)))?;
                Ok(HubActionResult {
                    ok: true,
                    message: "已在当前工作区打开 cmdc 快捷终端".to_string(),
                    url: None,
                    detail: None,
                })
            }
            #[cfg(not(windows))]
            {
                let _ = workspace_dir;
                Err(AppError::Config("当前系统请手动打开终端运行 cmdc-pool".into()))
            }
        }
        _ => Err(AppError::Config("未知 cmdc 快捷动作".into())),
    }
}

pub async fn probe_hub_url(url: &str, proxy_mode: &ProxyMode) -> HubProbeResult {
    let trimmed = url.trim();
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return HubProbeResult {
            ok: false,
            status_code: None,
            latency_ms: 0,
            diagnosis: "地址必须以 http:// 或 https:// 开头".to_string(),
        };
    }

    let is_local = trimmed.contains("127.0.0.1") || trimmed.contains("localhost");
    let mut proxy_candidates: Vec<Option<String>> = Vec::new();
    if is_local || matches!(proxy_mode, ProxyMode::Direct) {
        proxy_candidates.push(None);
    } else if let ProxyMode::Custom(ref raw) = proxy_mode {
        proxy_candidates.push(crate::tunnel::net_diag::normalize_proxy_entry(raw));
    } else {
        if let Some(px) = crate::tunnel::net_diag::resolve_proxy_url_async(proxy_mode).await {
            proxy_candidates.push(Some(px));
        }
        proxy_candidates.push(None);
    }

    let mut last_err_raw: Option<String> = None;
    let mut last_status: Option<(u16, u64)> = None;
    let t_all = Instant::now();

    for px_opt in proxy_candidates {
        let mut builder = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(6))
            .timeout(Duration::from_secs(10));
        if let Some(ref px) = px_opt {
            if let Ok(p) = reqwest::Proxy::all(px) {
                builder = builder.proxy(p);
            }
        } else {
            builder = builder.no_proxy();
        }
        let Ok(client) = builder.build() else { continue };

        for attempt in 0..2u8 {
            let t0 = Instant::now();
            match client.get(trimmed).send().await {
                Ok(resp) => {
                    let ms = t0.elapsed().as_millis() as u64;
                    let code = resp.status().as_u16();
                    // Cloudflare Quick Tunnel 边缘刚建立时前 2 秒偶发 530 预热，自动等 2 秒重试一次
                    if code == 530 && attempt == 0 {
                        tokio::time::sleep(Duration::from_secs(2)).await;
                        continue;
                    }
                    let reachable = code < 500;
                    if reachable {
                        return HubProbeResult {
                            ok: true,
                            status_code: Some(code),
                            latency_ms: ms,
                            diagnosis: if ms >= 2000 && !is_local {
                                format!("✅ 链路已通（延迟 {}ms，当前线路偏慢，换 Cloudflare 或 Tailscale 会快很多）", ms)
                            } else {
                                format!("✅ 链路畅通（延迟 {}ms），可以直接连接使用！", ms)
                            },
                        };
                    }
                    last_status = Some((code, ms));
                    break;
                }
                Err(e) => {
                    last_err_raw = Some(e.to_string());
                    break;
                }
            }
        }
    }

    if let Some((code, ms)) = last_status {
        return HubProbeResult {
            ok: false,
            status_code: Some(code),
            latency_ms: ms,
            diagnosis: format!(
                "⚠️ 通道已通但本机软件返回异常（{}ms），请确认对应软件是否已正常启动。",
                ms
            ),
        };
    }

    let ms = t_all.elapsed().as_millis() as u64;
    let raw = last_err_raw.unwrap_or_else(|| "连接失败".to_string());
    let diagnosis = if raw.contains("dns") || raw.contains("resolve") {
        "❌ 域名无法解析：请检查网络或代理规则是否拦住了该域名。".to_string()
    } else if raw.contains("refused") {
        "❌ 目标端口拒绝连接：请先确认本机对应的软件/网关已经点过「启动」。".to_string()
    } else if raw.contains("timed out") || raw.contains("timeout") {
        "❌ 连接超时：如果是 Tailscale 请确认已在网页后台打开权限；如果是临时通道请稍后重试或切换通道。".to_string()
    } else {
        format!("❌ 探活未通过：{}", raw)
    };
    HubProbeResult {
        ok: false,
        status_code: None,
        latency_ms: ms,
        diagnosis,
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
        assert!(routes.iter().any(|r| r.https_port == 443 && r.local_port == Some(3927) && r.funnel_public));
        assert!(routes.iter().any(|r| r.https_port == 8443 && r.local_port == Some(8787) && !r.funnel_public));

        let defaults = default_hub_services();
        let hark = defaults.iter().find(|s| s.id == "hark-gateway").unwrap();
        // 443 & 8443 occupied -> hark funnel gets 10000 cleanly!
        let assigned = choose_tailscale_port(hark, 8791, "funnel", &routes).expect("port 10000");
        assert_eq!(assigned, 10000);
        // Private serve mode uses hark's native 8791 port cleanly!
        let serve_p = choose_tailscale_port(hark, 8791, "serve", &routes).expect("serve 8791");
        assert_eq!(serve_p, 8791);
    }

    #[test]
    fn rejects_invalid_wireless_adb_addresses() {
        assert!(sanitize_host_port("192.168.1.9:5555").is_ok());
        assert!(sanitize_host_port("192.168.1.9:5555 && calc").is_err());
        assert!(sanitize_host_port("not-a-port").is_err());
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
