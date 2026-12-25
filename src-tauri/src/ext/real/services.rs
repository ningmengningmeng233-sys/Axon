//! 私有本地服务预设、可执行探测、简称、远程别名与快捷运维动作。

use crate::ball::copy_text_to_clipboard_hidden;
use crate::config::HubServiceProfile;
use crate::events::EVENT_BALL_PROGRESS;
use crate::hub::exec::{find_in_path, find_in_path_var, run_cmd_timeout};
use crate::hub::services::{find_shallow_file_capped, SHALLOW_SCAN_MAX_DIRS};
use crate::hub::HubActionResult;
use crate::mcp::tools::BallProgressPayload;
use crate::AppError;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::process::Command;
use std::time::Duration;
use tauri::{AppHandle, Emitter};

pub(crate) fn default_private_hub_services() -> Vec<HubServiceProfile> {
    vec![
        HubServiceProfile {
            id: "cmdc-pak".to_string(),
            name: "pak 工具网关".to_string(),
            kind: "local_http".to_string(),
            port: 8787,
            launch_path: None,
            launch_args: Vec::new(),
            exposure: "serve".to_string(),
            tailscale_port: 8443,
            description: "本地常用 AI 辅助面板与工具网关（默认端口 8787）".to_string(),
            guide_url: None,
            pinned_in_menu: true,
        },
        HubServiceProfile {
            id: "hark-gateway".to_string(),
            name: "hark 账号网关".to_string(),
            kind: "local_http".to_string(),
            port: 8791,
            launch_path: None,
            launch_args: Vec::new(),
            exposure: "serve".to_string(),
            tailscale_port: 10000,
            description: "hark 多账号额度面板与调度网关（默认端口 8791），支持一键启停与远程访问".to_string(),
            guide_url: None,
            pinned_in_menu: true,
        },
        HubServiceProfile {
            id: "cmdc-pool".to_string(),
            name: "cmdc 命令行工具".to_string(),
            kind: "cli_tool".to_string(),
            port: 0,
            launch_path: None,
            launch_args: Vec::new(),
            exposure: "none".to_string(),
            tailscale_port: 0,
            description: "Command Code 多账号轮换命令行工具，可一键查剩余号池与重置".to_string(),
            guide_url: None,
            pinned_in_menu: true,
        },
    ]
}

pub(crate) fn beginner_private_service_presets() -> Vec<HubServiceProfile> {
    vec![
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
    ]
}

pub(crate) fn private_service_process_hints(service_id: &str) -> &'static [&'static str] {
    match service_id {
        "cmdc-pak" => &["cmdc-pak.exe", "cmdc-pak"],
        "hark-gateway" => &[
            "Hark账号指挥台.exe",
            "hark.exe",
            "启动网关.bat",
            "hark控制台.bat",
            "gateway.py",
        ],
        "cmdc-pool" => &[
            "cmdc-pool.cmd",
            "cmdc-pool.exe",
            "cmdc-pool",
            "cmdc.cmd",
            "cmdc.exe",
            "cmdc",
        ],
        "c1-proxy" => &["StarTokenC1Connect.exe"],
        "magpie-codex" => &["magpie-windows-amd64.exe", "magpie.exe"],
        _ => &[],
    }
}

pub(crate) fn private_service_short_name(service_id: &str) -> Option<&'static str> {
    match service_id {
        "cmdc-pak" => Some("pak"),
        "hark-gateway" => Some("hark"),
        "cmdc-pool" => Some("cmdc"),
        "c1-proxy" => Some("c1"),
        "magpie-codex" => Some("magpie"),
        _ => None,
    }
}

pub(crate) fn private_remote_tool_aliases(service_id: &str) -> &'static [&'static str] {
    match service_id {
        "cmdc-pak" => &["cmdc-pak", "pak"],
        "hark-gateway" => &["hark-gateway", "hark"],
        "cmdc-pool" => &["cmdc-pool", "cmdc"],
        "c1-proxy" => &["c1-proxy", "c1"],
        "magpie-codex" => &["magpie-codex", "magpie"],
        _ => &[],
    }
}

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

fn matches_target_exe_name(candidate: &Path, exe_names: &[&str]) -> bool {
    candidate
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|fname| exe_names.iter().any(|t| fname.eq_ignore_ascii_case(t)))
}

fn is_valid_win_path_byte(b: u8) -> bool {
    b >= 0x20 && !matches!(b, b'"' | b'<' | b'>' | b'|' | b'*' | b'?')
}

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

pub(crate) fn detect_private_service_executable(
    service_id: &str,
    hints: &[&str],
    desktop_dir: Option<&Path>,
    doc_dir: Option<&Path>,
    local_app_data: Option<&Path>,
    program_files: &[&Path],
    path_var: Option<&OsStr>,
) -> Option<PathBuf> {
    match service_id {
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
        "cmdc-pool" => find_in_path_var(hints, path_var),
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
        _ => None,
    }
}

pub(crate) fn run_cmdc_quick_action(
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

#[inline]
pub(crate) fn is_private_hub_action(action: &str) -> bool {
    matches!(action, "cmdc_status" | "cmdc_reset" | "cmdc_terminal")
}

pub(crate) fn try_run_private_hub_service_action(
    action: &str,
    workspace_dir: Option<&Path>,
) -> Option<Result<HubActionResult, AppError>> {
    let sub = match action {
        "cmdc_status" => "status",
        "cmdc_reset" => "reset",
        "cmdc_terminal" => "open_terminal",
        _ => return None,
    };
    Some(run_cmdc_quick_action(sub, workspace_dir))
}

pub(crate) fn try_handle_private_ball_action(app: &AppHandle, action: &str) -> bool {
    let Some(path_str) = action.strip_prefix("drop_send_cmdc:") else {
        return false;
    };
    let p = path_str.trim();
    let cmd_text = format!("cmdc-pool -p \"请分析并处理文件：{}\"", p);
    let _ = copy_text_to_clipboard_hidden(&cmd_text);
    let parent = Path::new(p).parent().map(Path::to_path_buf);
    let _ = run_cmdc_quick_action("open_terminal", parent.as_deref());
    let _ = app.emit(
        EVENT_BALL_PROGRESS,
        BallProgressPayload {
            label: "已复制 cmdc 指令并打开终端".to_string(),
            kind: "done".to_string(),
            ttl_ms: 2600,
        },
    );
    true
}

pub(crate) fn validate_adb_serial_token(raw: &str) -> Result<String, AppError> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 80 || s.starts_with('-') {
        return Err(AppError::Config("手机序列号格式无效".into()));
    }
    if !s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '-' | '_'))
    {
        return Err(AppError::Security("手机序列号包含非法字符".into()));
    }
    Ok(s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::default_hub_services;
    use crate::hub::services::{
        apply_remote_tools_metadata, detect_service_executable_with_roots, service_process_hints,
    };
    use crate::remote_config::RemoteToolMeta;
    use std::collections::HashMap;

    #[test]
    fn private_hub_action_whitelist_blocks_unknown_actions() {
        assert!(is_private_hub_action("cmdc_status"));
        assert!(is_private_hub_action("cmdc_reset"));
        assert!(is_private_hub_action("cmdc_terminal"));
        assert!(!is_private_hub_action("start_local"));
        assert!(!is_private_hub_action("unknown_action"));
    }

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
}
