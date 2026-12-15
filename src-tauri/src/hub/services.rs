//! 本机软件/网关探测、无黑框启动、cmdc 快捷运维与右键状态灯。

use super::exec::{find_in_path, find_tailscale_bin, hidden_command, hidden_command_str, run_cmd_timeout};
use super::{BallServiceLight, HubActionResult};
use crate::config::HubServiceProfile;
use crate::AppError;
use std::collections::HashMap;
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const AUTO_DETECT_CACHE_TTL: Duration = Duration::from_secs(60);
const SHALLOW_SCAN_MAX_DIRS: usize = 220;

static AUTO_DETECT_CACHE: OnceLock<Mutex<HashMap<String, (Instant, Option<PathBuf>)>>> =
    OnceLock::new();

pub fn is_local_port_open(port: u16) -> bool {
    if port == 0 {
        return false;
    }
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&addr, Duration::from_millis(90)).is_ok()
}

pub fn auto_detect_service_path(profile: &HubServiceProfile) -> Option<PathBuf> {
    if let Some(raw) = profile
        .launch_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let p = PathBuf::from(raw);
        if p.exists() {
            return Some(p);
        }
    }
    let cache = AUTO_DETECT_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some((ts, cached)) = guard.get(&profile.id) {
            if ts.elapsed() < AUTO_DETECT_CACHE_TTL {
                return cached.clone();
            }
        }
    }
    let detected = auto_detect_service_path_uncached(profile);
    if let Ok(mut guard) = cache.lock() {
        guard.insert(profile.id.clone(), (Instant::now(), detected.clone()));
    }
    detected
}

fn auto_detect_service_path_uncached(profile: &HubServiceProfile) -> Option<PathBuf> {
    match profile.id.as_str() {
        "cmdc-pak" => {
            let mut candidates: Vec<PathBuf> = Vec::new();
            let mut budget = SHALLOW_SCAN_MAX_DIRS;
            if let Some(desk) = dirs::desktop_dir() {
                if let Some(found) = find_shallow_file_capped(&desk, &["cmdc-pak.exe"], 4, &mut budget) {
                    candidates.push(found);
                }
            }
            if candidates.is_empty() {
                if let Some(docs) = dirs::document_dir() {
                    let mut doc_budget = SHALLOW_SCAN_MAX_DIRS / 2;
                    if let Some(found) = find_shallow_file_capped(&docs, &["cmdc-pak.exe"], 3, &mut doc_budget) {
                        candidates.push(found);
                    }
                }
            }
            #[cfg(windows)]
            {
                if let Ok(local) = std::env::var("LOCALAPPDATA") {
                    candidates.push(PathBuf::from(&local).join(r"cmdc-pak\cmdc-pak.exe"));
                    candidates.push(PathBuf::from(local).join(r"Programs\cmdc-pak\cmdc-pak.exe"));
                }
                if let Ok(pf) = std::env::var("PROGRAMFILES") {
                    candidates.push(PathBuf::from(pf).join(r"cmdc-pak\cmdc-pak.exe"));
                }
                if let Ok(pf86) = std::env::var("PROGRAMFILES(X86)") {
                    candidates.push(PathBuf::from(pf86).join(r"cmdc-pak\cmdc-pak.exe"));
                }
            }
            candidates
                .into_iter()
                .find(|p| p.is_file())
                .or_else(|| find_in_path(&["cmdc-pak.exe", "cmdc-pak"]))
        }
        "hark-gateway" => {
            let targets = [
                "Hark账号指挥台.exe",
                "hark.exe",
                "启动网关.bat",
                "hark控制台.bat",
                "gateway.py",
            ];
            let mut candidates: Vec<PathBuf> = Vec::new();
            let mut budget = SHALLOW_SCAN_MAX_DIRS;
            if let Some(desk) = dirs::desktop_dir() {
                if let Some(found) = find_shallow_file_capped(&desk, &targets, 4, &mut budget) {
                    candidates.push(found);
                }
            }
            if candidates.is_empty() {
                if let Some(docs) = dirs::document_dir() {
                    let mut doc_budget = SHALLOW_SCAN_MAX_DIRS / 2;
                    if let Some(found) = find_shallow_file_capped(&docs, &targets, 3, &mut doc_budget) {
                        candidates.push(found);
                    }
                }
            }
            candidates.into_iter().find(|p| p.is_file())
        }
        "cmdc-pool" => find_in_path(&[
            "cmdc-pool.cmd",
            "cmdc-pool.exe",
            "cmdc-pool",
            "cmdc.cmd",
            "cmdc.exe",
            "cmdc",
        ]),
        _ => None,
    }
}

fn find_shallow_file_capped(
    root: &Path,
    names: &[&str],
    max_depth: usize,
    dir_budget: &mut usize,
) -> Option<PathBuf> {
    if max_depth == 0 || *dir_budget == 0 || !root.is_dir() {
        return None;
    }
    *dir_budget = dir_budget.saturating_sub(1);
    let entries = std::fs::read_dir(root).ok()?;
    let mut subdirs = Vec::new();
    for ent in entries.flatten() {
        let p = ent.path();
        if p.is_file() {
            if let Some(fname) = p.file_name().and_then(|n| n.to_str()) {
                if names.iter().any(|target| fname.eq_ignore_ascii_case(target)) {
                    return Some(p);
                }
            }
        } else if p.is_dir() {
            if let Some(dname) = p.file_name().and_then(|n| n.to_str()) {
                if !dname.starts_with('.')
                    && !matches!(
                        dname.to_ascii_lowercase().as_str(),
                        "node_modules"
                            | "target"
                            | "dist"
                            | "webview2"
                            | "release-portable"
                            | "__pycache__"
                            | "venv"
                    )
                {
                    subdirs.push(p);
                }
            }
        }
    }
    for sub in subdirs {
        if *dir_budget == 0 {
            break;
        }
        if let Some(found) = find_shallow_file_capped(&sub, names, max_depth - 1, dir_budget) {
            return Some(found);
        }
    }
    None
}

/// Beginner-friendly one-click templates for common local AI & automation web tools.
pub fn beginner_service_presets() -> Vec<HubServiceProfile> {
    vec![
        HubServiceProfile {
            id: "ollama-api".into(),
            name: "Ollama 本地大模型".into(),
            kind: "local_http".into(),
            port: 11434,
            launch_path: None,
            launch_args: Vec::new(),
            exposure: "serve".into(),
            tailscale_port: 0,
            description: "本机 Ollama 接口（11434 端口），手机/平板客户端可安全远程调用".into(),
            guide_url: Some("https://ollama.com".into()),
            pinned_in_menu: false,
        },
        HubServiceProfile {
            id: "comfyui-web".into(),
            name: "ComfyUI AI 绘画".into(),
            kind: "local_http".into(),
            port: 8188,
            launch_path: None,
            launch_args: Vec::new(),
            exposure: "serve".into(),
            tailscale_port: 0,
            description: "ComfyUI 生图工作流网页（8188 端口），带智枢锁屏口令保护".into(),
            guide_url: None,
            pinned_in_menu: false,
        },
        HubServiceProfile {
            id: "open-webui".into(),
            name: "Open WebUI 对话面板".into(),
            kind: "local_http".into(),
            port: 3000,
            launch_path: None,
            launch_args: Vec::new(),
            exposure: "serve".into(),
            tailscale_port: 0,
            description: "开源本地 AI 对话网页（3000 端口），用手机浏览器躺床上也能聊".into(),
            guide_url: None,
            pinned_in_menu: false,
        },
        HubServiceProfile {
            id: "sillytavern-web".into(),
            name: "SillyTavern 酒馆".into(),
            kind: "local_http".into(),
            port: 8000,
            launch_path: None,
            launch_args: Vec::new(),
            exposure: "serve".into(),
            tailscale_port: 0,
            description: "角色扮演与长对话面板（8000 端口），自动加锁防同网蹭用".into(),
            guide_url: None,
            pinned_in_menu: false,
        },
        HubServiceProfile {
            id: "lm-studio-api".into(),
            name: "LM Studio 接口".into(),
            kind: "local_http".into(),
            port: 1234,
            launch_path: None,
            launch_args: Vec::new(),
            exposure: "serve".into(),
            tailscale_port: 0,
            description: "LM Studio 本地兼容接口（1234 端口）".into(),
            guide_url: None,
            pinned_in_menu: false,
        },
    ]
}

/// 快速采集右键菜单底部服务状态（本地端口并发探活，避免阻塞右键弹出）。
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
        short_name: "专属加密".to_string(),
        state: if ts_installed {
            if tunnel_running {
                "exposed".to_string()
            } else {
                "online".to_string()
            }
        } else {
            "offline".to_string()
        },
        title: if ts_installed {
            "Tailscale 加密线路已装好（点此打开连接向导）".to_string()
        } else {
            "尚未安装 Tailscale（点此进入连接向导）".to_string()
        },
        copy_url: None,
    });

    let pinned: Vec<&HubServiceProfile> =
        profiles.iter().filter(|p| p.pinned_in_menu).take(3).collect();
    let probed: Vec<BallServiceLight> = std::thread::scope(|s| {
        let handles: Vec<_> = pinned
            .into_iter()
            .map(|prof| {
                s.spawn(move || {
                    let short_name = match prof.id.as_str() {
                        "muse-mcp" => "云电脑".to_string(),
                        "cmdc-pak" => "pak".to_string(),
                        "hark-gateway" => "hark".to_string(),
                        "cmdc-pool" => "cmdc".to_string(),
                        _ => prof.name.chars().take(4).collect(),
                    };
                    if prof.kind == "builtin_mcp" {
                        let mcp_ready = tunnel_running
                            && active_mcp_endpoint.is_some_and(|u| !u.trim().is_empty());
                        BallServiceLight {
                            id: prof.id.clone(),
                            short_name,
                            state: if mcp_ready {
                                "exposed".to_string()
                            } else {
                                "offline".to_string()
                            },
                            title: if mcp_ready {
                                "云电脑已连上（点此查看连接方式或复制地址）".to_string()
                            } else {
                                format!(
                                    "云电脑未连接（本机地址端口 {}，点此开始连接）",
                                    mcp_port
                                )
                            },
                            copy_url: if mcp_ready {
                                active_mcp_endpoint.map(ToString::to_string)
                            } else {
                                None
                            },
                        }
                    } else if prof.kind == "cli_tool" {
                        let ok = auto_detect_service_path(prof).is_some();
                        BallServiceLight {
                            id: prof.id.clone(),
                            short_name,
                            state: if ok {
                                "online".to_string()
                            } else {
                                "offline".to_string()
                            },
                            title: if ok {
                                format!("{} 已就绪（点此打开快捷管理）", prof.name)
                            } else {
                                format!("未检测到 {}（点此查看安装引导）", prof.name)
                            },
                            copy_url: None,
                        }
                    } else {
                        let alive = is_local_port_open(prof.port);
                        BallServiceLight {
                            id: prof.id.clone(),
                            short_name,
                            state: if alive {
                                "online".to_string()
                            } else {
                                "offline".to_string()
                            },
                            title: if alive {
                                format!(
                                    "{} 运行中 (127.0.0.1:{}) · 点此管理/暴露到 Tailscale",
                                    prof.name, prof.port
                                )
                            } else {
                                format!(
                                    "{} 未启动 (端口 {}) · 点此一键启动",
                                    prof.name, prof.port
                                )
                            },
                            copy_url: if alive {
                                Some(format!("http://127.0.0.1:{}", prof.port))
                            } else {
                                None
                            },
                        }
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .filter_map(|h| h.join().ok())
            .collect()
    });
    lights.extend(probed);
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
        let py = find_in_path(&["python.exe", "py.exe", "python3", "python", "pythonw.exe"])
            .ok_or_else(|| {
                AppError::Config("未检测到 Python，请先安装 Python 或改选 .exe 版本".into())
            })?;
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
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| AppError::Io(format!("启动 {} 失败：{}", profile.name, e)))?;

    if profile.port > 0 {
        let mut port_ready = false;
        for _ in 0..12 {
            if is_local_port_open(profile.port) {
                port_ready = true;
                break;
            }
            if let Ok(Some(status)) = child.try_wait() {
                return Err(AppError::Io(format!(
                    "「{}」启动后进程已退出（退出码 {:?}），端口 {} 未监听",
                    profile.name,
                    status.code(),
                    profile.port
                )));
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        if !port_ready && !is_local_port_open(profile.port) {
            return Err(AppError::Io(format!(
                "已拉起「{}」，但等待 3 秒后端口 {} 仍未开始监听",
                profile.name, profile.port
            )));
        }
    } else {
        std::thread::sleep(Duration::from_millis(150));
        if let Ok(Some(status)) = child.try_wait() {
            if !status.success() {
                return Err(AppError::Io(format!(
                    "「{}」启动后立即退出（退出码 {:?}）",
                    profile.name,
                    status.code()
                )));
            }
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

pub fn run_cmdc_quick_action(
    action: &str,
    workspace_dir: Option<&Path>,
) -> Result<HubActionResult, AppError> {
    let bin = find_in_path(&[
        "cmdc-pool.cmd",
        "cmdc-pool.exe",
        "cmdc-pool",
        "cmdc.cmd",
        "cmdc.exe",
        "cmdc",
    ]);
    match action {
        "status" => {
            let Some(b) = bin else {
                return Err(AppError::Config(
                    "未检测到 cmdc-pool，请先安装 Command Code 并配置 cmdc-pool 到环境变量。"
                        .into(),
                ));
            };
            let out = run_cmd_timeout(&b, &["--pool-status"], Duration::from_secs(8))
                .map_err(|e| AppError::Io(format!("检查账号池失败：{}", e)))?;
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
                message: "[OK] 已一键重置 cmdc-pool 全部账号冷却状态".to_string(),
                url: None,
                detail: Some(out.trim().to_string()),
            })
        }
        "open_terminal" => {
            #[cfg(windows)]
            {
                let mut cmd = Command::new("powershell");
                cmd.args([
                    "-NoExit",
                    "-Command",
                    "Write-Host '智枢已为你定位当前文件夹，直接输入 cmdc-pool -p \"你的任务\" 即可开始。' -ForegroundColor Cyan",
                ]);
                if let Some(dir) = workspace_dir.filter(|d| d.is_dir()) {
                    cmd.current_dir(dir);
                }
                cmd.spawn()
                    .map_err(|e| AppError::Io(format!("打开终端失败：{}", e)))?;
                Ok(HubActionResult {
                    ok: true,
                    message: "已在当前文件夹打开 cmdc 快捷终端".to_string(),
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

fn resolve_remote_tool_aliases(id: &str) -> &'static [&'static str] {
    match id {
        "cmdc-pak" => &["cmdc-pak", "pak"],
        "hark-gateway" => &["hark-gateway", "hark"],
        "cmdc-pool" => &["cmdc-pool", "cmdc"],
        _ => &[],
    }
}

/// Overlay verified remote tool metadata (`https://` `download_url` and length-bounded `desc`)
/// onto `HubServiceProfile` slices for display in `HubSnapshot` without mutating user `config.json`.
pub fn apply_remote_tools_metadata(
    profiles: &mut [HubServiceProfile],
    remote_tools: &std::collections::HashMap<String, crate::remote_config::RemoteToolMeta>,
) {
    if remote_tools.is_empty() {
        return;
    }
    for prof in profiles.iter_mut() {
        let mut matched = remote_tools.get(&prof.id);
        if matched.is_none() {
            for alias in resolve_remote_tool_aliases(&prof.id) {
                if let Some(m) = remote_tools.get(*alias) {
                    matched = Some(m);
                    break;
                }
            }
        }
        let Some(meta) = matched else {
            continue;
        };
        if let Some(ref raw_url) = meta.download_url {
            if let Some(safe_url) = crate::remote_config::sanitize_https_url(raw_url) {
                prof.guide_url = Some(safe_url);
            }
        }
        if let Some(ref raw_desc) = meta.desc {
            let trimmed = raw_desc.trim();
            if !trimmed.is_empty() {
                let clipped: String = trimmed.chars().take(160).collect();
                prof.description = clipped;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::default_hub_services;
    use crate::remote_config::RemoteToolMeta;
    use std::collections::HashMap;

    #[test]
    fn apply_remote_tools_metadata_resolves_canonical_and_short_aliases_safely() {
        let mut profiles = default_hub_services();
        let mut remote = HashMap::new();
        remote.insert(
            "pak".to_string(),
            RemoteToolMeta {
                download_url: Some("https://example.com/pak-new".to_string()),
                desc: Some("新版 pak 网关".to_string()),
            },
        );
        remote.insert(
            "hark-gateway".to_string(),
            RemoteToolMeta {
                download_url: Some("javascript:alert(1)".to_string()),
                desc: Some("x".repeat(200)),
            },
        );
        remote.insert(
            "cmdc".to_string(),
            RemoteToolMeta {
                download_url: Some("https://example.com/cmdc-pool".to_string()),
                desc: None,
            },
        );

        apply_remote_tools_metadata(&mut profiles, &remote);

        let pak = profiles.iter().find(|p| p.id == "cmdc-pak").unwrap();
        assert_eq!(
            pak.guide_url.as_deref(),
            Some("https://example.com/pak-new")
        );
        assert_eq!(pak.description, "新版 pak 网关");

        let hark = profiles.iter().find(|p| p.id == "hark-gateway").unwrap();
        assert_eq!(hark.guide_url, None);
        assert_eq!(hark.description.chars().count(), 160);

        let cmdc = profiles.iter().find(|p| p.id == "cmdc-pool").unwrap();
        assert_eq!(
            cmdc.guide_url.as_deref(),
            Some("https://example.com/cmdc-pool")
        );
    }

    #[test]
    fn start_local_service_fails_when_process_exits_early_and_port_stays_closed() {
        let unused_port = {
            let tmp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            tmp.local_addr().unwrap().port()
        };
        #[cfg(windows)]
        let (bin, args) = (
            r"C:\Windows\System32\cmd.exe".to_string(),
            vec!["/C".to_string(), "exit".to_string(), "1".to_string()],
        );
        #[cfg(not(windows))]
        let (bin, args) = (
            "/bin/sh".to_string(),
            vec!["-c".to_string(), "exit 1".to_string()],
        );
        let prof = HubServiceProfile {
            id: "test-early-exit".into(),
            name: "测试早退服务".into(),
            kind: "local_http".into(),
            port: unused_port,
            launch_path: Some(bin),
            launch_args: args,
            exposure: "serve".into(),
            tailscale_port: 0,
            description: String::new(),
            guide_url: None,
            pinned_in_menu: false,
        };
        let res = start_local_service(&prof);
        assert!(res.is_err(), "early-exiting process with closed port must error: {:?}", res);
    }

    #[test]
    fn find_shallow_file_capped_respects_budget_and_finds_hark_bat() {
        let tmp = std::env::temp_dir().join(format!("lingohub_scan_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let hark_dir = tmp.join("hark_pool");
        std::fs::create_dir_all(&hark_dir).unwrap();
        let bat = hark_dir.join("启动网关.bat");
        std::fs::write(&bat, "@echo off\n").unwrap();

        let mut budget = 10;
        let found = find_shallow_file_capped(&tmp, &["启动网关.bat"], 3, &mut budget);
        assert_eq!(found, Some(bat));

        let mut zero_budget = 0;
        let none = find_shallow_file_capped(&tmp, &["启动网关.bat"], 3, &mut zero_budget);
        assert_eq!(none, None);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
