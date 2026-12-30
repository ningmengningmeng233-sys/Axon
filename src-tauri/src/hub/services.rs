//! 本机软件/网关探测、无黑框启动、cmdc 快捷运维与右键状态灯。

use super::exec::{
    find_in_path, find_tailscale_bin, hidden_command, hidden_command_str,
};
use super::{BallServiceLight, HubActionResult};
use crate::config::HubServiceProfile;
use crate::AppError;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const AUTO_DETECT_CACHE_TTL: Duration = Duration::from_secs(60);
const AUTO_DETECT_MISS_CACHE_TTL: Duration = Duration::from_secs(5);
pub(crate) const SHALLOW_SCAN_MAX_DIRS: usize = 220;
pub const AGY_AGENT_TEAM_REPO_URL: &str = "https://github.com/rein1t/agy-agent-team";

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
            let ttl = if cached.is_some() {
                AUTO_DETECT_CACHE_TTL
            } else {
                AUTO_DETECT_MISS_CACHE_TTL
            };
            if ts.elapsed() < ttl {
                match cached {
                    Some(p) if p.exists() => return Some(p.clone()),
                    None => return None,
                    Some(_) => {}
                }
            }
        }
    }
    let detected = auto_detect_service_path_uncached(profile);
    if let Ok(mut guard) = cache.lock() {
        guard.insert(profile.id.clone(), (Instant::now(), detected.clone()));
    }
    detected
}

pub fn service_process_hints(service_id: &str) -> &'static [&'static str] {
    match service_id {
        "antigravity-usage-monitor" => &["standalone.mjs"],
        // 仅用于 detect_service_executable_with_roots 的非空门控；实际路径探测走 detect_dreamskin_prism_entry_with_roots
        "dreamskin-prism" => &["main.mjs", "studio-daemon.mjs", "install.mjs"],
        "agy-agent-team" => &["plugin.json"],
        other => crate::ext::private_service_process_hints(other),
    }
}

pub fn detect_service_executable(service_id: &str) -> Option<PathBuf> {
    let desk = dirs::desktop_dir();
    let docs = dirs::document_dir();
    let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let mut pf_roots: Vec<PathBuf> = Vec::new();
    for key in ["PROGRAMFILES", "PROGRAMFILES(X86)"] {
        if let Some(val) = std::env::var_os(key) {
            if !val.is_empty() {
                pf_roots.push(PathBuf::from(val));
            }
        }
    }
    let pf_refs: Vec<&Path> = pf_roots.iter().map(PathBuf::as_path).collect();
    let path_var = std::env::var_os("PATH");
    detect_service_executable_with_roots(
        service_id,
        desk.as_deref(),
        docs.as_deref(),
        local_app_data.as_deref(),
        &pf_refs,
        path_var.as_deref(),
    )
}

pub(crate) fn detect_service_executable_with_roots(
    service_id: &str,
    desktop_dir: Option<&Path>,
    doc_dir: Option<&Path>,
    local_app_data: Option<&Path>,
    program_files: &[&Path],
    path_var: Option<&OsStr>,
) -> Option<PathBuf> {
    let hints = service_process_hints(service_id);
    if hints.is_empty() {
        return None;
    }

    match service_id {
        "antigravity-usage-monitor" => {
            let roaming = std::env::var_os("APPDATA").map(PathBuf::from);
            let home = dirs::home_dir();
            detect_usage_monitor_standalone_with_roots(
                roaming.as_deref(),
                home.as_deref(),
                desktop_dir,
                doc_dir,
            )
        }
        "dreamskin-prism" => {
            let roaming = std::env::var_os("APPDATA").map(PathBuf::from);
            let home = dirs::home_dir();
            detect_dreamskin_prism_entry_with_roots(
                roaming.as_deref(),
                home.as_deref(),
                desktop_dir,
                doc_dir,
            )
        }
        "agy-agent-team" => detect_agy_agent_team_manifest(),
        other => crate::ext::detect_private_service_executable(
            other,
            hints,
            desktop_dir,
            doc_dir,
            local_app_data,
            program_files,
            path_var,
        ),
    }
}

pub(crate) fn detect_usage_monitor_standalone_with_roots(
    roaming_app_data: Option<&Path>,
    home_dir: Option<&Path>,
    desktop_dir: Option<&Path>,
    doc_dir: Option<&Path>,
) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(roaming) = roaming_app_data {
        candidates.push(
            roaming
                .join("AGY Lab")
                .join("gemini")
                .join("config")
                .join("plugins")
                .join("usage-monitor")
                .join("sidecars")
                .join("panel")
                .join("standalone.mjs"),
        );
    }
    if let Some(home) = home_dir {
        candidates.push(
            home.join(".gemini")
                .join("config")
                .join("plugins")
                .join("usage-monitor")
                .join("sidecars")
                .join("panel")
                .join("standalone.mjs"),
        );
        candidates.push(
            home.join(".gemini")
                .join("antigravity")
                .join("plugins")
                .join("usage-monitor")
                .join("sidecars")
                .join("panel")
                .join("standalone.mjs"),
        );
    }
    if let Some(found) = candidates.into_iter().find(|p| p.is_file()) {
        return Some(found);
    }
    for root in [desktop_dir, doc_dir].into_iter().flatten() {
        for sub in ["antigravity-usage-monitor", "usage-monitor"] {
            let direct = root
                .join(sub)
                .join("sidecars")
                .join("panel")
                .join("standalone.mjs");
            if direct.is_file() {
                return Some(direct);
            }
        }
        let mut budget = SHALLOW_SCAN_MAX_DIRS / 2;
        if let Some(found) = find_shallow_file_capped(root, &["standalone.mjs"], 4, &mut budget) {
            let norm = found.to_string_lossy().to_ascii_lowercase();
            if norm.contains("usage-monitor") {
                return Some(found);
            }
        }
    }
    None
}

pub(crate) fn agy_agent_team_manifest_candidates_with_roots(
    roaming_app_data: Option<&Path>,
    macos_app_support: Option<&Path>,
    home_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(roaming) = roaming_app_data {
        candidates.push(
            roaming
                .join("AGY Lab")
                .join("gemini")
                .join("config")
                .join("plugins")
                .join("agent-team")
                .join("plugin.json"),
        );
    }
    if let Some(app_support) = macos_app_support {
        candidates.push(
            app_support
                .join("AGY Lab")
                .join("gemini")
                .join("config")
                .join("plugins")
                .join("agent-team")
                .join("plugin.json"),
        );
    }
    if let Some(home) = home_dir {
        candidates.push(
            home.join(".gemini")
                .join("config")
                .join("plugins")
                .join("agent-team")
                .join("plugin.json"),
        );
        candidates.push(
            home.join(".gemini")
                .join("antigravity")
                .join("plugins")
                .join("agent-team")
                .join("plugin.json"),
        );
    }
    candidates
}

pub(crate) fn agy_agent_team_manifest_candidates() -> Vec<PathBuf> {
    let roaming = std::env::var_os("APPDATA").map(PathBuf::from);
    let home = dirs::home_dir().or_else(|| {
        std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
    });
    let macos_app_support = if cfg!(target_os = "macos") {
        home.as_deref()
            .map(|h| h.join("Library").join("Application Support"))
    } else {
        None
    };
    agy_agent_team_manifest_candidates_with_roots(
        roaming.as_deref(),
        macos_app_support.as_deref(),
        home.as_deref(),
    )
}

#[cfg(test)]
pub(crate) fn detect_agy_agent_team_manifest_with_roots(
    roaming_app_data: Option<&Path>,
    macos_app_support: Option<&Path>,
    home_dir: Option<&Path>,
) -> Option<PathBuf> {
    agy_agent_team_manifest_candidates_with_roots(roaming_app_data, macos_app_support, home_dir)
        .into_iter()
        .find(|p| p.is_file())
}

fn detect_agy_agent_team_manifest() -> Option<PathBuf> {
    agy_agent_team_manifest_candidates()
        .into_iter()
        .find(|p| p.is_file())
}

pub(crate) fn usage_monitor_launch_args_for(
    script_path: &Path,
    port: u16,
    roaming_app_data: Option<&Path>,
) -> Vec<String> {
    let mut args = vec!["--port".to_string(), port.to_string()];
    if let Some(roaming) = roaming_app_data {
        let agy_gemini = roaming.join("AGY Lab").join("gemini");
        let agy_lab = agy_gemini.join("agy-lab");
        let under_agy_lab = script_path
            .to_string_lossy()
            .to_ascii_lowercase()
            .contains("agy lab");
        if under_agy_lab || agy_lab.is_dir() {
            args.push("--app-data-dir".to_string());
            args.push(agy_lab.to_string_lossy().to_string());
            args.push("--gemini-dir".to_string());
            args.push(agy_gemini.to_string_lossy().to_string());
            args.push("--data-dir".to_string());
            args.push(
                agy_lab
                    .join("sidecar_data")
                    .join("usage-monitor")
                    .join("panel")
                    .join("data")
                    .to_string_lossy()
                    .to_string(),
            );
        }
    }
    args
}

fn is_prism_studio_main(path: &Path) -> bool {
    let file_ok = path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("main.mjs"));
    let parent_ok = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("prism_studio"));
    let grand_ok = path
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("sidecars"));
    file_ok && parent_ok && grand_ok
}

fn collect_dreamskin_candidate_dirs(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .take(SHALLOW_SCAN_MAX_DIRS / 2)
        .flatten()
        .filter(|ent| {
            ent.file_type().is_ok_and(|t| t.is_dir())
                && ent
                    .file_name()
                    .to_str()
                    .map(|n| n.to_ascii_lowercase())
                    .is_some_and(|lower| {
                        lower == "dreamskin-prism"
                            || lower == "mengjinghuanfu"
                            || lower.starts_with("dreamskin-prism-")
                            || lower.starts_with("mengjinghuanfu-")
                    })
        })
        .map(|ent| ent.path())
        .collect();
    dirs.sort();
    dirs
}

pub(crate) fn detect_dreamskin_prism_entry_with_roots(
    roaming_app_data: Option<&Path>,
    home_dir: Option<&Path>,
    desktop_dir: Option<&Path>,
    doc_dir: Option<&Path>,
) -> Option<PathBuf> {
    let mut plugin_roots: Vec<PathBuf> = Vec::new();
    if let Some(roaming) = roaming_app_data {
        plugin_roots.push(
            roaming
                .join("AGY Lab")
                .join("gemini")
                .join("config")
                .join("plugins")
                .join("dreamskin-prism"),
        );
    }
    if let Some(home) = home_dir {
        plugin_roots.push(
            home.join(".gemini")
                .join("config")
                .join("plugins")
                .join("dreamskin-prism"),
        );
        plugin_roots.push(
            home.join(".gemini")
                .join("antigravity")
                .join("plugins")
                .join("dreamskin-prism"),
        );
    }

    // 1. 优先三处标准插件目录下的 sidecars/prism_studio/main.mjs（内置单守护防脑裂反代）
    for root in &plugin_roots {
        let sidecar = root.join("sidecars").join("prism_studio").join("main.mjs");
        if sidecar.is_file() {
            return Some(sidecar);
        }
    }
    // 2. 其次以上三目录下 src/studio-daemon.mjs
    for root in &plugin_roots {
        let daemon = root.join("src").join("studio-daemon.mjs");
        if daemon.is_file() {
            return Some(daemon);
        }
    }
    // 3. desktop_dir / doc_dir 直接目录名与候选子目录有界浅扫（sidecar 优先于 studio-daemon，不受无关目录短路）
    let user_roots: Vec<&Path> = [desktop_dir, doc_dir].into_iter().flatten().collect();
    for root in &user_roots {
        for sub in ["dreamskin-prism", "mengjinghuanfu"] {
            let direct_sidecar = root
                .join(sub)
                .join("sidecars")
                .join("prism_studio")
                .join("main.mjs");
            if direct_sidecar.is_file() {
                return Some(direct_sidecar);
            }
        }
    }
    let mut shared_budget = SHALLOW_SCAN_MAX_DIRS / 2;
    let candidate_dirs: Vec<PathBuf> = user_roots
        .iter()
        .flat_map(|root| collect_dreamskin_candidate_dirs(root))
        .collect();
    for cand in &candidate_dirs {
        let direct_sidecar = cand.join("sidecars").join("prism_studio").join("main.mjs");
        if direct_sidecar.is_file() {
            return Some(direct_sidecar);
        }
        if shared_budget > 0 {
            if let Some(found) = find_shallow_file_matching_capped(
                cand,
                &["main.mjs"],
                4,
                &mut shared_budget,
                is_prism_studio_main,
            ) {
                return Some(found);
            }
        }
    }
    for root in &user_roots {
        for sub in ["dreamskin-prism", "mengjinghuanfu"] {
            let direct_daemon = root.join(sub).join("src").join("studio-daemon.mjs");
            if direct_daemon.is_file() {
                return Some(direct_daemon);
            }
        }
    }
    for cand in &candidate_dirs {
        let direct_daemon = cand.join("src").join("studio-daemon.mjs");
        if direct_daemon.is_file() {
            return Some(direct_daemon);
        }
        if shared_budget > 0 {
            if let Some(found) = find_shallow_file_matching_capped(
                cand,
                &["studio-daemon.mjs"],
                4,
                &mut shared_budget,
                |_| true,
            ) {
                return Some(found);
            }
        }
    }
    None
}

pub(crate) fn dreamskin_launch_plan_for(
    script_path: &Path,
    port: u16,
) -> (Vec<String>, Vec<(&'static str, String)>) {
    let port_str = port.to_string();
    let file_name = script_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match file_name.as_str() {
        "main.mjs" => (
            Vec::new(),
            vec![
                ("PORT", port_str.clone()),
                ("ANTIGRAVITY_SIDECAR_PORT", port_str),
            ],
        ),
        "studio-daemon.mjs" => (
            vec!["--port".to_string(), port_str.clone()],
            vec![("DREAMSKIN_STUDIO_PORT", port_str)],
        ),
        "install.mjs" => (
            vec![
                "studio".to_string(),
                "--port".to_string(),
                port_str,
                "--no-open".to_string(),
            ],
            Vec::new(),
        ),
        // 用户自定义或改名入口脚本兜底：默认沿用 sidecar 端口环境变量约定
        _ => (
            Vec::new(),
            vec![
                ("PORT", port_str.clone()),
                ("ANTIGRAVITY_SIDECAR_PORT", port_str),
            ],
        ),
    }
}

pub(crate) fn dreamskin_effective_launch(
    script_path: &Path,
    port: u16,
    custom_args: &[String],
) -> (Vec<String>, Vec<(&'static str, String)>) {
    let (mut default_args, envs) = dreamskin_launch_plan_for(script_path, port);
    let args = if custom_args.is_empty() {
        default_args
    } else {
        let is_install_mjs = script_path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("install.mjs"));
        if is_install_mjs {
            let has_explicit_port = custom_args
                .iter()
                .any(|arg| arg == "--port" || arg.starts_with("--port="));
            if has_explicit_port {
                custom_args.to_vec()
            } else {
                let extra = if custom_args.first().is_some_and(|a| a == "studio") {
                    &custom_args[1..]
                } else {
                    custom_args
                };
                default_args.extend(extra.iter().cloned());
                default_args
            }
        } else {
            custom_args.to_vec()
        }
    };
    (args, envs)
}

fn auto_detect_service_path_uncached(profile: &HubServiceProfile) -> Option<PathBuf> {
    detect_service_executable(&profile.id)
}

pub(crate) fn find_shallow_file_capped(
    root: &Path,
    names: &[&str],
    max_depth: usize,
    dir_budget: &mut usize,
) -> Option<PathBuf> {
    find_shallow_file_matching_capped(root, names, max_depth, dir_budget, |_| true)
}

fn find_shallow_file_matching_capped<F>(
    root: &Path,
    names: &[&str],
    max_depth: usize,
    dir_budget: &mut usize,
    predicate: F,
) -> Option<PathBuf>
where
    F: Fn(&Path) -> bool + Copy,
{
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
                if names.iter().any(|target| fname.eq_ignore_ascii_case(target)) && predicate(&p) {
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
        if let Some(found) =
            find_shallow_file_matching_capped(&sub, names, max_depth - 1, dir_budget, predicate)
        {
            return Some(found);
        }
    }
    None
}

/// Beginner-friendly one-click templates for common local AI & automation web tools.
pub fn beginner_service_presets() -> Vec<HubServiceProfile> {
    let mut list = vec![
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
    ];
    list.extend(crate::ext::beginner_private_service_presets());
    list.push(crate::config::model::antigravity_usage_monitor_profile());
    list.push(crate::config::model::dreamskin_prism_profile());
    list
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
                        "antigravity-usage-monitor" => "用量".to_string(),
                        "dreamskin-prism" => "换肤".to_string(),
                        other => crate::ext::private_service_short_name(other)
                            .map(str::to_string)
                            .unwrap_or_else(|| prof.name.chars().take(4).collect()),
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
                                if prof.exposure == "none" {
                                    format!(
                                        "{} 运行中 (127.0.0.1:{}) · 仅本机使用",
                                        prof.name, prof.port
                                    )
                                } else {
                                    format!(
                                        "{} 运行中 (127.0.0.1:{}) · 点此管理/暴露到 Tailscale",
                                        prof.name, prof.port
                                    )
                                }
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
    if profile.id == "agy-agent-team" {
        return Err(AppError::Config(format!(
            "AGY Agent Team 仅支持只读检测，请在 Antigravity / AGY Lab 中使用；开源仓库：{}",
            AGY_AGENT_TEAM_REPO_URL
        )));
    }
    if profile.port > 0 && is_local_port_open(profile.port) {
        return Ok(HubActionResult {
            ok: true,
            message: format!("{} 已经在运行中（端口 {}）", profile.name, profile.port),
            url: Some(format!("http://127.0.0.1:{}", profile.port)),
            detail: None,
        });
    }
    let Some(path) = auto_detect_service_path(profile).or_else(|| {
        let fresh = auto_detect_service_path_uncached(profile);
        if let Some(ref found) = fresh {
            let cache = AUTO_DETECT_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
            if let Ok(mut guard) = cache.lock() {
                guard.insert(profile.id.clone(), (Instant::now(), Some(found.clone())));
            }
        }
        fresh
    }) else {
        return Err(AppError::Config(format!(
            "还没找到「{}」的程序位置，请先点右侧「指定程序」选中它的 .exe、.py 或 .mjs 文件。",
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
    } else if ext == "mjs" || ext == "js" {
        let node = find_in_path(&["node.exe", "node"]).ok_or_else(|| {
            AppError::Config("未检测到 Node.js，请先安装 Node.js 22+ 后再启动该服务".into())
        })?;
        let mut c = hidden_command(&node);
        c.arg(&path);
        c
    } else if ext == "cmd" || ext == "bat" {
        let mut c = hidden_command_str("cmd");
        c.arg("/C").arg(&path);
        c
    } else {
        hidden_command(&path)
    };

    if profile.id == "dreamskin-prism" && profile.port > 0 {
        let (args, envs) = dreamskin_effective_launch(&path, profile.port, &profile.launch_args);
        cmd.args(args);
        for (k, v) in envs {
            cmd.env(k, v);
        }
    } else if !profile.launch_args.is_empty() {
        cmd.args(&profile.launch_args);
    } else if profile.id == "antigravity-usage-monitor" && profile.port > 0 {
        let roaming = std::env::var_os("APPDATA").map(PathBuf::from);
        cmd.args(usage_monitor_launch_args_for(
            &path,
            profile.port,
            roaming.as_deref(),
        ));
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

fn resolve_remote_tool_aliases(id: &str) -> &'static [&'static str] {
    match id {
        "antigravity-usage-monitor" => &["antigravity-usage-monitor", "usage-monitor", "aum"],
        "dreamskin-prism" => &["dreamskin-prism", "dreamskin", "prism"],
        "agy-agent-team" => &["agy-agent-team", "agent-team"],
        other => crate::ext::private_remote_tool_aliases(other),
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
        let tmp = std::env::temp_dir().join(format!("axon_scan_test_{}", std::process::id()));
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

    #[test]
    fn beginner_service_presets_includes_c1_proxy_and_magpie_codex_local_only() {
        let presets = beginner_service_presets();
        if crate::ext::IS_PERSONAL_CHANNEL {
            let c1 = presets.iter().find(|p| p.id == "c1-proxy").unwrap();
            assert_eq!(c1.port, 18080);
            assert_eq!(c1.kind, "local_http");
            assert_eq!(c1.exposure, "none");

            let magpie = presets.iter().find(|p| p.id == "magpie-codex").unwrap();
            assert_eq!(magpie.port, 3425);
            assert_eq!(magpie.kind, "local_http");
            assert_eq!(magpie.exposure, "none");
        } else {
            assert!(!presets.iter().any(|p| p.id == "c1-proxy"));
            assert!(!presets.iter().any(|p| p.id == "magpie-codex"));
        }

        let aum = presets
            .iter()
            .find(|p| p.id == "antigravity-usage-monitor")
            .unwrap();
        assert_eq!(aum.port, 8788);
        assert_eq!(aum.kind, "local_http");
        assert_eq!(aum.exposure, "none");
        assert!(aum
            .guide_url
            .as_deref()
            .is_some_and(|u| u.contains("yuhuan-dev/antigravity-usage-monitor")));
    }

    #[test]
    fn detect_usage_monitor_standalone_prefers_agy_lab_then_home_and_builds_args() {
        let tmp = tempfile::tempdir().unwrap();
        let roaming = tmp.path().join("Roaming");
        let home = tmp.path().join("Home");
        let agy_script = roaming
            .join("AGY Lab")
            .join("gemini")
            .join("config")
            .join("plugins")
            .join("usage-monitor")
            .join("sidecars")
            .join("panel")
            .join("standalone.mjs");
        let home_script = home
            .join(".gemini")
            .join("config")
            .join("plugins")
            .join("usage-monitor")
            .join("sidecars")
            .join("panel")
            .join("standalone.mjs");

        std::fs::create_dir_all(home_script.parent().unwrap()).unwrap();
        std::fs::write(&home_script, "// standalone").unwrap();
        let found_home = detect_usage_monitor_standalone_with_roots(
            Some(&roaming),
            Some(&home),
            None,
            None,
        );
        assert_eq!(found_home.as_deref(), Some(home_script.as_path()));

        // When AGY Lab plugin exists, prefer AGY Lab copy and build aligned AGY Lab args.
        std::fs::create_dir_all(agy_script.parent().unwrap()).unwrap();
        std::fs::write(&agy_script, "// standalone").unwrap();
        let found_agy = detect_usage_monitor_standalone_with_roots(
            Some(&roaming),
            Some(&home),
            None,
            None,
        );
        assert_eq!(found_agy.as_deref(), Some(agy_script.as_path()));

        let args = usage_monitor_launch_args_for(&agy_script, 8788, Some(&roaming));
        assert_eq!(args[0], "--port");
        assert_eq!(args[1], "8788");
        assert!(args.iter().any(|a| a == "--app-data-dir"));
        assert!(args.iter().any(|a| a == "--gemini-dir"));
        assert!(args.iter().any(|a| a == "--data-dir"));
    }

    #[test]
    fn beginner_presets_and_fast_lights_include_dreamskin_prism_local_only() {
        let presets = beginner_service_presets();
        let ds = presets
            .iter()
            .find(|p| p.id == "dreamskin-prism")
            .expect("dreamskin-prism preset");
        assert_eq!(ds.name, "梦境换肤 Prism");
        assert_eq!(ds.kind, "local_http");
        assert_eq!(ds.port, 17420);
        assert_eq!(ds.exposure, "none");
        assert_eq!(ds.tailscale_port, 0);
        assert_eq!(ds.guide_url, None);
        assert!(!ds.pinned_in_menu);

        let mut pinned_ds = ds.clone();
        pinned_ds.pinned_in_menu = true;
        let lights = build_fast_service_lights(&[pinned_ds], false, 3927, None);
        let light = lights
            .iter()
            .find(|l| l.id == "dreamskin-prism")
            .expect("dreamskin light");
        assert_eq!(light.short_name, "换肤");

        let mut profiles = vec![ds.clone()];
        let mut remote = HashMap::new();
        remote.insert(
            "prism".to_string(),
            crate::remote_config::RemoteToolMeta {
                download_url: Some("https://example.com/dreamskin".to_string()),
                desc: Some("远程说明".to_string()),
            },
        );
        apply_remote_tools_metadata(&mut profiles, &remote);
        assert_eq!(
            profiles[0].guide_url.as_deref(),
            Some("https://example.com/dreamskin")
        );
        assert_eq!(profiles[0].description, "远程说明");
    }

    #[test]
    fn detect_dreamskin_prism_entry_priority_table() {
        struct Case {
            name: &'static str,
            create_files: &'static [&'static str],
            expected_rel: Option<&'static str>,
        }

        let cases = [
            Case {
                name: "missing_returns_none",
                create_files: &[],
                expected_rel: None,
            },
            Case {
                name: "desktop_mengjinghuanfu_daemon_fallback",
                create_files: &["Desktop/mengjinghuanfu/src/studio-daemon.mjs"],
                expected_rel: Some("Desktop/mengjinghuanfu/src/studio-daemon.mjs"),
            },
            Case {
                name: "desktop_sidecar_beats_desktop_daemon",
                create_files: &[
                    "Desktop/mengjinghuanfu/src/studio-daemon.mjs",
                    "Desktop/dreamskin-prism/sidecars/prism_studio/main.mjs",
                ],
                expected_rel: Some("Desktop/dreamskin-prism/sidecars/prism_studio/main.mjs"),
            },
            Case {
                name: "plugin_daemon_beats_desktop_sidecar",
                create_files: &[
                    "Desktop/dreamskin-prism/sidecars/prism_studio/main.mjs",
                    "Home/.gemini/antigravity/plugins/dreamskin-prism/src/studio-daemon.mjs",
                ],
                expected_rel: Some(
                    "Home/.gemini/antigravity/plugins/dreamskin-prism/src/studio-daemon.mjs",
                ),
            },
            Case {
                name: "home_config_sidecar_beats_agy_lab_daemon",
                create_files: &[
                    "Roaming/AGY Lab/gemini/config/plugins/dreamskin-prism/src/studio-daemon.mjs",
                    "Home/.gemini/config/plugins/dreamskin-prism/sidecars/prism_studio/main.mjs",
                ],
                expected_rel: Some(
                    "Home/.gemini/config/plugins/dreamskin-prism/sidecars/prism_studio/main.mjs",
                ),
            },
            Case {
                name: "agy_lab_sidecar_has_highest_priority",
                create_files: &[
                    "Home/.gemini/antigravity/plugins/dreamskin-prism/sidecars/prism_studio/main.mjs",
                    "Home/.gemini/config/plugins/dreamskin-prism/sidecars/prism_studio/main.mjs",
                    "Roaming/AGY Lab/gemini/config/plugins/dreamskin-prism/sidecars/prism_studio/main.mjs",
                ],
                expected_rel: Some(
                    "Roaming/AGY Lab/gemini/config/plugins/dreamskin-prism/sidecars/prism_studio/main.mjs",
                ),
            },
            Case {
                name: "desktop_shallow_scan_ignores_unrelated_main_mjs_and_finds_versioned_dir",
                create_files: &[
                    "Desktop/aaa-other-app/main.mjs",
                    "Desktop/dreamskin-prism-v5/unrelated/main.mjs",
                    "Desktop/dreamskin-prism-v5/sidecars/prism_studio/main.mjs",
                ],
                expected_rel: Some("Desktop/dreamskin-prism-v5/sidecars/prism_studio/main.mjs"),
            },
            Case {
                name: "doc_dir_candidate_hits_sidecar_over_desktop_daemon",
                create_files: &[
                    "Desktop/other-project/main.mjs",
                    "Desktop/mengjinghuanfu/src/studio-daemon.mjs",
                    "Documents/dreamskin-prism-v5/release/sidecars/prism_studio/main.mjs",
                ],
                expected_rel: Some(
                    "Documents/dreamskin-prism-v5/release/sidecars/prism_studio/main.mjs",
                ),
            },
            Case {
                name: "doc_dir_direct_daemon_hit",
                create_files: &[
                    "Desktop/unrelated/studio-daemon.mjs",
                    "Documents/dreamskin-prism/src/studio-daemon.mjs",
                ],
                expected_rel: Some("Documents/dreamskin-prism/src/studio-daemon.mjs"),
            },
            Case {
                name: "ignores_third_party_fork_dirs_without_exact_prefix",
                create_files: &[
                    "Desktop/my-dreamskin-fork/sidecars/prism_studio/main.mjs",
                    "Documents/other-mengjinghuanfu-backup/src/studio-daemon.mjs",
                ],
                expected_rel: None,
            },
            Case {
                name: "ignores_third_party_fork_and_hits_versioned_dreamskin_prism",
                create_files: &[
                    "Desktop/aaa-my-dreamskin-fork/sidecars/prism_studio/main.mjs",
                    "Desktop/dreamskin-prism-v5/sidecars/prism_studio/main.mjs",
                ],
                expected_rel: Some("Desktop/dreamskin-prism-v5/sidecars/prism_studio/main.mjs"),
            },
        ];

        for c in cases {
            let tmp = tempfile::tempdir().unwrap();
            let base = tmp.path();
            let roaming = base.join("Roaming");
            let home = base.join("Home");
            let desktop = base.join("Desktop");
            let docs = base.join("Documents");
            for rel in c.create_files {
                let full = base.join(rel);
                std::fs::create_dir_all(full.parent().unwrap()).unwrap();
                std::fs::write(&full, "// test\n").unwrap();
            }
            let got = detect_dreamskin_prism_entry_with_roots(
                Some(&roaming),
                Some(&home),
                Some(&desktop),
                Some(&docs),
            );
            let expected = c.expected_rel.map(|rel| base.join(rel));
            assert_eq!(got, expected, "case failed: {}", c.name);
        }
    }

    #[test]
    fn dreamskin_launch_plan_covers_all_three_entrypoints() {
        let cases: &[(&str, u16, &[&str], &[(&str, &str)])] = &[
            (
                "sidecars/prism_studio/main.mjs",
                17420,
                &[],
                &[("PORT", "17420"), ("ANTIGRAVITY_SIDECAR_PORT", "17420")],
            ),
            (
                "src/studio-daemon.mjs",
                17421,
                &["--port", "17421"],
                &[("DREAMSKIN_STUDIO_PORT", "17421")],
            ),
            (
                "install.mjs",
                17422,
                &["studio", "--port", "17422", "--no-open"],
                &[],
            ),
        ];

        for (path, port, exp_args, exp_envs) in cases {
            let (args, envs) = dreamskin_launch_plan_for(Path::new(path), *port);
            let exp_args_vec: Vec<String> = exp_args.iter().map(|s| (*s).to_string()).collect();
            let exp_envs_vec: Vec<(&'static str, String)> =
                exp_envs.iter().map(|(k, v)| (*k, (*v).to_string())).collect();
            assert_eq!(args, exp_args_vec, "args mismatch for {}", path);
            assert_eq!(envs, exp_envs_vec, "envs mismatch for {}", path);
        }
    }

    #[test]
    fn dreamskin_effective_launch_preserves_custom_args_while_keeping_port_envs() {
        let custom = vec!["--verbose".to_string(), "--lang".to_string(), "zh".to_string()];

        let (main_args, main_envs) =
            dreamskin_effective_launch(Path::new("sidecars/prism_studio/main.mjs"), 17420, &custom);
        assert_eq!(main_args, custom);
        assert_eq!(
            main_envs,
            vec![
                ("PORT", "17420".to_string()),
                ("ANTIGRAVITY_SIDECAR_PORT", "17420".to_string()),
            ]
        );

        let (daemon_args, daemon_envs) =
            dreamskin_effective_launch(Path::new("src/studio-daemon.mjs"), 17425, &custom);
        assert_eq!(daemon_args, custom);
        assert_eq!(
            daemon_envs,
            vec![("DREAMSKIN_STUDIO_PORT", "17425".to_string())]
        );

        let (default_daemon_args, default_daemon_envs) =
            dreamskin_effective_launch(Path::new("src/studio-daemon.mjs"), 17425, &[]);
        assert_eq!(
            default_daemon_args,
            vec!["--port".to_string(), "17425".to_string()]
        );
        assert_eq!(
            default_daemon_envs,
            vec![("DREAMSKIN_STUDIO_PORT", "17425".to_string())]
        );

        let (install_appended_args, install_appended_envs) =
            dreamskin_effective_launch(Path::new("install.mjs"), 17422, &custom);
        assert_eq!(
            install_appended_args,
            vec![
                "studio".to_string(),
                "--port".to_string(),
                "17422".to_string(),
                "--no-open".to_string(),
                "--verbose".to_string(),
                "--lang".to_string(),
                "zh".to_string(),
            ]
        );
        assert!(install_appended_envs.is_empty());

        let studio_prefixed = vec!["studio".to_string(), "--verbose".to_string()];
        let (install_dedup_studio_args, install_dedup_studio_envs) =
            dreamskin_effective_launch(Path::new("install.mjs"), 17422, &studio_prefixed);
        assert_eq!(
            install_dedup_studio_args,
            vec![
                "studio".to_string(),
                "--port".to_string(),
                "17422".to_string(),
                "--no-open".to_string(),
                "--verbose".to_string(),
            ]
        );
        assert!(install_dedup_studio_envs.is_empty());

        let explicit_port = vec![
            "studio".to_string(),
            "--port".to_string(),
            "19000".to_string(),
            "--verbose".to_string(),
        ];
        let (install_explicit_args, install_explicit_envs) =
            dreamskin_effective_launch(Path::new("install.mjs"), 17422, &explicit_port);
        assert_eq!(install_explicit_args, explicit_port);
        assert!(install_explicit_envs.is_empty());

        let explicit_port_eq = vec![
            "studio".to_string(),
            "--port=19001".to_string(),
            "--no-open".to_string(),
        ];
        let (install_explicit_eq_args, install_explicit_eq_envs) =
            dreamskin_effective_launch(Path::new("install.mjs"), 17422, &explicit_port_eq);
        assert_eq!(install_explicit_eq_args, explicit_port_eq);
        assert!(install_explicit_eq_envs.is_empty());
    }

    #[test]
    fn detect_agy_agent_team_manifest_priority_and_readonly_start_guard() {
        let tmp = tempfile::tempdir().unwrap();
        let roaming = tmp.path().join("Roaming");
        let app_support = tmp.path().join("AppSupport");
        let home = tmp.path().join("Home");

        let win_manifest = roaming
            .join("AGY Lab/gemini/config/plugins/agent-team/plugin.json");
        let mac_manifest = app_support
            .join("AGY Lab/gemini/config/plugins/agent-team/plugin.json");
        let home_cfg_manifest = home
            .join(".gemini/config/plugins/agent-team/plugin.json");
        let home_agy_manifest = home
            .join(".gemini/antigravity/plugins/agent-team/plugin.json");

        assert_eq!(
            detect_agy_agent_team_manifest_with_roots(Some(&roaming), Some(&app_support), Some(&home)),
            None
        );

        std::fs::create_dir_all(home_agy_manifest.parent().unwrap()).unwrap();
        std::fs::write(&home_agy_manifest, r#"{"name":"agent-team","version":"1.4.0"}"#).unwrap();
        assert_eq!(
            detect_agy_agent_team_manifest_with_roots(Some(&roaming), Some(&app_support), Some(&home)).as_deref(),
            Some(home_agy_manifest.as_path())
        );

        std::fs::create_dir_all(home_cfg_manifest.parent().unwrap()).unwrap();
        std::fs::write(&home_cfg_manifest, r#"{"name":"agent-team","version":"1.4.0"}"#).unwrap();
        assert_eq!(
            detect_agy_agent_team_manifest_with_roots(Some(&roaming), Some(&app_support), Some(&home)).as_deref(),
            Some(home_cfg_manifest.as_path())
        );

        std::fs::create_dir_all(mac_manifest.parent().unwrap()).unwrap();
        std::fs::write(&mac_manifest, r#"{"name":"agent-team","version":"1.4.0"}"#).unwrap();
        assert_eq!(
            detect_agy_agent_team_manifest_with_roots(Some(&roaming), Some(&app_support), Some(&home)).as_deref(),
            Some(mac_manifest.as_path())
        );

        std::fs::create_dir_all(win_manifest.parent().unwrap()).unwrap();
        std::fs::write(&win_manifest, r#"{"name":"agent-team","version":"1.4.0"}"#).unwrap();
        assert_eq!(
            detect_agy_agent_team_manifest_with_roots(Some(&roaming), Some(&app_support), Some(&home)).as_deref(),
            Some(win_manifest.as_path())
        );

        let readonly_prof = HubServiceProfile {
            id: "agy-agent-team".into(),
            name: "AGY Agent Team".into(),
            kind: "cli_tool".into(),
            port: 0,
            launch_path: Some(win_manifest.display().to_string()),
            launch_args: Vec::new(),
            exposure: "none".into(),
            tailscale_port: 0,
            description: String::new(),
            guide_url: Some(AGY_AGENT_TEAM_REPO_URL.into()),
            pinned_in_menu: false,
        };
        let err = start_local_service(&readonly_prof).unwrap_err();
        assert!(err.to_string().contains("只读检测"));
        assert!(err.to_string().contains(AGY_AGENT_TEAM_REPO_URL));
        assert_eq!(service_process_hints("agy-agent-team"), &["plugin.json"]);
        assert_eq!(resolve_remote_tool_aliases("agy-agent-team"), &["agy-agent-team", "agent-team"]);
    }
}
