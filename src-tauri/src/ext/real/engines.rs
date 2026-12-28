//! 私有引擎（Gemini 网页额度网关、Mihomo 代理内核）版本探测与 SHA-256 升级实现。

use crate::engines::{
    choose_upgrade_bin_dir, classify_binary_source, file_matches_sha256, map_busy_upgrade_error,
    parse_semver_tuple, probe_cli_version_line, EngineStatusItem,
};
use crate::env_shield::mihomo_bin::{
    download_and_install_mihomo_from_url, locate_mihomo_binary, mihomo_binary_name,
    mihomo_release_asset, MIHOMO_PINNED_TAG,
};
use crate::infra::download::download_verified_binary;
use crate::webquota::gateway_bin::{
    gateway_binary_name, gateway_release_asset, locate_gateway_binary, PINNED_GATEWAY_TAG,
};
use crate::AppError;
use std::fs;
use std::path::Path;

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
        "outdated" => format!(
            "当前版本偏旧，建议升级至 {}（支持真额度与 o200k 计数）",
            PINNED_GATEWAY_TAG
        ),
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
    let pinned_tuple = parse_semver_tuple(MIHOMO_PINNED_TAG).unwrap_or((1, 19, 36));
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

pub(crate) async fn collect_private_engines(
    exe_dir: Option<&Path>,
    data_dir: Option<&Path>,
) -> Vec<EngineStatusItem> {
    let (gw, mh) = tokio::join!(
        inspect_gateway(exe_dir, data_dir),
        inspect_mihomo(exe_dir, data_dir),
    );
    vec![gw, mh]
}

pub(crate) async fn upgrade_private_engine(
    engine_id: &str,
    exe_dir: Option<&Path>,
    data_dir: Option<&Path>,
    proxy_url: Option<&str>,
) -> Option<Result<EngineStatusItem, AppError>> {
    match engine_id {
        "gemini-web2api-go" => Some(upgrade_gateway(exe_dir, data_dir, proxy_url).await),
        "mihomo" => Some(upgrade_mihomo(exe_dir, data_dir, proxy_url).await),
        _ => None,
    }
}

async fn upgrade_gateway(
    exe_dir: Option<&Path>,
    data_dir: Option<&Path>,
    proxy_url: Option<&str>,
) -> Result<EngineStatusItem, AppError> {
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

async fn upgrade_mihomo(
    exe_dir: Option<&Path>,
    data_dir: Option<&Path>,
    proxy_url: Option<&str>,
) -> Result<EngineStatusItem, AppError> {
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
