//! 本机软件/网关探测、无黑框启动、cmdc 快捷运维与右键状态灯。

use super::exec::{
    find_in_path, find_tailscale_bin, hidden_command, hidden_command_str,
};
#[cfg(feature = "private-ext")]
use super::exec::{find_in_path_var, run_cmd_timeout};
use super::{BallServiceLight, HubActionResult};
use crate::config::HubServiceProfile;
use crate::AppError;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
#[cfg(feature = "private-ext")]
use std::process::Command;
use std::process::Stdio;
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

pub fn service_process_hints(service_id: &str) -> &'static [&'static str] {
    match service_id {
        #[cfg(feature = "private-ext")]
        "cmdc-pak" => &["cmdc-pak.exe", "cmdc-pak"],
        #[cfg(feature = "private-ext")]
        "hark-gateway" => &[
            "Hark账号指挥台.exe",
            "hark.exe",
            "启动网关.bat",
            "hark控制台.bat",
            "gateway.py",
        ],
        #[cfg(feature = "private-ext")]
        "cmdc-pool" => &[
            "cmdc-pool.cmd",
            "cmdc-pool.exe",
            "cmdc-pool",
            "cmdc.cmd",
            "cmdc.exe",
            "cmdc",
        ],
        #[cfg(feature = "private-ext")]
        "c1-proxy" => &["StarTokenC1Connect.exe"],
        #[cfg(feature = "private-ext")]
        "magpie-codex" => &["magpie-windows-amd64.exe", "magpie.exe"],
        "antigravity-usage-monitor" => &["standalone.mjs"],
        _ => &[],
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

#[cfg(feature = "private-ext")]
fn push_install_dir_candidates(
    candidates: &mut Vec<PathBuf>,
    local_app_data: Option<&Path>,
    program_files: &[&Path],
    local_subdirs: &[&str],
    pf_subdirs: &[&str],
    exe_names: &[&str],
) {
    if let Some(local) = local_app_data {
        for sub in local_subdirs {
            for exe in exe_names {
                candidates.push(local.join(sub).join(exe));
            }
        }
    }
    for pf in program_files {
        for sub in pf_subdirs {
            for exe in exe_names {
                candidates.push(pf.join(sub).join(exe));
            }
        }
    }
}

fn detect_service_executable_with_roots(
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

    #[cfg(not(feature = "private-ext"))]
    let _ = (local_app_data, program_files, path_var);
    match service_id {
        #[cfg(feature = "private-ext")]
        "cmdc-pak" => {
            let mut candidates: Vec<PathBuf> = Vec::new();
            let mut budget = SHALLOW_SCAN_MAX_DIRS;
            if let Some(desk) = desktop_dir {
                if let Some(found) = find_shallow_file_capped(desk, &["cmdc-pak.exe"], 4, &mut budget) {
                    candidates.push(found);
                }
            }
            if candidates.is_empty() {
                if let Some(docs) = doc_dir {
                    let mut doc_budget = SHALLOW_SCAN_MAX_DIRS / 2;
                    if let Some(found) =
                        find_shallow_file_capped(docs, &["cmdc-pak.exe"], 3, &mut doc_budget)
                    {
                        candidates.push(found);
                    }
                }
            }
            push_install_dir_candidates(
                &mut candidates,
                local_app_data,
                program_files,
                &["cmdc-pak", r"Programs\cmdc-pak"],
                &["cmdc-pak"],
                &["cmdc-pak.exe"],
            );
            candidates
                .into_iter()
                .find(|p| p.is_file())
                .or_else(|| find_in_path_var(hints, path_var))
        }
        #[cfg(feature = "private-ext")]
        "hark-gateway" => {
            let mut candidates: Vec<PathBuf> = Vec::new();
            let mut budget = SHALLOW_SCAN_MAX_DIRS;
            if let Some(desk) = desktop_dir {
                let hark_lnk_dir = desk.join("hark");
                if hark_lnk_dir.is_dir() {
                    if let Some(found) = find_lnk_target_in_dir(&hark_lnk_dir, hints, 16) {
                        candidates.push(found);
                    }
                }
                if candidates.is_empty() {
                    if let Some(found) = find_lnk_target_in_dir(desk, hints, 32) {
                        candidates.push(found);
                    }
                }
                if candidates.is_empty() {
                    if let Some(found) = find_shallow_file_capped(desk, hints, 5, &mut budget) {
                        candidates.push(found);
                    }
                }
            }
            if candidates.is_empty() {
                if let Some(docs) = doc_dir {
                    let mut doc_budget = SHALLOW_SCAN_MAX_DIRS / 2;
                    if let Some(found) = find_shallow_file_capped(docs, hints, 3, &mut doc_budget) {
                        candidates.push(found);
                    }
                }
            }
            candidates.into_iter().find(|p| p.is_file())
        }
        #[cfg(feature = "private-ext")]
        "cmdc-pool" => find_in_path_var(hints, path_var),
        #[cfg(feature = "private-ext")]
        "c1-proxy" => {
            let mut candidates: Vec<PathBuf> = Vec::new();
            let mut budget = SHALLOW_SCAN_MAX_DIRS;
            if let Some(desk) = desktop_dir {
                if let Some(found) = find_shallow_file_capped(desk, hints, 4, &mut budget) {
                    candidates.push(found);
                } else if let Some(found) = find_lnk_target_in_dir(desk, hints, 32) {
                    candidates.push(found);
                }
            }
            if candidates.is_empty() {
                if let Some(docs) = doc_dir {
                    let mut doc_budget = SHALLOW_SCAN_MAX_DIRS / 2;
                    if let Some(found) = find_shallow_file_capped(docs, hints, 3, &mut doc_budget) {
                        candidates.push(found);
                    }
                }
            }
            push_install_dir_candidates(
                &mut candidates,
                local_app_data,
                program_files,
                &[
                    "StarTokenC1Connect",
                    r"Programs\StarTokenC1Connect",
                    "c1-proxy",
                    r"Programs\c1-proxy",
                    "StarToken",
                ],
                &["StarTokenC1Connect", "StarToken", "c1-proxy"],
                hints,
            );
            candidates
                .into_iter()
                .find(|p| p.is_file())
                .or_else(|| find_in_path_var(hints, path_var))
        }
        #[cfg(feature = "private-ext")]
        "magpie-codex" => {
            let mut candidates: Vec<PathBuf> = Vec::new();
            let mut budget = SHALLOW_SCAN_MAX_DIRS;
            if let Some(desk) = desktop_dir {
                if let Some(found) = find_shallow_file_capped(desk, hints, 4, &mut budget) {
                    candidates.push(found);
                } else if let Some(found) = find_lnk_target_in_dir(desk, hints, 32) {
                    candidates.push(found);
                }
            }
            if candidates.is_empty() {
                if let Some(docs) = doc_dir {
                    let mut doc_budget = SHALLOW_SCAN_MAX_DIRS / 2;
                    if let Some(found) = find_shallow_file_capped(docs, hints, 3, &mut doc_budget) {
                        candidates.push(found);
                    }
                }
            }
            push_install_dir_candidates(
                &mut candidates,
                local_app_data,
                program_files,
                &[
                    "magpie",
                    r"Programs\magpie",
                    "magpie-codex",
                    r"Programs\magpie-codex",
                ],
                &["magpie", "magpie-codex"],
                hints,
            );
            candidates
                .into_iter()
                .find(|p| p.is_file())
                .or_else(|| find_in_path_var(hints, path_var))
        }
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
        _ => None,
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

fn auto_detect_service_path_uncached(profile: &HubServiceProfile) -> Option<PathBuf> {
    detect_service_executable(&profile.id)
}

#[cfg(feature = "private-ext")]
fn matches_target_exe_name(candidate: &Path, exe_names: &[&str]) -> bool {
    candidate
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|fname| exe_names.iter().any(|t| fname.eq_ignore_ascii_case(t)))
}

#[cfg(feature = "private-ext")]
fn is_valid_win_path_byte(b: u8) -> bool {
    b >= 0x20 && !matches!(b, b'"' | b'<' | b'>' | b'|' | b'*' | b'?')
}

#[cfg(feature = "private-ext")]
fn extract_lnk_target_exe(bytes: &[u8], exe_names: &[&str]) -> Option<PathBuf> {
    if bytes.len() < 76 || bytes[0..4] != [0x4C, 0x00, 0x00, 0x00] {
        return None;
    }
    let mut i = 76usize;
    while i + 3 < bytes.len() {
        if bytes[i].is_ascii_alphabetic() && bytes[i + 1] == b':' && bytes[i + 2] == b'\\' {
            let mut end = i + 3;
            while end < bytes.len() && is_valid_win_path_byte(bytes[end]) {
                end += 1;
            }
            if let Ok(raw) = std::str::from_utf8(&bytes[i..end]) {
                let candidate = PathBuf::from(raw.trim());
                if matches_target_exe_name(&candidate, exe_names) && candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        i += 1;
    }
    let mut j = 76usize;
    while j + 6 < bytes.len() {
        if bytes[j].is_ascii_alphabetic()
            && bytes[j + 1] == 0
            && bytes[j + 2] == b':'
            && bytes[j + 3] == 0
            && bytes[j + 4] == b'\\'
            && bytes[j + 5] == 0
        {
            let mut units = Vec::new();
            let mut k = j;
            while k + 1 < bytes.len() {
                let u = u16::from_le_bytes([bytes[k], bytes[k + 1]]);
                if u == 0 || (u < 0x20) || matches!(u, 34 | 60 | 62 | 124 | 42 | 63) {
                    break;
                }
                units.push(u);
                k += 2;
            }
            if let Ok(raw) = String::from_utf16(&units) {
                let candidate = PathBuf::from(raw.trim());
                if matches_target_exe_name(&candidate, exe_names) && candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        j += 1;
    }
    None
}

#[cfg(feature = "private-ext")]
fn find_lnk_target_in_dir(root: &Path, exe_names: &[&str], max_files: usize) -> Option<PathBuf> {
    let entries = std::fs::read_dir(root).ok()?;
    let mut checked = 0usize;
    for ent in entries.flatten() {
        if checked >= max_files {
            break;
        }
        let p = ent.path();
        if !p.is_file() {
            continue;
        }
        let is_lnk = p
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
        if !is_lnk {
            continue;
        }
        checked += 1;
        let Ok(meta) = std::fs::metadata(&p) else {
            continue;
        };
        if meta.len() > 64 * 1024 {
            continue;
        }
        if let Ok(bytes) = std::fs::read(&p) {
            if let Some(target) = extract_lnk_target_exe(&bytes, exe_names) {
                return Some(target);
            }
        }
    }
    None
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
        #[cfg(feature = "private-ext")]
        HubServiceProfile {
            id: "c1-proxy".into(),
            name: "C1 本地代理网关".into(),
            kind: "local_http".into(),
            port: 18080,
            launch_path: None,
            launch_args: Vec::new(),
            exposure: "none".into(),
            tailscale_port: 0,
            description: "StarToken C1 本地代理网关（默认端口 18080，仅本机使用）".into(),
            guide_url: None,
            pinned_in_menu: false,
        },
        #[cfg(feature = "private-ext")]
        HubServiceProfile {
            id: "magpie-codex".into(),
            name: "Magpie Codex 网关".into(),
            kind: "local_http".into(),
            port: 3425,
            launch_path: None,
            launch_args: Vec::new(),
            exposure: "none".into(),
            tailscale_port: 0,
            description: "Magpie 本地 Codex 转发网关（默认端口 3425，仅本机使用）".into(),
            guide_url: None,
            pinned_in_menu: false,
        },
        HubServiceProfile {
            id: "antigravity-usage-monitor".into(),
            name: "Antigravity 用量监控".into(),
            kind: "local_http".into(),
            port: 8788,
            launch_path: None,
            launch_args: Vec::new(),
            exposure: "none".into(),
            tailscale_port: 0,
            description: "Antigravity 实时速率/上下文/5h与周配额独立监控面板（默认端口 8788，仅本机使用）".into(),
            guide_url: Some("https://github.com/yuhuan-dev/antigravity-usage-monitor".into()),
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
                        #[cfg(feature = "private-ext")]
                        "cmdc-pak" => "pak".to_string(),
                        #[cfg(feature = "private-ext")]
                        "hark-gateway" => "hark".to_string(),
                        #[cfg(feature = "private-ext")]
                        "cmdc-pool" => "cmdc".to_string(),
                        #[cfg(feature = "private-ext")]
                        "c1-proxy" => "c1".to_string(),
                        #[cfg(feature = "private-ext")]
                        "magpie-codex" => "magpie".to_string(),
                        "antigravity-usage-monitor" => "用量".to_string(),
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
            AppError::Config("未检测到 Node.js，请先安装 Node.js 22+ 后再启动该监控面板".into())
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

    if !profile.launch_args.is_empty() {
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

#[cfg(feature = "private-ext")]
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
        #[cfg(feature = "private-ext")]
        "cmdc-pak" => &["cmdc-pak", "pak"],
        #[cfg(feature = "private-ext")]
        "hark-gateway" => &["hark-gateway", "hark"],
        #[cfg(feature = "private-ext")]
        "cmdc-pool" => &["cmdc-pool", "cmdc"],
        #[cfg(feature = "private-ext")]
        "c1-proxy" => &["c1-proxy", "c1"],
        #[cfg(feature = "private-ext")]
        "magpie-codex" => &["magpie-codex", "magpie"],
        "antigravity-usage-monitor" => &["antigravity-usage-monitor", "usage-monitor", "aum"],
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

    #[test]
    fn service_process_hints_covers_c1_proxy_and_magpie_codex() {
        assert_eq!(
            service_process_hints("c1-proxy"),
            &["StarTokenC1Connect.exe"]
        );
        assert_eq!(
            service_process_hints("magpie-codex"),
            &["magpie-windows-amd64.exe", "magpie.exe"]
        );
        assert!(service_process_hints("unknown-service").is_empty());
    }

    #[test]
    fn detect_service_executable_finds_c1_proxy_and_magpie_codex_across_standard_roots() {
        let tmp = tempfile::tempdir().unwrap();
        let desk = tmp.path().join("Desktop");
        let local = tmp.path().join("LocalAppData");
        let pf = tmp.path().join("ProgramFiles");
        let path_bin = tmp.path().join("PathBin");
        std::fs::create_dir_all(&desk).unwrap();
        std::fs::create_dir_all(local.join("Programs").join("StarTokenC1Connect")).unwrap();
        std::fs::create_dir_all(&pf).unwrap();
        std::fs::create_dir_all(&path_bin).unwrap();

        let c1_exe = local
            .join("Programs")
            .join("StarTokenC1Connect")
            .join("StarTokenC1Connect.exe");
        std::fs::write(&c1_exe, b"MZ").unwrap();

        let found_c1 = detect_service_executable_with_roots(
            "c1-proxy",
            Some(&desk),
            None,
            Some(&local),
            &[&pf],
            None,
        );
        assert_eq!(found_c1.as_deref(), Some(c1_exe.as_path()));

        // Also verify .lnk shortcut resolution on Desktop for c1-proxy
        let _ = std::fs::remove_file(&c1_exe);
        let external_dir = tmp.path().join("CustomInstall");
        std::fs::create_dir_all(&external_dir).unwrap();
        let lnk_target = external_dir.join("StarTokenC1Connect.exe");
        std::fs::write(&lnk_target, b"MZ").unwrap();
        let mut lnk_bytes = vec![0u8; 76];
        lnk_bytes[0] = 0x4C;
        lnk_bytes.extend_from_slice(lnk_target.to_string_lossy().as_bytes());
        lnk_bytes.push(0);
        std::fs::write(desk.join("C1.lnk"), &lnk_bytes).unwrap();

        let found_lnk = detect_service_executable_with_roots(
            "c1-proxy",
            Some(&desk),
            None,
            Some(&local),
            &[&pf],
            None,
        );
        assert_eq!(found_lnk.as_deref(), Some(lnk_target.as_path()));

        // Verify PATH discovery for magpie-codex (magpie-windows-amd64.exe preferred or magpie.exe)
        let magpie_exe = path_bin.join("magpie-windows-amd64.exe");
        std::fs::write(&magpie_exe, b"MZ").unwrap();
        let found_magpie = detect_service_executable_with_roots(
            "magpie-codex",
            Some(&desk),
            None,
            Some(&local),
            &[&pf],
            Some(path_bin.as_os_str()),
        );
        assert_eq!(found_magpie.as_deref(), Some(magpie_exe.as_path()));
    }

    #[test]
    fn beginner_service_presets_includes_c1_proxy_and_magpie_codex_local_only() {
        let presets = beginner_service_presets();
        let c1 = presets.iter().find(|p| p.id == "c1-proxy").unwrap();
        assert_eq!(c1.port, 18080);
        assert_eq!(c1.kind, "local_http");
        assert_eq!(c1.exposure, "none");

        let magpie = presets.iter().find(|p| p.id == "magpie-codex").unwrap();
        assert_eq!(magpie.port, 3425);
        assert_eq!(magpie.kind, "local_http");
        assert_eq!(magpie.exposure, "none");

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
}
