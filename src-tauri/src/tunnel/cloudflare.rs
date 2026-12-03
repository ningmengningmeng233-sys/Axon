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

    pub async fn ensure_binary(&self) -> Result<PathBuf, AppError> {
        if let Some(existing) = crate::hub::find_cloudflared_bin(Some(&self.bin_dir)) {
            return Ok(existing);
        }
        fs::create_dir_all(&self.bin_dir)?;
        let local_bin = self.bin_dir.join(CLOUDFLARED_BIN_NAME);
        if local_bin.is_file() {
            return Ok(local_bin);
        }

        // Download official cloudflared release into isolated data/bin/ (official GitHub first, then mirror fallbacks)
        let (official_url, expected_sha256_url) = official_cloudflared_release_urls();
        let candidate_urls = build_cloudflared_download_urls(official_url);
        let proxy_candidates =
            crate::tunnel::net_diag::proxy_candidates_for_url(official_url, &self.proxy_mode).await;

        let mut downloaded: Option<(Vec<u8>, reqwest::Client)> = None;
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
                            downloaded = Some((bytes.to_vec(), client));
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
        let (bytes, client) = downloaded.ok_or(AppError::Tunnel(last_err))?;

        let tmp = self.bin_dir.join(format!("{}.downloading", CLOUDFLARED_BIN_NAME));
        fs::write(&tmp, &bytes)?;

        if let Some(sha_url) = expected_sha256_url {
            if let Ok(r) = client.get(sha_url).send().await {
                if let Ok(text) = r.text().await {
                    if let Some(expected) = parse_sha256_for_asset(&text, official_url) {
                        if let Err(err) = Self::verify_sha256(&tmp, &expected) {
                            let _ = fs::remove_file(&tmp);
                            return Err(err);
                        }
                    }
                }
            }
        }

        #[cfg(target_os = "macos")]
        {
            // macOS release ships as `.tgz`; extract the binary before placing at local_bin
            let tar_out = Command::new("tar")
                .args([
                    "-xzf",
                    &tmp.to_string_lossy(),
                    "-C",
                    &self.bin_dir.to_string_lossy(),
                ])
                .output();
            let _ = fs::remove_file(&tmp);
            if !tar_out.is_ok_and(|o| o.status.success()) || !local_bin.is_file() {
                return Err(AppError::Tunnel("解压 macOS cloudflared 压缩包失败".into()));
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            #[cfg(windows)]
            {
                let tmp_check = tmp.clone();
                let sig_ok = tokio::task::spawn_blocking(move || {
                    let p_str = tmp_check.display().to_string().replace('\'', "''");
                    let script = format!(
                        "$s=Get-AuthenticodeSignature -LiteralPath '{}'; if($s.Status -eq 'Valid' -and $s.SignerCertificate.Subject -match 'Cloudflare'){{'OK'}}else{{$s.Status}}",
                        p_str
                    );
                    crate::hub::exec::run_cmd_timeout(
                        Path::new("powershell"),
                        &["-NoProfile", "-Command", &script],
                        Duration::from_secs(12),
                    )
                    .map(|o| o.trim() == "OK")
                })
                .await
                .map_err(|e| AppError::Tunnel(e.to_string()))?;
                if !matches!(sig_ok, Ok(true)) {
                    let _ = fs::remove_file(&tmp);
                    return Err(AppError::Security(
                        "安全校验失败：cloudflared.exe 缺少有效 Cloudflare 官方签名，已丢弃文件"
                            .into(),
                    ));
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
                        "cloudflared Named Tunnel exited immediately ({}): 请检查 Cloudflare Tunnel Token 是否正确",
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

fn official_cloudflared_release_urls() -> (&'static str, Option<&'static str>) {
    #[cfg(all(windows, target_arch = "x86_64"))]
    {
        (
            "https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-windows-amd64.exe",
            None,
        )
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        (
            "https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-darwin-arm64.tgz",
            None,
        )
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        (
            "https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-darwin-amd64.tgz",
            None,
        )
    }
    #[cfg(not(any(
        all(windows, target_arch = "x86_64"),
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64")
    )))]
    {
        (
            "https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-linux-amd64",
            None,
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

fn parse_sha256_for_asset(manifest: &str, asset_url: &str) -> Option<String> {
    let filename = asset_url.rsplit('/').next()?;
    for line in manifest.lines() {
        if line.contains(filename) {
            if let Some(hex_tok) = line.split_whitespace().next() {
                if hex_tok.len() == 64 && hex_tok.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Some(hex_tok.to_string());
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
        let urls = build_cloudflared_download_urls(
            "https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-windows-amd64.exe",
        );
        assert!(urls[0].starts_with("https://github.com/cloudflare/cloudflared/"));
        assert!(urls.len() >= 2);
        assert!(!is_valid_cloudflared_binary(b"<html>502 Bad Gateway</html>"));
        assert!(!is_valid_cloudflared_binary(b"MZtiny"));
    }
}
