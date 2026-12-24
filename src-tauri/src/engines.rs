use crate::crash_guard::{read_last_crash, LastCrashSummary};
use crate::crypto_util::sha256_hex;
#[cfg(feature = "private-ext")]
use crate::env_shield::mihomo_bin::{
    download_and_install_mihomo_from_url, locate_mihomo_binary, mihomo_binary_name,
    mihomo_release_asset, MIHOMO_PINNED_TAG,
};
use crate::monitor::tokscale::{
    download_verified_binary, locate_tokscale_binary, query_tokscale_version,
    run_hidden_command_stdout, tokscale_release_asset, PINNED_TOKSCALE_TAG,
};
use crate::tunnel::cloudflare::{
    build_cloudflared_download_urls, official_cloudflared_release_urls, CLOUDFLARED_PINNED_TAG,
};
#[cfg(feature = "private-ext")]
use crate::webquota::gateway_bin::{
    gateway_binary_name, gateway_release_asset, locate_gateway_binary, PINNED_GATEWAY_TAG,
};
use crate::AppError;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const TOKSCALE_PINNED_SEMVER: (u32, u32, u32) = (4, 27, 1);
pub const TOKSCALE_PINNED_DISPLAY: &str = "4.27.1";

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

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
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

fn classify_binary_source(bin: &Path, exe_dir: Option<&Path>, data_dir: Option<&Path>) -> String {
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

fn file_matches_sha256(path: &Path, expected_hex: &str) -> bool {
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    sha256_hex(&bytes).eq_ignore_ascii_case(expected_hex.trim())
}

#[cfg(feature = "private-ext")]
fn file_matches_sidecar_sha256(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    let sidecar = path.with_file_name(format!("{}.sha256", name));
    let Ok(expected) = fs::read_to_string(sidecar) else {
        return false;
    };
    let clean = expected.trim();
    clean.len() == 64 && file_matches_sha256(path, clean)
}

async fn probe_cli_version_line(bin: &Path, args: &[&str]) -> Option<String> {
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

#[cfg(feature = "private-ext")]
async fn inspect_gateway(exe_dir: Option<&Path>, data_dir: Option<&Path>) -> EngineStatusItem {
    let asset = gateway_release_asset();
    let expected_sha = asset.map(|(_, _, sha)| sha);
    let pinned_ver = PINNED_GATEWAY_TAG.to_string();
    let Some(bin) = locate_gateway_binary(exe_dir, data_dir) else {
        return EngineStatusItem {
            id: "gemini-web2api-go".into(),
            name: "Gemini 网页额度网关".into(),
            role: "将浏览器 Gemini 额度转为本地 OpenAI 接口".into(),
            installed: false,
            source: "missing".into(),
            installed_version: None,
            pinned_version: pinned_ver.clone(),
            pinned_tag: pinned_ver,
            status: "not_installed".into(),
            sha256_verified: false,
            can_upgrade: asset.is_some(),
            note: "按需未下载，开启网页额度或点击一键安装".into(),
        };
    };

    let source = classify_binary_source(&bin, exe_dir, data_dir);
    let sha_ok = expected_sha.is_some_and(|sha| file_matches_sha256(&bin, sha));
    let probed = probe_cli_version_line(&bin, &["--version"]).await;
    let ver_display = probed
        .as_deref()
        .and_then(parse_semver_tuple)
        .map(|(a, b, c)| format!("v{}.{}.{}", a, b, c))
        .or_else(|| sha_ok.then(|| PINNED_GATEWAY_TAG.to_string()));
    let pinned_tuple = parse_semver_tuple(PINNED_GATEWAY_TAG).unwrap_or((4, 37, 0));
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
        "outdated" => format!("当前版本偏旧，建议升级至 {}（支持真额度与 o200k 计数）", PINNED_GATEWAY_TAG),
        _ => "已检测到本地网关，无法通过 --version 读取版本".into(),
    };
    EngineStatusItem {
        id: "gemini-web2api-go".into(),
        name: "Gemini 网页额度网关".into(),
        role: "将浏览器 Gemini 额度转为本地 OpenAI 接口".into(),
        installed: true,
        source,
        installed_version: ver_display,
        pinned_version: pinned_ver.clone(),
        pinned_tag: pinned_ver,
        status: status.into(),
        sha256_verified: sha_ok,
        can_upgrade: asset.is_some(),
        note,
    }
}

#[cfg(feature = "private-ext")]
async fn inspect_mihomo(exe_dir: Option<&Path>, data_dir: Option<&Path>) -> EngineStatusItem {
    let asset = mihomo_release_asset();
    let pinned_ver = MIHOMO_PINNED_TAG.to_string();
    let Some(bin) = locate_mihomo_binary(exe_dir, data_dir) else {
        return EngineStatusItem {
            id: "mihomo".into(),
            name: "Mihomo 独立代理内核".into(),
            role: "可信环境防风控链式出口与断流保护（独立进程）".into(),
            installed: false,
            source: "missing".into(),
            installed_version: None,
            pinned_version: pinned_ver.clone(),
            pinned_tag: pinned_ver,
            status: "not_installed".into(),
            sha256_verified: false,
            can_upgrade: asset.is_some(),
            note: "仅在开启防封沙盒时按需下载".into(),
        };
    };

    let source = classify_binary_source(&bin, exe_dir, data_dir);
    let sha_ok = file_matches_sidecar_sha256(&bin);
    let probed = probe_cli_version_line(&bin, &["-v"]).await;
    let ver_display = probed
        .as_deref()
        .and_then(parse_semver_tuple)
        .map(|(a, b, c)| format!("v{}.{}.{}", a, b, c));
    let pinned_tuple = parse_semver_tuple(MIHOMO_PINNED_TAG).unwrap_or((1, 19, 35));
    let status = match ver_display.as_deref().and_then(parse_semver_tuple) {
        Some(cur) if cur >= pinned_tuple => "up_to_date",
        Some(_) => "outdated",
        None if sha_ok => "up_to_date",
        None => "unknown",
    };
    let note = match status {
        "up_to_date" if sha_ok => "侧车 SHA-256 校验通过，已是最新锁定版".into(),
        "up_to_date" => "版本已满足要求".into(),
        "outdated" => format!("检测到旧版内核，建议一键升级至 {}", MIHOMO_PINNED_TAG),
        _ => "已检测到 mihomo 内核，未能读取版本号".into(),
    };
    EngineStatusItem {
        id: "mihomo".into(),
        name: "Mihomo 独立代理内核".into(),
        role: "可信环境防风控链式出口与断流保护（独立进程）".into(),
        installed: true,
        source,
        installed_version: ver_display,
        pinned_version: pinned_ver.clone(),
        pinned_tag: pinned_ver,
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

pub async fn inspect_engine_center(
    exe_dir: Option<&Path>,
    data_dir: Option<&Path>,
    logs_dir: Option<&Path>,
    is_portable: bool,
) -> EngineCenterSnapshot {
    #[cfg(feature = "private-ext")]
    let engines = {
        let (tok, gw, mh, cf) = tokio::join!(
            inspect_tokscale(exe_dir, data_dir),
            inspect_gateway(exe_dir, data_dir),
            inspect_mihomo(exe_dir, data_dir),
            inspect_cloudflared(exe_dir, data_dir),
        );
        vec![tok, gw, mh, cf]
    };
    #[cfg(not(feature = "private-ext"))]
    let engines = {
        let (tok, cf) = tokio::join!(
            inspect_tokscale(exe_dir, data_dir),
            inspect_cloudflared(exe_dir, data_dir),
        );
        vec![tok, cf]
    };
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

fn choose_upgrade_bin_dir(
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

fn map_busy_upgrade_error(engine_name: &str, raw: String) -> AppError {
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
        #[cfg(feature = "private-ext")]
        "gemini-web2api-go" => {
            let (tag, asset, sha) = gateway_release_asset()
                .ok_or_else(|| AppError::Platform("当前平台暂无预编译网页额度网关".into()))?;
            let current = locate_gateway_binary(exe_dir, data_dir);
            let target_dir = choose_upgrade_bin_dir(current.as_deref(), exe_dir, data_dir)?;
            let dest = target_dir.join(gateway_binary_name());
            let url = format!(
                "https://github.com/zexadev/gemini-web2api-go/releases/download/{}/{}",
                tag, asset
            );
            download_verified_binary(&url, sha, &dest, proxy_url)
                .await
                .map_err(|e| map_busy_upgrade_error("Gemini 网页额度网关", e))?;
            Ok(inspect_gateway(exe_dir, data_dir).await)
        }
        #[cfg(feature = "private-ext")]
        "mihomo" => {
            let (tag, asset, archive_kind, sha) = mihomo_release_asset()
                .ok_or_else(|| AppError::Platform("当前平台暂无预编译 mihomo 内核".into()))?;
            let current = locate_mihomo_binary(exe_dir, data_dir);
            let base_bin = choose_upgrade_bin_dir(current.as_deref(), exe_dir, data_dir)?;
            let mihomo_root = base_bin.parent().unwrap_or(&base_bin);
            let dest = base_bin.join("mihomo").join(mihomo_binary_name());
            let url = format!(
                "https://github.com/MetaCubeX/mihomo/releases/download/{}/{}",
                tag, asset
            );
            download_and_install_mihomo_from_url(
                &url,
                asset,
                archive_kind,
                sha,
                mihomo_root,
                proxy_url,
            )
            .await
            .map_err(|e| map_busy_upgrade_error("Mihomo 代理内核", e.to_string()))?;
            let _ = dest;
            Ok(inspect_mihomo(exe_dir, data_dir).await)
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
        other => Err(AppError::Config(format!("未知引擎标识: {}", other))),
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
        #[cfg(feature = "private-ext")]
        assert_eq!(ids, vec!["tokscale", "gemini-web2api-go", "mihomo", "cloudflared"]);
        #[cfg(not(feature = "private-ext"))]
        assert_eq!(ids, vec!["tokscale", "cloudflared"]);

        let err = upgrade_engine_binary("evil-engine", Some(tmp.path()), Some(tmp.path()), None)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("未知引擎标识"));
    }
}
