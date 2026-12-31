//! 绿色版安全下载、SHA-256 校验、防 Zip-Slip 单文件提取、原子替换与启动自检自动回滚。
//!
//! 铁律：所有暂存文件（`.axon_update_download.part`、`Axon.exe.staged`、`Axon.exe.old`、
//! `.update_pending.json`、`.update_rolled_back.json`）均仅位于 `exe_dir` 根目录，
//! **全程绝不读写、列举或触碰 `data/` 目录**。

use super::edition::{detect_binary_edition, BuildEdition};
use super::manifest::AssetKind;
use crate::config::{atomic_write_bytes, ProxyMode};
use crate::crypto_util::{hex_encode, sha256_context};
use crate::infra::http::{
    build_probe_http_client, classify_reqwest_probe_error, is_loopback_url,
    resolve_probe_proxy_plan_async, should_allow_auto_direct_fallback, ProbeProxyPlan,
};
use crate::remote_config::{parse_semver_lenient, sanitize_fetch_url};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const DOWNLOAD_PART_FILE: &str = ".axon_update_download.part";
pub const PENDING_MARKER_FILE: &str = ".update_pending.json";
pub const ROLLED_BACK_MARKER_FILE: &str = ".update_rolled_back.json";

pub const MAX_UPDATE_ASSET_BYTES: u64 = 96 * 1024 * 1024;
pub const MAX_EXTRACTED_EXE_BYTES: u64 = 128 * 1024 * 1024;
pub const DEFAULT_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(180);
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdatePendingMarker {
    pub schema_version: u32,
    pub edition: String,
    pub from_version: String,
    pub to_version: String,
    pub old_exe_sha256: String,
    pub new_exe_sha256: String,
    pub created_unix: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RolledBackMarker {
    pub from_version: String,
    pub failed_version: String,
    pub reason: String,
    pub rolled_back_unix: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartupCheckOutcome {
    Clean,
    HealthyUpgraded {
        from_version: String,
        to_version: String,
    },
    RolledBack {
        from_version: String,
        failed_version: String,
        reason: String,
    },
    RollbackFailed {
        from_version: String,
        failed_version: String,
        reason: String,
        rollback_error: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwapError {
    InsecureUrl(String),
    Network(String),
    Sha256Mismatch { expected: String, actual: String },
    EditionMismatch(String),
    UnsafeArchive(String),
    Extraction(String),
    Io(String),
    SwapRolledBack(String),
}

impl SwapError {
    pub fn user_message(&self) -> String {
        match self {
            Self::InsecureUrl(m) => format!("升级包地址不安全：{}", m),
            Self::Network(m) => format!("下载升级包中断或网络异常：{}", m),
            Self::Sha256Mismatch { expected, actual } => {
                let exp_short = &expected[..expected.len().min(12)];
                let act_short = &actual[..actual.len().min(12)];
                format!(
                    "升级包完整性校验失败（SHA-256 不匹配：期望 {}，实际 {}），已清理临时文件并保留当前版本",
                    exp_short, act_short
                )
            }
            Self::EditionMismatch(m) => {
                format!("升级包主程序版别校验未通过（{}），已清理暂存并拒绝安装", m)
            }
            Self::UnsafeArchive(m) => format!("升级压缩包安全检查未通过：{}", m),
            Self::Extraction(m) => format!("提取新版主程序失败：{}", m),
            Self::Io(m) => format!("准备升级文件失败：{}", m),
            Self::SwapRolledBack(m) => {
                format!("替换新版程序失败，已自动回滚并恢复原版程序：{}", m)
            }
        }
    }
}

impl std::fmt::Display for SwapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.user_message())
    }
}

pub fn staged_exe_path(target_exe: &Path) -> PathBuf {
    let name = target_exe
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Axon.exe");
    target_exe.with_file_name(format!("{}.staged", name))
}

pub fn old_exe_path(target_exe: &Path) -> PathBuf {
    let name = target_exe
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Axon.exe");
    target_exe.with_file_name(format!("{}.old", name))
}

pub fn failed_exe_path(target_exe: &Path) -> PathBuf {
    let name = target_exe
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Axon.exe");
    target_exe.with_file_name(format!("{}.failed", name))
}

pub fn part_download_path(exe_dir: &Path) -> PathBuf {
    exe_dir.join(DOWNLOAD_PART_FILE)
}

pub fn pending_marker_path(exe_dir: &Path) -> PathBuf {
    exe_dir.join(PENDING_MARKER_FILE)
}

pub fn rolled_back_marker_path(exe_dir: &Path) -> PathBuf {
    exe_dir.join(ROLLED_BACK_MARKER_FILE)
}

pub fn sha256_file_hex(path: &Path) -> Result<String, String> {
    let mut file =
        fs::File::open(path).map_err(|e| format!("无法读取 {}: {}", path.display(), e))?;
    let mut hasher = sha256_context();
    let mut buf = [0u8; 65536];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("读取文件失败 {}: {}", path.display(), e))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_encode(hasher.finish().as_ref()))
}

pub fn cleanup_staging_artifacts(target_exe: &Path) {
    if let Some(exe_dir) = target_exe.parent() {
        let _ = fs::remove_file(part_download_path(exe_dir));
    }
    let _ = fs::remove_file(staged_exe_path(target_exe));
}

/// 清理旧下载暂存、暂存主程序与 `.update_pending.json`（仅限 `exe_dir` 根目录，绝不触碰 `data/`）。
pub fn cleanup_stale_update_artifacts(target_exe: &Path) {
    cleanup_staging_artifacts(target_exe);
    if let Some(exe_dir) = target_exe.parent() {
        let _ = fs::remove_file(pending_marker_path(exe_dir));
    }
}

/// 零执行静态扫描暂存/目标主程序的 `AXON_BUILD_EDITION=<edition>\0` 标记，验证其严格等于 `expected_edition`。
pub fn verify_binary_file_edition(path: &Path, expected_edition: BuildEdition) -> Result<(), SwapError> {
    let meta = fs::metadata(path).map_err(|e| {
        SwapError::EditionMismatch(format!("无法读取主程序元数据（{}）: {}", path.display(), e))
    })?;
    if meta.len() == 0 || meta.len() > MAX_EXTRACTED_EXE_BYTES {
        return Err(SwapError::EditionMismatch(format!(
            "主程序文件大小异常（{} 字节）",
            meta.len()
        )));
    }
    let bytes = fs::read(path).map_err(|e| {
        SwapError::EditionMismatch(format!("无法读取主程序以核验版别: {}", e))
    })?;
    match detect_binary_edition(&bytes) {
        Some(found) if found == expected_edition => Ok(()),
        Some(found) => Err(SwapError::EditionMismatch(format!(
            "期望 {} 版，但包内主程序为 {} 版",
            expected_edition, found
        ))),
        None => Err(SwapError::EditionMismatch(format!(
            "包内主程序缺少唯一有效的版别静态标记（期望 {} 版）",
            expected_edition
        ))),
    }
}

/// 严格校验 ZIP 条目名称是否安全（防 Zip-Slip 路径穿越、盘符注入、绝对路径与控制字符）。
pub fn validate_zip_entry_safe_relpath(raw_name: &str) -> Result<String, String> {
    if raw_name.is_empty() || raw_name.chars().any(|c| c.is_control()) {
        return Err("ZIP 条目包含空路径或控制字符".into());
    }
    if raw_name.starts_with('/') || raw_name.starts_with('\\') || raw_name.contains(':') {
        return Err(format!("ZIP 条目包含绝对路径或盘符: {}", raw_name));
    }
    let normalized = raw_name.replace('\\', "/");
    for seg in normalized.split('/') {
        if seg == ".." || seg == "." {
            return Err(format!("ZIP 条目存在路径穿越风险: {}", raw_name));
        }
    }
    Ok(normalized)
}

/// 仅允许提取主程序本体（`Axon.exe` / `智枢/Axon.exe`，或 Unix 下 `Axon` / `智枢/Axon`）。
pub fn is_allowed_app_binary_zip_entry(normalized_entry: &str) -> bool {
    matches!(
        normalized_entry,
        "Axon.exe" | "智枢/Axon.exe" | "Axon" | "智枢/Axon"
    )
}

#[derive(Debug, Clone)]
pub struct ZipEntryHeader {
    pub raw_name: String,
    pub normalized_name: String,
    pub compression_method: u16,
    pub crc32: u32,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub local_header_offset: u64,
}

fn read_u16_le(buf: &[u8], off: usize) -> Option<u16> {
    let slice = buf.get(off..off + 2)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(buf: &[u8], off: usize) -> Option<u32> {
    let slice = buf.get(off..off + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

pub fn compute_crc32(bytes: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

/// 纯 Rust 解析 ZIP 中央目录（零外部依赖）：全量扫描并拦截任何 Zip-Slip 恶意条目，
/// 精确定位唯一的 `Axon.exe` / `智枢/Axon.exe` 条目元数据。
pub fn inspect_zip_for_app_binary(zip_bytes: &[u8]) -> Result<ZipEntryHeader, SwapError> {
    if zip_bytes.len() < 22 {
        return Err(SwapError::UnsafeArchive("ZIP 文件过短或已损坏".into()));
    }
    let min_eocd = zip_bytes.len().saturating_sub(65_557);
    let mut eocd_off = None;
    for pos in (min_eocd..=zip_bytes.len() - 22).rev() {
        if read_u32_le(zip_bytes, pos) == Some(0x0605_4B50) {
            let comment_len = read_u16_le(zip_bytes, pos + 20).unwrap_or(0) as usize;
            if pos + 22 + comment_len == zip_bytes.len() {
                eocd_off = Some(pos);
                break;
            }
        }
    }
    let eocd = eocd_off
        .ok_or_else(|| SwapError::UnsafeArchive("未找到有效的 ZIP EOCD 结尾签名".into()))?;

    let total_entries = read_u16_le(zip_bytes, eocd + 10)
        .ok_or_else(|| SwapError::UnsafeArchive("读取条目总数失败".into()))?
        as usize;
    let cd_size = read_u32_le(zip_bytes, eocd + 12)
        .ok_or_else(|| SwapError::UnsafeArchive("读取中央目录大小失败".into()))?
        as usize;
    let cd_offset = read_u32_le(zip_bytes, eocd + 16)
        .ok_or_else(|| SwapError::UnsafeArchive("读取中央目录偏移失败".into()))?
        as usize;

    if cd_offset.saturating_add(cd_size) > eocd {
        return Err(SwapError::UnsafeArchive("ZIP 中央目录偏移越界".into()));
    }

    let mut cur = cd_offset;
    let cd_end = cd_offset + cd_size;
    let mut matched: Vec<ZipEntryHeader> = Vec::new();

    for _ in 0..total_entries {
        if cur + 46 > cd_end || read_u32_le(zip_bytes, cur) != Some(0x0201_4B50) {
            return Err(SwapError::UnsafeArchive("ZIP 中央目录头签名损坏".into()));
        }
        let method = read_u16_le(zip_bytes, cur + 10).unwrap_or(0);
        let crc32 = read_u32_le(zip_bytes, cur + 16).unwrap_or(0);
        let comp_size = u64::from(read_u32_le(zip_bytes, cur + 20).unwrap_or(0));
        let uncomp_size = u64::from(read_u32_le(zip_bytes, cur + 24).unwrap_or(0));
        let name_len = read_u16_le(zip_bytes, cur + 28).unwrap_or(0) as usize;
        let extra_len = read_u16_le(zip_bytes, cur + 30).unwrap_or(0) as usize;
        let comment_len = read_u16_le(zip_bytes, cur + 32).unwrap_or(0) as usize;
        let local_off = u64::from(read_u32_le(zip_bytes, cur + 42).unwrap_or(0));

        let name_start = cur + 46;
        let next_cur = name_start
            .saturating_add(name_len)
            .saturating_add(extra_len)
            .saturating_add(comment_len);
        if next_cur > cd_end {
            return Err(SwapError::UnsafeArchive("ZIP 条目名称越界".into()));
        }

        let raw_name = std::str::from_utf8(&zip_bytes[name_start..name_start + name_len])
            .map_err(|_| SwapError::UnsafeArchive("ZIP 条目名称不是有效 UTF-8".into()))?
            .to_string();
        let normalized_name = validate_zip_entry_safe_relpath(&raw_name)
            .map_err(SwapError::UnsafeArchive)?;

        if !normalized_name.ends_with('/') && is_allowed_app_binary_zip_entry(&normalized_name) {
            if uncomp_size == 0 || uncomp_size > MAX_EXTRACTED_EXE_BYTES {
                return Err(SwapError::UnsafeArchive(format!(
                    "主程序条目大小异常（{} 字节）",
                    uncomp_size
                )));
            }
            if comp_size == 0xFFFF_FFFF || uncomp_size == 0xFFFF_FFFF {
                return Err(SwapError::UnsafeArchive("不支持 ZIP64 超大条目".into()));
            }
            matched.push(ZipEntryHeader {
                raw_name,
                normalized_name,
                compression_method: method,
                crc32,
                compressed_size: comp_size,
                uncompressed_size: uncomp_size,
                local_header_offset: local_off,
            });
        }
        cur = next_cur;
    }

    if matched.is_empty() {
        return Err(SwapError::UnsafeArchive(
            "升级包内未找到 Axon.exe 或 智枢/Axon.exe".into(),
        ));
    }
    if matched.len() > 1 {
        return Err(SwapError::UnsafeArchive(
            "升级包内包含多个同名主程序条目，已拒绝提取".into(),
        ));
    }
    Ok(matched.remove(0))
}

fn extract_stored_entry_pure_rust(
    zip_bytes: &[u8],
    entry: &ZipEntryHeader,
    staged_dest: &Path,
) -> Result<(), SwapError> {
    if entry.compressed_size != entry.uncompressed_size {
        return Err(SwapError::UnsafeArchive(
            "Stored ZIP 条目压缩前后长度不一致".into(),
        ));
    }
    let loc = entry.local_header_offset as usize;
    if loc.saturating_add(30) > zip_bytes.len()
        || read_u32_le(zip_bytes, loc) != Some(0x0403_4B50)
    {
        return Err(SwapError::UnsafeArchive("ZIP 本地文件头签名损坏".into()));
    }
    let loc_name_len = read_u16_le(zip_bytes, loc + 26).unwrap_or(0) as usize;
    let loc_extra_len = read_u16_le(zip_bytes, loc + 28).unwrap_or(0) as usize;
    let data_start = loc
        .saturating_add(30)
        .saturating_add(loc_name_len)
        .saturating_add(loc_extra_len);
    let data_end = data_start.saturating_add(entry.compressed_size as usize);
    if data_end > zip_bytes.len() {
        return Err(SwapError::UnsafeArchive("ZIP 条目数据区越界".into()));
    }
    let payload = &zip_bytes[data_start..data_end];
    let actual_crc = compute_crc32(payload);
    if actual_crc != entry.crc32 {
        return Err(SwapError::Extraction("ZIP 条目 CRC-32 校验失败".into()));
    }
    write_staged_bytes_sync(staged_dest, payload)
}

fn write_staged_bytes_sync(staged_dest: &Path, payload: &[u8]) -> Result<(), SwapError> {
    let mut f = fs::File::create(staged_dest)
        .map_err(|e| SwapError::Extraction(format!("创建暂存程序失败: {}", e)))?;
    if let Err(e) = f.write_all(payload).and_then(|_| f.flush()).and_then(|_| f.sync_all()) {
        drop(f);
        let _ = fs::remove_file(staged_dest);
        return Err(SwapError::Extraction(format!("写入暂存程序失败: {}", e)));
    }
    Ok(())
}

#[cfg(windows)]
fn extract_deflate_entry_platform(
    zip_path: &Path,
    entry: &ZipEntryHeader,
    staged_dest: &Path,
) -> Result<(), SwapError> {
    let script = concat!(
        "$ErrorActionPreference = 'Stop'; ",
        "Add-Type -AssemblyName System.IO.Compression.FileSystem; ",
        "$z = [System.IO.Compression.ZipFile]::OpenRead($env:AXON_UPD_ZIP); ",
        "try { ",
        "  $target = $env:AXON_UPD_ENTRY; ",
        "  $e = $z.Entries | Where-Object { ($_.FullName -replace '\\\\','/') -eq $target } | Select-Object -First 1; ",
        "  if ($null -eq $e) { throw 'target entry missing' } ",
        "  $max = [int64]$env:AXON_UPD_MAX; ",
        "  if ($e.Length -le 0 -or $e.Length -gt $max) { throw 'invalid entry length' } ",
        "  $inS = $e.Open(); ",
        "  try { ",
        "    $outS = [System.IO.File]::Open($env:AXON_UPD_OUT, [System.IO.FileMode]::Create, [System.IO.FileAccess]::Write, [System.IO.FileShare]::None); ",
        "    try { ",
        "      $buf = New-Object byte[] 65536; ",
        "      $tot = [int64]0; ",
        "      while (($n = $inS.Read($buf, 0, $buf.Length)) -gt 0) { ",
        "        $tot += $n; ",
        "        if ($tot -gt $max) { throw 'entry exceeded size cap' } ",
        "        $outS.Write($buf, 0, $n); ",
        "      } ",
        "      $outS.Flush($true); ",
        "    } finally { $outS.Dispose() } ",
        "  } finally { $inS.Dispose() } ",
        "} finally { $z.Dispose() }"
    );

    let output = crate::infra::exec::hidden_command_str("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("AXON_UPD_ZIP", zip_path)
        .env("AXON_UPD_ENTRY", &entry.normalized_name)
        .env("AXON_UPD_OUT", staged_dest)
        .env("AXON_UPD_MAX", MAX_EXTRACTED_EXE_BYTES.to_string())
        .output()
        .map_err(|e| SwapError::Extraction(format!("调用系统流式解压失败: {}", e)))?;

    if !output.status.success() {
        let _ = fs::remove_file(staged_dest);
        let stderr = crate::infra::exec::decode_command_output(&output.stderr);
        return Err(SwapError::Extraction(format!(
            "流式提取主程序失败: {}",
            stderr.trim()
        )));
    }
    Ok(())
}

#[cfg(not(windows))]
fn extract_deflate_entry_platform(
    zip_path: &Path,
    entry: &ZipEntryHeader,
    staged_dest: &Path,
) -> Result<(), SwapError> {
    let unzip_bin = crate::infra::exec::find_in_path(&["unzip"])
        .unwrap_or_else(|| PathBuf::from("/usr/bin/unzip"));
    let zip_str = zip_path
        .to_str()
        .ok_or_else(|| SwapError::Extraction("ZIP 路径包含非 UTF-8 字符".into()))?;
    let bytes = crate::infra::exec::run_cmd_bytes_timeout(
        &unzip_bin,
        &["-p", zip_str, &entry.raw_name],
        Duration::from_secs(30),
        MAX_EXTRACTED_EXE_BYTES as usize,
    )
    .map_err(|e| SwapError::Extraction(format!("unzip -p 提取失败: {}", e)))?;
    write_staged_bytes_sync(staged_dest, &bytes)
}

/// 从已通过 SHA-256 校验的本地 ZIP 中安全提取唯一主程序到 `staged_dest`。
pub fn extract_verified_zip_to_staged(
    zip_path: &Path,
    staged_dest: &Path,
) -> Result<(), SwapError> {
    let zip_bytes = fs::read(zip_path)
        .map_err(|e| SwapError::Io(format!("读取已校验 ZIP 失败: {}", e)))?;
    let entry = inspect_zip_for_app_binary(&zip_bytes)?;

    let extract_res = match entry.compression_method {
        0 => extract_stored_entry_pure_rust(&zip_bytes, &entry, staged_dest),
        8 => extract_deflate_entry_platform(zip_path, &entry, staged_dest),
        other => Err(SwapError::UnsafeArchive(format!(
            "不支持的 ZIP 压缩算法 ({})",
            other
        ))),
    };
    if let Err(err) = extract_res {
        let _ = fs::remove_file(staged_dest);
        return Err(err);
    }

    let meta = fs::metadata(staged_dest).map_err(|e| {
        let _ = fs::remove_file(staged_dest);
        SwapError::Extraction(format!("校验暂存主程序元数据失败: {}", e))
    })?;
    if meta.len() == 0 || meta.len() != entry.uncompressed_size {
        let _ = fs::remove_file(staged_dest);
        return Err(SwapError::Extraction(format!(
            "提取后的主程序大小不匹配（期望 {}，实际 {}）",
            entry.uncompressed_size,
            meta.len()
        )));
    }

    apply_unix_exec_permissions(staged_dest);
    Ok(())
}

fn apply_unix_exec_permissions(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o755));
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("xattr")
            .args(["-d", "com.apple.quarantine"])
            .arg(path)
            .output();
    }
    #[cfg(windows)]
    {
        let _ = path;
    }
}

async fn send_asset_get_once(
    url: &str,
    proxy_url: Option<&str>,
    timeout: Duration,
) -> Result<reqwest::Response, (reqwest::Error, bool)> {
    let via_proxy = proxy_url.is_some();
    let connect_timeout = DEFAULT_CONNECT_TIMEOUT.min(timeout);
    let client = match build_probe_http_client(proxy_url, connect_timeout, timeout) {
        Ok(c) => c,
        Err(_) => {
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
        .send()
        .await
        .map_err(|e| (e, via_proxy))
}

/// 下载升级产物至 `exe_dir/.axon_update_download.part`，流式校验 SHA-256，
/// 并根据 `asset_kind` 提取/就位为 `Axon.exe.staged`，随后零执行静态校验版别标记。
/// 任何一步失败均彻底清理 `.part` 与 `.staged`（错版时同时清理 `.update_pending.json`）。
#[allow(clippy::too_many_arguments)]
pub async fn download_verify_and_stage_asset<P>(
    url: &str,
    expected_sha256: &str,
    expected_size: Option<u64>,
    asset_kind: AssetKind,
    expected_edition: BuildEdition,
    target_exe: &Path,
    proxy_mode: &ProxyMode,
    allow_loopback_http: bool,
    timeout: Duration,
    mut on_progress: P,
) -> Result<PathBuf, SwapError>
where
    P: FnMut(u8),
{
    let clean_url = sanitize_fetch_url(url, allow_loopback_http)
        .ok_or_else(|| SwapError::InsecureUrl(url.to_string()))?;
    let exe_dir = target_exe
        .parent()
        .ok_or_else(|| SwapError::Io("主程序路径缺少父目录".into()))?;
    fs::create_dir_all(exe_dir)
        .map_err(|e| SwapError::Io(format!("创建程序目录失败: {}", e)))?;

    let part_path = part_download_path(exe_dir);
    let staged_path = staged_exe_path(target_exe);
    let _ = fs::remove_file(&part_path);
    let _ = fs::remove_file(&staged_path);

    let target_is_loopback = is_loopback_url(&clean_url);
    let plan = if target_is_loopback {
        ProbeProxyPlan::DirectOnly
    } else {
        resolve_probe_proxy_plan_async(proxy_mode).await
    };
    if let ProbeProxyPlan::BlockedExternal(ref cfg_err) = plan {
        return Err(SwapError::Network(cfg_err.user_message()));
    }

    let first_proxy = plan.active_proxy_url();
    if let Some(px) = first_proxy {
        if let Err(msg) =
            build_probe_http_client(Some(px), DEFAULT_CONNECT_TIMEOUT.min(timeout), timeout)
        {
            return Err(SwapError::Network(msg));
        }
    }

    let resp = match send_asset_get_once(&clean_url, first_proxy, timeout).await {
        Ok(r) => r,
        Err((err, via_proxy)) => {
            let kind = classify_reqwest_probe_error(&err, via_proxy);
            if should_allow_auto_direct_fallback(&plan, target_is_loopback, "GET", kind) {
                send_asset_get_once(&clean_url, None, timeout)
                    .await
                    .map_err(|(e2, _)| SwapError::Network(e2.to_string()))?
            } else {
                return Err(SwapError::Network(err.to_string()));
            }
        }
    };

    if !resp.status().is_success() {
        return Err(SwapError::Network(format!(
            "HTTP {}",
            resp.status().as_u16()
        )));
    }

    let total_hint = resp.content_length().or(expected_size);
    if let Some(len) = total_hint {
        if len > MAX_UPDATE_ASSET_BYTES {
            return Err(SwapError::UnsafeArchive("升级包体积超出安全上限".into()));
        }
    }

    let mut file = fs::File::create(&part_path)
        .map_err(|e| SwapError::Io(format!("创建下载临时文件失败: {}", e)))?;
    let mut hasher = sha256_context();
    let mut downloaded: u64 = 0;
    let mut last_pct: u8 = 0;
    on_progress(0);

    let stream_res = tokio::time::timeout(timeout, async {
        let mut stream = resp.bytes_stream();
        while let Some(chunk_res) = stream.next().await {
            let chunk = chunk_res.map_err(|e| SwapError::Network(e.to_string()))?;
            downloaded = downloaded.saturating_add(chunk.len() as u64);
            if downloaded > MAX_UPDATE_ASSET_BYTES {
                return Err(SwapError::UnsafeArchive("下载数据超出体积上限".into()));
            }
            hasher.update(&chunk);
            file.write_all(&chunk)
                .map_err(|e| SwapError::Io(format!("写入下载临时文件失败: {}", e)))?;
            if let Some(total) = total_hint.filter(|&t| t > 0) {
                let pct = ((downloaded.saturating_mul(90)) / total).min(90) as u8;
                if pct >= last_pct.saturating_add(2) {
                    last_pct = pct;
                    on_progress(pct);
                }
            }
        }
        Ok::<(), SwapError>(())
    })
    .await;

    match stream_res {
        Ok(Ok(())) => {}
        Ok(Err(err)) => {
            drop(file);
            cleanup_staging_artifacts(target_exe);
            return Err(err);
        }
        Err(_) => {
            drop(file);
            cleanup_staging_artifacts(target_exe);
            return Err(SwapError::Network("下载升级包超时".into()));
        }
    }

    if let Some(exp_len) = total_hint {
        if downloaded != exp_len {
            drop(file);
            cleanup_staging_artifacts(target_exe);
            return Err(SwapError::Network(format!(
                "下载连接提前中断（已接收 {}/{} 字节）",
                downloaded, exp_len
            )));
        }
    }
    if downloaded == 0 {
        drop(file);
        cleanup_staging_artifacts(target_exe);
        return Err(SwapError::Network("下载到的升级包为空".into()));
    }

    if let Err(e) = file.flush().and_then(|_| file.sync_all()) {
        drop(file);
        cleanup_staging_artifacts(target_exe);
        return Err(SwapError::Io(format!("同步临时文件落盘失败: {}", e)));
    }
    drop(file);

    on_progress(95);
    let actual_sha256 = hex_encode(hasher.finish().as_ref());
    let expected_clean = expected_sha256.trim().to_ascii_lowercase();
    if !actual_sha256.eq_ignore_ascii_case(&expected_clean) {
        cleanup_staging_artifacts(target_exe);
        return Err(SwapError::Sha256Mismatch {
            expected: expected_clean,
            actual: actual_sha256,
        });
    }

    match asset_kind {
        AssetKind::Zip => {
            let res = extract_verified_zip_to_staged(&part_path, &staged_path);
            let _ = fs::remove_file(&part_path);
            if let Err(err) = res {
                let _ = fs::remove_file(&staged_path);
                return Err(err);
            }
        }
        AssetKind::Exe => {
            apply_unix_exec_permissions(&part_path);
            if let Err(e) = fs::rename(&part_path, &staged_path) {
                cleanup_staging_artifacts(target_exe);
                return Err(SwapError::Io(format!("重命名暂存程序失败: {}", e)));
            }
        }
    }

    if let Err(err) = verify_binary_file_edition(&staged_path, expected_edition) {
        cleanup_stale_update_artifacts(target_exe);
        return Err(err);
    }

    Ok(staged_path)
}

/// 原子替换绿色版主程序：
/// 0. 替换前再次零执行静态扫描 `staged_exe` 版别标记，防止错版缓存/暂存绕过；
/// 1. 写入 `.update_pending.json`（`schema_version: 2`, 含 `edition`）待自检标记；
/// 2. `Axon.exe` -> `Axon.exe.old`；
/// 3. `promote_fn(Axon.exe.staged -> Axon.exe)`；
/// 4. 若第 3 步失败，立即回滚 `Axon.exe.old` -> `Axon.exe`，清理 `.staged` 与 `.update_pending.json`！
pub fn commit_portable_swap_with<F>(
    target_exe: &Path,
    staged_exe: &Path,
    from_version: &str,
    to_version: &str,
    expected_edition: BuildEdition,
    promote_fn: F,
) -> Result<UpdatePendingMarker, SwapError>
where
    F: FnOnce(&Path, &Path) -> std::io::Result<()>,
{
    let exe_dir = target_exe
        .parent()
        .ok_or_else(|| SwapError::Io("主程序路径缺少父目录".into()))?;
    if !target_exe.is_file() {
        let _ = fs::remove_file(staged_exe);
        return Err(SwapError::Io(format!(
            "未找到当前主程序文件: {}",
            target_exe.display()
        )));
    }
    if !staged_exe.is_file() {
        return Err(SwapError::Io("未找到已校验的暂存主程序".into()));
    }

    if let Err(err) = verify_binary_file_edition(staged_exe, expected_edition) {
        let _ = fs::remove_file(staged_exe);
        cleanup_stale_update_artifacts(target_exe);
        return Err(err);
    }

    let old_sha = sha256_file_hex(target_exe).map_err(SwapError::Io)?;
    let new_sha = sha256_file_hex(staged_exe).map_err(SwapError::Io)?;

    let old_path = old_exe_path(target_exe);
    let failed_path = failed_exe_path(target_exe);
    let _ = fs::remove_file(&failed_path);
    if old_path.exists() {
        if let Err(e) = fs::remove_file(&old_path) {
            let stale_path = exe_dir.join(format!(
                ".axon_stale_old_{}.bak",
                crate::infra::time::now_unix_secs()
            ));
            if fs::rename(&old_path, &stale_path).is_err() {
                let _ = fs::remove_file(staged_exe);
                return Err(SwapError::Io(format!("无法清理上次残留的 .old 备份: {}", e)));
            }
        }
    }

    let marker = UpdatePendingMarker {
        schema_version: 2,
        edition: expected_edition.as_str().to_string(),
        from_version: from_version.to_string(),
        to_version: to_version.to_string(),
        old_exe_sha256: old_sha,
        new_exe_sha256: new_sha,
        created_unix: crate::infra::time::now_unix_secs(),
    };
    let marker_path = pending_marker_path(exe_dir);
    let marker_bytes =
        serde_json::to_vec_pretty(&marker).map_err(|e| SwapError::Io(e.to_string()))?;
    atomic_write_bytes(&marker_path, &marker_bytes)
        .map_err(|e| SwapError::Io(format!("写入待自检标记失败: {}", e)))?;

    if let Err(e) = fs::rename(target_exe, &old_path) {
        let _ = fs::remove_file(&marker_path);
        let _ = fs::remove_file(staged_exe);
        return Err(SwapError::Io(format!("备份当前主程序失败: {}", e)));
    }

    if let Err(e) = promote_fn(staged_exe, target_exe) {
        let _ = fs::remove_file(staged_exe);
        if target_exe.exists() {
            let _ = fs::remove_file(target_exe);
        }
        let rb_res = fs::rename(&old_path, target_exe);
        let _ = fs::remove_file(&marker_path);
        return match rb_res {
            Ok(()) => {
                write_rolled_back_marker(
                    exe_dir,
                    from_version,
                    to_version,
                    &format!("替换新版文件失败: {}", e),
                );
                Err(SwapError::SwapRolledBack(e.to_string()))
            }
            Err(rb_err) => Err(SwapError::Io(format!(
                "替换主程序失败（{}）且回滚 .old 失败：{}",
                e, rb_err
            ))),
        };
    }

    let _ = fs::remove_file(rolled_back_marker_path(exe_dir));
    Ok(marker)
}

fn write_rolled_back_marker(
    exe_dir: &Path,
    from_version: &str,
    failed_version: &str,
    reason: &str,
) {
    let rb = RolledBackMarker {
        from_version: from_version.to_string(),
        failed_version: failed_version.to_string(),
        reason: reason.to_string(),
        rolled_back_unix: crate::infra::time::now_unix_secs(),
    };
    if let Ok(bytes) = serde_json::to_vec_pretty(&rb) {
        let _ = atomic_write_bytes(&rolled_back_marker_path(exe_dir), &bytes);
    }
}

fn sweep_stale_temp_files(target_exe: &Path) {
    let _ = fs::remove_file(failed_exe_path(target_exe));
    let _ = fs::remove_file(staged_exe_path(target_exe));
    if let Some(exe_dir) = target_exe.parent() {
        let _ = fs::remove_file(part_download_path(exe_dir));
        if let Ok(rd) = fs::read_dir(exe_dir) {
            for ent in rd.flatten() {
                if let Some(name) = ent.file_name().to_str() {
                    if name.starts_with(".axon_stale_old_") && name.ends_with(".bak") {
                        let _ = fs::remove_file(ent.path());
                    }
                }
            }
        }
    }
}

/// 将 `Axon.exe.old` 安全恢复回 `Axon.exe`（兼容 Windows 正在运行中的当前进程文件句柄占用：
/// 先将当前损坏/未过检的 `Axon.exe` 移至 `Axon.exe.failed`，再把 `Axon.exe.old` 移回 `Axon.exe`）。
pub fn restore_old_backup(
    target_exe: &Path,
    from_version: &str,
    failed_version: &str,
    reason: &str,
) -> Result<(), String> {
    let exe_dir = target_exe
        .parent()
        .ok_or_else(|| "主程序路径缺少父目录".to_string())?;
    let old_path = old_exe_path(target_exe);
    let failed_path = failed_exe_path(target_exe);
    let marker_path = pending_marker_path(exe_dir);

    if !old_path.is_file() {
        let _ = fs::remove_file(&marker_path);
        return Err("未找到可用于回滚的 .old 备份文件".into());
    }

    let _ = fs::remove_file(&failed_path);
    let moved_current = if target_exe.exists() {
        fs::rename(target_exe, &failed_path)
            .map_err(|e| format!("移出异常主程序失败: {}", e))?;
        true
    } else {
        false
    };

    if let Err(e) = fs::rename(&old_path, target_exe) {
        if moved_current && failed_path.exists() {
            let _ = fs::rename(&failed_path, target_exe);
        }
        return Err(format!("恢复 .old 备份失败: {}", e));
    }

    let _ = fs::remove_file(&failed_path);
    let _ = fs::remove_file(&marker_path);
    cleanup_staging_artifacts(target_exe);
    write_rolled_back_marker(exe_dir, from_version, failed_version, reason);
    Ok(())
}

/// 启动期健康自检与自动回滚：
/// - 若存在上次已回滚标记 `.update_rolled_back.json`，读取并消费以向 UI 报告 `rolled_back`；
/// - 若存在 `.update_pending.json`：校验磁盘 `Axon.exe` 的 SHA-256、目标版本号与自定义健康探针；
///   - 全部通过：清理 `Axon.exe.old` 与 `.update_pending.json`；
///   - 任一失败：自动将 `Axon.exe.old` 恢复为 `Axon.exe` 并返回 `RolledBack`！
pub fn startup_self_check_with<F>(
    target_exe: &Path,
    current_version: &str,
    expected_edition: BuildEdition,
    health_fn: F,
) -> StartupCheckOutcome
where
    F: FnOnce(&UpdatePendingMarker) -> Result<(), String>,
{
    let Some(exe_dir) = target_exe.parent() else {
        return StartupCheckOutcome::Clean;
    };
    let marker_path = pending_marker_path(exe_dir);
    let rb_path = rolled_back_marker_path(exe_dir);

    if !marker_path.exists() {
        sweep_stale_temp_files(target_exe);
        if rb_path.is_file() {
            if let Ok(raw) = fs::read_to_string(&rb_path) {
                let _ = fs::remove_file(&rb_path);
                if let Ok(rb) = serde_json::from_str::<RolledBackMarker>(&raw) {
                    return StartupCheckOutcome::RolledBack {
                        from_version: rb.from_version,
                        failed_version: rb.failed_version,
                        reason: rb.reason,
                    };
                }
            }
            let _ = fs::remove_file(&rb_path);
        }
        return StartupCheckOutcome::Clean;
    }

    let parsed_marker: Result<UpdatePendingMarker, String> = fs::read_to_string(&marker_path)
        .map_err(|e| format!("读取待自检标记失败: {}", e))
        .and_then(|raw| {
            serde_json::from_str::<UpdatePendingMarker>(&raw)
                .map_err(|e| format!("待自检标记格式损坏: {}", e))
        });

    let marker = match parsed_marker {
        Ok(m) => m,
        Err(reason) => {
            let rb_res = restore_old_backup(target_exe, current_version, "unknown", &reason);
            let _ = fs::remove_file(&rb_path);
            return match rb_res {
                Ok(()) => StartupCheckOutcome::RolledBack {
                    from_version: current_version.to_string(),
                    failed_version: "unknown".to_string(),
                    reason,
                },
                Err(rollback_error) => StartupCheckOutcome::RollbackFailed {
                    from_version: current_version.to_string(),
                    failed_version: "unknown".to_string(),
                    reason,
                    rollback_error,
                },
            };
        }
    };

    let check_result = (|| -> Result<(), String> {
        if marker.schema_version != 2 {
            return Err(format!(
                "不支持的自检标记版本 {}（需要 schema_version == 2）",
                marker.schema_version
            ));
        }
        let marker_edition = BuildEdition::parse(&marker.edition).ok_or_else(|| {
            format!("待自检标记包含未知版别 '{}'", marker.edition)
        })?;
        if marker_edition != expected_edition {
            return Err(format!(
                "待自检标记版别（{}）与当前运行版别（{}）不一致",
                marker_edition, expected_edition
            ));
        }
        if !target_exe.is_file() {
            return Err("未找到升级后的主程序文件".into());
        }
        verify_binary_file_edition(target_exe, expected_edition)
            .map_err(|e| e.user_message())?;
        let actual_sha = sha256_file_hex(target_exe)?;
        if !actual_sha.eq_ignore_ascii_case(&marker.new_exe_sha256) {
            return Err("升级后的主程序 SHA-256 与自检标记不一致".into());
        }
        let cur_sv = parse_semver_lenient(current_version)?;
        let exp_sv = parse_semver_lenient(&marker.to_version)?;
        if cur_sv != exp_sv {
            return Err(format!(
                "运行版本号（v{}）与目标版本（v{}）不一致",
                cur_sv, exp_sv
            ));
        }
        health_fn(&marker)
    })();

    match check_result {
        Ok(()) => {
            let _ = fs::remove_file(old_exe_path(target_exe));
            let _ = fs::remove_file(&marker_path);
            let _ = fs::remove_file(&rb_path);
            sweep_stale_temp_files(target_exe);
            StartupCheckOutcome::HealthyUpgraded {
                from_version: marker.from_version,
                to_version: marker.to_version,
            }
        }
        Err(reason) => {
            let rb_res = restore_old_backup(
                target_exe,
                &marker.from_version,
                &marker.to_version,
                &reason,
            );
            let _ = fs::remove_file(&rb_path);
            match rb_res {
                Ok(()) => StartupCheckOutcome::RolledBack {
                    from_version: marker.from_version,
                    failed_version: marker.to_version,
                    reason,
                },
                Err(rollback_error) => StartupCheckOutcome::RollbackFailed {
                    from_version: marker.from_version,
                    failed_version: marker.to_version,
                    reason,
                    rollback_error,
                },
            }
        }
    }
}

/// 当进程极早期初始化失败时，若检测到存在待自检升级标记则紧急回滚恢复 `Axon.exe.old`。
pub fn emergency_rollback_current_exe_if_pending(reason: &str) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(exe_dir) = exe.parent() else {
        return false;
    };
    let marker_path = pending_marker_path(exe_dir);
    if !marker_path.is_file() {
        return false;
    }
    let (from_ver, to_ver) = fs::read_to_string(&marker_path)
        .ok()
        .and_then(|s| serde_json::from_str::<UpdatePendingMarker>(&s).ok())
        .map(|m| (m.from_version, m.to_version))
        .unwrap_or_else(|| (env!("CARGO_PKG_VERSION").to_string(), "unknown".to_string()));
    restore_old_backup(&exe, &from_ver, &to_ver, reason).is_ok()
}

/// 启动独立后台等待子进程：等待当前旧版 PID 完全退出并释放单实例锁与 WebView2 目录锁后再拉起新版 `Axon.exe`。
pub fn spawn_post_exit_relaunch(target_exe: &Path) -> Result<(), String> {
    if !target_exe.is_file() {
        return Err("新版主程序不存在，无法重启".into());
    }
    #[cfg(windows)]
    {
        let mut head = [0u8; 2];
        let mut f =
            fs::File::open(target_exe).map_err(|e| format!("无法打开新版程序: {}", e))?;
        f.read_exact(&mut head)
            .map_err(|_| "新版程序不是有效的 Windows 可执行文件".to_string())?;
        if &head != b"MZ" {
            return Err("新版程序缺少有效的 PE (MZ) 可执行头".into());
        }

        let exe_dir = target_exe
            .parent()
            .ok_or_else(|| "主程序缺少父目录".to_string())?;
        let pid = std::process::id().to_string();
        let script = concat!(
            "Wait-Process -Id ([int]$env:AXON_RELAUNCH_PID) -Timeout 15 -ErrorAction SilentlyContinue; ",
            "Start-Sleep -Milliseconds 150; ",
            "Start-Process -FilePath $env:AXON_RELAUNCH_EXE -WorkingDirectory $env:AXON_RELAUNCH_CWD"
        );
        crate::infra::exec::hidden_command_str("powershell")
            .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", script])
            .env("AXON_RELAUNCH_PID", &pid)
            .env("AXON_RELAUNCH_EXE", target_exe)
            .env("AXON_RELAUNCH_CWD", exe_dir)
            .current_dir(exe_dir)
            .spawn()
            .map_err(|e| format!("启动升级重启助手失败: {}", e))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let exe_dir = target_exe
            .parent()
            .ok_or_else(|| "主程序缺少父目录".to_string())?;
        let pid = std::process::id().to_string();
        std::process::Command::new("/bin/sh")
            .args([
                "-c",
                "while kill -0 \"$1\" 2>/dev/null; do sleep 0.1; done; exec \"$2\"",
                "axon-relaunch",
                &pid,
            ])
            .arg(target_exe)
            .current_dir(exe_dir)
            .spawn()
            .map_err(|e| format!("启动升级重启助手失败: {}", e))?;
        Ok(())
    }
}

/// 纯 Rust 生成标准 Stored（无压缩）ZIP 字节流，供跨平台故障注入测试与快速提取验证使用。
#[cfg(test)]
pub fn build_stored_zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut cd = Vec::new();

    for &(name, data) in entries {
        let name_bytes = name.as_bytes();
        let crc = compute_crc32(data);
        let size = data.len() as u32;
        let local_offset = out.len() as u32;

        // Local file header (30 bytes + filename)
        out.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 flag
        out.extend_from_slice(&0u16.to_le_bytes()); // method 0 = Stored
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0u16.to_le_bytes()); // mod date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        // Central directory header (46 bytes + filename)
        cd.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes()); // version made by
        cd.extend_from_slice(&20u16.to_le_bytes()); // version needed
        cd.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 flag
        cd.extend_from_slice(&0u16.to_le_bytes()); // method 0 = Stored
        cd.extend_from_slice(&0u16.to_le_bytes()); // mod time
        cd.extend_from_slice(&0u16.to_le_bytes()); // mod date
        cd.extend_from_slice(&crc.to_le_bytes());
        cd.extend_from_slice(&size.to_le_bytes());
        cd.extend_from_slice(&size.to_le_bytes());
        cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes()); // extra len
        cd.extend_from_slice(&0u16.to_le_bytes()); // comment len
        cd.extend_from_slice(&0u16.to_le_bytes()); // disk number
        cd.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        cd.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        cd.extend_from_slice(&local_offset.to_le_bytes());
        cd.extend_from_slice(name_bytes);
    }

    let cd_offset = out.len() as u32;
    let cd_size = cd.len() as u32;
    let count = entries.len() as u16;
    out.extend_from_slice(&cd);

    // EOCD (22 bytes)
    out.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}
