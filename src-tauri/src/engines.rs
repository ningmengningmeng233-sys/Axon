use crate::crash_guard::{read_last_crash, LastCrashSummary};
use crate::crypto_util::sha256_hex;
use crate::infra::download::download_verified_binary;
use crate::infra::time::now_unix_ms;
use crate::monitor::tokscale::{
    locate_tokscale_binary, query_tokscale_version, run_hidden_command_stdout,
    tokscale_release_asset, PINNED_TOKSCALE_TAG,
};
use crate::tunnel::cloudflare::{
    build_cloudflared_download_urls, official_cloudflared_release_urls, CLOUDFLARED_PINNED_TAG,
};
use crate::AppError;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const TOKSCALE_PINNED_SEMVER: (u32, u32, u32) = (4, 27, 1);
pub const TOKSCALE_PINNED_DISPLAY: &str = "4.27.1";
pub const DSH_AGY_BRIDGE_PINNED_SEMVER: (u32, u32, u32) = (0, 4, 1);
pub const DSH_AGY_BRIDGE_PINNED_DISPLAY: &str = "0.4.1";
pub const DSH_AGY_BRIDGE_PINNED_TAG: &str = "v0.4.1";
pub const DSH_AGY_BRIDGE_REPO_URL: &str = "https://github.com/HaGemi-11233/dsh-agy-bridge";
pub const AGY_LAB_PINNED_SEMVER: (u32, u32, u32) = (1, 4, 6);
pub const AGY_LAB_PINNED_DISPLAY: &str = "1.4.6";
pub const AGY_LAB_PINNED_TAG: &str = "v1.4.6";
pub const AGY_AGENT_TEAM_PINNED_SEMVER: (u32, u32, u32) = (1, 4, 0);
pub const AGY_AGENT_TEAM_PINNED_DISPLAY: &str = "1.4.0";
pub const AGY_AGENT_TEAM_PINNED_TAG: &str = "v1.4.0";
pub use crate::hub::services::AGY_AGENT_TEAM_REPO_URL;

const MAX_ENGINE_METADATA_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineStatusItem {
    pub id: String,
    pub name: String,
    pub role: String,
    pub installed: bool,
    /// `"portable"` | `"managed"` | `"path"` | `"missing"`
    pub source: String,
    pub installed_version: Option<String>,
    pub pinned_version: String,
    pub pinned_tag: String,
    /// `"up_to_date"` | `"outdated"` | `"not_installed"` | `"unknown"`
    pub status: String,
    pub sha256_verified: bool,
    pub can_upgrade: bool,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineCenterSnapshot {
    pub app_version: String,
    pub os: String,
    pub arch: String,
    pub is_portable: bool,
    pub engines: Vec<EngineStatusItem>,
    pub outdated_count: usize,
    pub last_crash: Option<LastCrashSummary>,
    pub checked_at_ms: u64,
}

pub fn parse_semver_tuple(raw: &str) -> Option<(u32, u32, u32)> {
    for token in raw.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.')) {
        let trimmed = token.trim_start_matches(['v', 'V']);
        if trimmed.is_empty() || !trimmed.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            continue;
        }
        let mut parts = trimmed.split('.');
        let major = parts.next().and_then(|p| p.parse::<u32>().ok())?;
        let minor = match parts.next().and_then(|p| p.parse::<u32>().ok()) {
            Some(m) => m,
            None => continue,
        };
        let patch = parts
            .next()
            .and_then(|p| p.parse::<u32>().ok())
            .unwrap_or(0);
        return Some((major, minor, patch));
    }
    None
}

pub(crate) fn classify_binary_source(bin: &Path, exe_dir: Option<&Path>, data_dir: Option<&Path>) -> String {
    if let Some(ed) = exe_dir {
        if bin.starts_with(ed) {
            return "portable".to_string();
        }
    }
    if let Some(dd) = data_dir {
        if bin.starts_with(dd) {
            return "managed".to_string();
        }
    }
    "path".to_string()
}

pub(crate) fn file_matches_sha256(path: &Path, expected_hex: &str) -> bool {
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    sha256_hex(&bytes).eq_ignore_ascii_case(expected_hex.trim())
}

pub(crate) async fn probe_cli_version_line(bin: &Path, args: &[&str]) -> Option<String> {
    let out = run_hidden_command_stdout(bin, args, Duration::from_secs(3))
        .await
        .ok()?;
    out.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|s| s.chars().take(80).collect())
}

async fn inspect_tokscale(exe_dir: Option<&Path>, data_dir: Option<&Path>) -> EngineStatusItem {
    let asset = tokscale_release_asset();
    let expected_sha = asset.map(|(_, _, sha)| sha);
    let pinned_ver = TOKSCALE_PINNED_DISPLAY.to_string();
    let pinned_tag = PINNED_TOKSCALE_TAG.to_string();
    let Some(bin) = locate_tokscale_binary(exe_dir, data_dir) else {
        return EngineStatusItem {
            id: "tokscale".into(),
            name: "Tokscale 扫描引擎".into(),
            role: "全机 40+ AI 客户端用量与花费扫描".into(),
            installed: false,
            source: "missing".into(),
            installed_version: None,
            pinned_version: pinned_ver,
            pinned_tag,
            status: "not_installed".into(),
            sha256_verified: false,
            can_upgrade: asset.is_some(),
            note: "按需未下载，点击即可一键校验安装".into(),
        };
    };

    let source = classify_binary_source(&bin, exe_dir, data_dir);
    let sha_ok = expected_sha.is_some_and(|sha| file_matches_sha256(&bin, sha));
    let ver_opt = query_tokscale_version(&bin).await;
    let status = if sha_ok {
        "up_to_date"
    } else if let Some(ref v) = ver_opt {
        match parse_semver_tuple(v) {
            Some(cur) if cur >= TOKSCALE_PINNED_SEMVER => "up_to_date",
            Some(_) => "outdated",
            None => "unknown",
        }
    } else {
        "unknown"
    };
    let note = match status {
        "up_to_date" if sha_ok => "官方 SHA-256 校验通过，已是最新锁定版".into(),
        "up_to_date" => "版本已满足要求".into(),
        "outdated" => format!(
            "当前为 {}，建议一键升级至 {}（含 Antigravity / DSH / Codex 新修复）",
            ver_opt.as_deref().unwrap_or("旧版"),
            TOKSCALE_PINNED_DISPLAY
        ),
        _ => "已检测到本地可执行文件，但未能识别版本号".into(),
    };
    EngineStatusItem {
        id: "tokscale".into(),
        name: "Tokscale 扫描引擎".into(),
        role: "全机 40+ AI 客户端用量与花费扫描".into(),
        installed: true,
        source,
        installed_version: ver_opt,
        pinned_version: pinned_ver,
        pinned_tag,
        status: status.into(),
        sha256_verified: sha_ok,
        can_upgrade: asset.is_some(),
        note,
    }
}

fn locate_cloudflared_engine(exe_dir: Option<&Path>, data_dir: Option<&Path>) -> Option<PathBuf> {
    let bin_name = if cfg!(windows) {
        "cloudflared.exe"
    } else {
        "cloudflared"
    };
    if let Some(ed) = exe_dir {
        let p = ed.join("bin").join(bin_name);
        if p.is_file() {
            return Some(p);
        }
    }
    let data_bin = data_dir.map(|d| d.join("bin"));
    crate::hub::find_cloudflared_bin(data_bin.as_deref())
}

async fn inspect_cloudflared(exe_dir: Option<&Path>, data_dir: Option<&Path>) -> EngineStatusItem {
    let (official_url, expected_sha) = official_cloudflared_release_urls();
    let can_direct_upgrade = !official_url.ends_with(".tgz");
    let pinned_ver = CLOUDFLARED_PINNED_TAG.to_string();
    let Some(bin) = locate_cloudflared_engine(exe_dir, data_dir) else {
        return EngineStatusItem {
            id: "cloudflared".into(),
            name: "Cloudflared 隧道组件".into(),
            role: "免注册 10 秒临时公网加密隧道".into(),
            installed: false,
            source: "missing".into(),
            installed_version: None,
            pinned_version: pinned_ver.clone(),
            pinned_tag: pinned_ver,
            status: "not_installed".into(),
            sha256_verified: false,
            can_upgrade: can_direct_upgrade,
            note: "使用免注册公网线路时按需下载".into(),
        };
    };

    let source = classify_binary_source(&bin, exe_dir, data_dir);
    let sha_ok = can_direct_upgrade && file_matches_sha256(&bin, expected_sha);
    let probed = probe_cli_version_line(&bin, &["--version"]).await;
    let ver_display = probed
        .as_deref()
        .and_then(parse_semver_tuple)
        .map(|(a, b, c)| format!("{}.{}.{}", a, b, c));
    let pinned_tuple = parse_semver_tuple(CLOUDFLARED_PINNED_TAG).unwrap_or((2026, 12, 2));
    let status = if sha_ok {
        "up_to_date"
    } else if let Some(cur) = ver_display.as_deref().and_then(parse_semver_tuple) {
        if cur >= pinned_tuple {
            "up_to_date"
        } else {
            "outdated"
        }
    } else {
        "unknown"
    };
    let note = match status {
        "up_to_date" if sha_ok => "官方 SHA-256 校验通过，已是最新锁定版".into(),
        "up_to_date" => "版本已满足要求".into(),
        "outdated" => format!("检测到旧版隧道组件，建议升级至 {}", CLOUDFLARED_PINNED_TAG),
        _ => "已检测到 cloudflared，未能读取版本号".into(),
    };
    EngineStatusItem {
        id: "cloudflared".into(),
        name: "Cloudflared 隧道组件".into(),
        role: "免注册 10 秒临时公网加密隧道".into(),
        installed: true,
        source,
        installed_version: ver_display,
        pinned_version: pinned_ver.clone(),
        pinned_tag: pinned_ver,
        status: status.into(),
        sha256_verified: sha_ok,
        can_upgrade: can_direct_upgrade,
        note,
    }
}

fn read_json_file_capped(path: &Path, max_bytes: u64) -> Option<serde_json::Value> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > max_bytes {
        return None;
    }
    let raw = fs::read(path).ok()?;
    if (raw.len() as u64) > max_bytes {
        return None;
    }
    serde_json::from_slice(&raw).ok()
}

fn read_dsh_bridge_version(pkg_path: &Path, require_name_match: bool) -> Option<String> {
    let val = read_json_file_capped(pkg_path, MAX_ENGINE_METADATA_BYTES)?;
    if require_name_match {
        let name = val
            .get("name")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_ascii_lowercase())?;
        if name != "dsh-agy-bridge" && !name.ends_with("/dsh-agy-bridge") {
            return None;
        }
    }
    val.get("version")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn format_node_status_note(node_version: Option<&str>) -> String {
    match node_version.map(str::trim).filter(|s| !s.is_empty()) {
        Some(v) => match parse_semver_tuple(v) {
            Some((maj, _, _)) if maj >= 20 => format!("Node {} 已就绪", v),
            Some(_) => format!("当前 Node {} 低于 20", v),
            None => format!("已检测到 Node（{}）", v),
        },
        None => "未检测到 Node 20+".to_string(),
    }
}

fn dsh_agy_bridge_candidate_dirs() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let home = dirs::home_dir().or_else(|| {
        std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
    });
    if let Some(h) = home {
        candidates.push(h.join(".dsh").join("dsh-agy-bridge"));
        candidates.push(h.join(".dsh").join("plugins").join("dsh-agy-bridge"));
        candidates.push(h.join(".dsh").join("agy-bridge"));
    }
    candidates
}

/// 纯函数只读检测 `dsh-agy-bridge`（供生产调用与单测隔离使用，绝不触发下载或覆盖安装）。
pub fn inspect_dsh_agy_bridge_with(
    candidates: &[PathBuf],
    path_bin: Option<&Path>,
    node_version: Option<&str>,
) -> EngineStatusItem {
    let node_note = format_node_status_note(node_version);
    let mut located_source: Option<&'static str> = None;
    let mut version_opt: Option<String> = None;

    for dir in candidates {
        if dir.is_dir() {
            located_source = Some("managed");
            version_opt = read_dsh_bridge_version(&dir.join("package.json"), false);
            break;
        }
    }

    if located_source.is_none() {
        if let Some(bin) = path_bin {
            located_source = Some("path");
            if let Some(parent) = bin.parent() {
                version_opt =
                    read_dsh_bridge_version(&parent.join("node_modules/dsh-agy-bridge/package.json"), false)
                        .or_else(|| {
                            parent.parent().and_then(|gp| {
                                read_dsh_bridge_version(
                                    &gp.join("lib/node_modules/dsh-agy-bridge/package.json"),
                                    false,
                                )
                            })
                        })
                        .or_else(|| read_dsh_bridge_version(&parent.join("package.json"), true));
            }
        }
    }

    let Some(source) = located_source else {
        return EngineStatusItem {
            id: "dsh-agy-bridge".into(),
            name: "dsh-agy-bridge 生态桥".into(),
            role: "第三方可选 AGY 桥接组件（只读检测）".into(),
            installed: false,
            source: "missing".into(),
            installed_version: None,
            pinned_version: DSH_AGY_BRIDGE_PINNED_DISPLAY.to_string(),
            pinned_tag: DSH_AGY_BRIDGE_PINNED_TAG.to_string(),
            status: "not_installed".into(),
            sha256_verified: false,
            can_upgrade: false,
            note: format!(
                "未检测到 dsh-agy-bridge（{}）。无独立发布者验签前不自动下载安装，如需使用请参考：{}",
                node_note, DSH_AGY_BRIDGE_REPO_URL
            ),
        };
    };

    let status = match version_opt.as_deref().and_then(parse_semver_tuple) {
        Some(cur) if cur >= DSH_AGY_BRIDGE_PINNED_SEMVER => "up_to_date",
        Some(_) => "outdated",
        None => "unknown",
    };
    let note = match status {
        "up_to_date" => format!(
            "只读检测到 {}（{}）。无独立发布者验签前不自动覆盖升级；来源：{}",
            version_opt.as_deref().unwrap_or(DSH_AGY_BRIDGE_PINNED_DISPLAY),
            node_note,
            DSH_AGY_BRIDGE_REPO_URL
        ),
        "outdated" => format!(
            "当前为 {}，推荐参考版本 {}（{}）。无独立发布者验签前不自动升级，请前往官方仓库手动更新：{}",
            version_opt.as_deref().unwrap_or("旧版"),
            DSH_AGY_BRIDGE_PINNED_DISPLAY,
            node_note,
            DSH_AGY_BRIDGE_REPO_URL
        ),
        _ => format!(
            "已检测到 dsh-agy-bridge，未能读取 package.json 版本号（{}）。仅只读检测，请参考：{}",
            node_note, DSH_AGY_BRIDGE_REPO_URL
        ),
    };

    EngineStatusItem {
        id: "dsh-agy-bridge".into(),
        name: "dsh-agy-bridge 生态桥".into(),
        role: "第三方可选 AGY 桥接组件（只读检测）".into(),
        installed: true,
        source: source.to_string(),
        installed_version: version_opt,
        pinned_version: DSH_AGY_BRIDGE_PINNED_DISPLAY.to_string(),
        pinned_tag: DSH_AGY_BRIDGE_PINNED_TAG.to_string(),
        status: status.into(),
        sha256_verified: false,
        can_upgrade: false,
        note,
    }
}

/// 只读检测本机 `dsh-agy-bridge`（探测 `~/.dsh/dsh-agy-bridge`、PATH 与 Node 20+ 可用性）。
///
/// 按 B6 裁决：在缺少可信独立发布者验签前，绝不执行自动下载或覆盖安装（`can_upgrade: false`）。
pub async fn inspect_dsh_agy_bridge() -> EngineStatusItem {
    let candidates = dsh_agy_bridge_candidate_dirs();
    let path_bin = crate::infra::exec::find_in_path(&[
        "dsh-agy-bridge.cmd",
        "dsh-agy-bridge.exe",
        "dsh-agy-bridge.ps1",
        "dsh-agy-bridge",
    ]);
    let node_version = match crate::infra::exec::find_in_path(&["node.exe", "node"]) {
        Some(node_bin) => probe_cli_version_line(&node_bin, &["--version"]).await,
        None => None,
    };
    inspect_dsh_agy_bridge_with(&candidates, path_bin.as_deref(), node_version.as_deref())
}

fn read_agy_lab_version(meta_path: &Path) -> Option<String> {
    let val = read_json_file_capped(meta_path, MAX_ENGINE_METADATA_BYTES)?;
    val.get("labVersion")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn agy_lab_metadata_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            candidates.push(local.join("Programs").join("AGY Lab").join("resources").join("build-info.json"));
            candidates.push(local.join("Programs").join("AGY Lab").join("build-info.json"));
            candidates.push(local.join("AGY Lab").join("build-info.json"));
            candidates.push(local.join("agy-lab").join("build-info.json"));
        }
        if let Some(roaming) = std::env::var_os("APPDATA").map(PathBuf::from) {
            candidates.push(roaming.join("AGY Lab").join("build-info.json"));
            candidates.push(roaming.join("AGY Lab").join("gemini").join("agy-lab").join("build-info.json"));
        }
        if let Some(pf) = std::env::var_os("ProgramFiles").map(PathBuf::from) {
            candidates.push(pf.join("AGY Lab").join("resources").join("build-info.json"));
            candidates.push(pf.join("AGY Lab").join("build-info.json"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        candidates.push(PathBuf::from("/Applications/AGY Lab.app/Contents/Resources/build-info.json"));
        if let Some(home) = dirs::home_dir() {
            candidates.push(home.join("Applications/AGY Lab.app/Contents/Resources/build-info.json"));
            candidates.push(home.join("Library/Application Support/AGY Lab/build-info.json"));
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(home) = dirs::home_dir() {
            candidates.push(home.join(".local/share/AGY Lab/build-info.json"));
            candidates.push(home.join(".config/AGY Lab/build-info.json"));
        }
        candidates.push(PathBuf::from("/opt/AGY Lab/resources/build-info.json"));
        candidates.push(PathBuf::from("/opt/agy-lab/resources/build-info.json"));
    }
    candidates
}

/// 纯函数只读读取 AGY Lab 安装元数据 `build-info.json` 的 `labVersion`。
///
/// 绝不读取凭据、不接触运行中进程、不触发静默更新。
pub fn inspect_agy_lab_with(metadata_candidates: &[PathBuf]) -> EngineStatusItem {
    let mut found_file = false;
    let mut version_opt: Option<String> = None;
    for meta_path in metadata_candidates {
        if !meta_path.is_file() {
            continue;
        }
        found_file = true;
        if let Some(ver) = read_agy_lab_version(meta_path) {
            version_opt = Some(ver);
            break;
        }
    }

    if !found_file {
        return EngineStatusItem {
            id: "agy-lab".into(),
            name: "AGY Lab 客户端".into(),
            role: "本机 AGY Lab 版本只读参考检查".into(),
            installed: false,
            source: "missing".into(),
            installed_version: None,
            pinned_version: AGY_LAB_PINNED_DISPLAY.to_string(),
            pinned_tag: AGY_LAB_PINNED_TAG.to_string(),
            status: "not_installed".into(),
            sha256_verified: false,
            can_upgrade: false,
            note: "未检测到本机 AGY Lab 安装元数据（仅只读检测，不接触凭据或运行中进程）；可在官方仓库按需组件化安装或升级".into(),
        };
    }

    let status = match version_opt.as_deref().and_then(parse_semver_tuple) {
        Some(cur) if cur >= AGY_LAB_PINNED_SEMVER => "up_to_date",
        Some(_) => "outdated",
        None => "unknown",
    };
    let note = match status {
        "up_to_date" => format!(
            "只读检测到 AGY Lab {}（不接触凭据或运行中进程），已达到参考版本 {}",
            version_opt.as_deref().unwrap_or(AGY_LAB_PINNED_DISPLAY),
            AGY_LAB_PINNED_DISPLAY
        ),
        "outdated" => format!(
            "只读检测到 AGY Lab {}，低于参考版本 {}；可在官方仓库按需组件化升级（不触发静默更新）",
            version_opt.as_deref().unwrap_or("旧版"),
            AGY_LAB_PINNED_DISPLAY
        ),
        _ => "已检测到 AGY Lab 安装元数据，但未能解析 labVersion；可在官方仓库按需组件化升级".into(),
    };

    EngineStatusItem {
        id: "agy-lab".into(),
        name: "AGY Lab 客户端".into(),
        role: "本机 AGY Lab 版本只读参考检查".into(),
        installed: true,
        source: "path".into(),
        installed_version: version_opt,
        pinned_version: AGY_LAB_PINNED_DISPLAY.to_string(),
        pinned_tag: AGY_LAB_PINNED_TAG.to_string(),
        status: status.into(),
        sha256_verified: false,
        can_upgrade: false,
        note,
    }
}

/// 只读检查本机标准安装位置的 AGY Lab `build-info.json` 版本号（`labVersion` 对比 `1.4.6`）。
pub async fn inspect_agy_lab() -> EngineStatusItem {
    inspect_agy_lab_with(&agy_lab_metadata_candidates())
}

fn read_agy_agent_team_version(manifest_path: &Path) -> Option<String> {
    let val = read_json_file_capped(manifest_path, MAX_ENGINE_METADATA_BYTES)?;
    let name = val
        .get("name")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_ascii_lowercase())?;
    if name != "agent-team" && name != "agy-agent-team" {
        return None;
    }
    val.get("version")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// 纯函数只读检测 `rein1t/agy-agent-team` 插件清单 `plugin.json`（绝不下载或打包 Node 产物）。
pub fn inspect_agy_agent_team_with(manifest_candidates: &[PathBuf]) -> EngineStatusItem {
    let mut found_file = false;
    let mut version_opt: Option<String> = None;
    for manifest_path in manifest_candidates {
        if !manifest_path.is_file() {
            continue;
        }
        found_file = true;
        if let Some(ver) = read_agy_agent_team_version(manifest_path) {
            version_opt = Some(ver);
            break;
        }
    }

    if !found_file {
        return EngineStatusItem {
            id: "agy-agent-team".into(),
            name: "AGY Agent Team 插件".into(),
            role: "第三方可选多代理看板生态插件（只读检测）".into(),
            installed: false,
            source: "missing".into(),
            installed_version: None,
            pinned_version: AGY_AGENT_TEAM_PINNED_DISPLAY.to_string(),
            pinned_tag: AGY_AGENT_TEAM_PINNED_TAG.to_string(),
            status: "not_installed".into(),
            sha256_verified: false,
            can_upgrade: false,
            note: format!(
                "未检测到 AGY Agent Team 插件（仅只读检测，零 Node 产物打包）。如需使用请前往官方开源仓库安装：{}",
                AGY_AGENT_TEAM_REPO_URL
            ),
        };
    }

    let status = match version_opt.as_deref().and_then(parse_semver_tuple) {
        Some(cur) if cur >= AGY_AGENT_TEAM_PINNED_SEMVER => "up_to_date",
        Some(_) => "outdated",
        None => "unknown",
    };
    let note = match status {
        "up_to_date" => format!(
            "只读检测到 AGY Agent Team {}（已达到参考版本 {}）。不触发自动下载或覆盖升级；开源仓库：{}",
            version_opt.as_deref().unwrap_or(AGY_AGENT_TEAM_PINNED_DISPLAY),
            AGY_AGENT_TEAM_PINNED_DISPLAY,
            AGY_AGENT_TEAM_REPO_URL
        ),
        "outdated" => format!(
            "只读检测到 AGY Agent Team {}，低于参考版本 {}。不触发自动升级，请前往官方开源仓库手动更新：{}",
            version_opt.as_deref().unwrap_or("旧版"),
            AGY_AGENT_TEAM_PINNED_DISPLAY,
            AGY_AGENT_TEAM_REPO_URL
        ),
        _ => format!(
            "已检测到 agent-team/plugin.json，但未能识别版本号。仅只读检测，请参考：{}",
            AGY_AGENT_TEAM_REPO_URL
        ),
    };

    EngineStatusItem {
        id: "agy-agent-team".into(),
        name: "AGY Agent Team 插件".into(),
        role: "第三方可选多代理看板生态插件（只读检测）".into(),
        installed: true,
        source: "managed".into(),
        installed_version: version_opt,
        pinned_version: AGY_AGENT_TEAM_PINNED_DISPLAY.to_string(),
        pinned_tag: AGY_AGENT_TEAM_PINNED_TAG.to_string(),
        status: status.into(),
        sha256_verified: false,
        can_upgrade: false,
        note,
    }
}

/// 只读检查本机 AGY Lab 与 `~/.gemini` 插件目录中的 `agent-team/plugin.json`。
pub async fn inspect_agy_agent_team() -> EngineStatusItem {
    inspect_agy_agent_team_with(&crate::hub::services::agy_agent_team_manifest_candidates())
}

pub async fn inspect_engine_center(
    exe_dir: Option<&Path>,
    data_dir: Option<&Path>,
    logs_dir: Option<&Path>,
    is_portable: bool,
) -> EngineCenterSnapshot {
    let (tok, private_engines, cf, dsh_bridge, agy_lab, agy_agent_team) = tokio::join!(
        inspect_tokscale(exe_dir, data_dir),
        crate::ext::collect_private_engines(exe_dir, data_dir),
        inspect_cloudflared(exe_dir, data_dir),
        inspect_dsh_agy_bridge(),
        inspect_agy_lab(),
        inspect_agy_agent_team(),
    );
    let mut engines = Vec::with_capacity(5 + private_engines.len());
    engines.push(tok);
    engines.extend(private_engines);
    engines.push(cf);
    engines.push(dsh_bridge);
    engines.push(agy_lab);
    engines.push(agy_agent_team);
    let outdated_count = engines.iter().filter(|e| e.status == "outdated").count();
    let last_crash = logs_dir.and_then(read_last_crash);
    EngineCenterSnapshot {
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        is_portable,
        engines,
        outdated_count,
        last_crash,
        checked_at_ms: now_unix_ms(),
    }
}

fn dir_is_writable(dir: &Path) -> bool {
    if fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(format!(".lh_write_probe_{}", uuid::Uuid::new_v4().simple()));
    match fs::write(&probe, b"ok") {
        Ok(()) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

pub(crate) fn choose_upgrade_bin_dir(
    current: Option<&Path>,
    exe_dir: Option<&Path>,
    data_dir: Option<&Path>,
) -> Result<PathBuf, AppError> {
    if let (Some(cur), Some(ed)) = (current, exe_dir) {
        let portable_bin = ed.join("bin");
        if cur.starts_with(&portable_bin) && dir_is_writable(&portable_bin) {
            return Ok(portable_bin);
        }
    }
    let data_root = data_dir
        .ok_or_else(|| AppError::Config("缺少数据目录，无法保存升级后的引擎文件".into()))?;
    let managed_bin = data_root.join("bin");
    fs::create_dir_all(&managed_bin)?;
    Ok(managed_bin)
}

pub(crate) fn map_busy_upgrade_error(engine_name: &str, raw: String) -> AppError {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("os error 32")
        || lower.contains("os error 5")
        || lower.contains("being used by another process")
        || lower.contains("access is denied")
    {
        AppError::Io(format!(
            "{} 当前正在运行并占用文件，请先暂停对应通道或等待扫描结束后再点升级。",
            engine_name
        ))
    } else {
        AppError::Io(raw)
    }
}

pub async fn upgrade_engine_binary(
    engine_id: &str,
    exe_dir: Option<&Path>,
    data_dir: Option<&Path>,
    proxy_url: Option<&str>,
) -> Result<EngineStatusItem, AppError> {
    match engine_id.trim() {
        "tokscale" => {
            let (tag, asset, sha) = tokscale_release_asset()
                .ok_or_else(|| AppError::Platform("当前平台暂无预编译 tokscale 引擎".into()))?;
            let current = locate_tokscale_binary(exe_dir, data_dir);
            let target_dir = choose_upgrade_bin_dir(current.as_deref(), exe_dir, data_dir)?;
            let bin_name = if cfg!(windows) { "tokscale.exe" } else { "tokscale" };
            let dest = target_dir.join(bin_name);
            let url = format!(
                "https://github.com/Javis603/tokscale/releases/download/{}/{}",
                tag, asset
            );
            download_verified_binary(&url, sha, &dest, proxy_url)
                .await
                .map_err(|e| map_busy_upgrade_error("Tokscale 扫描引擎", e))?;
            let _ = fs::write(target_dir.join("tokscale.pinned_tag"), tag);
            Ok(inspect_tokscale(exe_dir, data_dir).await)
        }
        "cloudflared" => {
            let (official_url, sha) = official_cloudflared_release_urls();
            if official_url.ends_with(".tgz") {
                return Err(AppError::Platform(
                    "macOS 请在连接向导启动免注册隧道以自动解压安装 cloudflared".into(),
                ));
            }
            let current = locate_cloudflared_engine(exe_dir, data_dir);
            let target_dir = choose_upgrade_bin_dir(current.as_deref(), exe_dir, data_dir)?;
            let bin_name = if cfg!(windows) {
                "cloudflared.exe"
            } else {
                "cloudflared"
            };
            let dest = target_dir.join(bin_name);
            let mut last_err = String::new();
            let mut ok = false;
            for url in build_cloudflared_download_urls(official_url) {
                match download_verified_binary(&url, sha, &dest, proxy_url).await {
                    Ok(_) => {
                        ok = true;
                        break;
                    }
                    Err(e) => last_err = e,
                }
            }
            if !ok {
                return Err(map_busy_upgrade_error("Cloudflared 隧道组件", last_err));
            }
            Ok(inspect_cloudflared(exe_dir, data_dir).await)
        }
        "dsh-agy-bridge" => Err(AppError::Config(format!(
            "dsh-agy-bridge 仅支持只读版本检测，无独立发布者验签前不自动下载安装，请参考：{}",
            DSH_AGY_BRIDGE_REPO_URL
        ))),
        "agy-lab" => Err(AppError::Config(
            "AGY Lab 仅支持只读版本检测，不触发静默更新，请在官方仓库按需组件化升级".into(),
        )),
        "agy-agent-team" => Err(AppError::Config(format!(
            "AGY Agent Team 仅支持只读版本检测，无独立发布者验签前不自动下载安装，请参考：{}",
            AGY_AGENT_TEAM_REPO_URL
        ))),
        other => {
            if let Some(res) =
                crate::ext::upgrade_private_engine(other, exe_dir, data_dir, proxy_url).await
            {
                return res;
            }
            Err(AppError::Config(format!("未知引擎标识: {}", other)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_parser_handles_all_four_engine_version_formats() {
        assert_eq!(parse_semver_tuple("tokscale 4.23.1"), Some((4, 23, 1)));
        assert_eq!(parse_semver_tuple("4.27.1"), Some((4, 27, 1)));
        assert!(parse_semver_tuple("4.23.1").unwrap() < TOKSCALE_PINNED_SEMVER);
        assert!(parse_semver_tuple("4.27.1").unwrap() >= TOKSCALE_PINNED_SEMVER);
        assert_eq!(
            parse_semver_tuple("Mihomo Meta v1.19.35 windows amd64"),
            Some((1, 19, 35))
        );
        assert_eq!(
            parse_semver_tuple("cloudflared version 2026.12.2 (built 2026-12-17)"),
            Some((2026, 12, 2))
        );
        assert_eq!(parse_semver_tuple("gemini-web2api-go v4.37.0"), Some((4, 37, 0)));
        assert_eq!(parse_semver_tuple("no version here"), None);
    }

    #[tokio::test]
    async fn inspect_engine_center_reports_missing_and_rejects_unknown_upgrade_id() {
        let tmp = tempfile::tempdir().unwrap();
        let snap = inspect_engine_center(
            Some(tmp.path()),
            Some(tmp.path()),
            Some(&tmp.path().join("logs")),
            true,
        )
        .await;
        assert!(snap.last_crash.is_none());
        let ids: Vec<&str> = snap.engines.iter().map(|e| e.id.as_str()).collect();
        if crate::ext::IS_PRIVATE_EXT {
            assert_eq!(
                ids,
                vec![
                    "tokscale",
                    "gemini-web2api-go",
                    "mihomo",
                    "cloudflared",
                    "dsh-agy-bridge",
                    "agy-lab",
                    "agy-agent-team",
                ]
            );
        } else {
            assert_eq!(
                ids,
                vec!["tokscale", "cloudflared", "dsh-agy-bridge", "agy-lab", "agy-agent-team"]
            );
        }

        let err = upgrade_engine_binary("evil-engine", Some(tmp.path()), Some(tmp.path()), None)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("未知引擎标识"));

        let dsh_err = upgrade_engine_binary("dsh-agy-bridge", Some(tmp.path()), Some(tmp.path()), None)
            .await
            .unwrap_err();
        assert!(dsh_err.to_string().contains("只读版本检测"));

        let lab_err = upgrade_engine_binary("agy-lab", Some(tmp.path()), Some(tmp.path()), None)
            .await
            .unwrap_err();
        assert!(lab_err.to_string().contains("只读版本检测"));

        let team_err = upgrade_engine_binary("agy-agent-team", Some(tmp.path()), Some(tmp.path()), None)
            .await
            .unwrap_err();
        assert!(team_err.to_string().contains("只读版本检测"));
        assert!(team_err.to_string().contains(AGY_AGENT_TEAM_REPO_URL));
    }

    #[test]
    fn dsh_agy_bridge_detection_handles_missing_outdated_current_and_node_note() {
        let missing = inspect_dsh_agy_bridge_with(&[], None, None);
        assert!(!missing.installed);
        assert_eq!(missing.status, "not_installed");
        assert!(!missing.can_upgrade);
        assert!(!missing.sha256_verified);
        assert!(missing.note.contains(DSH_AGY_BRIDGE_REPO_URL));
        assert!(missing.note.contains("未检测到 Node 20+"));

        let tmp = tempfile::tempdir().unwrap();
        let pkg_dir = tmp.path().join("dsh-agy-bridge");
        fs::create_dir_all(&pkg_dir).unwrap();
        fs::write(pkg_dir.join("package.json"), r#"{"name":"dsh-agy-bridge","version":"0.4.0"}"#).unwrap();

        let outdated = inspect_dsh_agy_bridge_with(&[pkg_dir.clone()], None, Some("v18.20.4"));
        assert!(outdated.installed);
        assert_eq!(outdated.source, "managed");
        assert_eq!(outdated.installed_version.as_deref(), Some("0.4.0"));
        assert_eq!(outdated.status, "outdated");
        assert!(!outdated.can_upgrade);
        assert!(outdated.note.contains("低于 20"));

        fs::write(pkg_dir.join("package.json"), r#"{"name":"dsh-agy-bridge","version":"0.4.1"}"#).unwrap();
        let current = inspect_dsh_agy_bridge_with(&[pkg_dir], None, Some("v22.12.0"));
        assert!(current.installed);
        assert_eq!(current.installed_version.as_deref(), Some("0.4.1"));
        assert_eq!(current.status, "up_to_date");
        assert!(!current.can_upgrade);
        assert!(current.note.contains("已就绪"));
    }

    #[test]
    fn dsh_agy_bridge_path_detection_ignores_unrelated_package_json() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("dsh-agy-bridge.cmd");
        fs::write(&bin, "@echo off\n").unwrap();
        fs::write(tmp.path().join("package.json"), r#"{"name":"other-tool","version":"9.9.9"}"#).unwrap();

        let item = inspect_dsh_agy_bridge_with(&[], Some(&bin), Some("v20.11.0"));
        assert!(item.installed);
        assert_eq!(item.source, "path");
        assert_eq!(item.installed_version, None);
        assert_eq!(item.status, "unknown");
        assert!(!item.can_upgrade);
    }

    #[test]
    fn agy_lab_detection_handles_missing_outdated_current_and_fallback() {
        let missing = inspect_agy_lab_with(&[]);
        assert!(!missing.installed);
        assert_eq!(missing.status, "not_installed");
        assert!(!missing.can_upgrade);
        assert!(!missing.sha256_verified);

        let tmp = tempfile::tempdir().unwrap();
        let empty_meta = tmp.path().join("empty-build-info.json");
        let valid_meta = tmp.path().join("build-info.json");
        fs::write(&empty_meta, r#"{"other":true}"#).unwrap();
        fs::write(&valid_meta, r#"{"labVersion":"1.3.6"}"#).unwrap();

        let outdated = inspect_agy_lab_with(&[empty_meta.clone(), valid_meta.clone()]);
        assert!(outdated.installed);
        assert_eq!(outdated.installed_version.as_deref(), Some("1.3.6"));
        assert_eq!(outdated.status, "outdated");
        assert!(!outdated.can_upgrade);

        fs::write(&valid_meta, r#"{"labVersion":"1.4.6"}"#).unwrap();
        let current = inspect_agy_lab_with(&[valid_meta]);
        assert!(current.installed);
        assert_eq!(current.installed_version.as_deref(), Some("1.4.6"));
        assert_eq!(current.status, "up_to_date");
        assert!(!current.can_upgrade);

        let malformed = inspect_agy_lab_with(&[empty_meta]);
        assert!(malformed.installed);
        assert_eq!(malformed.installed_version, None);
        assert_eq!(malformed.status, "unknown");
        assert!(!malformed.can_upgrade);
    }

    #[test]
    fn agy_agent_team_detection_handles_missing_outdated_current_and_unrelated_name() {
        let missing = inspect_agy_agent_team_with(&[]);
        assert!(!missing.installed);
        assert_eq!(missing.source, "missing");
        assert_eq!(missing.status, "not_installed");
        assert!(!missing.can_upgrade);
        assert!(!missing.sha256_verified);
        assert!(missing.note.contains(AGY_AGENT_TEAM_REPO_URL));

        let tmp = tempfile::tempdir().unwrap();
        let unrelated = tmp.path().join("unrelated-plugin.json");
        let valid = tmp.path().join("plugin.json");
        fs::write(&unrelated, r#"{"name":"other-plugin","version":"9.9.9"}"#).unwrap();
        fs::write(&valid, r#"{"name":"agent-team","version":"1.3.0"}"#).unwrap();

        let outdated = inspect_agy_agent_team_with(&[unrelated.clone(), valid.clone()]);
        assert!(outdated.installed);
        assert_eq!(outdated.source, "managed");
        assert_eq!(outdated.installed_version.as_deref(), Some("1.3.0"));
        assert_eq!(outdated.status, "outdated");
        assert!(!outdated.can_upgrade);
        assert!(outdated.note.contains(AGY_AGENT_TEAM_REPO_URL));

        fs::write(&valid, r#"{"name":"agent-team","version":"1.4.0"}"#).unwrap();
        let current = inspect_agy_agent_team_with(&[valid]);
        assert!(current.installed);
        assert_eq!(current.installed_version.as_deref(), Some("1.4.0"));
        assert_eq!(current.status, "up_to_date");
        assert!(!current.can_upgrade);

        let wrong_name = inspect_agy_agent_team_with(&[unrelated]);
        assert!(wrong_name.installed);
        assert_eq!(wrong_name.installed_version, None);
        assert_eq!(wrong_name.status, "unknown");
        assert!(!wrong_name.can_upgrade);
    }
}
