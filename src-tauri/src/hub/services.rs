//! 本机软件/网关探测、无黑框启动、cmdc 快捷运维与右键状态灯。

use super::exec::{find_in_path, find_tailscale_bin, hidden_command, hidden_command_str, run_cmd_timeout};
use super::{BallServiceLight, HubActionResult};
use crate::config::HubServiceProfile;
use crate::AppError;
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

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
                candidates.push(desk.join("hark_pool").join("app").join("gateway.py"));
                candidates.push(desk.join("hark").join("Hark账号指挥台.exe"));
                if let Some(found) = find_shallow_file(&desk, &["Hark账号指挥台.exe", "hark.exe"], 4) {
                    candidates.push(found);
                }
            }
            if let Some(docs) = dirs::document_dir() {
                if let Some(found) = find_shallow_file(&docs, &["Hark账号指挥台.exe"], 3) {
                    candidates.push(found);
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

fn find_shallow_file(root: &Path, names: &[&str], max_depth: usize) -> Option<PathBuf> {
    if max_depth == 0 || !root.is_dir() {
        return None;
    }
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
                        "node_modules" | "target" | "dist" | "webview2"
                    )
                {
                    subdirs.push(p);
                }
            }
        }
    }
    for sub in subdirs {
        if let Some(found) = find_shallow_file(&sub, names, max_depth - 1) {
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
        short_name: "TS".to_string(),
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
            "Tailscale 已安装（点此打开连接向导与体检）".to_string()
        } else {
            "尚未安装 Tailscale（点此进入三步安装引导）".to_string()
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
                        "muse-mcp" => "桥接".to_string(),
                        "cmdc-pak" => "pak".to_string(),
                        "hark-gateway" => "hark".to_string(),
                        "cmdc-pool" => "cmdc".to_string(),
                        _ => prof.name.chars().take(4).collect(),
                    };
                    if prof.kind == "builtin_mcp" {
                        BallServiceLight {
                            id: prof.id.clone(),
                            short_name,
                            state: if tunnel_running {
                                "exposed".to_string()
                            } else {
                                "offline".to_string()
                            },
                            title: if tunnel_running {
                                "云电脑桥接在线（点此打开连接向导或复制地址）".to_string()
                            } else {
                                format!(
                                    "云电脑桥接未开启（本机 MCP 端口 {}，点此一键启动）",
                                    mcp_port
                                )
                            },
                            copy_url: active_mcp_endpoint.map(ToString::to_string),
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
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| AppError::Io(format!("启动 {} 失败：{}", profile.name, e)))?;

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
                message: "✅ 已一键重置 cmdc-pool 全部账号冷却状态".to_string(),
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
                    "Write-Host '智枢已为你定位当前工作区，直接输入 cmdc-pool -p \"你的任务\" 即可开始。' -ForegroundColor Cyan",
                ]);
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
