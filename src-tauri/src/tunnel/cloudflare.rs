use crate::config::ProxyMode;
use crate::platform::{ManagedChild, PlatformDriver};
use crate::tunnel::TunnelProvider;
use crate::AppError;
use async_trait::async_trait;
use regex::Regex;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

#[cfg(windows)]
const CLOUDFLARED_BIN_NAME: &str = "cloudflared.exe";
#[cfg(not(windows))]
const CLOUDFLARED_BIN_NAME: &str = "cloudflared";

pub struct CloudflareProvider {
    bin_dir: PathBuf,
    named_token: Option<String>,
    named_public_url: Option<String>,
    proxy_mode: ProxyMode,
    driver: Arc<dyn PlatformDriver>,
    child: Option<ManagedChild>,
}

impl CloudflareProvider {
    pub fn new(
        bin_dir: PathBuf,
        named_token: Option<String>,
        named_public_url: Option<String>,
        proxy_mode: ProxyMode,
        driver: Arc<dyn PlatformDriver>,
    ) -> Self {
        Self {
            bin_dir,
            named_token: named_token.filter(|s| !s.trim().is_empty()),
            named_public_url: named_public_url.filter(|s| !s.trim().is_empty()),
            proxy_mode,
            driver,
            child: None,
        }
    }

    /// Uses `--protocol auto` so cloudflared negotiates QUIC when available and seamlessly falls back
    /// to HTTP/2 inside the same tunnel process when UDP is blocked, avoiding wasted reconnects & 429s.
    pub fn build_args(port: u16, named_token: Option<&str>) -> Vec<String> {
        if let Some(tok) = named_token.map(str::trim).filter(|s| !s.is_empty()) {
            vec![
                "tunnel".into(),
                "--protocol".into(),
                "auto".into(),
                "run".into(),
                "--token".into(),
                tok.into(),
            ]
        } else {
            vec![
                "tunnel".into(),
                "--protocol".into(),
                "auto".into(),
                "--url".into(),
                format!("http://127.0.0.1:{}", port),
            ]
        }
    }

    pub fn verify_sha256(path: &Path, expected_hex: &str) -> Result<(), AppError> {
        let data = fs::read(path)?;
        let actual = hex::encode(Sha256::digest(&data));
        if actual.eq_ignore_ascii_case(expected_hex.trim()) {
            Ok(())
        } else {
            Err(AppError::Security(format!(
                "SHA-256 mismatch for {}: expected {}, got {}",
                path.display(),
                expected_hex,
                actual
            )))
        }
    }

    pub fn verify_sha256_or_cleanup(path: &Path, expected_hex: &str) -> Result<(), AppError> {
        if let Err(err) = Self::verify_sha256(path, expected_hex) {
            let _ = fs::remove_file(path);
            return Err(err);
        }
        Ok(())
    }

    pub async fn ensure_binary(&self) -> Result<PathBuf, AppError> {
        if let Some(existing) = crate::hub::find_cloudflared_bin(Some(&self.bin_dir)) {
            return Ok(existing);
        }
        fs::create_dir_all(&self.bin_dir)?;
        let local_bin = self.bin_dir.join(CLOUDFLARED_BIN_NAME);
        if local_bin.is_file() {
            return Ok(local_bin);
        }

        // Download pinned official cloudflared release into isolated data/bin/ (official GitHub first, then mirror fallbacks)
        let (official_url, pinned_sha256) = official_cloudflared_release_urls();
        let candidate_urls = build_cloudflared_download_urls(official_url);
        let proxy_candidates =
            crate::tunnel::net_diag::proxy_candidates_for_url(official_url, &self.proxy_mode).await;

        let mut downloaded: Option<Vec<u8>> = None;
        let mut last_err = String::from("download cloudflared failed");
        'outer: for dl_url in &candidate_urls {
            for px_opt in &proxy_candidates {
                let client = match crate::tunnel::net_diag::build_http_client(
                    px_opt.as_deref(),
                    Duration::from_secs(10),
                    Duration::from_secs(90),
                ) {
                    Ok(c) => c,
                    Err(e) => {
                        last_err = e.to_string();
                        continue;
                    }
                };
                match client.get(dl_url).send().await {
                    Ok(resp) if resp.status().is_success() => match resp.bytes().await {
                        Ok(bytes) if is_valid_cloudflared_binary(&bytes) => {
                            downloaded = Some(bytes.to_vec());
                            break 'outer;
                        }
                        Ok(bytes) => {
                            last_err = format!(
                                "cloudflared download invalid payload ({} bytes)",
                                bytes.len()
                            );
                        }
                        Err(e) => last_err = format!("download cloudflared failed: {}", e),
                    },
                    Ok(resp) => {
                        last_err = format!("cloudflared download HTTP {}", resp.status());
                    }
                    Err(e) => {
                        last_err = format!("download cloudflared failed: {}", e);
                    }
                }
            }
        }
        let bytes = downloaded.ok_or(AppError::Tunnel(last_err))?;

        let tmp = self.bin_dir.join(format!(
            "{}.downloading.{}",
            CLOUDFLARED_BIN_NAME,
            uuid::Uuid::new_v4().simple()
        ));
        fs::write(&tmp, &bytes)?;

        // Fail-closed SHA-256 verification before any extraction or promotion (protects official & mirrors alike)
        Self::verify_sha256_or_cleanup(&tmp, pinned_sha256)?;

        #[cfg(target_os = "macos")]
        {
            // macOS release ships as `.tgz`; extract into an isolated staging dir and verify codesign identity before promote
            let stage_dir = self
                .bin_dir
                .join(format!(".cf_stage_{}", uuid::Uuid::new_v4().simple()));
            fs::create_dir_all(&stage_dir)?;
            let tar_out = Command::new("tar")
                .args([
                    "-xzf",
                    &tmp.to_string_lossy(),
                    "-C",
                    &stage_dir.to_string_lossy(),
                ])
                .output();
            let _ = fs::remove_file(&tmp);
            let staged_bin = stage_dir.join(CLOUDFLARED_BIN_NAME);
            if !tar_out.is_ok_and(|o| o.status.success()) || !staged_bin.is_file() {
                let _ = fs::remove_dir_all(&stage_dir);
                return Err(AppError::Tunnel("解压 macOS cloudflared 压缩包失败".into()));
            }
            let staged_check = staged_bin.clone();
            let sig_res = tokio::task::spawn_blocking(move || -> Result<(), String> {
                let p = staged_check.to_string_lossy().to_string();
                let verify = Command::new("/usr/bin/codesign")
                    .args(["--verify", "--deep", "--strict", &p])
                    .output()
                    .map_err(|e| format!("codesign verify failed to spawn: {}", e))?;
                if !verify.status.success() {
                    return Err(format!(
                        "codesign --verify failed: {}",
                        String::from_utf8_lossy(&verify.stderr)
                    ));
                }
                let dv = Command::new("/usr/bin/codesign")
                    .args(["-dv", "--verbose=2", &p])
                    .output()
                    .map_err(|e| format!("codesign -dv failed to spawn: {}", e))?;
                let info = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&dv.stdout),
                    String::from_utf8_lossy(&dv.stderr)
                );
                if !dv.status.success()
                    || !crate::platform::codesign_output_matches_vendor(&info, "Cloudflare")
                {
                    return Err("macOS codesign signer is not Cloudflare".into());
                }
                Ok(())
            })
            .await
            .map_err(|e| AppError::Tunnel(e.to_string()))?;
            if let Err(reason) = sig_res {
                let _ = fs::remove_dir_all(&stage_dir);
                return Err(AppError::Security(format!(
                    "安全校验失败：备用线路组件未通过官方签名校验，已删除临时文件\n[技术详情] macOS cloudflared codesign failed: {}",
                    reason
                )));
            }
            if let Err(e) = fs::rename(&staged_bin, &local_bin) {
                let _ = fs::remove_dir_all(&stage_dir);
                return Err(e.into());
            }
            let _ = fs::remove_dir_all(&stage_dir);
        }
        #[cfg(not(target_os = "macos"))]
        {
            #[cfg(windows)]
            {
                let tmp_check = tmp.clone();
                let sig_res = tokio::task::spawn_blocking(move || {
                    crate::platform::win::verify_pe_authenticode(&tmp_check, "Cloudflare")
                })
                .await
                .map_err(|e| AppError::Tunnel(e.to_string()))?;
                if let Err(reason) = sig_res {
                    let _ = fs::remove_file(&tmp);
                    return Err(AppError::Security(format!(
                        "安全校验失败：备用线路组件未通过官方签名校验，已丢弃文件\n[技术详情] cloudflared.exe Authenticode failed: {}",
                        reason
                    )));
                }
            }
            fs::rename(&tmp, &local_bin)?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&local_bin, fs::Permissions::from_mode(0o755));
        }
        Ok(local_bin)
    }

    fn apply_proxy_env(cmd: &mut Command, proxy_opt: Option<&str>) {
        for key in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
        ] {
            cmd.env_remove(key);
        }
        if let Some(px) = proxy_opt {
            cmd.env("HTTP_PROXY", px)
                .env("HTTPS_PROXY", px)
                .env("ALL_PROXY", px);
        }
    }

    async fn spawn_quick_tunnel_once(
        &mut self,
        bin: &Path,
        args: &[String],
        proxy_opt: Option<&str>,
        timeout: Duration,
    ) -> Result<String, AppError> {
        let _ = self.disconnect().await;
        let mut cmd = Command::new(bin);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        Self::apply_proxy_env(&mut cmd, proxy_opt);

        let mut managed = self.driver.spawn_managed_command(&mut cmd)?;
        let stderr = managed
            .take_stderr()
            .ok_or_else(|| AppError::Tunnel("failed to capture cloudflared stderr".into()))?;

        let (url_tx, url_rx) = tokio::sync::oneshot::channel::<Result<String, String>>();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel::<()>();
        std::thread::spawn(move || {
            static URL_RE: OnceLock<Regex> = OnceLock::new();
            let re = URL_RE.get_or_init(|| {
                Regex::new(r"https://[a-zA-Z0-9-]+\.trycloudflare\.com").unwrap()
            });
            let reader = BufReader::new(stderr);
            let mut url_tx_opt = Some(url_tx);
            let mut ready_tx_opt = Some(ready_tx);
            let mut last_lines = Vec::new();
            for line in reader.lines().map_while(Result::ok) {
                if let Some(m) = re.find(&line) {
                    if let Some(sender) = url_tx_opt.take() {
                        let _ = sender.send(Ok(m.as_str().to_string()));
                    }
                }
                if line.contains("Registered tunnel connection") {
                    if let Some(sender) = ready_tx_opt.take() {
                        let _ = sender.send(());
                    }
                }
                if last_lines.len() >= 10 {
                    last_lines.remove(0);
                }
                last_lines.push(line);
            }
            if let Some(sender) = url_tx_opt.take() {
                let _ = sender.send(Err(format!(
                    "cloudflared exited before emitting trycloudflare.com URL: {}",
                    last_lines.join(" | ")
                )));
            }
        });

        self.child = Some(managed);
        match tokio::time::timeout(timeout, url_rx).await {
            Ok(Ok(Ok(url))) => {
                // 等待边缘节点完成首次注册（最多 6 秒，一旦注册完成毫秒级返回），消除刚上线时的 530 与重连抖动
                let _ = tokio::time::timeout(Duration::from_secs(6), ready_rx).await;
                Ok(url)
            }
            Ok(Ok(Err(msg))) => {
                let _ = self.disconnect().await;
                Err(AppError::Tunnel(msg))
            }
            Ok(Err(_)) => {
                let _ = self.disconnect().await;
                Err(AppError::Tunnel(
                    "cloudflared stderr reader terminated unexpectedly".into(),
                ))
            }
            Err(_) => {
                let _ = self.disconnect().await;
                Err(AppError::Tunnel(
                    "timed out waiting for Cloudflare Quick Tunnel URL".into(),
                ))
            }
        }
    }
}

#[async_trait]
impl TunnelProvider for CloudflareProvider {
    async fn connect(&mut self, local_port: u16) -> Result<String, AppError> {
        let _ = self.disconnect().await;

        // Validate Named Tunnel public URL BEFORE spawning cloudflared so we never spawn an orphan process.
        let named_url_opt = if self.named_token.is_some() {
            let raw = self.named_public_url.clone().ok_or_else(|| {
                AppError::Tunnel(
                    "Named Cloudflare Tunnel requires a configured public URL for /health probing"
                        .into(),
                )
            })?;
            let trimmed = raw.trim().trim_end_matches('/');
            let normalized = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
                trimmed.to_string()
            } else {
                format!("https://{}", trimmed)
            };
            Some(normalized)
        } else {
            None
        };

        let bin = self.ensure_binary().await?;
        let args = Self::build_args(local_port, self.named_token.as_deref());
        let resolved_proxy =
            crate::tunnel::net_diag::resolve_proxy_url_async(&self.proxy_mode).await;

        if let Some(public_url) = named_url_opt {
            let mut cmd = Command::new(&bin);
            // Never pipe stdout/stderr in Named mode to avoid Windows 4KB pipe buffer deadlock.
            cmd.args(&args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            Self::apply_proxy_env(&mut cmd, resolved_proxy.as_deref());
            let managed = self.driver.spawn_managed_command(&mut cmd)?;
            self.child = Some(managed);
            tokio::time::sleep(Duration::from_secs(2)).await;
            if let Some(ref mut ch) = self.child {
                if let Ok(Some(status)) = ch.try_wait() {
                    let _ = self.disconnect().await;
                    return Err(AppError::Tunnel(format!(
                        "固定域名模式启动失败，请检查备用线路连接密码是否正确\n[技术详情] cloudflared Named Tunnel exited immediately ({})",
                        status
                    )));
                }
            }
            return Ok(public_url);
        }

        // Quick Tunnel: cloudflared 的 HTTP/2 边缘隧道走直连/TUN 最稳（避免与本地 HTTP 代理产生分裂路由/530），
        // Auto/System 下优先清代理直连，仅直连拿不到网址时再回退系统代理。
        let attempts: Vec<Option<String>> = match self.proxy_mode {
            ProxyMode::Direct => vec![None],
            ProxyMode::Custom(_) => vec![resolved_proxy],
            ProxyMode::Auto | ProxyMode::System => {
                if let Some(px) = resolved_proxy {
                    vec![None, Some(px)]
                } else {
                    vec![None]
                }
            }
        };

        let mut last_err = AppError::Tunnel("Cloudflare Quick Tunnel connect failed".into());
        let per_attempt = if attempts.len() > 1 {
            Duration::from_secs(16)
        } else {
            Duration::from_secs(28)
        };
        for px_opt in attempts {
            match self
                .spawn_quick_tunnel_once(&bin, &args, px_opt.as_deref(), per_attempt)
                .await
            {
                Ok(url) => return Ok(url),
                Err(e) => {
                    let lower = e.to_string().to_ascii_lowercase();
                    last_err = e;
                    // Stop immediately on Cloudflare 429 rate-limit instead of hammering a 2nd attempt
                    if lower.contains("status 429") || lower.contains("tunnelstore request failed") {
                        break;
                    }
                }
            }
        }
        Err(last_err)
    }

    async fn disconnect(&mut self) -> Result<(), AppError> {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill_tree();
        }
        Ok(())
    }
}

fn official_cloudflared_release_urls() -> (&'static str, &'static str) {
    #[cfg(all(windows, target_arch = "x86_64"))]
    {
        (
            "https://github.com/cloudflare/cloudflared/releases/download/2026.12.0/cloudflared-windows-amd64.exe",
            "d0e5ea55d46d0d28e5b55029f5a960b08751594634eb75e43652aeeb0082bcba",
        )
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        (
            "https://github.com/cloudflare/cloudflared/releases/download/2026.12.0/cloudflared-darwin-arm64.tgz",
            "898c3fbb9660b56c1badc03e9cb978e9c503c206dc9ce611126da681de726d60",
        )
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        (
            "https://github.com/cloudflare/cloudflared/releases/download/2026.12.0/cloudflared-darwin-amd64.tgz",
            "09d1bf18ac1659e14d008e4111be2e312b0227173ace39f96219c8e1fa3bf5a7",
        )
    }
    #[cfg(not(any(
        all(windows, target_arch = "x86_64"),
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64")
    )))]
    {
        (
            "https://github.com/cloudflare/cloudflared/releases/download/2026.12.0/cloudflared-linux-amd64",
            "55a73f40dfac9bee4a3bde83d8e8ff9364ba35816c4921adca949dc4fb9ba3ef",
        )
    }
}

fn build_cloudflared_download_urls(official_url: &str) -> Vec<String> {
    vec![
        official_url.to_string(),
        format!("https://gh-proxy.org/{}", official_url),
        format!("https://ghfast.top/{}", official_url),
    ]
}

fn is_valid_cloudflared_binary(bytes: &[u8]) -> bool {
    // Reject HTML error pages / captive portals / truncated downloads (< 5 MB)
    if bytes.len() < 5 * 1024 * 1024 {
        return false;
    }
    #[cfg(windows)]
    {
        bytes.starts_with(b"MZ")
    }
    #[cfg(target_os = "macos")]
    {
        bytes.starts_with(&[0x1f, 0x8b]) || bytes.starts_with(&[0xcf, 0xfa, 0xed, 0xfe])
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        bytes.starts_with(b"\x7fELF")
    }
}

pub fn parse_sha256_for_asset(manifest: &str, asset_url: &str) -> Option<String> {
    let filename = asset_url.rsplit('/').next()?;
    for line in manifest.lines() {
        if line.contains(filename) {
            if let Some(hex_tok) = line.split_whitespace().next() {
                if hex_tok.len() == 64 && hex_tok.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Some(hex_tok.to_ascii_lowercase());
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloudflared_download_urls_prioritize_official_and_validate_binary_magic() {
        let (official, sha) = official_cloudflared_release_urls();
        assert!(official.contains("/releases/download/2026.12.0/"));
        assert_eq!(sha.len(), 64);
        assert!(sha.chars().all(|c| c.is_ascii_hexdigit()));

        let urls = build_cloudflared_download_urls(official);
        assert!(urls[0].starts_with("https://github.com/cloudflare/cloudflared/releases/download/2026.12.0/"));
        assert!(urls.len() >= 2);
        assert!(urls[1].contains("2026.12.0"));
        assert!(!is_valid_cloudflared_binary(b"<html>502 Bad Gateway</html>"));
        assert!(!is_valid_cloudflared_binary(b"MZtiny"));
    }

    #[test]
    fn verify_sha256_or_cleanup_deletes_mismatched_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let tmp = dir.path().join("cloudflared.downloading");
        std::fs::write(&tmp, b"tampered-mirror-binary").unwrap();
        let err = CloudflareProvider::verify_sha256_or_cleanup(
            &tmp,
            "0000000000000000000000000000000000000000000000000000000000000000",
        );
        assert!(matches!(err, Err(AppError::Security(_))));
        assert!(!tmp.exists(), "mismatched temp file must be deleted");

        let ok_file = dir.path().join("cloudflared.ok");
        std::fs::write(&ok_file, b"abc").unwrap();
        let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        CloudflareProvider::verify_sha256_or_cleanup(&ok_file, expected).unwrap();
        assert!(ok_file.exists());
    }

    #[test]
    fn parse_sha256_for_asset_validates_hex_and_filename() {
        let manifest = concat!(
            "D0E5EA55D46D0D28E5B55029F5A960B08751594634EB75E43652AEEB0082BCBA  cloudflared-windows-amd64.exe\n",
            "shorthex cloudflared-linux-amd64\n"
        );
        assert_eq!(
            parse_sha256_for_asset(manifest, "https://github.com/cloudflare/cloudflared/releases/download/2026.12.0/cloudflared-windows-amd64.exe").as_deref(),
            Some("d0e5ea55d46d0d28e5b55029f5a960b08751594634eb75e43652aeeb0082bcba")
        );
        assert_eq!(
            parse_sha256_for_asset(manifest, "https://example.com/cloudflared-linux-amd64"),
            None
        );
    }
}
