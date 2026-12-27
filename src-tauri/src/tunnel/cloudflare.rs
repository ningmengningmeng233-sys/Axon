use crate::config::model::normalize_cloudflare_protocol;
use crate::config::ProxyMode;
use crate::log_vault::LogVault;
use crate::platform::{ManagedChild, PlatformDriver};
use crate::tunnel::TunnelProvider;
use crate::AppError;
use async_trait::async_trait;
use regex::Regex;
use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{ChildStderr, Command, Stdio};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

#[cfg(windows)]
const CLOUDFLARED_BIN_NAME: &str = "cloudflared.exe";
#[cfg(not(windows))]
const CLOUDFLARED_BIN_NAME: &str = "cloudflared";

const NAMED_STDERR_RING_CAP: usize = 32;
const NAMED_STDERR_MAX_LINE_BYTES: usize = 512;
const NAMED_STDERR_RATE_WINDOW: Duration = Duration::from_secs(1);
const NAMED_STDERR_MAX_LOGS_PER_WINDOW: usize = 8;

pub struct CloudflareProvider {
    bin_dir: PathBuf,
    named_token: Option<String>,
    named_public_url: Option<String>,
    proxy_mode: ProxyMode,
    protocol: Option<String>,
    driver: Arc<dyn PlatformDriver>,
    child: Option<ManagedChild>,
    log_vault: Option<Arc<LogVault>>,
    named_stderr_cancel: Option<CancellationToken>,
    named_stderr_ring: Arc<std::sync::Mutex<VecDeque<String>>>,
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
            protocol: None,
            driver,
            child: None,
            log_vault: None,
            named_stderr_cancel: None,
            named_stderr_ring: Arc::new(std::sync::Mutex::new(VecDeque::with_capacity(
                NAMED_STDERR_RING_CAP,
            ))),
        }
    }

    pub fn with_log_vault(mut self, vault: Arc<LogVault>) -> Self {
        self.log_vault = Some(vault);
        self
    }

    pub fn with_protocol(mut self, protocol: Option<String>) -> Self {
        self.protocol =
            protocol.map(|p| normalize_cloudflare_protocol(Some(&p)).to_string());
        self
    }

    pub fn effective_protocol(&self) -> &'static str {
        normalize_cloudflare_protocol(self.protocol.as_deref())
    }

    pub fn recent_named_stderr(&self) -> Vec<String> {
        self.named_stderr_ring
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    /// Uses `--protocol auto` by default (cloudflared negotiates QUIC and seamlessly falls back
    /// to HTTP/2 inside the same process when UDP is blocked), or `--protocol http2` when explicitly
    /// selected by the user. Invalid protocol values safely fall back to `"auto"`.
    pub fn build_args(port: u16, named_token: Option<&str>) -> Vec<String> {
        Self::build_args_with_protocol(port, named_token, None)
    }

    pub fn build_args_with_protocol(
        port: u16,
        named_token: Option<&str>,
        protocol: Option<&str>,
    ) -> Vec<String> {
        let proto = normalize_cloudflare_protocol(protocol);
        if let Some(tok) = named_token.map(str::trim).filter(|s| !s.is_empty()) {
            vec![
                "tunnel".into(),
                "--protocol".into(),
                proto.into(),
                "run".into(),
                "--token".into(),
                tok.into(),
            ]
        } else {
            vec![
                "tunnel".into(),
                "--protocol".into(),
                proto.into(),
                "--url".into(),
                format!("http://127.0.0.1:{}", port),
            ]
        }
    }

    pub fn verify_sha256(path: &Path, expected_hex: &str) -> Result<(), AppError> {
        let data = fs::read(path)?;
        let actual = crate::crypto_util::sha256_hex(&data);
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
        if let Some(existing) = crate::infra::exec::find_cloudflared_bin(Some(&self.bin_dir)) {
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
            crate::infra::http::proxy_candidates_for_url(official_url, &self.proxy_mode).await;

        let mut downloaded: Option<Vec<u8>> = None;
        let mut last_err = String::from("download cloudflared failed");
        'outer: for dl_url in &candidate_urls {
            for px_opt in &proxy_candidates {
                let client = match crate::infra::http::build_http_client(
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
            "NO_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
            "no_proxy",
            "TUNNEL_TRANSPORT_PROTOCOL",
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
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
        let recent_lines: Arc<std::sync::Mutex<Vec<String>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let recent_lines_thread = Arc::clone(&recent_lines);
        let vault_opt = self.log_vault.clone();
        std::thread::spawn(move || {
            static URL_RE: OnceLock<Regex> = OnceLock::new();
            let re = URL_RE.get_or_init(|| {
                Regex::new(r"https://[a-zA-Z0-9-]+\.trycloudflare\.com").unwrap()
            });
            let reader = BufReader::new(stderr);
            let mut url_tx_opt = Some(url_tx);
            let mut ready_tx_opt = Some(ready_tx);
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
                if is_cloudflared_error_line(&line) {
                    if let Some(ref vault) = vault_opt {
                        let redacted = LogVault::redact(&line);
                        vault.emit_log("WARN", "cloudflared", &redacted);
                    }
                }
                let mut g = recent_lines_thread
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                if g.len() >= 10 {
                    g.remove(0);
                }
                g.push(line);
            }
            if let Some(sender) = url_tx_opt.take() {
                let tail = recent_lines_thread
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .join(" | ");
                let redacted_tail = LogVault::redact(&tail);
                if let Some(ref vault) = vault_opt {
                    vault.emit_log("ERROR", "cloudflared", &redacted_tail);
                }
                let _ = sender.send(Err(format!(
                    "cloudflared exited before emitting trycloudflare.com URL: {}",
                    redacted_tail
                )));
            }
            let _ = done_tx.send(());
        });

        self.child = Some(managed);
        match tokio::time::timeout(timeout, url_rx).await {
            Ok(Ok(Ok(url))) => {
                // 等待边缘节点完成首次注册（最多 12 秒，注册完成即毫秒级返回），
                // 注册后再留 1.2 秒让新随机域名完成权威 DNS 传播，避免代理/Clash 缓存 NXDOMAIN 导致误判掉线
                if let Ok(Ok(())) = tokio::time::timeout(Duration::from_secs(12), ready_rx).await {
                    tokio::time::sleep(Duration::from_millis(1200)).await;
                }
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
                let _ = tokio::time::timeout(Duration::from_millis(120), done_rx).await;
                let tail = recent_lines
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .join(" | ");
                let redacted_tail = LogVault::redact(&tail);
                let msg = if redacted_tail.is_empty() {
                    "timed out waiting for Cloudflare Quick Tunnel URL".to_string()
                } else {
                    if let Some(ref vault) = self.log_vault {
                        vault.emit_log("ERROR", "cloudflared", &redacted_tail);
                    }
                    format!(
                        "timed out waiting for Cloudflare Quick Tunnel URL: {}",
                        redacted_tail
                    )
                };
                Err(AppError::Tunnel(msg))
            }
        }
    }

    async fn connect_quick_tunnel_with_attempts(
        &mut self,
        bin: &Path,
        args: &[String],
        attempts: &[Option<String>],
        per_attempt: Duration,
        same_exit_fake_ip: bool,
    ) -> Result<String, AppError> {
        let mut last_err = AppError::Tunnel("Cloudflare Quick Tunnel connect failed".into());
        for (idx, px_opt) in attempts.iter().enumerate() {
            match self
                .spawn_quick_tunnel_once(bin, args, px_opt.as_deref(), per_attempt)
                .await
            {
                Ok(url) => return Ok(url),
                Err(e) => {
                    let msg = e.to_string();
                    last_err = e;
                    if !should_fallback_to_proxy_after_direct_failure_with_tun(
                        px_opt.is_none(),
                        idx + 1 < attempts.len(),
                        &msg,
                        same_exit_fake_ip,
                    ) {
                        break;
                    }
                }
            }
        }
        Err(last_err)
    }
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

fn redact_named_stderr_line(line: &str) -> String {
    static URL_SECRET_RE: OnceLock<Regex> = OnceLock::new();
    let trimmed = line.trim_end_matches(['\r', '\n']);
    let bounded = truncate_utf8_bytes(trimmed, NAMED_STDERR_MAX_LINE_BYTES);
    let base = LogVault::redact(&bounded);
    let url_re = URL_SECRET_RE.get_or_init(|| {
        Regex::new(r"(?i)([?&](?:token|secret|key|auth|sig|signature|password)=)[^&\s#]+")
            .unwrap_or_else(|_| unreachable!("static URL secret regex must compile"))
    });
    url_re.replace_all(&base, "${1}[REDACTED]").into_owned()
}

fn spawn_named_stderr_drain(
    stderr: ChildStderr,
    cancel: CancellationToken,
    ring: Arc<std::sync::Mutex<VecDeque<String>>>,
    vault: Option<Arc<LogVault>>,
) -> tokio::task::JoinHandle<()> {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<(&'static str, String)>(64);
    let ring_reader = Arc::clone(&ring);

    // Blocking pipe reader continuously drains stderr until EOF so Windows 4KB pipe buffers never deadlock,
    // even if LogVault is slow or rate-limited.
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stderr);
        let mut raw_buf: Vec<u8> = Vec::with_capacity(512);
        loop {
            raw_buf.clear();
            match reader.read_until(b'\n', &mut raw_buf) {
                Ok(0) => break,
                Ok(_) => {
                    // Bound in-memory decoding for pathological single lines without newlines.
                    let slice = if raw_buf.len() > NAMED_STDERR_MAX_LINE_BYTES * 2 {
                        &raw_buf[..NAMED_STDERR_MAX_LINE_BYTES * 2]
                    } else {
                        &raw_buf[..]
                    };
                    let decoded = String::from_utf8_lossy(slice);
                    let clean = redact_named_stderr_line(&decoded);
                    if clean.is_empty() {
                        continue;
                    }
                    {
                        let mut g = ring_reader.lock().unwrap_or_else(|p| p.into_inner());
                        if g.len() >= NAMED_STDERR_RING_CAP {
                            g.pop_front();
                        }
                        g.push_back(clean.clone());
                    }
                    if is_cloudflared_error_line(&clean) {
                        let level = if clean.to_ascii_lowercase().contains("err")
                            || clean.to_ascii_lowercase().contains("fail")
                        {
                            "ERROR"
                        } else {
                            "WARN"
                        };
                        let _ = tx.try_send((level, clean));
                    }
                }
                Err(_) => break,
            }
        }
    });

    tokio::spawn(async move {
        let mut window_start = Instant::now();
        let mut emitted_in_window: usize = 0;
        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => break,
                maybe_item = rx.recv() => {
                    let Some((level, line)) = maybe_item else {
                        break;
                    };
                    let now = Instant::now();
                    if now.duration_since(window_start) >= NAMED_STDERR_RATE_WINDOW {
                        window_start = now;
                        emitted_in_window = 0;
                    }
                    if emitted_in_window < NAMED_STDERR_MAX_LOGS_PER_WINDOW {
                        emitted_in_window += 1;
                        if let Some(ref v) = vault {
                            v.emit_log(level, "cloudflared-named", &line);
                        }
                    }
                }
            }
        }
    })
}

fn is_cloudflared_error_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains("err")
        || lower.contains("wrn")
        || lower.contains("warn")
        || lower.contains("fail")
        || lower.contains("429")
        || lower.contains("tunnelstore")
        || lower.contains("timeout")
        || lower.contains("timed out")
        || lower.contains("connection refused")
        || lower.contains("connection reset")
        || lower.contains("unexpected eof")
        || lower.contains("tls")
        || lower.contains("certificate")
        || lower.contains("unable to")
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
        let args = Self::build_args_with_protocol(
            local_port,
            self.named_token.as_deref(),
            self.protocol.as_deref(),
        );
        let resolved_proxy =
            crate::tunnel::net_diag::resolve_proxy_url_async(&self.proxy_mode).await;

        if let Some(public_url) = named_url_opt {
            self.named_stderr_ring
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clear();
            let mut cmd = Command::new(&bin);
            cmd.args(&args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped());
            Self::apply_proxy_env(&mut cmd, resolved_proxy.as_deref());
            let mut managed = self.driver.spawn_managed_command(&mut cmd)?;
            let drain_cancel = CancellationToken::new();
            if let Some(stderr) = managed.take_stderr() {
                let _ = spawn_named_stderr_drain(
                    stderr,
                    drain_cancel.clone(),
                    Arc::clone(&self.named_stderr_ring),
                    self.log_vault.clone(),
                );
            }
            self.named_stderr_cancel = Some(drain_cancel);
            self.child = Some(managed);
            tokio::time::sleep(Duration::from_secs(2)).await;
            if let Some(ref mut ch) = self.child {
                if let Ok(Some(status)) = ch.try_wait() {
                    let tail = self
                        .recent_named_stderr()
                        .into_iter()
                        .rev()
                        .take(4)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect::<Vec<_>>()
                        .join(" | ");
                    let _ = self.disconnect().await;
                    let detail = if tail.is_empty() {
                        format!("cloudflared Named Tunnel exited immediately ({})", status)
                    } else {
                        format!(
                            "cloudflared Named Tunnel exited immediately ({}): {}",
                            status, tail
                        )
                    };
                    return Err(AppError::Tunnel(format!(
                        "固定域名模式启动失败，请检查备用线路连接密码是否正确\n[技术详情] {}",
                        detail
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

        let per_attempt = Duration::from_secs(28);
        let same_exit_fake_ip = if attempts.len() > 1 {
            detect_trycloudflare_fake_ip().await
        } else {
            false
        };
        self.connect_quick_tunnel_with_attempts(
            &bin,
            &args,
            &attempts,
            per_attempt,
            same_exit_fake_ip,
        )
        .await
    }

    async fn disconnect(&mut self) -> Result<(), AppError> {
        if let Some(cancel) = self.named_stderr_cancel.take() {
            cancel.cancel();
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.kill_tree();
        }
        Ok(())
    }
}

pub const CLOUDFLARED_PINNED_TAG: &str = "2026.12.2";

pub(crate) fn official_cloudflared_release_urls() -> (&'static str, &'static str) {
    #[cfg(all(windows, target_arch = "x86_64"))]
    {
        (
            "https://github.com/cloudflare/cloudflared/releases/download/2026.12.2/cloudflared-windows-amd64.exe",
            "6957105acaf646bd45a85f651057bde93738a7124dc41d6324f8abfe530a7264",
        )
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        (
            "https://github.com/cloudflare/cloudflared/releases/download/2026.12.2/cloudflared-darwin-arm64.tgz",
            "9a01239dc2fbdb1af4b7ea7230db612069ae2e6a2ca4466ee70e18b04b7156e3",
        )
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        (
            "https://github.com/cloudflare/cloudflared/releases/download/2026.12.2/cloudflared-darwin-amd64.tgz",
            "f64432dc7b116f78f70853900cc2bb2fd8bc2d9b38acd704b23dcdce2cacfa97",
        )
    }
    #[cfg(not(any(
        all(windows, target_arch = "x86_64"),
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64")
    )))]
    {
        (
            "https://github.com/cloudflare/cloudflared/releases/download/2026.12.2/cloudflared-linux-amd64",
            "758796d8fdea3c095a6899865e50a7a80b99d12d63a6e0e881ac14dcb1da51c2",
        )
    }
}

pub(crate) fn build_cloudflared_download_urls(official_url: &str) -> Vec<String> {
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

async fn detect_trycloudflare_fake_ip() -> bool {
    let lookup = tokio::time::timeout(
        Duration::from_millis(600),
        tokio::net::lookup_host(("api.trycloudflare.com", 443)),
    )
    .await;
    match lookup {
        Ok(Ok(addrs)) => addrs
            .take(4)
            .any(|sa| crate::tunnel::net_diag::is_fake_ip_198_18(sa.ip())),
        _ => false,
    }
}

pub fn should_fallback_to_proxy_after_direct_failure(
    was_direct: bool,
    has_fallback_attempt: bool,
    err_msg: &str,
) -> bool {
    should_fallback_to_proxy_after_direct_failure_with_tun(
        was_direct,
        has_fallback_attempt,
        err_msg,
        false,
    )
}

pub fn should_fallback_to_proxy_after_direct_failure_with_tun(
    was_direct: bool,
    has_fallback_attempt: bool,
    err_msg: &str,
    same_exit_fake_ip: bool,
) -> bool {
    if !was_direct || !has_fallback_attempt {
        return false;
    }
    let lower = err_msg.to_ascii_lowercase();
    if lower.contains("named tunnel exited immediately") {
        return false;
    }
    if same_exit_fake_ip
        && (lower.contains("status 429") || lower.contains("429 too many requests"))
    {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_fallback_to_proxy_after_direct_failure_allows_one_proxy_retry() {
        assert!(should_fallback_to_proxy_after_direct_failure(
            true,
            true,
            "cloudflared exited: failed to request quick Tunnel: status 429 Too Many Requests"
        ));
        assert!(should_fallback_to_proxy_after_direct_failure(
            true,
            true,
            "cloudflared exited: tunnelstore request failed: dial tcp timeout"
        ));
        assert!(!should_fallback_to_proxy_after_direct_failure(
            false,
            false,
            "status 429 Too Many Requests"
        ));
        assert!(!should_fallback_to_proxy_after_direct_failure_with_tun(
            true,
            true,
            "cloudflared exited: failed to request quick Tunnel: status 429 Too Many Requests",
            true
        ));
        assert!(should_fallback_to_proxy_after_direct_failure_with_tun(
            true,
            true,
            "cloudflared exited: tunnelstore request failed: dial tcp timeout",
            true
        ));
        assert!(!should_fallback_to_proxy_after_direct_failure(
            true,
            false,
            "tunnelstore request failed: dial tcp timeout"
        ));
    }

    #[tokio::test]
    async fn quick_tunnel_logs_redacted_stderr_and_includes_last_lines_on_timeout() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct ScriptedDriver {
            calls: AtomicUsize,
        }
        impl PlatformDriver for ScriptedDriver {
            fn spawn_managed_command(&self, _cmd: &mut Command) -> Result<ManagedChild, AppError> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                #[cfg(windows)]
                let child = Command::new("cmd")
                    .args([
                        "/C",
                        "echo ERR tunnelstore request failed --token cf_secret_leak_999 1>&2 & ping -n 4 127.0.0.1 >nul 2>nul",
                    ])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .spawn()
                    .map_err(|e| AppError::Tunnel(e.to_string()))?;
                #[cfg(not(windows))]
                let child = Command::new("sh")
                    .args([
                        "-c",
                        "echo 'ERR tunnelstore request failed --token cf_secret_leak_999' >&2; sleep 3",
                    ])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .spawn()
                    .map_err(|e| AppError::Tunnel(e.to_string()))?;

                Ok(ManagedChild {
                    child,
                    #[cfg(windows)]
                    job: None,
                    #[cfg(unix)]
                    pgid: None,
                    killed: false,
                })
            }
            fn is_fullscreen_active(&self, _: Option<isize>) -> bool { false }
            fn set_capture_stealth(&self, _: &tauri::WebviewWindow, _: bool) -> Result<(), AppError> { Ok(()) }
            fn set_no_activate(&self, _: &tauri::WebviewWindow, _: bool) -> Result<(), AppError> { Ok(()) }
            fn apply_window_vibrancy(&self, _: &tauri::WebviewWindow) -> Result<(), AppError> { Ok(()) }
            fn register_power_resume(&self, _: Arc<dyn Fn() + Send + Sync>) -> Result<(), AppError> { Ok(()) }
        }

        let dir = tempfile::tempdir().unwrap();
        let vault = Arc::new(LogVault::new(&dir.path().join("logs"), 50).unwrap());
        let mut prov = CloudflareProvider::new(
            dir.path().to_path_buf(),
            None,
            None,
            ProxyMode::Direct,
            Arc::new(ScriptedDriver {
                calls: AtomicUsize::new(0),
            }),
        )
        .with_log_vault(Arc::clone(&vault));

        let fake_bin = dir.path().join(CLOUDFLARED_BIN_NAME);
        let args = CloudflareProvider::build_args(3927, None);
        let err = prov
            .spawn_quick_tunnel_once(&fake_bin, &args, None, Duration::from_millis(1200))
            .await
            .expect_err("must time out before trycloudflare URL");
        let msg = err.to_string();
        assert!(
            msg.contains("tunnelstore request failed"),
            "timeout error must carry last_lines, got: {}",
            msg
        );
        assert!(
            !msg.contains("cf_secret_leak_999"),
            "timeout error must redact secret tokens, got: {}",
            msg
        );

        let logs = vault.recent_logs();
        assert!(
            logs.iter().any(|l| l.contains("tunnelstore request failed")),
            "LogVault must record cloudflared stderr error lines, got: {:?}",
            logs
        );
        assert!(
            logs.iter().all(|l| !l.contains("cf_secret_leak_999")),
            "LogVault must redact secret tokens, got: {:?}",
            logs
        );
    }

    #[tokio::test]
    async fn connect_quick_tunnel_with_attempts_retries_proxy_once_after_429_or_tunnelstore() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct FallbackDriver {
            calls: AtomicUsize,
            second_succeeds: bool,
        }
        impl PlatformDriver for FallbackDriver {
            fn spawn_managed_command(&self, cmd: &mut Command) -> Result<ManagedChild, AppError> {
                let idx = self.calls.fetch_add(1, Ordering::SeqCst);
                let has_proxy = cmd
                    .get_envs()
                    .any(|(k, v)| k == "HTTPS_PROXY" && v.is_some());
                let line = if idx == 0 {
                    assert!(!has_proxy, "attempt 0 must run direct without proxy env");
                    "ERR failed to request quick Tunnel: status 429 Too Many Requests"
                } else if self.second_succeeds {
                    assert!(has_proxy, "attempt 1 must run with fallback proxy env");
                    "INF https://demo-fallback-ok.trycloudflare.com"
                } else {
                    assert!(has_proxy, "attempt 1 must run with fallback proxy env");
                    "ERR tunnelstore request failed: dial tcp timeout"
                };

                #[cfg(windows)]
                let child = Command::new("cmd")
                    .args(["/C", &format!("echo {} 1>&2", line)])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .spawn()
                    .map_err(|e| AppError::Tunnel(e.to_string()))?;
                #[cfg(not(windows))]
                let child = Command::new("sh")
                    .args(["-c", &format!("echo '{}' >&2", line)])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .spawn()
                    .map_err(|e| AppError::Tunnel(e.to_string()))?;

                Ok(ManagedChild {
                    child,
                    #[cfg(windows)]
                    job: None,
                    #[cfg(unix)]
                    pgid: None,
                    killed: false,
                })
            }
            fn is_fullscreen_active(&self, _: Option<isize>) -> bool { false }
            fn set_capture_stealth(&self, _: &tauri::WebviewWindow, _: bool) -> Result<(), AppError> { Ok(()) }
            fn set_no_activate(&self, _: &tauri::WebviewWindow, _: bool) -> Result<(), AppError> { Ok(()) }
            fn apply_window_vibrancy(&self, _: &tauri::WebviewWindow) -> Result<(), AppError> { Ok(()) }
            fn register_power_resume(&self, _: Arc<dyn Fn() + Send + Sync>) -> Result<(), AppError> { Ok(()) }
        }

        let dir = tempfile::tempdir().unwrap();
        let fake_bin = dir.path().join(CLOUDFLARED_BIN_NAME);
        let args = CloudflareProvider::build_args(3927, None);
        let attempts = vec![None, Some("http://127.0.0.1:7897".to_string())];

        let driver_ok = Arc::new(FallbackDriver {
            calls: AtomicUsize::new(0),
            second_succeeds: true,
        });
        let mut prov_ok = CloudflareProvider::new(
            dir.path().to_path_buf(),
            None,
            None,
            ProxyMode::Auto,
            driver_ok.clone(),
        );
        let url = prov_ok
            .connect_quick_tunnel_with_attempts(
                &fake_bin,
                &args,
                &attempts,
                Duration::from_secs(3),
                false,
            )
            .await
            .expect("proxy fallback attempt should succeed");
        assert_eq!(url, "https://demo-fallback-ok.trycloudflare.com");
        assert_eq!(driver_ok.calls.load(Ordering::SeqCst), 2);

        let driver_tun = Arc::new(FallbackDriver {
            calls: AtomicUsize::new(0),
            second_succeeds: true,
        });
        let mut prov_tun = CloudflareProvider::new(
            dir.path().to_path_buf(),
            None,
            None,
            ProxyMode::Auto,
            driver_tun.clone(),
        );
        let err_tun = prov_tun
            .connect_quick_tunnel_with_attempts(
                &fake_bin,
                &args,
                &attempts,
                Duration::from_secs(3),
                true,
            )
            .await
            .expect_err("same-exit Clash Fake-IP 429 must not hammer proxy a second time");
        assert!(err_tun.to_string().contains("429"));
        assert_eq!(driver_tun.calls.load(Ordering::SeqCst), 1);

        let driver_fail = Arc::new(FallbackDriver {
            calls: AtomicUsize::new(0),
            second_succeeds: false,
        });
        let mut prov_fail = CloudflareProvider::new(
            dir.path().to_path_buf(),
            None,
            None,
            ProxyMode::Auto,
            driver_fail.clone(),
        );
        let err = prov_fail
            .connect_quick_tunnel_with_attempts(
                &fake_bin,
                &args,
                &attempts,
                Duration::from_secs(3),
                false,
            )
            .await
            .expect_err("second failure should stop without extra loops");
        assert!(err.to_string().contains("tunnelstore request failed"));
        assert_eq!(driver_fail.calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn cloudflared_download_urls_prioritize_official_and_validate_binary_magic() {
        let (official, sha) = official_cloudflared_release_urls();
        assert!(official.contains("/releases/download/2026.12.2/"));
        assert_eq!(sha.len(), 64);
        assert!(sha.chars().all(|c| c.is_ascii_hexdigit()));

        let urls = build_cloudflared_download_urls(official);
        assert!(urls[0].starts_with("https://github.com/cloudflare/cloudflared/releases/download/2026.12.2/"));
        assert!(urls.len() >= 2);
        assert!(urls[1].contains("2026.12.2"));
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
            parse_sha256_for_asset(manifest, "https://github.com/cloudflare/cloudflared/releases/download/2026.12.2/cloudflared-windows-amd64.exe").as_deref(),
            Some("d0e5ea55d46d0d28e5b55029f5a960b08751594634eb75e43652aeeb0082bcba")
        );
        assert_eq!(
            parse_sha256_for_asset(manifest, "https://example.com/cloudflared-linux-amd64"),
            None
        );
    }

    #[test]
    fn build_args_with_protocol_supports_auto_http2_and_falls_back_on_invalid() {
        let quick_default = CloudflareProvider::build_args(3927, None);
        assert_eq!(
            quick_default,
            vec!["tunnel", "--protocol", "auto", "--url", "http://127.0.0.1:3927"]
        );

        let quick_h2 = CloudflareProvider::build_args_with_protocol(3927, None, Some("http2"));
        assert_eq!(
            quick_h2,
            vec!["tunnel", "--protocol", "http2", "--url", "http://127.0.0.1:3927"]
        );

        let named_h2 =
            CloudflareProvider::build_args_with_protocol(3927, Some("tok_demo"), Some(" HTTP2 "));
        assert_eq!(
            named_h2,
            vec!["tunnel", "--protocol", "http2", "run", "--token", "tok_demo"]
        );

        let invalid_fallback =
            CloudflareProvider::build_args_with_protocol(3927, None, Some("quic"));
        assert_eq!(invalid_fallback[2], "auto");
    }

    #[tokio::test]
    async fn named_tunnel_stderr_drain_non_blocking_bounds_ring_redacts_and_exits_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Arc::new(LogVault::new(&dir.path().join("logs"), 100).unwrap());
        let ring = Arc::new(std::sync::Mutex::new(VecDeque::with_capacity(
            NAMED_STDERR_RING_CAP,
        )));
        let cancel = CancellationToken::new();

        // Emit 50 lines with secret tokens, URL query tokens, and an oversized line to verify
        // non-blocking pipe draining, 32-line ring cap, line truncation, redaction, and rate limiting.
        #[cfg(windows)]
        let mut child = Command::new("cmd")
            .args([
                "/C",
                "for /L %i in (1,1,50) do @echo ERR line-%i --token cf_named_secret_abc https://edge.example.com/cb?token=url_secret_xyz 1>&2",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        #[cfg(not(windows))]
        let mut child = Command::new("sh")
            .args([
                "-c",
                "i=1; while [ $i -le 50 ]; do echo \"ERR line-$i --token cf_named_secret_abc https://edge.example.com/cb?token=url_secret_xyz\" >&2; i=$((i+1)); done",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();

        let stderr = child.stderr.take().unwrap();
        let handle = spawn_named_stderr_drain(
            stderr,
            cancel.clone(),
            Arc::clone(&ring),
            Some(Arc::clone(&vault)),
        );

        let status = tokio::task::spawn_blocking(move || child.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(status.success(), "child process must not block on stderr pipe");

        // Drain task must exit cleanly once child closes stderr.
        tokio::time::timeout(Duration::from_secs(3), handle)
            .await
            .expect("named stderr drain task must finish on EOF")
            .unwrap();

        let captured: Vec<String> = ring.lock().unwrap().iter().cloned().collect();
        assert_eq!(captured.len(), NAMED_STDERR_RING_CAP);
        assert!(captured.iter().all(|l| !l.contains("cf_named_secret_abc")));
        assert!(captured.iter().all(|l| !l.contains("url_secret_xyz")));
        assert!(captured.iter().all(|l| l.len() <= NAMED_STDERR_MAX_LINE_BYTES + 16));

        let logs = vault.recent_logs();
        assert!(!logs.is_empty());
        assert!(
            logs.len() <= NAMED_STDERR_MAX_LOGS_PER_WINDOW + 1,
            "rate limit must cap LogVault writes per window, got {}",
            logs.len()
        );
        assert!(logs.iter().all(|l| !l.contains("cf_named_secret_abc")));
        assert!(logs.iter().all(|l| !l.contains("url_secret_xyz")));

        // Verify truncation helper handles multi-byte UTF-8 safely.
        let long_cn = "中".repeat(300);
        let truncated = redact_named_stderr_line(&long_cn);
        assert!(truncated.len() <= NAMED_STDERR_MAX_LINE_BYTES + 4);
        assert!(truncated.ends_with('…'));
    }
}
