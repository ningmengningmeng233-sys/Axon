use crate::platform::{ManagedChild, PlatformDriver};
use crate::tunnel::TunnelProvider;
use crate::AppError;
use async_trait::async_trait;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct CustomTunnelOptions {
    pub kind: String,
    pub public_url: Option<String>,
    pub bin_path: Option<PathBuf>,
    pub server_addr: Option<String>,
    pub config_path: Option<PathBuf>,
    pub token: Option<String>,
    pub bin_dir: PathBuf,
}

pub struct CustomProvider {
    opts: CustomTunnelOptions,
    driver: Arc<dyn PlatformDriver>,
    child: Option<ManagedChild>,
}

impl CustomProvider {
    pub fn new(opts: CustomTunnelOptions, driver: Arc<dyn PlatformDriver>) -> Self {
        Self {
            opts,
            driver,
            child: None,
        }
    }

    pub fn build_frpc_toml(
        local_port: u16,
        server_addr: &str,
        token: Option<&str>,
        custom_domain: Option<&str>,
    ) -> String {
        let (host, port_str) = server_addr
            .rsplit_once(':')
            .unwrap_or((server_addr, "7000"));
        let port: u16 = port_str.trim().parse().unwrap_or(7000);
        let mut toml = format!(
            "serverAddr = \"{}\"\nserverPort = {}\n",
            host.trim(),
            port
        );
        if let Some(tok) = token.map(str::trim).filter(|s| !s.is_empty()) {
            toml.push_str(&format!("auth.token = \"{}\"\n", tok));
        }
        toml.push_str(&format!(
            "\n[[proxies]]\nname = \"lingoball-v2\"\ntype = \"http\"\nlocalIP = \"127.0.0.1\"\nlocalPort = {}\n",
            local_port
        ));
        if let Some(dom) = custom_domain.map(str::trim).filter(|s| !s.is_empty()) {
            let bare = dom
                .trim_start_matches("https://")
                .trim_start_matches("http://")
                .split('/')
                .next()
                .unwrap_or(dom);
            toml.push_str(&format!("customDomains = [\"{}\"]\n", bare));
        }
        toml
    }

    fn resolve_frpc_config(&self, local_port: u16) -> Result<PathBuf, AppError> {
        if let Some(ref existing) = self.opts.config_path {
            if existing.is_file() {
                return Ok(existing.clone());
            }
            return Err(AppError::Tunnel(format!(
                "configured frpc config not found: {}",
                existing.display()
            )));
        }
        let server = self.opts.server_addr.as_deref().ok_or_else(|| {
            AppError::Tunnel("frpc requires custom_tunnel_config or custom_tunnel_server".into())
        })?;
        fs::create_dir_all(&self.opts.bin_dir)?;
        let generated = self.opts.bin_dir.join("frpc.generated.toml");
        let content = Self::build_frpc_toml(
            local_port,
            server,
            self.opts.token.as_deref(),
            self.opts.public_url.as_deref(),
        );
        fs::write(&generated, content)?;
        Ok(generated)
    }

    fn resolve_bin(&self, default_name: &str) -> Result<PathBuf, AppError> {
        if let Some(ref p) = self.opts.bin_path {
            if p.is_file() {
                return Ok(p.clone());
            }
        }
        let candidate = self.opts.bin_dir.join(default_name);
        if candidate.is_file() {
            return Ok(candidate);
        }
        Err(AppError::Tunnel(format!(
            "custom tunnel binary '{}' not found in {} (configure custom_tunnel_bin or place binary in data/bin/)",
            default_name,
            self.opts.bin_dir.display()
        )))
    }
}

#[async_trait]
impl TunnelProvider for CustomProvider {
    async fn connect(&mut self, local_port: u16) -> Result<String, AppError> {
        let _ = self.disconnect().await;
        let raw_url = self
            .opts
            .public_url
            .clone()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                AppError::Tunnel("Custom tunnel requires a public_url for /health probing".into())
            })?;
        let trimmed_url = raw_url.trim().trim_end_matches('/');
        let public_url = if trimmed_url.starts_with("http://") || trimmed_url.starts_with("https://")
        {
            trimmed_url.to_string()
        } else {
            format!("https://{}", trimmed_url)
        };

        let kind = self.opts.kind.trim().to_ascii_lowercase();
        if kind == "frpc" {
            let bin_name = if cfg!(windows) { "frpc.exe" } else { "frpc" };
            let bin = self.resolve_bin(bin_name)?;
            let cfg_path = self.resolve_frpc_config(local_port)?;
            let mut cmd = Command::new(&bin);
            cmd.args(["-c", &cfg_path.to_string_lossy()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            self.child = Some(self.driver.spawn_managed_command(&mut cmd)?);
            tokio::time::sleep(Duration::from_millis(1200)).await;
            if let Some(ref mut ch) = self.child {
                if let Ok(Some(st)) = ch.try_wait() {
                    let _ = self.disconnect().await;
                    return Err(AppError::Tunnel(format!(
                        "frpc exited immediately ({}): 请检查 frpc.toml 配置与服务端地址",
                        st
                    )));
                }
            }
        } else if kind == "bore" {
            let bin_name = if cfg!(windows) { "bore.exe" } else { "bore" };
            let bin = self.resolve_bin(bin_name)?;
            let server = self
                .opts
                .server_addr
                .as_deref()
                .unwrap_or("bore.pub");
            let mut cmd = Command::new(&bin);
            cmd.args([
                "local",
                &local_port.to_string(),
                "--to",
                server,
            ]);
            if let Some(ref tok) = self.opts.token {
                if !tok.trim().is_empty() {
                    cmd.args(["--secret", tok.trim()]);
                }
            }
            cmd.stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            self.child = Some(self.driver.spawn_managed_command(&mut cmd)?);
            tokio::time::sleep(Duration::from_millis(1200)).await;
            if let Some(ref mut ch) = self.child {
                if let Ok(Some(st)) = ch.try_wait() {
                    let _ = self.disconnect().await;
                    return Err(AppError::Tunnel(format!(
                        "bore exited immediately ({}): 请检查 bore 服务端地址与密钥",
                        st
                    )));
                }
            }
        }
        // For external reverse proxy (kind == "url" or empty), directly probe configured public_url.
        Ok(public_url)
    }

    async fn disconnect(&mut self) -> Result<(), AppError> {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill_tree();
        }
        Ok(())
    }
}

pub struct LocalNoneProvider;

#[async_trait]
impl TunnelProvider for LocalNoneProvider {
    async fn connect(&mut self, local_port: u16) -> Result<String, AppError> {
        Ok(format!("http://127.0.0.1:{}", local_port))
    }

    async fn disconnect(&mut self) -> Result<(), AppError> {
        Ok(())
    }
}

pub fn is_valid_existing_config(path: &Path) -> bool {
    path.is_file()
}
