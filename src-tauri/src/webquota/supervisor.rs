use async_trait::async_trait;
use crate::config::ProxyMode;
use crate::tunnel::net_diag::{normalize_proxy_entry, resolve_proxy_url};
pub use crate::webquota::GatewayStatus;
use crate::webquota::WebQuotaSecrets;
use std::collections::HashMap;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, OnceLock, RwLock as StdRwLock};
use std::time::Duration;
use tokio::process::Child;
use tokio::sync::{oneshot, Mutex as AsyncMutex};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

#[cfg(windows)]
const CREATE_NO_WINDOW_FLAG: u32 = 0x0800_0000;

const COMMON_PROXY_ADDRS: [&str; 4] = [
    "127.0.0.1:7897",
    "127.0.0.1:7890",
    "127.0.0.1:10809",
    "127.0.0.1:10808",
];

const RESET_DEBOUNCE: Duration = Duration::from_secs(3);
const HEALTH_POLL_INTERVAL: Duration = Duration::from_secs(10);
const STABILITY_WINDOW: Duration = Duration::from_secs(30);
const STOP_TASK_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone)]
struct LaunchSpec {
    bin: PathBuf,
    gateway_port: u16,
    data_dir: PathBuf,
    secrets: WebQuotaSecrets,
    proxy_url: Option<String>,
}

#[async_trait]
trait ManagedProcess: Send + Sync {
    fn pid(&self) -> u32;
    async fn check_healthy(&mut self, gateway_port: u16) -> Result<(), String>;
    async fn kill_and_wait(&mut self);
}

#[async_trait]
trait GatewayDriver: Send + Sync {
    async fn spawn_and_wait_ready(
        &self,
        spec: &LaunchSpec,
        cancel: &CancellationToken,
    ) -> Result<Box<dyn ManagedProcess>, String>;

    async fn on_restarted(&self, spec: &LaunchSpec);
}

struct RealManagedProcess(Option<Child>);

#[async_trait]
impl ManagedProcess for RealManagedProcess {
    fn pid(&self) -> u32 {
        self.0.as_ref().and_then(|c| c.id()).unwrap_or(0)
    }

    async fn check_healthy(&mut self, gateway_port: u16) -> Result<(), String> {
        let Some(child) = self.0.as_mut() else {
            return Err("网关进程未运行".to_string());
        };
        match child.try_wait() {
            Ok(None) => {
                let addr = format!("127.0.0.1:{}", gateway_port);
                if tcp_probe_addr(&addr) {
                    Ok(())
                } else {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    self.0 = None;
                    Err("网关端口无响应".to_string())
                }
            }
            Ok(Some(exit_status)) => {
                self.0 = None;
                Err(format!("网关进程已退出 ({})", exit_status))
            }
            Err(e) => {
                self.0 = None;
                Err(format!("网关状态检测失败: {}", e))
            }
        }
    }

    async fn kill_and_wait(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
    }
}

struct RealGatewayDriver;

#[async_trait]
impl GatewayDriver for RealGatewayDriver {
    async fn spawn_and_wait_ready(
        &self,
        spec: &LaunchSpec,
        cancel: &CancellationToken,
    ) -> Result<Box<dyn ManagedProcess>, String> {
        let child = spawn_and_wait_ready(spec, cancel).await?;
        Ok(Box::new(RealManagedProcess(Some(child))))
    }

    async fn on_restarted(&self, spec: &LaunchSpec) {
        let base = format!("http://127.0.0.1:{}", spec.gateway_port);
        let _ = apply_runtime_config(&base, &spec.secrets.admin_token).await;
    }
}

pub struct GatewaySupervisor {
    child: Arc<AsyncMutex<Option<Box<dyn ManagedProcess>>>>,
    status: Arc<StdRwLock<GatewayStatus>>,
    generation: Arc<AtomicU64>,
    active_cancel: Arc<StdMutex<Option<CancellationToken>>>,
    task_handle: AsyncMutex<Option<JoinHandle<()>>>,
    op_lock: AsyncMutex<()>,
    driver: Arc<dyn GatewayDriver>,
}

impl Default for GatewaySupervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl GatewaySupervisor {
    pub fn new() -> Self {
        Self::with_driver(Arc::new(RealGatewayDriver))
    }

    fn with_driver(driver: Arc<dyn GatewayDriver>) -> Self {
        Self {
            child: Arc::new(AsyncMutex::new(None)),
            status: Arc::new(StdRwLock::new(GatewayStatus::Stopped)),
            generation: Arc::new(AtomicU64::new(0)),
            active_cancel: Arc::new(StdMutex::new(None)),
            task_handle: AsyncMutex::new(None),
            op_lock: AsyncMutex::new(()),
            driver,
        }
    }

    pub fn status(&self) -> GatewayStatus {
        self.status
            .read()
            .map(|g| g.clone())
            .unwrap_or(GatewayStatus::Stopped)
    }

    pub async fn start(
        &self,
        bin: &Path,
        gateway_port: u16,
        data_dir: &Path,
        secrets: &WebQuotaSecrets,
        proxy_url: Option<String>,
    ) -> Result<(), String> {
        let spec = LaunchSpec {
            bin: bin.to_path_buf(),
            gateway_port,
            data_dir: data_dir.to_path_buf(),
            secrets: secrets.clone(),
            proxy_url: proxy_url.filter(|s| !s.trim().is_empty()),
        };

        let (cancel, ready_rx) = {
            let _op = self.op_lock.lock().await;
            self.stop_locked().await;

            let my_gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
            if let Ok(mut g) = self.status.write() {
                *g = GatewayStatus::Starting;
            }

            let cancel = CancellationToken::new();
            if let Ok(mut guard) = self.active_cancel.lock() {
                *guard = Some(cancel.clone());
            }

            let (ready_tx, ready_rx) = oneshot::channel::<Result<(), String>>();
            let child_arc = Arc::clone(&self.child);
            let status_arc = Arc::clone(&self.status);
            let gen_arc = Arc::clone(&self.generation);
            let driver = Arc::clone(&self.driver);
            let cancel_bg = cancel.clone();

            let jh = tokio::spawn(async move {
                run_lifecycle_loop(
                    my_gen,
                    cancel_bg,
                    spec,
                    driver,
                    child_arc,
                    status_arc,
                    gen_arc,
                    ready_tx,
                )
                .await;
            });
            *self.task_handle.lock().await = Some(jh);
            (cancel, ready_rx)
        };

        tokio::select! {
            _ = cancel.cancelled() => Err("网关启动已取消".to_string()),
            res = ready_rx => match res {
                Ok(inner) => inner,
                Err(_) => Err("网关启动任务已退出".to_string()),
            }
        }
    }

    pub async fn stop(&self) {
        let _op = self.op_lock.lock().await;
        self.stop_locked().await;
    }

    async fn stop_locked(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut guard) = self.active_cancel.lock() {
            if let Some(tok) = guard.take() {
                tok.cancel();
            }
        }
        if let Some(mut jh) = self.task_handle.lock().await.take() {
            if tokio::time::timeout(STOP_TASK_TIMEOUT, &mut jh)
                .await
                .is_err()
            {
                jh.abort();
                let _ = jh.await;
            }
        }
        let proc_opt = self.child.lock().await.take();
        if let Some(mut proc) = proc_opt {
            proc.kill_and_wait().await;
        }
        if let Ok(mut g) = self.status.write() {
            *g = GatewayStatus::Stopped;
        }
    }
}

impl Drop for GatewaySupervisor {
    fn drop(&mut self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut guard) = self.active_cancel.lock() {
            if let Some(tok) = guard.take() {
                tok.cancel();
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_lifecycle_loop(
    my_gen: u64,
    cancel: CancellationToken,
    spec: LaunchSpec,
    driver: Arc<dyn GatewayDriver>,
    child_arc: Arc<AsyncMutex<Option<Box<dyn ManagedProcess>>>>,
    status_arc: Arc<StdRwLock<GatewayStatus>>,
    gen_arc: Arc<AtomicU64>,
    ready_tx: oneshot::Sender<Result<(), String>>,
) {
    let mut ready_tx = Some(ready_tx);
    let mut consecutive_failures: u32 = 0;
    let mut running_since: Option<tokio::time::Instant> = None;

    let is_stale = || cancel.is_cancelled() || gen_arc.load(Ordering::SeqCst) != my_gen;

    let initial_err: Option<String> = match driver.spawn_and_wait_ready(&spec, &cancel).await {
        Ok(mut proc) => {
            let pid = proc.pid();
            let mut guard = child_arc.lock().await;
            if is_stale() {
                drop(guard);
                proc.kill_and_wait().await;
                if let Some(tx) = ready_tx.take() {
                    let _ = tx.send(Err("网关启动已取消".to_string()));
                }
                return;
            }
            *guard = Some(proc);
            if let Ok(mut g) = status_arc.write() {
                *g = GatewayStatus::Running {
                    pid,
                    port: spec.gateway_port,
                };
            }
            drop(guard);
            running_since = Some(tokio::time::Instant::now());
            if let Some(tx) = ready_tx.take() {
                let _ = tx.send(Ok(()));
            }
            None
        }
        Err(err) => {
            if is_stale() {
                if let Some(tx) = ready_tx.take() {
                    let _ = tx.send(Err(err));
                }
                return;
            }
            Some(err)
        }
    };

    let mut pending_backoff_error = initial_err;

    loop {
        if is_stale() {
            return;
        }

        if let Some(mut last_error) = pending_backoff_error.take() {
            loop {
                if is_stale() {
                    return;
                }
                let delay = next_backoff(consecutive_failures);
                consecutive_failures = consecutive_failures.saturating_add(1);
                {
                    let _guard = child_arc.lock().await;
                    if is_stale() {
                        return;
                    }
                    if let Ok(mut g) = status_arc.write() {
                        *g = GatewayStatus::Backoff {
                            retry_in_secs: delay.as_secs(),
                            last_error: last_error.clone(),
                        };
                    }
                }
                if let Some(tx) = ready_tx.take() {
                    let _ = tx.send(Err(last_error.clone()));
                }

                tokio::select! {
                    _ = cancel.cancelled() => return,
                    _ = tokio::time::sleep(delay) => {}
                }
                if is_stale() {
                    return;
                }

                {
                    let _guard = child_arc.lock().await;
                    if is_stale() {
                        return;
                    }
                    if let Ok(mut g) = status_arc.write() {
                        *g = GatewayStatus::Starting;
                    }
                }

                match driver.spawn_and_wait_ready(&spec, &cancel).await {
                    Ok(mut new_proc) => {
                        let pid = new_proc.pid();
                        let mut guard = child_arc.lock().await;
                        if is_stale() {
                            drop(guard);
                            new_proc.kill_and_wait().await;
                            return;
                        }
                        *guard = Some(new_proc);
                        if let Ok(mut g) = status_arc.write() {
                            *g = GatewayStatus::Running {
                                pid,
                                port: spec.gateway_port,
                            };
                        }
                        drop(guard);
                        running_since = Some(tokio::time::Instant::now());
                        tokio::select! {
                            _ = cancel.cancelled() => return,
                            _ = driver.on_restarted(&spec) => {}
                        }
                        break;
                    }
                    Err(err) => {
                        if is_stale() {
                            return;
                        }
                        last_error = err;
                    }
                }
            }
        }

        tokio::select! {
            _ = cancel.cancelled() => return,
            _ = tokio::time::sleep(HEALTH_POLL_INTERVAL) => {}
        }
        if is_stale() {
            return;
        }

        let dead_reason: Option<String> = {
            let mut guard = child_arc.lock().await;
            if is_stale() {
                return;
            }
            match guard.as_mut() {
                Some(proc) => match proc.check_healthy(spec.gateway_port).await {
                    Ok(()) => None,
                    Err(reason) => {
                        let mut old = guard.take();
                        drop(guard);
                        if let Some(ref mut p) = old {
                            p.kill_and_wait().await;
                        }
                        Some(reason)
                    }
                },
                None => Some("网关进程未运行".to_string()),
            }
        };

        if let Some(reason) = dead_reason {
            running_since = None;
            pending_backoff_error = Some(reason);
        } else if running_since.is_some_and(|t| t.elapsed() >= STABILITY_WINDOW) {
            consecutive_failures = 0;
        }
    }
}

async fn spawn_and_wait_ready(
    spec: &LaunchSpec,
    cancel: &CancellationToken,
) -> Result<Child, String> {
    if cancel.is_cancelled() {
        return Err("网关启动已取消".to_string());
    }
    if !spec.bin.is_file() {
        return Err(format!("网关可执行文件不存在: {}", spec.bin.display()));
    }

    let webquota_dir = spec.data_dir.join("webquota");
    std::fs::create_dir_all(&webquota_dir)
        .map_err(|e| format!("创建网页额度数据目录失败: {}", e))?;
    restrict_dir_perms(&webquota_dir);

    let db_path = webquota_dir.join("gemini.db");
    if db_path.is_file() {
        restrict_file_perms(&db_path);
    }

    let mut cmd = tokio::process::Command::new(&spec.bin);
    cmd.arg("--port")
        .arg(spec.gateway_port.to_string())
        .arg("--admin-token")
        .arg(&spec.secrets.admin_token)
        .arg("--api-key")
        .arg(&spec.secrets.gateway_api_key)
        .arg("--db")
        .arg(&db_path);

    if let Some(ref px) = spec.proxy_url {
        cmd.arg("--proxy").arg(px);
    }

    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);

    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW_FLAG);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动网页额度网关失败: {}", e))?;

    let client = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(2))
        .build()
        .map_err(|e| format!("创建网关探活客户端失败: {}", e))?;

    let models_url = format!("http://127.0.0.1:{}/v1/models", spec.gateway_port);
    let auth_header = format!("Bearer {}", spec.secrets.gateway_api_key);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);

    loop {
        if cancel.is_cancelled() {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err("网关启动已取消".to_string());
        }
        if let Ok(Some(exit_status)) = child.try_wait() {
            return Err(format!("网关启动后立即退出 ({})", exit_status));
        }
        let probe_res = tokio::select! {
            _ = cancel.cancelled() => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Err("网关启动已取消".to_string());
            }
            res = client
                .get(&models_url)
                .header(reqwest::header::AUTHORIZATION, &auth_header)
                .send() => res,
        };
        if let Ok(resp) = probe_res {
            if resp.status().is_success() {
                if db_path.is_file() {
                    restrict_file_perms(&db_path);
                }
                return Ok(child);
            }
        }
        if tokio::time::Instant::now() >= deadline {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err("等待网关就绪超时（15 秒）".to_string());
        }
        tokio::select! {
            _ = cancel.cancelled() => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Err("网关启动已取消".to_string());
            }
            _ = tokio::time::sleep(Duration::from_millis(200)) => {}
        }
    }
}

fn restrict_dir_perms(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
    }
}

fn restrict_file_perms(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

pub async fn apply_runtime_config(base: &str, admin_token: &str) -> Result<(), String> {
    let clean_base = base.trim_end_matches('/');
    let url = format!("{}/admin/api/config", clean_base);
    let auth_header = format!("Bearer {}", admin_token);
    let client = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| format!("初始化管理请求失败: {}", e))?;

    let get_resp = client
        .get(&url)
        .header(reqwest::header::AUTHORIZATION, &auth_header)
        .send()
        .await
        .map_err(|e| format!("读取网关运行配置失败: {}", e))?;
    if !get_resp.status().is_success() {
        return Err(format!(
            "读取网关运行配置返回 HTTP {}",
            get_resp.status().as_u16()
        ));
    }

    let doc: serde_json::Value = get_resp
        .json()
        .await
        .map_err(|e| format!("解析网关运行配置失败: {}", e))?;
    // gemini-web2api-go GET /admin/api/config returns { config: {...}, deploy: {...}, models: [...] },
    // while PUT /admin/api/config expects the inner flat config object. Unwrap if present.
    let mut cfg_doc = doc
        .get("config")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or(doc);
    let Some(obj) = cfg_doc.as_object_mut() else {
        return Err("网关运行配置不是 JSON 对象".to_string());
    };
    obj.insert("proxy_cooldown_min".to_string(), serde_json::json!(1));
    obj.insert("multi_turn".to_string(), serde_json::json!(false));
    obj.insert(
        "stream_idle_timeout_sec".to_string(),
        serde_json::json!(180),
    );
    obj.insert("max_prompt_bytes".to_string(), serde_json::json!(128000));

    let put_resp = client
        .put(&url)
        .header(reqwest::header::AUTHORIZATION, &auth_header)
        .json(&cfg_doc)
        .send()
        .await
        .map_err(|e| format!("写入网关运行配置失败: {}", e))?;
    if !put_resp.status().is_success() {
        return Err(format!(
            "写入网关运行配置返回 HTTP {}",
            put_resp.status().as_u16()
        ));
    }
    Ok(())
}

fn extract_enabled_proxy_ids(payload: &serde_json::Value) -> Vec<String> {
    let items: &[serde_json::Value] = if let Some(arr) = payload.as_array() {
        arr
    } else if let Some(arr) = payload.get("items").and_then(|v| v.as_array()) {
        arr
    } else if let Some(arr) = payload.get("proxies").and_then(|v| v.as_array()) {
        arr
    } else {
        &[]
    };

    let mut ids = Vec::new();
    for item in items {
        if let Some(obj) = item.as_object() {
            let enabled = obj.get("enabled").and_then(|v| v.as_bool()) != Some(false);
            if !enabled {
                continue;
            }
            if let Some(id_val) = obj.get("id") {
                if let Some(s) = id_val.as_str() {
                    if !s.trim().is_empty() {
                        ids.push(s.to_string());
                    }
                } else if let Some(n) = id_val.as_i64() {
                    ids.push(n.to_string());
                } else if let Some(u) = id_val.as_u64() {
                    ids.push(u.to_string());
                }
            }
        } else if let Some(s) = item.as_str() {
            if !s.trim().is_empty() {
                ids.push(s.to_string());
            }
        } else if let Some(n) = item.as_i64() {
            ids.push(n.to_string());
        } else if let Some(u) = item.as_u64() {
            ids.push(u.to_string());
        }
    }

    if ids.is_empty() {
        ids.push("1".to_string());
    }
    ids
}

fn reset_debounce_map() -> &'static StdMutex<HashMap<String, std::time::Instant>> {
    static MAP: OnceLock<StdMutex<HashMap<String, std::time::Instant>>> = OnceLock::new();
    MAP.get_or_init(|| StdMutex::new(HashMap::new()))
}

pub async fn reset_cooled_proxies(base: &str, admin_token: &str) -> Result<Vec<String>, String> {
    let clean_base = base.trim_end_matches('/').to_string();
    {
        let mut guard = reset_debounce_map()
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let now = std::time::Instant::now();
        if let Some(last) = guard.get(&clean_base) {
            if now.duration_since(*last) < RESET_DEBOUNCE {
                return Ok(Vec::new());
            }
        }
        guard.insert(clean_base.clone(), now);
    }

    let auth_header = format!("Bearer {}", admin_token);
    let client = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| format!("初始化代理重置客户端失败: {}", e))?;

    let list_url = format!("{}/admin/api/proxies", clean_base);
    let list_resp = client
        .get(&list_url)
        .header(reqwest::header::AUTHORIZATION, &auth_header)
        .send()
        .await
        .map_err(|e| format!("查询网关代理列表失败: {}", e))?;
    if !list_resp.status().is_success() {
        return Err(format!(
            "查询网关代理列表返回 HTTP {}",
            list_resp.status().as_u16()
        ));
    }

    let payload: serde_json::Value = list_resp
        .json()
        .await
        .map_err(|e| format!("解析网关代理列表失败: {}", e))?;
    let ids = extract_enabled_proxy_ids(&payload);

    let mut reset_ids = Vec::new();
    for id in ids {
        let reset_url = format!("{}/admin/api/proxies/{}/reset", clean_base, id);
        let resp = client
            .post(&reset_url)
            .header(reqwest::header::AUTHORIZATION, &auth_header)
            .send()
            .await
            .map_err(|e| format!("重置代理 {} 失败: {}", id, e))?;
        if resp.status().is_success() {
            reset_ids.push(id);
        }
    }

    if let Ok(mut guard) = reset_debounce_map().lock() {
        guard.insert(clean_base, std::time::Instant::now());
    }

    Ok(reset_ids)
}

pub fn next_backoff(consecutive_failures: u32) -> Duration {
    match consecutive_failures {
        0 => Duration::from_secs(10),
        1 => Duration::from_secs(30),
        2 => Duration::from_secs(60),
        _ => Duration::from_secs(120),
    }
}

pub fn pick_proxy(
    cfg_proxy: &str,
    system_proxy: Option<String>,
    mut probe: impl FnMut(&str) -> bool,
) -> Option<String> {
    let trimmed = cfg_proxy.trim();
    if trimmed.eq_ignore_ascii_case("none") || trimmed.eq_ignore_ascii_case("direct") {
        return None;
    }
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
        if let Some(sys_px) = system_proxy {
            let clean = sys_px.trim();
            if !clean.is_empty() {
                return Some(normalize_proxy_entry(clean).unwrap_or_else(|| clean.to_string()));
            }
        }
        for addr in COMMON_PROXY_ADDRS {
            if probe(addr) {
                return Some(format!("http://{}", addr));
            }
        }
        return None;
    }
    Some(normalize_proxy_entry(trimmed).unwrap_or_else(|| trimmed.to_string()))
}

pub fn tcp_probe_addr(addr: &str) -> bool {
    let Ok(sock_addr) = addr.parse() else {
        return false;
    };
    TcpStream::connect_timeout(&sock_addr, Duration::from_millis(300)).is_ok()
}

pub fn resolve_webquota_proxy(cfg_proxy: &str) -> Option<String> {
    let sys_px = resolve_proxy_url(&ProxyMode::System);
    pick_proxy(cfg_proxy, sys_px, tcp_probe_addr)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Bytes,
        extract::State as AxumState,
        http::{HeaderMap, StatusCode},
        routing::{get, post},
        Json, Router,
    };
    use std::sync::{Arc, Mutex as StdMutex};

    #[test]
    fn watchdog_backs_off_when_gateway_keeps_dying() {
        let seq: Vec<u64> = (0..5).map(|n| next_backoff(n).as_secs()).collect();
        assert_eq!(seq, vec![10, 30, 60, 120, 120]);
    }

    #[test]
    fn pick_proxy_auto_probes_common_ports_in_order() {
        let mut probed: Vec<String> = Vec::new();
        let found = pick_proxy("auto", None, |addr| {
            probed.push(addr.to_string());
            addr == "127.0.0.1:7890"
        });
        assert_eq!(found.as_deref(), Some("http://127.0.0.1:7890"));
        assert_eq!(probed, vec!["127.0.0.1:7897", "127.0.0.1:7890"]);

        assert_eq!(
            pick_proxy("none", Some("http://127.0.0.1:7897".into()), |_| true),
            None
        );
        assert_eq!(
            pick_proxy("direct", Some("http://127.0.0.1:7897".into()), |_| true),
            None
        );
        assert_eq!(
            pick_proxy("auto", Some("http://127.0.0.1:9090".into()), |_| false).as_deref(),
            Some("http://127.0.0.1:9090")
        );
        assert_eq!(pick_proxy("auto", None, |_| false), None);
        assert_eq!(
            pick_proxy("socks5://127.0.0.1:1080", None, |_| false).as_deref(),
            Some("socks5://127.0.0.1:1080")
        );
    }

    #[tokio::test]
    async fn apply_runtime_config_put_full_document() {
        #[derive(Clone, Default)]
        struct Capture {
            put_auth: Arc<StdMutex<Option<String>>>,
            put_body: Arc<StdMutex<Option<serde_json::Value>>>,
        }
        let cap = Capture::default();
        let app = Router::new()
            .route(
                "/admin/api/config",
                get(|| async {
                    Json(serde_json::json!({
                        "proxy_cooldown_min": 5,
                        "multi_turn": true,
                        "stream_idle_timeout_sec": 30,
                        "max_prompt_bytes": 4096,
                        "unknown_custom_field": "preserve-me",
                        "nested_extra": {"k": 42}
                    }))
                })
                .put(
                    |AxumState(cap): AxumState<Capture>, headers: HeaderMap, body: Bytes| async move {
                        let auth = headers
                            .get(axum::http::header::AUTHORIZATION)
                            .and_then(|v| v.to_str().ok())
                            .map(ToString::to_string);
                        *cap.put_auth.lock().unwrap() = auth;
                        let val: serde_json::Value = serde_json::from_slice(&body).unwrap();
                        *cap.put_body.lock().unwrap() = Some(val);
                        StatusCode::OK
                    },
                ),
            )
            .with_state(cap.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let base = format!("http://{}", addr);
        apply_runtime_config(&base, "adm-tok-xyz").await.unwrap();

        assert_eq!(
            cap.put_auth.lock().unwrap().as_deref(),
            Some("Bearer adm-tok-xyz")
        );
        let body = cap.put_body.lock().unwrap().clone().expect("PUT body");
        assert_eq!(body["proxy_cooldown_min"], 1);
        assert_eq!(body["multi_turn"], false);
        assert_eq!(body["stream_idle_timeout_sec"], 180);
        assert_eq!(body["max_prompt_bytes"], 128000);
        assert_eq!(body["unknown_custom_field"], "preserve-me");
        assert_eq!(body["nested_extra"]["k"], 42);
        srv.abort();
    }

    #[tokio::test]
    async fn apply_runtime_config_unwraps_gateway_config_envelope() {
        let put_body: Arc<StdMutex<Option<serde_json::Value>>> = Arc::new(StdMutex::new(None));
        let app = Router::new()
            .route(
                "/admin/api/config",
                get(|| async {
                    Json(serde_json::json!({
                        "config": {
                            "retry_attempts": 2,
                            "proxy_cooldown_min": 120,
                            "multi_turn": true,
                            "stream_idle_timeout_sec": 30,
                            "max_prompt_bytes": 65536
                        },
                        "deploy": { "port": 18083 },
                        "models": ["gemini-4-neon"]
                    }))
                })
                .put(
                    |AxumState(put_body): AxumState<Arc<StdMutex<Option<serde_json::Value>>>>,
                     body: Bytes| async move {
                        *put_body.lock().unwrap() = serde_json::from_slice(&body).ok();
                        StatusCode::OK
                    },
                ),
            )
            .with_state(Arc::clone(&put_body));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        apply_runtime_config(&format!("http://{}", addr), "adm-tok").await.unwrap();
        let body = put_body.lock().unwrap().clone().expect("PUT body");
        assert!(body.get("config").is_none(), "PUT body should be unwrapped inner config");
        assert!(body.get("deploy").is_none());
        assert_eq!(body["retry_attempts"], 2);
        assert_eq!(body["proxy_cooldown_min"], 1);
        assert_eq!(body["multi_turn"], false);
        assert_eq!(body["stream_idle_timeout_sec"], 180);
        assert_eq!(body["max_prompt_bytes"], 128000);
        srv.abort();
    }

    #[tokio::test]
    async fn reset_cooled_proxies_debounced() {
        #[derive(Clone, Default)]
        struct Hits {
            reset_calls: Arc<StdMutex<Vec<String>>>,
        }
        let hits = Hits::default();
        let app = Router::new()
            .route(
                "/admin/api/proxies",
                get(|| async {
                    Json(serde_json::json!({
                        "items": [
                            {"id": 1, "enabled": true},
                            {"id": 2, "enabled": false},
                            {"id": 3, "enabled": true}
                        ]
                    }))
                }),
            )
            .route(
                "/admin/api/proxies/{id}/reset",
                post(
                    |AxumState(hits): AxumState<Hits>,
                     axum::extract::Path(id): axum::extract::Path<String>| async move {
                        hits.reset_calls.lock().unwrap().push(id);
                        StatusCode::OK
                    },
                ),
            )
            .with_state(hits.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let base = format!("http://{}", addr);
        let first = reset_cooled_proxies(&base, "adm-tok").await.unwrap();
        assert_eq!(first, vec!["1".to_string(), "3".to_string()]);
        assert_eq!(hits.reset_calls.lock().unwrap().len(), 2);

        // Second call within 3s must be debounced and send zero requests.
        let second = reset_cooled_proxies(&base, "adm-tok").await.unwrap();
        assert!(second.is_empty());
        assert_eq!(hits.reset_calls.lock().unwrap().len(), 2);
        srv.abort();
    }

    struct MockProcess {
        pid: u32,
        live_count: Arc<std::sync::atomic::AtomicUsize>,
        healthy: Arc<std::sync::atomic::AtomicBool>,
        killed: bool,
    }

    impl Drop for MockProcess {
        fn drop(&mut self) {
            if !self.killed {
                self.live_count.fetch_sub(1, Ordering::SeqCst);
            }
        }
    }

    #[async_trait]
    impl ManagedProcess for MockProcess {
        fn pid(&self) -> u32 {
            self.pid
        }

        async fn check_healthy(&mut self, _gateway_port: u16) -> Result<(), String> {
            if self.healthy.load(Ordering::SeqCst) {
                Ok(())
            } else {
                Err("mock gateway exited".to_string())
            }
        }

        async fn kill_and_wait(&mut self) {
            if !self.killed {
                self.killed = true;
                self.live_count.fetch_sub(1, Ordering::SeqCst);
            }
        }
    }

    enum MockLaunchStep {
        Fail(String),
        Succeed {
            delay: Duration,
            healthy: Arc<std::sync::atomic::AtomicBool>,
            ignore_cancel: bool,
        },
    }

    struct MockGatewayDriver {
        steps: StdMutex<std::collections::VecDeque<MockLaunchStep>>,
        live_count: Arc<std::sync::atomic::AtomicUsize>,
        spawn_calls: Arc<std::sync::atomic::AtomicUsize>,
        next_pid: AtomicU64,
        on_spawn_notify: Option<Arc<tokio::sync::Notify>>,
    }

    impl MockGatewayDriver {
        fn new(steps: Vec<MockLaunchStep>) -> Self {
            Self {
                steps: StdMutex::new(steps.into()),
                live_count: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                spawn_calls: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                next_pid: AtomicU64::new(1000),
                on_spawn_notify: None,
            }
        }

        fn with_notify(mut self, notify: Arc<tokio::sync::Notify>) -> Self {
            self.on_spawn_notify = Some(notify);
            self
        }
    }

    #[async_trait]
    impl GatewayDriver for MockGatewayDriver {
        async fn spawn_and_wait_ready(
            &self,
            _spec: &LaunchSpec,
            cancel: &CancellationToken,
        ) -> Result<Box<dyn ManagedProcess>, String> {
            self.spawn_calls.fetch_add(1, Ordering::SeqCst);
            if let Some(ref notify) = self.on_spawn_notify {
                notify.notify_waiters();
            }
            let step = self
                .steps
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| MockLaunchStep::Fail("no more steps".to_string()));
            match step {
                MockLaunchStep::Fail(msg) => Err(msg),
                MockLaunchStep::Succeed {
                    delay,
                    healthy,
                    ignore_cancel,
                } => {
                    if !delay.is_zero() {
                        if ignore_cancel {
                            tokio::time::sleep(delay).await;
                        } else {
                            tokio::select! {
                                _ = cancel.cancelled() => return Err("网关启动已取消".to_string()),
                                _ = tokio::time::sleep(delay) => {}
                            }
                        }
                    }
                    let pid = self.next_pid.fetch_add(1, Ordering::SeqCst) as u32;
                    self.live_count.fetch_add(1, Ordering::SeqCst);
                    Ok(Box::new(MockProcess {
                        pid,
                        live_count: Arc::clone(&self.live_count),
                        healthy,
                        killed: false,
                    }))
                }
            }
        }

        async fn on_restarted(&self, _spec: &LaunchSpec) {}
    }

    async fn pump_virtual_clock(secs: u64) {
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
        // Advance 2ms past the nominal second boundary to cross Tokio's 1ms timer-wheel rounding
        // when tokio::time::pause() is invoked after runtime startup.
        tokio::time::advance(Duration::from_secs(secs) + Duration::from_millis(2)).await;
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn supervisor_first_start_failure_enters_backoff_and_recovers() {
        tokio::time::pause();
        let healthy = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let driver = Arc::new(MockGatewayDriver::new(vec![
            MockLaunchStep::Fail("initial fail 1".to_string()),
            MockLaunchStep::Fail("retry fail 2".to_string()),
            MockLaunchStep::Succeed {
                delay: Duration::ZERO,
                healthy: Arc::clone(&healthy),
                ignore_cancel: false,
            },
        ]));
        let sup = GatewaySupervisor::with_driver(driver.clone());
        let res = sup
            .start(
                Path::new("fake-gw"),
                18083,
                Path::new("."),
                &WebQuotaSecrets::default(),
                None,
            )
            .await;
        assert!(res.is_err());
        assert_eq!(
            sup.status(),
            GatewayStatus::Backoff {
                retry_in_secs: 10,
                last_error: "initial fail 1".to_string(),
            }
        );
        assert_eq!(driver.spawn_calls.load(Ordering::SeqCst), 1);

        // Advance 10s -> 2nd attempt fails -> enters 30s backoff
        pump_virtual_clock(10).await;
        assert_eq!(driver.spawn_calls.load(Ordering::SeqCst), 2);
        assert_eq!(
            sup.status(),
            GatewayStatus::Backoff {
                retry_in_secs: 30,
                last_error: "retry fail 2".to_string(),
            }
        );

        // Advance 30s -> 3rd attempt succeeds -> Running
        pump_virtual_clock(30).await;
        assert_eq!(driver.spawn_calls.load(Ordering::SeqCst), 3);
        assert!(matches!(sup.status(), GatewayStatus::Running { port: 18083, .. }));
        assert_eq!(driver.live_count.load(Ordering::SeqCst), 1);

        sup.stop().await;
        assert_eq!(sup.status(), GatewayStatus::Stopped);
        assert_eq!(driver.live_count.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn supervisor_short_lived_exits_escalate_10_30_60_120_and_reset_after_stability_window() {
        tokio::time::pause();
        let h1 = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let h2 = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let h3 = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let h4 = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let h5 = Arc::new(std::sync::atomic::AtomicBool::new(true));

        let driver = Arc::new(MockGatewayDriver::new(vec![
            MockLaunchStep::Succeed {
                delay: Duration::ZERO,
                healthy: Arc::clone(&h1),
                ignore_cancel: false,
            },
            MockLaunchStep::Succeed {
                delay: Duration::ZERO,
                healthy: Arc::clone(&h2),
                ignore_cancel: false,
            },
            MockLaunchStep::Succeed {
                delay: Duration::ZERO,
                healthy: Arc::clone(&h3),
                ignore_cancel: false,
            },
            MockLaunchStep::Succeed {
                delay: Duration::ZERO,
                healthy: Arc::clone(&h4),
                ignore_cancel: false,
            },
            MockLaunchStep::Succeed {
                delay: Duration::ZERO,
                healthy: Arc::clone(&h5),
                ignore_cancel: false,
            },
        ]));
        let sup = GatewaySupervisor::with_driver(driver.clone());
        sup.start(
            Path::new("fake-gw"),
            18083,
            Path::new("."),
            &WebQuotaSecrets::default(),
            None,
        )
        .await
        .unwrap();
        assert!(matches!(sup.status(), GatewayStatus::Running { .. }));

        // 1st poll at +10s: immediate death -> Backoff 10s
        pump_virtual_clock(10).await;
        assert!(matches!(
            sup.status(),
            GatewayStatus::Backoff { retry_in_secs: 10, .. }
        ));

        // +10s restart succeeds, +10s poll dies (< 30s stability window) -> Backoff 30s
        pump_virtual_clock(10).await;
        assert!(matches!(sup.status(), GatewayStatus::Running { .. }));
        pump_virtual_clock(10).await;
        assert!(matches!(
            sup.status(),
            GatewayStatus::Backoff { retry_in_secs: 30, .. }
        ));

        // +30s restart succeeds, +10s poll dies -> Backoff 60s
        pump_virtual_clock(30).await;
        assert!(matches!(sup.status(), GatewayStatus::Running { .. }));
        pump_virtual_clock(10).await;
        assert!(matches!(
            sup.status(),
            GatewayStatus::Backoff { retry_in_secs: 60, .. }
        ));

        // +60s restart succeeds, +10s poll dies -> Backoff 120s
        pump_virtual_clock(60).await;
        assert!(matches!(sup.status(), GatewayStatus::Running { .. }));
        pump_virtual_clock(10).await;
        assert!(matches!(
            sup.status(),
            GatewayStatus::Backoff { retry_in_secs: 120, .. }
        ));

        // +120s restart succeeds and stays healthy past 30s stability window (3 polls of 10s)
        pump_virtual_clock(120).await;
        assert!(matches!(sup.status(), GatewayStatus::Running { .. }));
        pump_virtual_clock(10).await;
        pump_virtual_clock(10).await;
        pump_virtual_clock(10).await;
        assert!(matches!(sup.status(), GatewayStatus::Running { .. }));

        // Now crash after stability window -> consecutive_failures must have reset to 0 (Backoff 10s)
        h5.store(false, Ordering::SeqCst);
        pump_virtual_clock(10).await;
        assert!(matches!(
            sup.status(),
            GatewayStatus::Backoff { retry_in_secs: 10, .. }
        ));

        sup.stop().await;
        assert_eq!(driver.live_count.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn supervisor_stop_during_restart_readiness_has_no_late_registration_or_leak() {
        tokio::time::pause();
        let h1 = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let h2 = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let restart_notify = Arc::new(tokio::sync::Notify::new());

        let driver = Arc::new(
            MockGatewayDriver::new(vec![
                MockLaunchStep::Succeed {
                    delay: Duration::ZERO,
                    healthy: Arc::clone(&h1),
                    ignore_cancel: false,
                },
                // Simulate a driver spawn that does not observe cancel until after 2s,
                // verifying generation/cancel check in the registration critical section kills it.
                MockLaunchStep::Succeed {
                    delay: Duration::from_secs(2),
                    healthy: Arc::clone(&h2),
                    ignore_cancel: true,
                },
            ])
            .with_notify(Arc::clone(&restart_notify)),
        );
        let sup = Arc::new(GatewaySupervisor::with_driver(driver.clone()));
        sup.start(
            Path::new("fake-gw"),
            18083,
            Path::new("."),
            &WebQuotaSecrets::default(),
            None,
        )
        .await
        .unwrap();

        // Trigger crash -> 10s backoff -> start 2nd readiness wait (2s)
        pump_virtual_clock(10).await;
        assert!(matches!(
            sup.status(),
            GatewayStatus::Backoff { retry_in_secs: 10, .. }
        ));
        pump_virtual_clock(10).await;
        assert_eq!(sup.status(), GatewayStatus::Starting);
        assert_eq!(driver.spawn_calls.load(Ordering::SeqCst), 2);

        // Call stop() while 2nd spawn is still in-flight (waiting 2s).
        let sup_stop = Arc::clone(&sup);
        let stop_fut = tokio::spawn(async move {
            sup_stop.stop().await;
        });
        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
        // Advance past the 2s in-flight readiness delay so stop() awaits task completion.
        pump_virtual_clock(2).await;
        stop_fut.await.unwrap();

        assert_eq!(sup.status(), GatewayStatus::Stopped);
        assert_eq!(
            driver.live_count.load(Ordering::SeqCst),
            0,
            "stale spawned process must be killed and reaped immediately"
        );

        // Advance more time: status must remain Stopped and no extra spawns occur.
        pump_virtual_clock(60).await;
        assert_eq!(sup.status(), GatewayStatus::Stopped);
        assert_eq!(driver.spawn_calls.load(Ordering::SeqCst), 2);
        assert_eq!(driver.live_count.load(Ordering::SeqCst), 0);
    }
}
