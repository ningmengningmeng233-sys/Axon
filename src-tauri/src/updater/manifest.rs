//! 升级清单（`latest.json` v2 双轨版别）Ed25519 验签、平台与版别精确匹配、HTTPS 强制校验与四模式代理拉取。

use super::edition::{BuildEdition, CURRENT_EDITION};
use crate::config::ProxyMode;
use crate::infra::http::{
    build_probe_http_client, classify_reqwest_probe_error, is_loopback_url,
    resolve_probe_proxy_plan_async, should_allow_auto_direct_fallback, ProbeProxyPlan,
};
use crate::remote_config::{
    canonicalize_json_value, decode_ed25519_signature, parse_semver_lenient,
    resolve_runtime_public_key, sanitize_fetch_url,
};
use futures_util::StreamExt;
use ring::signature::{UnparsedPublicKey, ED25519};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::Duration;

pub const DEFAULT_MANIFEST_PRIMARY_URL: &str =
    "https://raw.githubusercontent.com/ningmengningmeng233-sys/Axon-releases/main/latest.json";

pub const DEFAULT_MANIFEST_FALLBACK_URL: &str =
    "https://github.com/ningmengningmeng233-sys/Axon-releases/releases/latest/download/latest.json";

pub const DEFAULT_GITHUB_RELEASES_API_PRIMARY: &str =
    "https://api.github.com/repos/ningmengningmeng233-sys/Axon/releases/latest";

pub const DEFAULT_GITHUB_RELEASES_API_FALLBACK: &str =
    "https://api.github.com/repos/ningmengningmeng233-sys/Axon-releases/releases/latest";

pub const DEFAULT_GITHUB_RELEASES_PAGE_URL: &str =
    "https://github.com/ningmengningmeng233-sys/Axon/releases/latest";

const TRUSTED_GITHUB_RELEASE_URL_PREFIX: &str = "https://github.com/ningmengningmeng233-sys/";

pub const UPDATE_MANIFEST_FETCH_TIMEOUT: Duration = Duration::from_secs(5);
pub const UPDATE_MANIFEST_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
pub const UPDATE_MANIFEST_MAX_BYTES: usize = 256 * 1024;

/// 仅在单元测试或 `e2e-test-hooks` 特性下允许 `http://127.0.0.1` / `http://localhost` 回环地址；
/// 正式生产构建一律强制 `https://`。
pub const ALLOW_LOOPBACK_HTTP_DEFAULT: bool =
    cfg!(test) || cfg!(feature = "e2e-test-hooks");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AssetKind {
    #[default]
    #[serde(alias = "portable_zip")]
    Zip,
    Exe,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateAsset {
    pub url: String,
    pub sha256: String,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub asset_kind: AssetKind,
    #[serde(default)]
    pub edition: Option<String>,
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default)]
    pub arch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateManifest {
    pub schema_version: u32,
    #[serde(alias = "latest_version")]
    pub version: String,
    #[serde(default)]
    pub min_version: Option<String>,
    #[serde(default)]
    pub published_at: String,
    #[serde(default)]
    pub channel: String,
    #[serde(default, alias = "release_notes")]
    pub notes: String,
    #[serde(default)]
    pub release_url: Option<String>,
    #[serde(default)]
    pub assets: HashMap<String, UpdateAsset>,
    #[serde(default)]
    pub download_url: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub asset_kind: Option<AssetKind>,
    #[serde(default)]
    pub signature: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedUpdateTarget {
    pub version: semver::Version,
    pub version_str: String,
    pub min_version: Option<semver::Version>,
    pub published_at: String,
    pub notes: String,
    pub download_url: String,
    pub sha256: String,
    pub size: Option<u64>,
    pub asset_kind: AssetKind,
    pub edition: BuildEdition,
    pub release_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    TooLarge,
    InvalidJson(String),
    InvalidSchema(String),
    Signature(String),
    EditionMismatch(String),
    UnsupportedPlatform(String),
    InsecureUrl(String),
    Network(String),
}

impl ManifestError {
    pub fn user_message(&self) -> String {
        match self {
            Self::TooLarge => "更新清单体积超出安全上限（256 KiB），已拒绝加载".to_string(),
            Self::InvalidJson(_) => "更新清单格式损坏，无法解析".to_string(),
            Self::InvalidSchema(m) => format!("更新清单字段无效：{}", m),
            Self::Signature(_) => "更新清单数字签名校验未通过，已拒绝升级以保护安全".to_string(),
            Self::EditionMismatch(m) => format!("更新包版别与当前安装版别不匹配：{}", m),
            Self::UnsupportedPlatform(m) => {
                if m.trim().is_empty() {
                    "当前系统平台与版别暂无匹配的自动升级包".to_string()
                } else {
                    m.clone()
                }
            }
            Self::InsecureUrl(_) => "更新下载地址未采用安全 HTTPS 协议，已拦截".to_string(),
            Self::Network(m) => format!("获取更新清单失败：{}", m),
        }
    }
}

impl std::fmt::Display for ManifestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.user_message())
    }
}

pub fn resolve_manifest_public_key() -> [u8; 32] {
    #[cfg(feature = "e2e-test-hooks")]
    {
        if let Ok(raw) = std::env::var("AXON_UPDATE_PUBKEY") {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                if let Ok(pk) = crate::remote_config::parse_ed25519_public_key_str(trimmed) {
                    return pk;
                }
            }
        }
    }
    resolve_runtime_public_key()
}

pub fn resolve_manifest_urls(allow_loopback_http: bool) -> (String, String) {
    let env_primary = if ALLOW_LOOPBACK_HTTP_DEFAULT {
        std::env::var("AXON_UPDATE_MANIFEST_URL").ok()
    } else {
        std::env::var("AXON_UPDATE_MANIFEST_URL")
            .ok()
            .filter(|u| sanitize_fetch_url(u, false).is_some())
    };
    let env_fallback = if ALLOW_LOOPBACK_HTTP_DEFAULT {
        std::env::var("AXON_UPDATE_MANIFEST_FALLBACK_URL").ok()
    } else {
        std::env::var("AXON_UPDATE_MANIFEST_FALLBACK_URL")
            .ok()
            .filter(|u| sanitize_fetch_url(u, false).is_some())
    };

    let primary = env_primary
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|u| sanitize_fetch_url(u, allow_loopback_http))
        .unwrap_or_else(|| DEFAULT_MANIFEST_PRIMARY_URL.to_string());

    let fallback = env_fallback
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|u| sanitize_fetch_url(u, allow_loopback_http))
        .unwrap_or_else(|| DEFAULT_MANIFEST_FALLBACK_URL.to_string());

    (primary, fallback)
}

pub fn resolve_github_releases_urls(allow_loopback_http: bool) -> (String, String) {
    let env_primary = if ALLOW_LOOPBACK_HTTP_DEFAULT {
        std::env::var("AXON_UPDATE_RELEASES_API_URL").ok()
    } else {
        std::env::var("AXON_UPDATE_RELEASES_API_URL")
            .ok()
            .filter(|u| sanitize_fetch_url(u, false).is_some())
    };
    let env_fallback = if ALLOW_LOOPBACK_HTTP_DEFAULT {
        std::env::var("AXON_UPDATE_RELEASES_API_FALLBACK_URL").ok()
    } else {
        std::env::var("AXON_UPDATE_RELEASES_API_FALLBACK_URL")
            .ok()
            .filter(|u| sanitize_fetch_url(u, false).is_some())
    };

    let primary = env_primary
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|u| sanitize_fetch_url(u, allow_loopback_http))
        .unwrap_or_else(|| DEFAULT_GITHUB_RELEASES_API_PRIMARY.to_string());

    let fallback = env_fallback
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|u| sanitize_fetch_url(u, allow_loopback_http))
        .unwrap_or_else(|| DEFAULT_GITHUB_RELEASES_API_FALLBACK.to_string());

    (primary, fallback)
}

/// 仅用于提醒的 GitHub Release 元数据（严禁触发未签名自动替换）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubReleaseInfo {
    pub version: semver::Version,
    pub version_str: String,
    pub html_url: String,
    pub notes: String,
}

#[derive(Debug, Deserialize)]
struct RawGitHubRelease {
    #[serde(default)]
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

pub fn sanitize_github_release_html_url(raw: &str, allow_loopback_http: bool) -> Option<String> {
    let clean = sanitize_fetch_url(raw, allow_loopback_http)?;
    if allow_loopback_http && is_loopback_url(&clean) {
        return Some(clean);
    }
    if clean
        .to_ascii_lowercase()
        .starts_with(&TRUSTED_GITHUB_RELEASE_URL_PREFIX.to_ascii_lowercase())
    {
        Some(clean)
    } else {
        None
    }
}

pub fn parse_github_release_json(
    raw: &str,
    allow_loopback_http: bool,
) -> Result<GitHubReleaseInfo, ManifestError> {
    if raw.len() > UPDATE_MANIFEST_MAX_BYTES {
        return Err(ManifestError::TooLarge);
    }
    let parsed: RawGitHubRelease =
        serde_json::from_str(raw).map_err(|e| ManifestError::InvalidJson(e.to_string()))?;
    if parsed.draft || parsed.prerelease {
        return Err(ManifestError::InvalidSchema(
            "跳过草稿或预发布版本".into(),
        ));
    }
    let version = parse_semver_lenient(&parsed.tag_name)
        .map_err(|e| ManifestError::InvalidSchema(format!("tag_name 无效: {}", e)))?;
    let version_str = version.to_string();
    let html_url = sanitize_github_release_html_url(&parsed.html_url, allow_loopback_http)
        .ok_or_else(|| {
            ManifestError::InsecureUrl(format!("发行页地址不在受信任仓库范围: {}", parsed.html_url))
        })?;

    let title = parsed.name.unwrap_or_default();
    let body_first_line = parsed
        .body
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().trim_start_matches('#').trim_start_matches('-').trim())
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .to_string();
    let combined = match (title.trim().is_empty(), body_first_line.is_empty()) {
        (false, false) if !body_first_line.starts_with(title.trim()) => {
            format!("{} — {}", title.trim(), body_first_line)
        }
        (false, _) => title.trim().to_string(),
        (true, false) => body_first_line,
        (true, true) => String::new(),
    };

    Ok(GitHubReleaseInfo {
        version,
        version_str,
        html_url,
        notes: sanitize_notes(&combined, 280),
    })
}

pub fn normalize_sha256_hex(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("SHA-256 必须为 64 位十六进制字符串".into());
    }
    Ok(trimmed.to_ascii_lowercase())
}

fn sanitize_notes(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let mut s: String = trimmed.chars().take(max_chars).collect();
        s.push('…');
        s
    }
}

pub fn current_platform_arch() -> (&'static str, &'static str) {
    let platform = if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };
    (platform, arch)
}

pub fn exact_edition_asset_key(platform: &str, arch: &str, edition: BuildEdition) -> String {
    format!("{}_{}_{}", platform, arch, edition.as_str())
}

/// 严格按 `(platform, arch, expected_edition)` 精确查键（例如 `windows_x64_lite` / `windows_x64_full`）。
///
/// 裁决 1 铁律：严禁回退至通用键（`windows_x64` / `default` / `any`）、清单中第一份 ZIP 或顶层 `download_url`！
fn select_edition_asset_strict(
    manifest: &UpdateManifest,
    platform: &str,
    arch: &str,
    expected_edition: BuildEdition,
) -> Result<UpdateAsset, ManifestError> {
    let exact_key = exact_edition_asset_key(platform, arch, expected_edition);
    let Some(asset) = manifest.assets.get(&exact_key) else {
        let other_key = exact_edition_asset_key(platform, arch, expected_edition.other());
        if manifest.assets.contains_key(&other_key) {
            return Err(ManifestError::EditionMismatch(format!(
                "清单仅提供 {} 版资产（{}），缺少当前 {} 版资产（{}），已拒绝跨版自动更新",
                expected_edition.other(),
                other_key,
                expected_edition,
                exact_key
            )));
        }
        return Err(ManifestError::UnsupportedPlatform(format!(
            "未找到当前平台与版别（{}）对应的升级包配置",
            exact_key
        )));
    };

    let declared_ed = asset
        .edition
        .as_deref()
        .and_then(BuildEdition::parse)
        .ok_or_else(|| {
            ManifestError::EditionMismatch(format!(
                "资产 {} 缺少签名覆盖的有效 edition 字段（期望 {}）",
                exact_key, expected_edition
            ))
        })?;
    if declared_ed != expected_edition {
        return Err(ManifestError::EditionMismatch(format!(
            "期望 {} 版，但资产 {} 声明为 {} 版",
            expected_edition, exact_key, declared_ed
        )));
    }

    if let Some(ref declared_plat) = asset.platform {
        if !declared_plat.trim().eq_ignore_ascii_case(platform) {
            return Err(ManifestError::UnsupportedPlatform(format!(
                "资产 {} 声明平台 '{}' 与当前平台 '{}' 不一致",
                exact_key, declared_plat, platform
            )));
        }
    }
    if let Some(ref declared_arch) = asset.arch {
        if !declared_arch.trim().eq_ignore_ascii_case(arch) {
            return Err(ManifestError::UnsupportedPlatform(format!(
                "资产 {} 声明架构 '{}' 与当前架构 '{}' 不一致",
                exact_key, declared_arch, arch
            )));
        }
    }

    Ok(asset.clone())
}

/// 严格先执行 canonical JSON + Ed25519 验签，再按当前构建身份精确匹配 `schema_version == 2` 资产。
pub fn verify_update_manifest_json(
    raw: &str,
    pubkey: &[u8; 32],
    allow_loopback_http: bool,
) -> Result<VerifiedUpdateTarget, ManifestError> {
    let (platform, arch) = current_platform_arch();
    verify_update_manifest_json_for_edition(
        raw,
        pubkey,
        allow_loopback_http,
        CURRENT_EDITION,
        platform,
        arch,
    )
}

/// 指定目标 `(expected_edition, platform, arch)` 的严格双轨清单验签与解析函数。
pub fn verify_update_manifest_json_for_edition(
    raw: &str,
    pubkey: &[u8; 32],
    allow_loopback_http: bool,
    expected_edition: BuildEdition,
    platform: &str,
    arch: &str,
) -> Result<VerifiedUpdateTarget, ManifestError> {
    if raw.len() > UPDATE_MANIFEST_MAX_BYTES {
        return Err(ManifestError::TooLarge);
    }
    let val: serde_json::Value = serde_json::from_slice(raw.as_bytes())
        .map_err(|e| ManifestError::InvalidJson(e.to_string()))?;
    let Some(obj) = val.as_object() else {
        return Err(ManifestError::InvalidSchema(
            "清单根节点必须为 JSON 对象".into(),
        ));
    };

    let sig_raw = obj
        .get("signature")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ManifestError::Signature("缺少 signature 签名字段".into()))?;
    let canonical =
        canonicalize_json_value(&val, true).map_err(ManifestError::InvalidSchema)?;
    let sig_bytes =
        decode_ed25519_signature(sig_raw).map_err(ManifestError::Signature)?;
    let verifier = UnparsedPublicKey::new(&ED25519, pubkey);
    verifier
        .verify(canonical.as_bytes(), &sig_bytes)
        .map_err(|_| ManifestError::Signature("Ed25519 signature mismatch".into()))?;

    let manifest: UpdateManifest = serde_json::from_value(val)
        .map_err(|e| ManifestError::InvalidSchema(e.to_string()))?;
    if manifest.schema_version != 2 {
        return Err(ManifestError::InvalidSchema(format!(
            "不支持的 schema_version: {}（双轨更新器需要 schema_version == 2）",
            manifest.schema_version
        )));
    }

    let version =
        parse_semver_lenient(&manifest.version).map_err(ManifestError::InvalidSchema)?;
    let min_version = match manifest
        .min_version
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(mv) => Some(parse_semver_lenient(mv).map_err(ManifestError::InvalidSchema)?),
        None => None,
    };

    let asset = select_edition_asset_strict(&manifest, platform, arch, expected_edition)?;
    let clean_url = sanitize_fetch_url(&asset.url, allow_loopback_http).ok_or_else(|| {
        ManifestError::InsecureUrl(format!("不安全的下载链接: {}", asset.url))
    })?;
    let clean_sha256 =
        normalize_sha256_hex(&asset.sha256).map_err(ManifestError::InvalidSchema)?;
    if let Some(sz) = asset.size {
        if sz == 0 {
            return Err(ManifestError::InvalidSchema("升级包大小不能为 0".into()));
        }
    }

    let release_url = manifest
        .release_url
        .as_deref()
        .and_then(|u| sanitize_github_release_html_url(u, allow_loopback_http));

    Ok(VerifiedUpdateTarget {
        version_str: version.to_string(),
        version,
        min_version,
        published_at: manifest.published_at.trim().to_string(),
        notes: sanitize_notes(&manifest.notes, 800),
        download_url: clean_url,
        sha256: clean_sha256,
        size: asset.size,
        asset_kind: asset.asset_kind,
        edition: expected_edition,
        release_url,
    })
}

async fn send_manifest_get_once(
    url: &str,
    proxy_url: Option<&str>,
    timeout: Duration,
) -> Result<reqwest::Response, (reqwest::Error, bool)> {
    let via_proxy = proxy_url.is_some();
    let connect_timeout = UPDATE_MANIFEST_CONNECT_TIMEOUT.min(timeout);
    let client = match build_probe_http_client(proxy_url, connect_timeout, timeout) {
        Ok(c) => c,
        Err(msg) => {
            let dummy_err = reqwest::Client::new()
                .get("http://256.256.256.256")
                .build()
                .unwrap_err();
            let _ = msg;
            return Err((dummy_err, via_proxy));
        }
    };
    client
        .get(url)
        .header(reqwest::header::USER_AGENT, "Axon-Updater/2.6")
        .send()
        .await
        .map_err(|e| (e, via_proxy))
}

async fn fetch_single_manifest_url(
    url: &str,
    proxy_mode: &ProxyMode,
    pubkey: &[u8; 32],
    allow_loopback_http: bool,
    timeout: Duration,
    expected_edition: BuildEdition,
) -> Result<VerifiedUpdateTarget, ManifestError> {
    let clean_url = sanitize_fetch_url(url, allow_loopback_http)
        .ok_or_else(|| ManifestError::InsecureUrl(format!("不安全的清单地址: {}", url)))?;

    let target_is_loopback = is_loopback_url(&clean_url);
    let plan = if target_is_loopback {
        ProbeProxyPlan::DirectOnly
    } else {
        resolve_probe_proxy_plan_async(proxy_mode).await
    };

    if let ProbeProxyPlan::BlockedExternal(ref cfg_err) = plan {
        return Err(ManifestError::Network(cfg_err.user_message()));
    }

    let first_proxy = plan.active_proxy_url();
    if let Some(px) = first_proxy {
        if let Err(msg) = build_probe_http_client(
            Some(px),
            UPDATE_MANIFEST_CONNECT_TIMEOUT.min(timeout),
            timeout,
        ) {
            return Err(ManifestError::Network(msg));
        }
    }

    let resp = match send_manifest_get_once(&clean_url, first_proxy, timeout).await {
        Ok(r) => r,
        Err((err, via_proxy)) => {
            let kind = classify_reqwest_probe_error(&err, via_proxy);
            if should_allow_auto_direct_fallback(&plan, target_is_loopback, "GET", kind) {
                send_manifest_get_once(&clean_url, None, timeout)
                    .await
                    .map_err(|(e2, _)| ManifestError::Network(e2.to_string()))?
            } else {
                return Err(ManifestError::Network(err.to_string()));
            }
        }
    };

    if !resp.status().is_success() {
        return Err(ManifestError::Network(format!(
            "HTTP {}",
            resp.status().as_u16()
        )));
    }
    if let Some(len) = resp.content_length() {
        if len as usize > UPDATE_MANIFEST_MAX_BYTES {
            return Err(ManifestError::TooLarge);
        }
    }

    let mut buf = Vec::with_capacity(4096);
    let mut stream = resp.bytes_stream();
    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res.map_err(|e| ManifestError::Network(e.to_string()))?;
        if buf.len().saturating_add(chunk.len()) > UPDATE_MANIFEST_MAX_BYTES {
            return Err(ManifestError::TooLarge);
        }
        buf.extend_from_slice(&chunk);
    }

    let raw =
        String::from_utf8(buf).map_err(|e| ManifestError::InvalidJson(e.to_string()))?;
    let (platform, arch) = current_platform_arch();
    verify_update_manifest_json_for_edition(
        &raw,
        pubkey,
        allow_loopback_http,
        expected_edition,
        platform,
        arch,
    )
}

/// 按主源 -> 备源顺序拉取并验签 `latest.json`（使用当前编译版别身份，每源严格超时 `timeout`，默认 5s）。
pub async fn fetch_verified_manifest_from_urls(
    urls: &[&str],
    proxy_mode: &ProxyMode,
    pubkey: &[u8; 32],
    allow_loopback_http: bool,
    timeout: Duration,
) -> Result<VerifiedUpdateTarget, ManifestError> {
    fetch_verified_manifest_from_urls_for_edition(
        urls,
        proxy_mode,
        pubkey,
        allow_loopback_http,
        timeout,
        CURRENT_EDITION,
    )
    .await
}

/// 按主源 -> 备源顺序拉取并按指定版别身份验签 `latest.json`。
pub async fn fetch_verified_manifest_from_urls_for_edition(
    urls: &[&str],
    proxy_mode: &ProxyMode,
    pubkey: &[u8; 32],
    allow_loopback_http: bool,
    timeout: Duration,
    expected_edition: BuildEdition,
) -> Result<VerifiedUpdateTarget, ManifestError> {
    let mut last_err = ManifestError::Network("未配置更新清单地址".into());
    let mut saw_signature_err: Option<ManifestError> = None;
    let mut saw_edition_err: Option<ManifestError> = None;

    for (idx, raw_url) in urls.iter().enumerate() {
        let trimmed = raw_url.trim();
        if trimmed.is_empty() {
            continue;
        }
        if idx > 0 && urls[..idx].iter().any(|prev| prev.trim() == trimmed) {
            continue;
        }

        let attempt = tokio::time::timeout(
            timeout,
            fetch_single_manifest_url(
                trimmed,
                proxy_mode,
                pubkey,
                allow_loopback_http,
                timeout,
                expected_edition,
            ),
        )
        .await;

        match attempt {
            Ok(Ok(verified)) => return Ok(verified),
            Ok(Err(err @ ManifestError::Signature(_))) => {
                saw_signature_err = Some(err.clone());
                last_err = err;
            }
            Ok(Err(err @ ManifestError::EditionMismatch(_))) => {
                saw_edition_err = Some(err.clone());
                last_err = err;
            }
            Ok(Err(err)) => {
                last_err = err;
            }
            Err(_) => {
                last_err = ManifestError::Network("连接更新源超时（5s）".into());
            }
        }
    }

    if let Some(sig_err) = saw_signature_err {
        return Err(sig_err);
    }
    if let Some(ed_err) = saw_edition_err {
        return Err(ed_err);
    }
    Err(last_err)
}

async fn send_github_release_get_once(
    url: &str,
    proxy_url: Option<&str>,
    timeout: Duration,
) -> Result<reqwest::Response, (reqwest::Error, bool)> {
    let via_proxy = proxy_url.is_some();
    let connect_timeout = UPDATE_MANIFEST_CONNECT_TIMEOUT.min(timeout);
    let client = match build_probe_http_client(proxy_url, connect_timeout, timeout) {
        Ok(c) => c,
        Err(_msg) => {
            let dummy_err = reqwest::Client::new()
                .get("http://256.256.256.256")
                .build()
                .unwrap_err();
            return Err((dummy_err, via_proxy));
        }
    };
    client
        .get(url)
        .header(reqwest::header::USER_AGENT, "Axon-Updater/2.6")
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| (e, via_proxy))
}

async fn fetch_single_github_release_url(
    url: &str,
    proxy_mode: &ProxyMode,
    allow_loopback_http: bool,
    timeout: Duration,
) -> Result<GitHubReleaseInfo, ManifestError> {
    let clean_url = sanitize_fetch_url(url, allow_loopback_http)
        .ok_or_else(|| ManifestError::InsecureUrl(format!("不安全的发行接口地址: {}", url)))?;

    let target_is_loopback = is_loopback_url(&clean_url);
    let plan = if target_is_loopback {
        ProbeProxyPlan::DirectOnly
    } else {
        resolve_probe_proxy_plan_async(proxy_mode).await
    };

    if let ProbeProxyPlan::BlockedExternal(ref cfg_err) = plan {
        return Err(ManifestError::Network(cfg_err.user_message()));
    }

    let first_proxy = plan.active_proxy_url();
    if let Some(px) = first_proxy {
        if let Err(msg) = build_probe_http_client(
            Some(px),
            UPDATE_MANIFEST_CONNECT_TIMEOUT.min(timeout),
            timeout,
        ) {
            return Err(ManifestError::Network(msg));
        }
    }

    let resp = match send_github_release_get_once(&clean_url, first_proxy, timeout).await {
        Ok(r) => r,
        Err((err, via_proxy)) => {
            let kind = classify_reqwest_probe_error(&err, via_proxy);
            if should_allow_auto_direct_fallback(&plan, target_is_loopback, "GET", kind) {
                send_github_release_get_once(&clean_url, None, timeout)
                    .await
                    .map_err(|(e2, _)| ManifestError::Network(e2.to_string()))?
            } else {
                return Err(ManifestError::Network(err.to_string()));
            }
        }
    };

    if !resp.status().is_success() {
        return Err(ManifestError::Network(format!(
            "HTTP {}",
            resp.status().as_u16()
        )));
    }
    if let Some(len) = resp.content_length() {
        if len as usize > UPDATE_MANIFEST_MAX_BYTES {
            return Err(ManifestError::TooLarge);
        }
    }

    let mut buf = Vec::with_capacity(4096);
    let mut stream = resp.bytes_stream();
    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res.map_err(|e| ManifestError::Network(e.to_string()))?;
        if buf.len().saturating_add(chunk.len()) > UPDATE_MANIFEST_MAX_BYTES {
            return Err(ManifestError::TooLarge);
        }
        buf.extend_from_slice(&chunk);
    }

    let raw =
        String::from_utf8(buf).map_err(|e| ManifestError::InvalidJson(e.to_string()))?;
    parse_github_release_json(&raw, allow_loopback_http)
}

/// 仅提醒兜底：按主源 -> 备源拉取官方 GitHub Releases 最新版本信息（绝不用于自动替换二进制）。
pub async fn fetch_github_latest_release_from_urls(
    urls: &[&str],
    proxy_mode: &ProxyMode,
    allow_loopback_http: bool,
    timeout: Duration,
) -> Result<GitHubReleaseInfo, ManifestError> {
    let mut last_err = ManifestError::Network("未配置 GitHub 发行检查源".into());
    for (idx, raw_url) in urls.iter().enumerate() {
        let trimmed = raw_url.trim();
        if trimmed.is_empty() {
            continue;
        }
        if idx > 0 && urls[..idx].iter().any(|prev| prev.trim() == trimmed) {
            continue;
        }
        let attempt = tokio::time::timeout(
            timeout,
            fetch_single_github_release_url(trimmed, proxy_mode, allow_loopback_http, timeout),
        )
        .await;
        match attempt {
            Ok(Ok(info)) => return Ok(info),
            Ok(Err(err)) => last_err = err,
            Err(_) => last_err = ManifestError::Network("连接 GitHub 发行源超时（5s）".into()),
        }
    }
    Err(last_err)
}
