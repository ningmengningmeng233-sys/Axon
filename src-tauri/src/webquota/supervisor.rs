use crate::config::ProxyMode;
use crate::tunnel::net_diag::{normalize_proxy_entry, resolve_proxy_url};
pub use crate::webquota::GatewayStatus;
use crate::webquota::WebQuotaSecrets;
use std::collections::HashMap;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex as StdMutex, OnceLock, RwLock as StdRwLock};
use std::time::{Duration, Instant};
use tokio::process::Child;
use tokio::sync::Mutex as AsyncMutex;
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

#[derive(Clone)]
struct LaunchSpec {
    bin: PathBuf,
    gateway_port: u16,
    data_dir: PathBuf,
    secrets: WebQuotaSecrets,
    proxy_url: Option<String>,
}

pub struct GatewaySupervisor {
    child: Arc<AsyncMutex<Option<Child>>>,
    status: Arc<StdRwLock<GatewayStatus>>,
    watchdog_cancel: StdMutex<Option<CancellationToken>>,
}

impl Default for GatewaySupervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl GatewaySupervisor {
    pub fn new() -> Self {
        Self {
            child: Arc::new(AsyncMutex::new(None)),
            status: Arc::new(StdRwLock::new(GatewayStatus::Stopped)),
            watchdog_cancel: StdMutex::new(None),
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
        self.stop().await;

        if let Ok(mut g) = self.status.write() {
            *g = GatewayStatus::Starting;
        }

        let spec = LaunchSpec {
            bin: bin.to_path_buf(),
            gateway_port,
            data_dir: data_dir.to_path_buf(),
            secrets: secrets.clone(),
            proxy_url: proxy_url.filter(|s| !s.trim().is_empty()),
        };

        match spawn_and_wait_ready(&spec).await {
            Ok(child) => {
                let pid = child.id().unwrap_or(0);
                {
                    let mut guard = self.child.lock().await;
                    *guard = Some(child);
                }
                if let Ok(mut g) = self.status.write() {
                    *g = GatewayStatus::Running {
                        pid,
                        port: gateway_port,
                    };
                }
                self.spawn_watchdog(spec);
                Ok(())
            }
            Err(err) => {
                if let Ok(mut g) = self.status.write() {
                    *g = GatewayStatus::Backoff {
                        retry_in_secs: next_backoff(0).as_secs(),
                        last_error: err.clone(),
                    };
                }
                Err(err)
            }
        }
    }

    pub async fn stop(&self) {
        if let Ok(mut guard) = self.watchdog_cancel.lock() {
            if let Some(tok) = guard.take() {
                tok.cancel();
            }
        }
        let mut child_guard = self.child.lock().await;
        if let Some(mut child) = child_guard.take() {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
        if let Ok(mut g) = self.status.write() {
            *g = GatewayStatus::Stopped;
        }
    }

    fn spawn_watchdog(&self, spec: LaunchSpec) {
        let cancel = CancellationToken::new();
        if let Ok(mut guard) = self.watchdog_cancel.lock() {
            if let Some(prev) = guard.take() {
                prev.cancel();
            }
            *guard = Some(cancel.clone());
        }

        let child_arc = Arc::clone(&self.child);
        let status_arc = Arc::clone(&self.status);

        tokio::spawn(async move {
            let mut consecutive_failures: u32 = 0;
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = tokio::time::sleep(Duration::from_secs(10)) => {}
                }
                if cancel.is_cancelled() {
                    break;
                }

                let dead_reason: Option<String> = {
                    let mut guard = child_arc.lock().await;
                    match guard.as_mut() {
                        Some(child) => match child.try_wait() {
                            Ok(None) => {
                                let addr = format!("127.0.0.1:{}", spec.gateway_port);
                                if tcp_probe_addr(&addr) {
                                    None
                                } else {
                                    let _ = child.kill().await;
                                    let _ = child.wait().await;
                                    *guard = None;
                                    Some("网关端口无响应".to_string())
                                }
                            }
                            Ok(Some(exit_status)) => {
                                *guard = None;
                                Some(format!("网关进程已退出 ({})", exit_status))
                            }
                            Err(e) => {
                                *guard = None;
                                Some(format!("网关状态检测失败: {}", e))
                            }
                        },
                        None => Some("网关进程未运行".to_string()),
                    }
                };

                let Some(mut last_error) = dead_reason else {
                    consecutive_failures = 0;
                    continue;
                };

                loop {
                    if cancel.is_cancelled() {
                        return;
                    }
                    let delay = next_backoff(consecutive_failures);
                    consecutive_failures = consecutive_failures.saturating_add(1);
                    if let Ok(mut g) = status_arc.write() {
                        *g = GatewayStatus::Backoff {
                            retry_in_secs: delay.as_secs(),
                            last_error: last_error.clone(),
                        };
                    }

                    tokio::select! {
                        _ = cancel.cancelled() => return,
                        _ = tokio::time::sleep(delay) => {}
                    }
                    if cancel.is_cancelled() {
                        return;
                    }

                    if let Ok(mut g) = status_arc.write() {
                        *g = GatewayStatus::Starting;
                    }

                    match spawn_and_wait_ready(&spec).await {
                        Ok(new_child) => {
                            let pid = new_child.id().unwrap_or(0);
                            {
                                let mut guard = child_arc.lock().await;
                                *guard = Some(new_child);
                            }
                            if let Ok(mut g) = status_arc.write() {
                                *g = GatewayStatus::Running {
                                    pid,
                                    port: spec.gateway_port,
                                };
                            }
                            let base = format!("http://127.0.0.1:{}", spec.gateway_port);
                            let _ = apply_runtime_config(&base, &spec.secrets.admin_token).await;
                            consecutive_failures = 0;
                            break;
                        }
                        Err(err) => {
                            last_error = err;
                        }
                    }
                }
            }
        });
    }
}

impl Drop for GatewaySupervisor {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.watchdog_cancel.lock() {
            if let Some(tok) = guard.take() {
                tok.cancel();
            }
        }
    }
}

async fn spawn_and_wait_ready(spec: &LaunchSpec) -> Result<Child, String> {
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
    let deadline = Instant::now() + Duration::from_secs(15);

    loop {
        if let Ok(Some(exit_status)) = child.try_wait() {
            return Err(format!("网关启动后立即退出 ({})", exit_status));
        }
        if let Ok(resp) = client
            .get(&models_url)
            .header(reqwest::header::AUTHORIZATION, &auth_header)
            .send()
            .await
        {
            if resp.status().is_success() {
                if db_path.is_file() {
                    restrict_file_perms(&db_path);
                }
                return Ok(child);
            }
        }
        if Instant::now() >= deadline {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err("等待网关就绪超时（15 秒）".to_string());
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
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

    let mut doc: serde_json::Value = get_resp
        .json()
        .await
        .map_err(|e| format!("解析网关运行配置失败: {}", e))?;
    let Some(obj) = doc.as_object_mut() else {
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
        .json(&doc)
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

fn reset_debounce_map() -> &'static StdMutex<HashMap<String, Instant>> {
    static MAP: OnceLock<StdMutex<HashMap<String, Instant>>> = OnceLock::new();
    MAP.get_or_init(|| StdMutex::new(HashMap::new()))
}

pub async fn reset_cooled_proxies(base: &str, admin_token: &str) -> Result<Vec<String>, String> {
    let clean_base = base.trim_end_matches('/').to_string();
    {
        let mut guard = reset_debounce_map()
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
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
        guard.insert(clean_base, Instant::now());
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
}
