use super::EnvShieldError;
use crate::infra::exec::{run_cmd_bytes_timeout, run_cmd_timeout};
use crate::monitor::tokscale::download_verified_binary;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const MIHOMO_PINNED_TAG: &str = "v1.19.36";

pub fn mihomo_binary_name() -> &'static str {
    if cfg!(windows) {
        "mihomo.exe"
    } else {
        "mihomo"
    }
}

/// Official pinned `MetaCubeX/mihomo` `v1.19.36` release archives and SHA-256 digests.
/// Returns `(tag, asset_filename, archive_kind, sha256_hex)`.
pub fn mihomo_release_asset_for(
    os: &str,
    arch: &str,
) -> Option<(&'static str, &'static str, &'static str, &'static str)> {
    match (os, arch) {
        ("windows", "x86_64") => Some((
            MIHOMO_PINNED_TAG,
            "mihomo-windows-amd64-compatible-v1.19.36.zip",
            "zip",
            "db4f54de11ebc2e8dcfeb1fe5bee722a4cdcafe66c5f79fc652a55ad98911609",
        )),
        ("windows", "aarch64") => Some((
            MIHOMO_PINNED_TAG,
            "mihomo-windows-arm64-v1.19.36.zip",
            "zip",
            "814bfafc43d5d5ddc51b7cf9d8c97f8a083a84b8ba9aab1a002d6ca4a69a96ed",
        )),
        ("macos", "aarch64") => Some((
            MIHOMO_PINNED_TAG,
            "mihomo-darwin-arm64-v1.19.36.gz",
            "gz",
            "49ef7ee8877093f645c1c3b233af7846411591fca2c02c95e9626ae558536acb",
        )),
        ("macos", "x86_64") => Some((
            MIHOMO_PINNED_TAG,
            "mihomo-darwin-amd64-compatible-v1.19.36.gz",
            "gz",
            "36cd7990fe964a73fc17d0cfa7faf95e29e2d4cdfbd7c810bdb395f3e34c3f63",
        )),
        ("linux", "x86_64") => Some((
            MIHOMO_PINNED_TAG,
            "mihomo-linux-amd64-compatible-v1.19.36.gz",
            "gz",
            "fd5dffb1d8b3a9428fc63b42dc31c7620165cb46a76e0fe313eb1d41ef4d0f69",
        )),
        ("linux", "aarch64") => Some((
            MIHOMO_PINNED_TAG,
            "mihomo-linux-arm64-v1.19.36.gz",
            "gz",
            "8ded8c0519e8c10cecdc0e41f1317e798c47947f7337c91a562600ab3ce60925",
        )),
        _ => None,
    }
}

pub fn mihomo_release_asset() -> Option<(&'static str, &'static str, &'static str, &'static str)> {
    mihomo_release_asset_for(std::env::consts::OS, std::env::consts::ARCH)
}

fn is_regular_non_symlink_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .map(|m| !m.file_type().is_symlink() && m.file_type().is_file())
        .unwrap_or(false)
}

/// Locates isolated `mihomo` binary in `<exe_dir>/bin/mihomo/<bin>` or `<data_dir>/bin/mihomo/<bin>`.
pub fn locate_mihomo_binary(exe_dir: Option<&Path>, data_dir: Option<&Path>) -> Option<PathBuf> {
    let bin_name = mihomo_binary_name();
    if let Some(dir) = exe_dir {
        let candidate = dir.join("bin").join("mihomo").join(bin_name);
        if is_regular_non_symlink_file(&candidate) {
            return Some(candidate);
        }
    }
    if let Some(dir) = data_dir {
        let candidate = dir.join("bin").join("mihomo").join(bin_name);
        if is_regular_non_symlink_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

pub fn validate_mihomo_binary_path(
    bin: &Path,
    exe_dir: Option<&Path>,
    data_dir: Option<&Path>,
) -> Result<PathBuf, EnvShieldError> {
    let meta = std::fs::symlink_metadata(bin).map_err(|e| {
        EnvShieldError::BinaryVerifyFailed(format!("无法读取代理引擎文件属性: {}", e))
    })?;
    if meta.file_type().is_symlink() {
        return Err(EnvShieldError::BinaryVerifyFailed(
            "安全策略拒绝符号链接形式的代理引擎可执行文件".to_string(),
        ));
    }
    if !meta.file_type().is_file() {
        return Err(EnvShieldError::BinaryVerifyFailed(
            "代理引擎路径不是普通文件".to_string(),
        ));
    }
    if meta.len() == 0 {
        return Err(EnvShieldError::BinaryVerifyFailed(
            "代理引擎文件为空或已损坏，请重新下载".to_string(),
        ));
    }
    let canon_bin = std::fs::canonicalize(bin).map_err(|e| {
        EnvShieldError::BinaryVerifyFailed(format!("无法规范化代理引擎路径: {}", e))
    })?;
    let bin_name = mihomo_binary_name();
    let mut allowed = Vec::new();
    if let Some(dir) = exe_dir {
        allowed.push(dir.join("bin").join("mihomo").join(bin_name));
    }
    if let Some(dir) = data_dir {
        allowed.push(dir.join("bin").join("mihomo").join(bin_name));
    }
    for cand in allowed {
        if !is_regular_non_symlink_file(&cand) {
            continue;
        }
        if let Ok(canon_cand) = std::fs::canonicalize(&cand) {
            if canon_cand == canon_bin {
                let sidecar = canon_bin.with_file_name(format!("{}.sha256", bin_name));
                if is_regular_non_symlink_file(&sidecar) {
                    let expected = std::fs::read_to_string(&sidecar)
                        .map_err(|e| {
                            EnvShieldError::BinaryVerifyFailed(format!(
                                "读取缓存代理引擎校验和失败: {}",
                                e
                            ))
                        })?
                        .trim()
                        .to_ascii_lowercase();
                    if expected.len() == 64 && expected.chars().all(|c| c.is_ascii_hexdigit()) {
                        let bytes = std::fs::read(&canon_bin).map_err(|e| {
                            EnvShieldError::BinaryVerifyFailed(format!(
                                "读取缓存代理引擎文件失败: {}",
                                e
                            ))
                        })?;
                        let actual = crate::crypto_util::sha256_hex(&bytes);
                        if actual != expected {
                            return Err(EnvShieldError::BinaryVerifyFailed(
                                "本地缓存的 mihomo.exe SHA-256 校验未通过（文件可能已被篡改或损坏）"
                                    .to_string(),
                            ));
                        }
                    }
                }
                return Ok(canon_bin);
            }
        }
    }
    Err(EnvShieldError::BinaryVerifyFailed(
        "安全策略拒绝受信任 bin/mihomo 目录之外的可执行路径".to_string(),
    ))
}

fn find_extracted_mihomo_exe(stage_dir: &Path) -> Option<PathBuf> {
    let rd = std::fs::read_dir(stage_dir).ok()?;
    for entry in rd.flatten() {
        let p = entry.path();
        if !is_regular_non_symlink_file(&p) {
            continue;
        }
        let fname = p
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if cfg!(windows) {
            if fname.starts_with("mihomo") && fname.ends_with(".exe") {
                return Some(p);
            }
        } else if fname.starts_with("mihomo") && !fname.ends_with(".gz") && !fname.ends_with(".zip")
        {
            return Some(p);
        }
    }
    None
}

pub fn extract_verified_mihomo_archive(
    archive_path: &Path,
    archive_kind: &str,
    dest_bin: &Path,
) -> Result<PathBuf, EnvShieldError> {
    let mihomo_dir = dest_bin.parent().ok_or_else(|| {
        EnvShieldError::Io("目标代理引擎路径缺少父目录".to_string())
    })?;
    std::fs::create_dir_all(mihomo_dir)
        .map_err(|e| EnvShieldError::Io(format!("创建 bin/mihomo 目录失败: {}", e)))?;

    let stage_id = uuid::Uuid::new_v4().simple().to_string();
    let stage_dir = mihomo_dir.join(format!(".mihomo_stage_{}", stage_id));
    std::fs::create_dir_all(&stage_dir)
        .map_err(|e| EnvShieldError::Io(format!("创建临时解压目录失败: {}", e)))?;

    let extracted_bin = match archive_kind {
        "zip" => {
            #[cfg(windows)]
            {
                let zip_str = archive_path.display().to_string().replace('\'', "''");
                let dst_str = stage_dir.display().to_string().replace('\'', "''");
                let ps_script = format!(
                    "Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force",
                    zip_str, dst_str
                );
                if let Err(e) = run_cmd_timeout(
                    Path::new("powershell"),
                    &["-NoProfile", "-Command", &ps_script],
                    Duration::from_secs(30),
                ) {
                    let _ = std::fs::remove_dir_all(&stage_dir);
                    return Err(EnvShieldError::Io(format!("解压 mihomo zip 失败: {}", e)));
                }
            }
            #[cfg(not(windows))]
            {
                let z = archive_path.to_string_lossy().to_string();
                let d = stage_dir.to_string_lossy().to_string();
                if let Err(e) = run_cmd_timeout(
                    Path::new("/usr/bin/unzip"),
                    &["-o", &z, "-d", &d],
                    Duration::from_secs(30),
                ) {
                    let _ = std::fs::remove_dir_all(&stage_dir);
                    return Err(EnvShieldError::Io(format!("解压 mihomo zip 失败: {}", e)));
                }
            }
            match find_extracted_mihomo_exe(&stage_dir) {
                Some(found) => found,
                None => {
                    let _ = std::fs::remove_dir_all(&stage_dir);
                    return Err(EnvShieldError::BinaryVerifyFailed(
                        "压缩包校验通过但未找到 mihomo 可执行文件".to_string(),
                    ));
                }
            }
        }
        "gz" => {
            let gz_arg = archive_path.to_string_lossy().to_string();
            let gunzip_bin = if Path::new("/usr/bin/gzip").is_file() {
                Path::new("/usr/bin/gzip")
            } else {
                Path::new("gzip")
            };
            let raw_bytes = match run_cmd_bytes_timeout(
                gunzip_bin,
                &["-dc", &gz_arg],
                Duration::from_secs(30),
                64 * 1024 * 1024,
            ) {
                Ok(b) if !b.is_empty() => b,
                Ok(_) => {
                    let _ = std::fs::remove_dir_all(&stage_dir);
                    return Err(EnvShieldError::BinaryVerifyFailed(
                        "解压 mihomo gz 后内容为空".to_string(),
                    ));
                }
                Err(e) => {
                    let _ = std::fs::remove_dir_all(&stage_dir);
                    return Err(EnvShieldError::Io(format!("解压 mihomo gz 失败: {}", e)));
                }
            };
            let staged_file = stage_dir.join(mihomo_binary_name());
            if let Err(e) = std::fs::write(&staged_file, &raw_bytes) {
                let _ = std::fs::remove_dir_all(&stage_dir);
                return Err(EnvShieldError::Io(format!("写入解压后的 mihomo 失败: {}", e)));
            }
            staged_file
        }
        other => {
            let _ = std::fs::remove_dir_all(&stage_dir);
            return Err(EnvShieldError::BinaryVerifyFailed(format!(
                "不支持的压缩包类型: {}",
                other
            )));
        }
    };

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&extracted_bin, std::fs::Permissions::from_mode(0o755));
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("xattr")
            .args(["-d", "com.apple.quarantine"])
            .arg(&extracted_bin)
            .output();
    }

    if dest_bin.exists() {
        let _ = std::fs::remove_file(dest_bin);
    }
    if let Err(e) = std::fs::rename(&extracted_bin, dest_bin) {
        let _ = std::fs::remove_dir_all(&stage_dir);
        return Err(EnvShieldError::Io(format!("原子落盘 mihomo 可执行文件失败: {}", e)));
    }
    if let Ok(bin_bytes) = std::fs::read(dest_bin) {
        let sidecar = dest_bin.with_file_name(format!("{}.sha256", mihomo_binary_name()));
        let _ = std::fs::write(&sidecar, crate::crypto_util::sha256_hex(&bin_bytes));
    }
    let _ = std::fs::remove_dir_all(&stage_dir);
    Ok(dest_bin.to_path_buf())
}

pub async fn download_and_install_mihomo_from_url(
    url: &str,
    archive_filename: &str,
    archive_kind: &str,
    expected_sha256: &str,
    data_dir: &Path,
    proxy_url: Option<&str>,
) -> Result<PathBuf, EnvShieldError> {
    let mihomo_dir = data_dir.join("bin").join("mihomo");
    std::fs::create_dir_all(&mihomo_dir)
        .map_err(|e| EnvShieldError::Io(format!("创建 bin/mihomo 目录失败: {}", e)))?;
    let archive_dest = mihomo_dir.join(format!(
        ".dl_{}_{}",
        uuid::Uuid::new_v4().simple(),
        archive_filename
    ));
    let verified_archive =
        download_verified_binary(url, expected_sha256, &archive_dest, proxy_url)
            .await
            .map_err(|e| {
                let _ = std::fs::remove_file(&archive_dest);
                if e.contains("SHA-256") {
                    EnvShieldError::BinaryVerifyFailed(e)
                } else {
                    EnvShieldError::Io(e)
                }
            })?;

    let dest_bin = mihomo_dir.join(mihomo_binary_name());
    let extract_res = tokio::task::spawn_blocking({
        let verified_archive = verified_archive.clone();
        let archive_kind = archive_kind.to_string();
        let dest_bin = dest_bin.clone();
        move || extract_verified_mihomo_archive(&verified_archive, &archive_kind, &dest_bin)
    })
    .await
    .map_err(|e| EnvShieldError::Io(format!("解压任务异常终止: {}", e)))?;
    let _ = std::fs::remove_file(&verified_archive);
    let installed = extract_res?;
    validate_mihomo_binary_path(&installed, None, Some(data_dir))
}

/// Ensures unmodified `MetaCubeX/mihomo v1.19.36` exists under `<exe_dir>/bin/mihomo/` or
/// `<data_dir>/bin/mihomo/`, downloading and SHA-256 verifying it on demand when absent.
pub async fn ensure_mihomo_binary_in(
    exe_dir: Option<&Path>,
    data_dir: &Path,
    proxy_url: Option<&str>,
) -> Result<PathBuf, EnvShieldError> {
    if let Some(found) = locate_mihomo_binary(exe_dir, Some(data_dir)) {
        return validate_mihomo_binary_path(&found, exe_dir, Some(data_dir));
    }
    let Some((tag, asset, archive_kind, expected_sha256)) = mihomo_release_asset() else {
        return Err(EnvShieldError::BinaryVerifyFailed(
            "当前系统架构暂无预锁定的 mihomo 官方构建资产".to_string(),
        ));
    };
    let url = format!(
        "https://github.com/MetaCubeX/mihomo/releases/download/{}/{}",
        tag, asset
    );
    download_and_install_mihomo_from_url(
        &url,
        asset,
        archive_kind,
        expected_sha256,
        data_dir,
        proxy_url,
    )
    .await
}

/// Ensures unmodified `MetaCubeX/mihomo v1.19.36` exists under `<data_dir>/bin/mihomo/`,
/// downloading and SHA-256 verifying it on demand when absent.
pub async fn ensure_mihomo_binary(
    data_dir: &Path,
    proxy_url: Option<&str>,
) -> Result<PathBuf, EnvShieldError> {
    ensure_mihomo_binary_in(None, data_dir, proxy_url).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::get, Router};

    #[test]
    fn mihomo_asset_table_pins_v1_19_36_official_sha256() {
        let expected = [
            (
                "windows",
                "x86_64",
                "mihomo-windows-amd64-compatible-v1.19.36.zip",
                "zip",
                "db4f54de11ebc2e8dcfeb1fe5bee722a4cdcafe66c5f79fc652a55ad98911609",
            ),
            (
                "windows",
                "aarch64",
                "mihomo-windows-arm64-v1.19.36.zip",
                "zip",
                "814bfafc43d5d5ddc51b7cf9d8c97f8a083a84b8ba9aab1a002d6ca4a69a96ed",
            ),
            (
                "macos",
                "aarch64",
                "mihomo-darwin-arm64-v1.19.36.gz",
                "gz",
                "49ef7ee8877093f645c1c3b233af7846411591fca2c02c95e9626ae558536acb",
            ),
            (
                "macos",
                "x86_64",
                "mihomo-darwin-amd64-compatible-v1.19.36.gz",
                "gz",
                "36cd7990fe964a73fc17d0cfa7faf95e29e2d4cdfbd7c810bdb395f3e34c3f63",
            ),
            (
                "linux",
                "x86_64",
                "mihomo-linux-amd64-compatible-v1.19.36.gz",
                "gz",
                "fd5dffb1d8b3a9428fc63b42dc31c7620165cb46a76e0fe313eb1d41ef4d0f69",
            ),
            (
                "linux",
                "aarch64",
                "mihomo-linux-arm64-v1.19.36.gz",
                "gz",
                "8ded8c0519e8c10cecdc0e41f1317e798c47947f7337c91a562600ab3ce60925",
            ),
        ];

        for (os, arch, exp_asset, exp_kind, exp_sha) in expected {
            let (tag, asset, kind, sha) = mihomo_release_asset_for(os, arch)
                .unwrap_or_else(|| panic!("missing mihomo asset for {}/{}", os, arch));
            assert_eq!(tag, "v1.19.36");
            assert_eq!(asset, exp_asset);
            assert_eq!(kind, exp_kind);
            assert_eq!(sha, exp_sha);
            assert_eq!(sha.len(), 64);
            assert!(sha
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        }
    }

    #[tokio::test]
    async fn mihomo_download_rejects_sha256_mismatch_without_leaving_binary() {
        let app = Router::new().route("/bad.zip", get(|| async { b"tampered-archive".to_vec() }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let tmp = tempfile::tempdir().unwrap();
        let err = download_and_install_mihomo_from_url(
            &format!("http://{}/bad.zip", addr),
            "mihomo-test.zip",
            "zip",
            &"a".repeat(64),
            tmp.path(),
            None,
        )
        .await
        .expect_err("tampered archive must fail verification");
        assert!(matches!(err, EnvShieldError::BinaryVerifyFailed(_)));
        assert!(!tmp
            .path()
            .join("bin")
            .join("mihomo")
            .join(mihomo_binary_name())
            .exists());
        srv.abort();
    }

    #[test]
    fn cached_mihomo_binary_validation_checks_path_non_empty_and_sidecar_sha256() {
        let tmp = tempfile::tempdir().unwrap();
        let mihomo_dir = tmp.path().join("bin").join("mihomo");
        std::fs::create_dir_all(&mihomo_dir).unwrap();
        let bin = mihomo_dir.join(mihomo_binary_name());

        // Empty cached binary must be rejected
        std::fs::write(&bin, b"").unwrap();
        assert!(matches!(
            validate_mihomo_binary_path(&bin, None, Some(tmp.path())),
            Err(EnvShieldError::BinaryVerifyFailed(_))
        ));

        // Valid cached binary with matching sidecar passes
        let payload = b"MZ_fake_mihomo_binary_bytes";
        std::fs::write(&bin, payload).unwrap();
        let sidecar = mihomo_dir.join(format!("{}.sha256", mihomo_binary_name()));
        std::fs::write(&sidecar, crate::crypto_util::sha256_hex(payload)).unwrap();
        assert!(validate_mihomo_binary_path(&bin, None, Some(tmp.path())).is_ok());

        // Tampered cached binary fails sidecar SHA-256 check
        std::fs::write(&bin, b"MZ_tampered_bytes").unwrap();
        let err = validate_mihomo_binary_path(&bin, None, Some(tmp.path()))
            .expect_err("tampered cached binary must be rejected");
        assert!(err.to_string().contains("SHA-256"));
    }
}
