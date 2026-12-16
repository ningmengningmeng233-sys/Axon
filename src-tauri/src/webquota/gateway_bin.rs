use crate::monitor::tokscale::download_verified_binary;
use std::path::{Path, PathBuf};

pub fn gateway_binary_name() -> &'static str {
    if cfg!(windows) {
        "gemini-web2api-go.exe"
    } else {
        "gemini-web2api-go"
    }
}

/// Pinned MIT release assets for `zexadev/gemini-web2api-go` (`v4.34.1`).
pub fn gateway_release_asset_for(
    os: &str,
    arch: &str,
) -> Option<(&'static str, &'static str, &'static str)> {
    const TAG: &str = "v4.34.1";
    match (os, arch) {
        ("windows", "x86_64") => Some((
            TAG,
            "gemini-web2api-go_v4.34.1_windows_amd64.exe",
            "4bffb4a0a8cca4d99a57e1dc518dda2440f75c1dd1a342fe49219869a3730602",
        )),
        ("windows", "aarch64") => Some((
            TAG,
            "gemini-web2api-go_v4.34.1_windows_arm64.exe",
            "0286ec8e4791034be23bedd67b1007664ea3134871ed10f4f4509075c17bf9fa",
        )),
        ("macos", "aarch64") => Some((
            TAG,
            "gemini-web2api-go_v4.34.1_darwin_arm64",
            "28d3f47d3d1241efc35221d235595c0f22a7e4cd1875161181c85a85a2543aab",
        )),
        ("macos", "x86_64") => Some((
            TAG,
            "gemini-web2api-go_v4.34.1_darwin_amd64",
            "043c201082eef8b1f363f42b8f3f6e18438def652377f0ee5636e7aa456b228e",
        )),
        ("linux", "x86_64") => Some((
            TAG,
            "gemini-web2api-go_v4.34.1_linux_amd64",
            "256bf327f83737294856275b3fbb6f3dcfa92d5e47cd3f80160a7aa9f4b62c04",
        )),
        ("linux", "aarch64") => Some((
            TAG,
            "gemini-web2api-go_v4.34.1_linux_arm64",
            "07571510fb7e46e4ccc71d7a45b6ba224baa8043a8995490870a1ae38fb61c4c",
        )),
        _ => None,
    }
}

/// Pinned MIT release assets for `zexadev/gemini-web2api-go` (`v4.34.1`).
pub fn gateway_release_asset() -> Option<(&'static str, &'static str, &'static str)> {
    gateway_release_asset_for(std::env::consts::OS, std::env::consts::ARCH)
}

fn is_regular_non_symlink_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .map(|m| !m.file_type().is_symlink() && m.file_type().is_file())
        .unwrap_or(false)
}

/// Locates `gemini-web2api-go` in:
/// 1. `<exe_dir>/bin/<binary>`
/// 2. `<data_dir>/bin/<binary>`
/// 3. `$PATH`
pub fn locate_gateway_binary(exe_dir: Option<&Path>, data_dir: Option<&Path>) -> Option<PathBuf> {
    let bin_name = gateway_binary_name();

    if let Some(dir) = exe_dir {
        let in_bin = dir.join("bin").join(bin_name);
        if is_regular_non_symlink_file(&in_bin) {
            return Some(in_bin);
        }
    }

    if let Some(dir) = data_dir {
        let in_data_bin = dir.join("bin").join(bin_name);
        if is_regular_non_symlink_file(&in_data_bin) {
            return Some(in_data_bin);
        }
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(bin_name);
            if is_regular_non_symlink_file(&candidate) {
                return Some(candidate);
            }
        }
    }

    None
}

/// Ensures `gemini-web2api-go` is available locally: returns an existing binary
/// or downloads & SHA-256 verifies the pinned v4.34.1 release into `<data_dir>/bin/`.
pub async fn ensure_gateway_binary(
    exe_dir: Option<&Path>,
    data_dir: Option<&Path>,
    proxy_url: Option<&str>,
) -> Result<PathBuf, String> {
    if let Some(found) = locate_gateway_binary(exe_dir, data_dir) {
        return validate_gateway_binary_path(&found, exe_dir, data_dir);
    }

    let Some(data_root) = data_dir else {
        return Err("缺少数据目录，无法自动下载网页额度网关".into());
    };
    let Some((tag, asset, expected_sha256)) = gateway_release_asset() else {
        return Err("当前平台暂无预编译网页额度网关".into());
    };

    let dest = data_root.join("bin").join(gateway_binary_name());
    if dest.exists() {
        return validate_gateway_binary_path(&dest, exe_dir, data_dir);
    }

    let url = format!(
        "https://github.com/zexadev/gemini-web2api-go/releases/download/{}/{}",
        tag, asset
    );
    let downloaded = download_verified_binary(&url, expected_sha256, &dest, proxy_url).await?;
    validate_gateway_binary_path(&downloaded, exe_dir, data_dir)
}

/// Validates that a gateway binary path is a non-symlink regular file residing inside
/// `<exe_dir>/bin/<binary>`, `<data_dir>/bin/<binary>`, or an explicit `<PATH_DIR>/<binary>`.
pub fn validate_gateway_binary_path(
    bin: &Path,
    exe_dir: Option<&Path>,
    data_dir: Option<&Path>,
) -> Result<PathBuf, String> {
    let meta = std::fs::symlink_metadata(bin)
        .map_err(|e| format!("无法读取网关可执行文件元数据 ({}): {}", bin.display(), e))?;
    if meta.file_type().is_symlink() {
        return Err("安全策略拒绝符号链接形式的网关可执行文件".to_string());
    }
    if !meta.file_type().is_file() {
        return Err(format!(
            "安全策略拒绝非普通文件形式的网关路径（禁止目录/特殊文件）: {}",
            bin.display()
        ));
    }
    let canon_bin = std::fs::canonicalize(bin)
        .map_err(|e| format!("无法规范化网关可执行文件路径: {}", e))?;
    let bin_name = gateway_binary_name();
    let mut allowed = Vec::new();
    if let Some(dir) = exe_dir {
        allowed.push(dir.join("bin").join(bin_name));
    }
    if let Some(dir) = data_dir {
        allowed.push(dir.join("bin").join(bin_name));
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            allowed.push(dir.join(bin_name));
        }
    }
    for cand in allowed {
        if !is_regular_non_symlink_file(&cand) {
            continue;
        }
        if let Ok(canon_cand) = std::fs::canonicalize(&cand) {
            if canon_cand == canon_bin {
                return Ok(canon_bin);
            }
        }
    }
    Err("安全策略拒绝受信任目录之外的任意网关可执行路径".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::get, Router};

    #[tokio::test]
    async fn gateway_download_mismatch_cleans_partial_and_reports() {
        let app = Router::new().route("/bad-bin", get(|| async { b"not-the-right-binary".to_vec() }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("bin").join(gateway_binary_name());
        let part = tmp
            .path()
            .join("bin")
            .join(format!("{}.part", gateway_binary_name()));
        let wrong_sha = "0".repeat(64);
        let url = format!("http://{}/bad-bin", addr);

        let err = download_verified_binary(&url, &wrong_sha, &dest, None)
            .await
            .expect_err("checksum mismatch must fail");
        assert!(err.contains("SHA-256"), "unexpected error: {}", err);
        assert!(!dest.exists(), "destination must not exist on mismatch");
        assert!(!part.exists(), ".part file must be deleted on mismatch");
        srv.abort();
    }

    #[test]
    fn gateway_asset_table_covers_desktop_platforms() {
        let (tag, asset, sha256) = gateway_release_asset().expect("desktop platform asset");
        assert_eq!(tag, "v4.34.1");
        assert!(!asset.is_empty());
        assert_eq!(sha256.len(), 64);
        assert!(sha256
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    }

    #[test]
    fn gateway_asset_macos_arm64_and_x64() {
        let (tag_arm, asset_arm, sha_arm) =
            gateway_release_asset_for("macos", "aarch64").expect("macos arm64 asset");
        assert_eq!(tag_arm, "v4.34.1");
        assert_eq!(asset_arm, "gemini-web2api-go_v4.34.1_darwin_arm64");
        assert_eq!(sha_arm.len(), 64);
        assert!(sha_arm
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));

        let (tag_x64, asset_x64, sha_x64) =
            gateway_release_asset_for("macos", "x86_64").expect("macos x86_64 asset");
        assert_eq!(tag_x64, "v4.34.1");
        assert_eq!(asset_x64, "gemini-web2api-go_v4.34.1_darwin_amd64");
        assert_eq!(sha_x64.len(), 64);
        assert!(sha_x64
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        assert_ne!(sha_arm, sha_x64);
    }

    #[tokio::test]
    async fn tokscale_download_still_uses_shared_helper() {
        let payload = b"valid-tokscale-binary-payload-v1";
        let expected_sha = crate::crypto_util::sha256_hex(payload);
        let app = Router::new().route("/ok-bin", get(move || async move { payload.to_vec() }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("bin").join("tokscale.exe");
        let part = tmp.path().join("bin").join("tokscale.exe.part");
        let url = format!("http://{}/ok-bin", addr);

        let installed = download_verified_binary(&url, &expected_sha, &dest, None)
            .await
            .expect("matching sha256 should succeed");
        assert_eq!(installed, dest);
        assert!(dest.is_file());
        assert!(!part.exists());
        assert_eq!(std::fs::read(&dest).unwrap(), payload);
        assert!(crate::monitor::tokscale::tokscale_release_asset().is_some());
        srv.abort();
    }

    #[test]
    fn locate_gateway_binary_prefers_exe_dir_then_data_dir() {
        let exe_root = tempfile::tempdir().unwrap();
        let data_root = tempfile::tempdir().unwrap();
        let bin_name = gateway_binary_name();

        let data_bin = data_root.path().join("bin").join(bin_name);
        std::fs::create_dir_all(data_bin.parent().unwrap()).unwrap();
        std::fs::write(&data_bin, b"data-bin").unwrap();

        assert_eq!(
            locate_gateway_binary(Some(exe_root.path()), Some(data_root.path())),
            Some(data_bin.clone())
        );

        let exe_bin = exe_root.path().join("bin").join(bin_name);
        std::fs::create_dir_all(exe_bin.parent().unwrap()).unwrap();
        std::fs::write(&exe_bin, b"exe-bin").unwrap();

        assert_eq!(
            locate_gateway_binary(Some(exe_root.path()), Some(data_root.path())),
            Some(exe_bin)
        );
    }

    #[tokio::test]
    async fn gateway_download_preserves_existing_binary_on_checksum_mismatch_and_replaces_safely_on_match() {
        let new_payload = b"gateway-v4.34.1-new-binary";
        let new_sha = crate::crypto_util::sha256_hex(new_payload);
        let app = Router::new()
            .route("/bad-bin", get(|| async { b"corrupted-download".to_vec() }))
            .route("/good-bin", get(move || async move { new_payload.to_vec() }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("bin").join(gateway_binary_name());
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::write(&dest, b"gateway-v4.33.0-existing").unwrap();
        let part = tmp
            .path()
            .join("bin")
            .join(format!("{}.part", gateway_binary_name()));
        let old_bak = tmp
            .path()
            .join("bin")
            .join(format!("{}.old", gateway_binary_name()));

        // Mismatch must leave existing binary completely intact
        let bad_url = format!("http://{}/bad-bin", addr);
        let err = download_verified_binary(&bad_url, &new_sha, &dest, None)
            .await
            .expect_err("mismatch must fail");
        assert!(err.contains("SHA-256"));
        assert_eq!(std::fs::read(&dest).unwrap(), b"gateway-v4.33.0-existing");
        assert!(!part.exists());
        assert!(!old_bak.exists());

        // Matching download replaces existing binary cleanly without leaving .part or .old
        let good_url = format!("http://{}/good-bin", addr);
        let replaced = download_verified_binary(&good_url, &new_sha, &dest, None)
            .await
            .expect("valid download must replace existing");
        assert_eq!(replaced, dest);
        assert_eq!(std::fs::read(&dest).unwrap(), new_payload);
        assert!(!part.exists());
        assert!(!old_bak.exists());
        srv.abort();
    }

    #[test]
    fn gateway_binary_rollback_keeps_existing_when_final_rename_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let bin_dir = tmp.path().join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let dest = bin_dir.join(gateway_binary_name());
        let part = bin_dir.join(format!("{}.part", gateway_binary_name()));
        let old_bak = bin_dir.join(format!("{}.old", gateway_binary_name()));

        std::fs::write(&dest, b"gateway-old-v1").unwrap();
        std::fs::write(&part, b"gateway-new-v2").unwrap();

        let err = crate::monitor::tokscale::commit_staged_binary_with(&part, &dest, |_, _| {
            Err(std::io::Error::new(
                std::io::ErrorKind::Other,
                "simulated rename failure",
            ))
        })
        .unwrap_err();
        assert!(err.contains("已恢复旧版"));
        assert_eq!(std::fs::read(&dest).unwrap(), b"gateway-old-v1");
        assert!(!part.exists());
        assert!(!old_bak.exists());
    }

    #[test]
    fn validate_gateway_binary_path_enforces_trusted_regular_files_and_blocks_dirs() {
        let exe_root = tempfile::tempdir().unwrap();
        let data_root = tempfile::tempdir().unwrap();
        let untrusted_root = tempfile::tempdir().unwrap();
        let bin_name = gateway_binary_name();

        let data_bin = data_root.path().join("bin").join(bin_name);
        std::fs::create_dir_all(data_bin.parent().unwrap()).unwrap();
        std::fs::write(&data_bin, b"ok").unwrap();
        let validated = validate_gateway_binary_path(
            &data_bin,
            Some(exe_root.path()),
            Some(data_root.path()),
        )
        .expect("trusted data_dir binary must validate");
        assert_eq!(validated, std::fs::canonicalize(&data_bin).unwrap());

        // Untrusted path outside exe_dir/bin, data_dir/bin, and PATH must be rejected
        let untrusted_bin = untrusted_root.path().join(bin_name);
        std::fs::write(&untrusted_bin, b"evil").unwrap();
        let err = validate_gateway_binary_path(
            &untrusted_bin,
            Some(exe_root.path()),
            Some(data_root.path()),
        )
        .unwrap_err();
        assert!(err.contains("受信任目录之外"));

        // Directory masquerading as the binary filename inside exe_dir/bin must be rejected
        let fake_dir = exe_root.path().join("bin").join(bin_name);
        std::fs::create_dir_all(&fake_dir).unwrap();
        let dir_err = validate_gateway_binary_path(
            &fake_dir,
            Some(exe_root.path()),
            Some(data_root.path()),
        )
        .unwrap_err();
        assert!(dir_err.contains("非普通文件"));
        assert_eq!(
            locate_gateway_binary(Some(exe_root.path()), Some(data_root.path())),
            Some(data_bin)
        );
    }
}
