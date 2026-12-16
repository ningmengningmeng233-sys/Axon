use async_trait::async_trait;
use crate::config::ProxyMode;
use crate::tunnel::net_diag::{normalize_proxy_entry, resolve_proxy_url};
use crate::webquota::route::{ReadyRole, ReadyV1};
pub use crate::webquota::GatewayStatus;
use crate::webquota::WebQuotaSecrets;
use std::collections::{HashMap, VecDeque};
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
const STOP_TASK_TIMEOUT: Duration = Duration::from_secs(5);
const RECOVERY_WINDOW: Duration = Duration::from_secs(300);
const MAX_RECOVERIES_PER_WINDOW: usize = 3;
const HEALTH_FAILURE_THRESHOLD: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NonRetryableReason {
    ManualStop,
    UnverifiedIdentity,
    Revoked,
    ConfigConflict,
    SignatureMismatch,
}

impl NonRetryableReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ManualStop => "manual_stop",
            Self::UnverifiedIdentity => "unverified_identity",
            Self::Revoked => "revoked",
            Self::ConfigConflict => "config_conflict",
            Self::SignatureMismatch => "signature_mismatch",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HealthCheckOutcome {
    Healthy,
    ProbeFailed(String),
    ProcessExited(String),
    NonRetryable(NonRetryableReason, String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WatchdogPolicy {
    pub health_failure_threshold: u32,
    pub max_recoveries_per_window: usize,
    pub recovery_window: Duration,
    pub health_poll_interval: Duration,
}

impl Default for WatchdogPolicy {
    fn default() -> Self {
        Self {
            health_failure_threshold: HEALTH_FAILURE_THRESHOLD,
            max_recoveries_per_window: MAX_RECOVERIES_PER_WINDOW,
            recovery_window: RECOVERY_WINDOW,
            health_poll_interval: HEALTH_POLL_INTERVAL,
        }
    }
}

#[derive(Clone)]
struct LaunchSpec {
    instance_id: String,
    epoch: u64,
    bin: PathBuf,
    gateway_port: u16,
    db_path: PathBuf,
    secrets: WebQuotaSecrets,
    proxy_url: Option<String>,
}

#[async_trait]
trait ManagedProcess: Send + Sync {
    fn pid(&self) -> u32;
    async fn check_healthy(&mut self, gateway_port: u16) -> HealthCheckOutcome;
    async fn kill_and_wait(&mut self);
}

#[async_trait]
trait GatewayDriver: Send + Sync {
    async fn spawn_and_wait_ready(
        &self,
        spec: &LaunchSpec,
        cancel: &CancellationToken,
    ) -> Result<Box<dyn ManagedProcess>, LaunchFailure>;

    async fn on_restarted(&self, spec: &LaunchSpec);
}

#[derive(Debug, Clone)]
enum LaunchFailure {
    Retryable(String),
    NonRetryable(NonRetryableReason, String),
}

struct RealManagedProcess {
    child: Option<Child>,
    #[cfg(windows)]
    job: Option<win32job::Job>,
    #[cfg(unix)]
    pgid: Option<i32>,
    #[cfg(unix)]
    _liveness_write_fd: Option<std::os::unix::io::OwnedFd>,
}

#[async_trait]
impl ManagedProcess for RealManagedProcess {
    fn pid(&self) -> u32 {
        self.child.as_ref().and_then(|c| c.id()).unwrap_or(0)
    }

    async fn check_healthy(&mut self, gateway_port: u16) -> HealthCheckOutcome {
        let Some(child) = self.child.as_mut() else {
            return HealthCheckOutcome::ProcessExited("网关进程未运行".to_string());
        };
        match child.try_wait() {
            Ok(None) => {
                let addr = format!("127.0.0.1:{}", gateway_port);
                if tcp_probe_addr(&addr) {
                    HealthCheckOutcome::Healthy
                } else {
                    HealthCheckOutcome::ProbeFailed("网关端口无响应".to_string())
                }
            }
            Ok(Some(exit_status)) => {
                self.child = None;
                HealthCheckOutcome::ProcessExited(format!("网关进程已退出 ({})", exit_status))
            }
            Err(e) => {
                self.child = None;
                HealthCheckOutcome::ProcessExited(format!("网关状态检测失败: {}", e))
            }
        }
    }

    async fn kill_and_wait(&mut self) {
        #[cfg(windows)]
        {
            if let Some(ref job) = self.job {
                let _ = crate::platform::win::terminate_job(job);
            }
        }
        #[cfg(unix)]
        {
            // Closing parent-end of liveness pipe signals child tree to exit.
            self._liveness_write_fd = None;
            if let Some(pgid) = self.pgid.take() {
                if pgid > 0 {
                    unsafe {
                        let _ = libc::killpg(pgid, libc::SIGTERM);
                    }
                }
            }
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.kill().await;
            let _ = tokio::time::timeout(Duration::from_secs(3), child.wait()).await;
        }
        #[cfg(unix)]
        {
            if let Some(pgid) = self.pgid.take() {
                if pgid > 0 {
                    unsafe {
                        let _ = libc::killpg(pgid, libc::SIGKILL);
                    }
                }
            }
        }
        #[cfg(windows)]
        {
            self.job = None;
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
    ) -> Result<Box<dyn ManagedProcess>, LaunchFailure> {
        spawn_and_wait_ready(spec, cancel).await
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
    last_ready: Arc<StdRwLock<Option<ReadyV1>>>,
    last_stop_reason: Arc<StdRwLock<Option<String>>>,
    policy: WatchdogPolicy,
    driver: Arc<dyn GatewayDriver>,
}

impl Default for GatewaySupervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl GatewaySupervisor {
    pub fn new() -> Self {
        Self::with_driver_and_policy(Arc::new(RealGatewayDriver), WatchdogPolicy::default())
    }

    #[cfg(test)]
    fn with_driver(driver: Arc<dyn GatewayDriver>) -> Self {
        Self::with_driver_and_policy(driver, WatchdogPolicy::default())
    }

    fn with_driver_and_policy(driver: Arc<dyn GatewayDriver>, policy: WatchdogPolicy) -> Self {
        Self {
            child: Arc::new(AsyncMutex::new(None)),
            status: Arc::new(StdRwLock::new(GatewayStatus::Stopped)),
            generation: Arc::new(AtomicU64::new(0)),
            active_cancel: Arc::new(StdMutex::new(None)),
            task_handle: AsyncMutex::new(None),
            op_lock: AsyncMutex::new(()),
            last_ready: Arc::new(StdRwLock::new(None)),
            last_stop_reason: Arc::new(StdRwLock::new(None)),
            policy,
            driver,
        }
    }

    pub fn status(&self) -> GatewayStatus {
        self.status
            .read()
            .map(|g| g.clone())
            .unwrap_or(GatewayStatus::Stopped)
    }

    pub fn last_ready(&self) -> Option<ReadyV1> {
        self.last_ready.read().ok().and_then(|g| g.clone())
    }

    pub fn last_stop_reason(&self) -> Option<String> {
        self.last_stop_reason.read().ok().and_then(|g| g.clone())
    }

    pub async fn start(
        &self,
        bin: &Path,
        gateway_port: u16,
        data_dir: &Path,
        secrets: &WebQuotaSecrets,
        proxy_url: Option<String>,
    ) -> Result<(), String> {
        let db_path = data_dir.join("webquota").join("gemini.db");
        self.start_for_instance(
            "default",
            1,
            bin,
            gateway_port,
            &db_path,
            secrets,
            proxy_url,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn start_for_instance(
        &self,
        instance_id: &str,
        epoch: u64,
        bin: &Path,
        gateway_port: u16,
        db_path: &Path,
        secrets: &WebQuotaSecrets,
        proxy_url: Option<String>,
    ) -> Result<(), String> {
        let spec = LaunchSpec {
            instance_id: instance_id.to_string(),
            epoch,
            bin: bin.to_path_buf(),
            gateway_port,
            db_path: db_path.to_path_buf(),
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
            if let Ok(mut r) = self.last_stop_reason.write() {
                *r = None;
            }

            let cancel = CancellationToken::new();
            if let Ok(mut guard) = self.active_cancel.lock() {
                *guard = Some(cancel.clone());
            }

            let (ready_tx, ready_rx) = oneshot::channel::<Result<(), String>>();
            let child_arc = Arc::clone(&self.child);
            let status_arc = Arc::clone(&self.status);
            let gen_arc = Arc::clone(&self.generation);
            let ready_arc = Arc::clone(&self.last_ready);
            let stop_reason_arc = Arc::clone(&self.last_stop_reason);
            let driver = Arc::clone(&self.driver);
            let policy = self.policy;
            let cancel_bg = cancel.clone();

            let jh = tokio::spawn(async move {
                run_lifecycle_loop(
                    my_gen,
                    cancel_bg,
                    spec,
                    policy,
                    driver,
                    child_arc,
                    status_arc,
                    gen_arc,
                    ready_arc,
                    stop_reason_arc,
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
        if let Ok(mut r) = self.last_ready.write() {
            *r = None;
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

fn prune_and_check_recovery_budget(
    history: &mut VecDeque<tokio::time::Instant>,
    now: tokio::time::Instant,
    window: Duration,
    max_recoveries: usize,
) -> bool {
    while let Some(&front) = history.front() {
        if now.duration_since(front) >= window {
            history.pop_front();
        } else {
            break;
        }
    }
    history.len() < max_recoveries
}

#[allow(clippy::too_many_arguments)]
async fn run_lifecycle_loop(
    my_gen: u64,
    cancel: CancellationToken,
    spec: LaunchSpec,
    policy: WatchdogPolicy,
    driver: Arc<dyn GatewayDriver>,
    child_arc: Arc<AsyncMutex<Option<Box<dyn ManagedProcess>>>>,
    status_arc: Arc<StdRwLock<GatewayStatus>>,
    gen_arc: Arc<AtomicU64>,
    ready_arc: Arc<StdRwLock<Option<ReadyV1>>>,
    stop_reason_arc: Arc<StdRwLock<Option<String>>>,
    ready_tx: oneshot::Sender<Result<(), String>>,
) {
    let mut ready_tx = Some(ready_tx);
    let mut recovery_history: VecDeque<tokio::time::Instant> = VecDeque::new();
    let mut backoff_attempt: u32 = 0;
    let mut ready_seq: u64 = 0;
    let mut consecutive_health_failures: u32 = 0;

    let is_stale = || cancel.is_cancelled() || gen_arc.load(Ordering::SeqCst) != my_gen;

    let publish_ready = |port: u16, seq: &mut u64| {
        *seq += 1;
        if let Ok(mut rg) = ready_arc.write() {
            *rg = Some(ReadyV1 {
                schema: 1,
                instance_id: spec.instance_id.clone(),
                epoch: spec.epoch,
                role: ReadyRole::Gateway,
                seq: *seq,
                port,
                capabilities: vec![
                    "web_channel".to_string(),
                    "auto_delete_conversation".to_string(),
                ],
            });
        }
    };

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
            publish_ready(spec.gateway_port, &mut ready_seq);
            if let Some(tx) = ready_tx.take() {
                let _ = tx.send(Ok(()));
            }
            None
        }
        Err(LaunchFailure::NonRetryable(reason, msg)) => {
            let full = format!("{} ({})", msg, reason.as_str());
            if let Ok(mut sr) = stop_reason_arc.write() {
                *sr = Some(full.clone());
            }
            if let Ok(mut g) = status_arc.write() {
                *g = GatewayStatus::Stopped;
            }
            if let Some(tx) = ready_tx.take() {
                let _ = tx.send(Err(full));
            }
            return;
        }
        Err(LaunchFailure::Retryable(err)) => {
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
                let now = tokio::time::Instant::now();
                if !prune_and_check_recovery_budget(
                    &mut recovery_history,
                    now,
                    policy.recovery_window,
                    policy.max_recoveries_per_window,
                ) {
                    let limit_msg = format!(
                        "5 分钟内恢复次数已达上限（{} 次），已停止自动重启: {}",
                        policy.max_recoveries_per_window, last_error
                    );
                    if let Ok(mut sr) = stop_reason_arc.write() {
                        *sr = Some(limit_msg.clone());
                    }
                    if let Ok(mut g) = status_arc.write() {
                        *g = GatewayStatus::Stopped;
                    }
                    if let Some(tx) = ready_tx.take() {
                        let _ = tx.send(Err(limit_msg));
                    }
                    return;
                }

                let delay = next_backoff(backoff_attempt);
                backoff_attempt = backoff_attempt.saturating_add(1);
                recovery_history.push_back(now);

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
                        consecutive_health_failures = 0;
                        publish_ready(spec.gateway_port, &mut ready_seq);
                        tokio::select! {
                            _ = cancel.cancelled() => return,
                            _ = driver.on_restarted(&spec) => {}
                        }
                        break;
                    }
                    Err(LaunchFailure::NonRetryable(reason, msg)) => {
                        let full = format!("{} ({})", msg, reason.as_str());
                        if let Ok(mut sr) = stop_reason_arc.write() {
                            *sr = Some(full);
                        }
                        if let Ok(mut g) = status_arc.write() {
                            *g = GatewayStatus::Stopped;
                        }
                        return;
                    }
                    Err(LaunchFailure::Retryable(err)) => {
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
            _ = tokio::time::sleep(policy.health_poll_interval) => {}
        }
        if is_stale() {
            return;
        }

        enum PollDecision {
            Healthy,
            PendingFailure,
            Recover(String),
            StopNonRetryable(String),
        }

        let decision = {
            let mut guard = child_arc.lock().await;
            if is_stale() {
                return;
            }
            match guard.as_mut() {
                Some(proc) => match proc.check_healthy(spec.gateway_port).await {
                    HealthCheckOutcome::Healthy => {
                        consecutive_health_failures = 0;
                        PollDecision::Healthy
                    }
                    HealthCheckOutcome::ProbeFailed(reason) => {
                        consecutive_health_failures = consecutive_health_failures.saturating_add(1);
                        if consecutive_health_failures >= policy.health_failure_threshold {
                            let mut old = guard.take();
                            drop(guard);
                            if let Some(ref mut p) = old {
                                p.kill_and_wait().await;
                            }
                            PollDecision::Recover(format!(
                                "连续 {} 次健康检查失败: {}",
                                consecutive_health_failures, reason
                            ))
                        } else {
                            PollDecision::PendingFailure
                        }
                    }
                    HealthCheckOutcome::ProcessExited(reason) => {
                        let mut old = guard.take();
                        drop(guard);
                        if let Some(ref mut p) = old {
                            p.kill_and_wait().await;
                        }
                        PollDecision::Recover(reason)
                    }
                    HealthCheckOutcome::NonRetryable(reason, msg) => {
                        let mut old = guard.take();
                        drop(guard);
                        if let Some(ref mut p) = old {
                            p.kill_and_wait().await;
                        }
                        PollDecision::StopNonRetryable(format!("{} ({})", msg, reason.as_str()))
                    }
                },
                None => PollDecision::Recover("网关进程未运行".to_string()),
            }
        };

        match decision {
            PollDecision::Healthy => {
                // Only reset backoff schedule after sustained healthy polls beyond window.
                if let Some(&last_rec) = recovery_history.back() {
                    if tokio::time::Instant::now().duration_since(last_rec) >= policy.recovery_window {
                        backoff_attempt = 0;
                    }
                } else {
                    backoff_attempt = 0;
                }
            }
            PollDecision::PendingFailure => {}
            PollDecision::Recover(reason) => {
                consecutive_health_failures = 0;
                pending_backoff_error = Some(reason);
            }
            PollDecision::StopNonRetryable(msg) => {
                if let Ok(mut sr) = stop_reason_arc.write() {
                    *sr = Some(msg);
                }
                if let Ok(mut g) = status_arc.write() {
                    *g = GatewayStatus::Stopped;
                }
                return;
            }
        }
    }
}

async fn spawn_and_wait_ready(
    spec: &LaunchSpec,
    cancel: &CancellationToken,
) -> Result<Box<dyn ManagedProcess>, LaunchFailure> {
    if cancel.is_cancelled() {
        return Err(LaunchFailure::NonRetryable(
            NonRetryableReason::ManualStop,
            "网关启动已取消".to_string(),
        ));
    }
    if !spec.bin.is_file() {
        return Err(LaunchFailure::NonRetryable(
            NonRetryableReason::UnverifiedIdentity,
            format!("网关可执行文件不存在: {}", spec.bin.display()),
        ));
    }

    let db_parent = spec
        .db_path
        .parent()
        .ok_or_else(|| LaunchFailure::Retryable("无效网关数据库路径".to_string()))?;
    std::fs::create_dir_all(db_parent)
        .map_err(|e| LaunchFailure::Retryable(format!("创建网页额度数据目录失败: {}", e)))?;
    restrict_dir_perms(db_parent);

    if spec.db_path.is_file() {
        restrict_file_perms(&spec.db_path);
    }

    let mut cmd = tokio::process::Command::new(&spec.bin);
    cmd.arg("--port")
        .arg(spec.gateway_port.to_string())
        .arg("--admin-token")
        .arg(&spec.secrets.admin_token)
        .arg("--api-key")
        .arg(&spec.secrets.gateway_api_key)
        .arg("--db")
        .arg(&spec.db_path);

    if let Some(ref px) = spec.proxy_url {
        cmd.arg("--proxy").arg(px);
    }

    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);

    #[cfg(windows)]
    let win_job = {
        use win32job::{ExtendedLimitInfo, Job};
        let mut info = ExtendedLimitInfo::new();
        info.limit_kill_on_job_close();
        let job = Job::create_with_limit_info(&info).map_err(|e| {
            LaunchFailure::Retryable(format!("创建网关 Job Object 失败: {}", e))
        })?;
        cmd.creation_flags(CREATE_NO_WINDOW_FLAG);
        job
    };

    #[cfg(unix)]
    let liveness_write_fd = {
        use std::os::unix::io::{FromRawFd, IntoRawFd, OwnedFd};
        let mut fds = [0i32; 2];
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(LaunchFailure::Retryable("创建进程存活管道失败".to_string()));
        }
        let read_fd = unsafe { OwnedFd::from_raw_fd(fds[0]) };
        let write_fd = unsafe { OwnedFd::from_raw_fd(fds[1]) };
        cmd.process_group(0);
        // Pass read end fd into child environment/inheritance while keeping write end in parent.
        let raw_read = read_fd.into_raw_fd();
        cmd.env("LINGOHUB_PARENT_LIVENESS_FD", raw_read.to_string());
        Some((write_fd, raw_read))
    };

    let mut child = cmd
        .spawn()
        .map_err(|e| LaunchFailure::Retryable(format!("启动网页额度网关失败: {}", e)))?;

    #[cfg(unix)]
    let (liveness_write_fd, pgid) = {
        let (write_fd, raw_read) = liveness_write_fd.expect("pipe created");
        unsafe {
            let _ = libc::close(raw_read);
        }
        let pgid = child.id().map(|id| id as i32);
        (Some(write_fd), pgid)
    };

    #[cfg(windows)]
    {
        if let Some(raw_handle) = child.raw_handle() {
            if let Err(err) = win_job.assign_process(raw_handle as isize) {
                let already_exited = matches!(child.try_wait(), Ok(Some(_)));
                if !already_exited {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    return Err(LaunchFailure::Retryable(format!(
                        "纳管网关进程到 Job Object 失败: {}",
                        err
                    )));
                }
            }
        }
    }

    let client = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(2))
        .build()
        .map_err(|e| LaunchFailure::Retryable(format!("创建网关探活客户端失败: {}", e)))?;

    let models_url = format!("http://127.0.0.1:{}/v1/models", spec.gateway_port);
    let auth_header = format!("Bearer {}", spec.secrets.gateway_api_key);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);

    loop {
        if cancel.is_cancelled() {
            #[cfg(windows)]
            let _ = crate::platform::win::terminate_job(&win_job);
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(LaunchFailure::NonRetryable(
                NonRetryableReason::ManualStop,
                "网关启动已取消".to_string(),
            ));
        }
        if let Ok(Some(exit_status)) = child.try_wait() {
            return Err(LaunchFailure::Retryable(format!(
                "网关启动后立即退出 ({})",
                exit_status
            )));
        }
        let probe_res = tokio::select! {
            _ = cancel.cancelled() => {
                #[cfg(windows)]
                let _ = crate::platform::win::terminate_job(&win_job);
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Err(LaunchFailure::NonRetryable(
                    NonRetryableReason::ManualStop,
                    "网关启动已取消".to_string(),
                ));
            }
            res = client
                .get(&models_url)
                .header(reqwest::header::AUTHORIZATION, &auth_header)
                .send() => res,
        };
        if let Ok(resp) = probe_res {
            if resp.status().is_success() {
                if spec.db_path.is_file() {
                    restrict_file_perms(&spec.db_path);
                }
                return Ok(Box::new(RealManagedProcess {
                    child: Some(child),
                    #[cfg(windows)]
                    job: Some(win_job),
                    #[cfg(unix)]
                    pgid,
                    #[cfg(unix)]
                    _liveness_write_fd: liveness_write_fd,
                }));
            }
        }
        if tokio::time::Instant::now() >= deadline {
            #[cfg(windows)]
            let _ = crate::platform::win::terminate_job(&win_job);
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(LaunchFailure::Retryable(
                "等待网关就绪超时（15 秒）".to_string(),
            ));
        }
        tokio::select! {
            _ = cancel.cancelled() => {
                #[cfg(windows)]
                let _ = crate::platform::win::terminate_job(&win_job);
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Err(LaunchFailure::NonRetryable(
                    NonRetryableReason::ManualStop,
                    "网关启动已取消".to_string(),
                ));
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeConfigVerifyReport {
    pub web_channel: bool,
    pub multi_turn: bool,
    pub max_prompt_bytes: i64,
    pub stream_idle_timeout_sec: i64,
    pub request_timeout_sec: i64,
    pub auto_delete_conversation: bool,
    pub proxy_cooldown_min: i64,
    pub per_ip_concurrent: i64,
    pub per_ip_rpm: i64,
    pub per_ip_rph: i64,
}

fn unwrap_gateway_config_object(doc: serde_json::Value) -> Result<serde_json::Value, String> {
    let inner = doc
        .get("config")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or(doc);
    if !inner.is_object() {
        return Err("网关运行配置不是 JSON 对象".to_string());
    }
    Ok(inner)
}

pub async fn apply_runtime_config_verified(
    base: &str,
    admin_token: &str,
) -> Result<RuntimeConfigVerifyReport, String> {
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
    let mut cfg_doc = unwrap_gateway_config_object(doc)?;
    let obj = cfg_doc
        .as_object_mut()
        .ok_or_else(|| "网关运行配置不是 JSON 对象".to_string())?;

    // Q1–Q5 verified gateway tuning keys (strictly keeping max_prompt_bytes=128000 for message.txt threshold).
    obj.insert("web_channel".to_string(), serde_json::json!(true));
    obj.insert("multi_turn".to_string(), serde_json::json!(false));
    obj.insert("max_prompt_bytes".to_string(), serde_json::json!(128000));
    obj.insert(
        "stream_idle_timeout_sec".to_string(),
        serde_json::json!(180),
    );
    obj.insert("request_timeout_sec".to_string(), serde_json::json!(360));
    obj.insert(
        "auto_delete_conversation".to_string(),
        serde_json::json!(true),
    );
    obj.insert("proxy_cooldown_min".to_string(), serde_json::json!(1));
    obj.insert("per_ip_concurrent".to_string(), serde_json::json!(16));
    obj.insert("per_ip_rpm".to_string(), serde_json::json!(60));
    obj.insert("per_ip_rph".to_string(), serde_json::json!(1200));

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

    // Read-back verification (GET /admin/api/config after PUT).
    let verify_resp = client
        .get(&url)
        .header(reqwest::header::AUTHORIZATION, &auth_header)
        .send()
        .await
        .map_err(|e| format!("回读核验网关运行配置失败: {}", e))?;
    if !verify_resp.status().is_success() {
        return Err(format!(
            "回读核验网关运行配置返回 HTTP {}",
            verify_resp.status().as_u16()
        ));
    }
    let verify_doc: serde_json::Value = verify_resp
        .json()
        .await
        .map_err(|e| format!("解析回读核验配置失败: {}", e))?;
    let verified = unwrap_gateway_config_object(verify_doc)?;
    let vobj = verified
        .as_object()
        .ok_or_else(|| "回读核验配置不是 JSON 对象".to_string())?;

    let expect_bool = |key: &str, expected: bool| -> Result<bool, String> {
        let actual = vobj.get(key).and_then(|v| v.as_bool());
        if actual == Some(expected) {
            Ok(expected)
        } else {
            Err(format!(
                "回读核验失败: {} 期望 {}, 实际 {:?}",
                key, expected, actual
            ))
        }
    };
    let expect_i64 = |key: &str, expected: i64| -> Result<i64, String> {
        let actual = vobj.get(key).and_then(|v| v.as_i64());
        if actual == Some(expected) {
            Ok(expected)
        } else {
            Err(format!(
                "回读核验失败: {} 期望 {}, 实际 {:?}",
                key, expected, actual
            ))
        }
    };

    Ok(RuntimeConfigVerifyReport {
        web_channel: expect_bool("web_channel", true)?,
        multi_turn: expect_bool("multi_turn", false)?,
        max_prompt_bytes: expect_i64("max_prompt_bytes", 128000)?,
        stream_idle_timeout_sec: expect_i64("stream_idle_timeout_sec", 180)?,
        request_timeout_sec: expect_i64("request_timeout_sec", 360)?,
        auto_delete_conversation: expect_bool("auto_delete_conversation", true)?,
        proxy_cooldown_min: expect_i64("proxy_cooldown_min", 1)?,
        per_ip_concurrent: expect_i64("per_ip_concurrent", 16)?,
        per_ip_rpm: expect_i64("per_ip_rpm", 60)?,
        per_ip_rph: expect_i64("per_ip_rph", 1200)?,
    })
}

pub async fn apply_runtime_config(base: &str, admin_token: &str) -> Result<(), String> {
    apply_runtime_config_verified(base, admin_token)
        .await
        .map(|_| ())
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

/// B02 managed recovery backoff schedule: `1s / 2s / 4s`.
pub fn next_backoff(attempt: u32) -> Duration {
    match attempt {
        0 => Duration::from_secs(1),
        1 => Duration::from_secs(2),
        _ => Duration::from_secs(4),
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
    fn watchdog_backs_off_1_2_4_seconds() {
        let seq: Vec<u64> = (0..5).map(|n| next_backoff(n).as_secs()).collect();
        assert_eq!(seq, vec![1, 2, 4, 4, 4]);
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
    async fn apply_runtime_config_put_full_document_and_verifies_readback() {
        #[derive(Clone, Default)]
        struct Capture {
            put_auth: Arc<StdMutex<Option<String>>>,
            stored_cfg: Arc<StdMutex<serde_json::Value>>,
        }
        let cap = Capture {
            put_auth: Arc::new(StdMutex::new(None)),
            stored_cfg: Arc::new(StdMutex::new(serde_json::json!({
                "web_channel": false,
                "auto_delete_conversation": false,
                "proxy_cooldown_min": 5,
                "multi_turn": true,
                "stream_idle_timeout_sec": 30,
                "request_timeout_sec": 180,
                "max_prompt_bytes": 4096,
                "per_ip_concurrent": 5,
                "per_ip_rpm": 30,
                "per_ip_rph": 80,
                "unknown_custom_field": "preserve-me",
                "nested_extra": {"k": 42}
            }))),
        };
        let app = Router::new()
            .route(
                "/admin/api/config",
                get(|AxumState(cap): AxumState<Capture>| async move {
                    Json(cap.stored_cfg.lock().unwrap().clone())
                })
                .put(
                    |AxumState(cap): AxumState<Capture>, headers: HeaderMap, body: Bytes| async move {
                        let auth = headers
                            .get(axum::http::header::AUTHORIZATION)
                            .and_then(|v| v.to_str().ok())
                            .map(ToString::to_string);
                        *cap.put_auth.lock().unwrap() = auth;
                        let val: serde_json::Value = serde_json::from_slice(&body).unwrap();
                        *cap.stored_cfg.lock().unwrap() = val;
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
        let report = apply_runtime_config_verified(&base, "adm-tok-xyz")
            .await
            .unwrap();
        assert!(report.web_channel);
        assert!(!report.multi_turn);
        assert_eq!(report.max_prompt_bytes, 128000);
        assert_eq!(report.stream_idle_timeout_sec, 180);
        assert_eq!(report.request_timeout_sec, 360);
        assert!(report.auto_delete_conversation);
        assert_eq!(report.proxy_cooldown_min, 1);
        assert_eq!(report.per_ip_concurrent, 16);
        assert_eq!(report.per_ip_rpm, 60);
        assert_eq!(report.per_ip_rph, 1200);

        assert_eq!(
            cap.put_auth.lock().unwrap().as_deref(),
            Some("Bearer adm-tok-xyz")
        );
        let body = cap.stored_cfg.lock().unwrap().clone();
        assert_eq!(body["unknown_custom_field"], "preserve-me");
        assert_eq!(body["nested_extra"]["k"], 42);
        srv.abort();
    }

    #[tokio::test]
    async fn apply_runtime_config_unwraps_gateway_config_envelope_and_detects_readback_mismatch() {
        let stored: Arc<StdMutex<serde_json::Value>> = Arc::new(StdMutex::new(serde_json::json!({
            "retry_attempts": 2,
            "proxy_cooldown_min": 120,
            "multi_turn": true,
            "stream_idle_timeout_sec": 30,
            "max_prompt_bytes": 65536
        })));
        let put_body: Arc<StdMutex<Option<serde_json::Value>>> = Arc::new(StdMutex::new(None));
        let stored_get = Arc::clone(&stored);
        let stored_put = Arc::clone(&stored);
        let put_cap = Arc::clone(&put_body);

        let app = Router::new().route(
            "/admin/api/config",
            get(move || {
                let s = Arc::clone(&stored_get);
                async move {
                    Json(serde_json::json!({
                        "config": s.lock().unwrap().clone(),
                        "deploy": { "port": 18083 },
                        "models": ["gemini-4-neon"]
                    }))
                }
            })
            .put(move |body: Bytes| {
                let s = Arc::clone(&stored_put);
                let p = Arc::clone(&put_cap);
                async move {
                    let val: serde_json::Value = serde_json::from_slice(&body).unwrap();
                    *p.lock().unwrap() = Some(val.clone());
                    *s.lock().unwrap() = val;
                    StatusCode::OK
                }
            }),
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        apply_runtime_config(&format!("http://{}", addr), "adm-tok")
            .await
            .unwrap();
        let body = put_body.lock().unwrap().clone().expect("PUT body");
        assert!(
            body.get("config").is_none(),
            "PUT body should be unwrapped inner config"
        );
        assert!(body.get("deploy").is_none());
        assert_eq!(body["retry_attempts"], 2);
        assert_eq!(body["web_channel"], true);
        assert_eq!(body["auto_delete_conversation"], true);
        assert_eq!(body["request_timeout_sec"], 360);
        assert_eq!(body["per_ip_concurrent"], 16);
        assert_eq!(body["per_ip_rpm"], 60);
        assert_eq!(body["per_ip_rph"], 1200);
        srv.abort();

        // Negative case: gateway ignores PUT and read-back reports old values -> must fail
        let bad_app = Router::new().route(
            "/admin/api/config",
            get(|| async {
                Json(serde_json::json!({
                    "config": {"web_channel": false, "max_prompt_bytes": 3800000}
                }))
            })
            .put(|| async { StatusCode::OK }),
        );
        let bad_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bad_addr = bad_listener.local_addr().unwrap();
        let bad_srv = tokio::spawn(async move {
            let _ = axum::serve(bad_listener, bad_app).await;
        });
        let err = apply_runtime_config(&format!("http://{}", bad_addr), "adm-tok")
            .await
            .expect_err("read-back mismatch must fail");
        assert!(err.contains("回读核验失败"), "unexpected error: {}", err);
        bad_srv.abort();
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
        outcomes: StdMutex<VecDeque<HealthCheckOutcome>>,
        default_healthy: Arc<std::sync::atomic::AtomicBool>,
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

        async fn check_healthy(&mut self, _gateway_port: u16) -> HealthCheckOutcome {
            if let Some(next) = self.outcomes.lock().unwrap().pop_front() {
                return next;
            }
            if self.default_healthy.load(Ordering::SeqCst) {
                HealthCheckOutcome::Healthy
            } else {
                HealthCheckOutcome::ProcessExited("mock gateway exited".to_string())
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
        Fail(LaunchFailure),
        Succeed {
            delay: Duration,
            healthy: Arc<std::sync::atomic::AtomicBool>,
            outcomes: Vec<HealthCheckOutcome>,
            ignore_cancel: bool,
        },
    }

    struct MockGatewayDriver {
        steps: StdMutex<VecDeque<MockLaunchStep>>,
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
        ) -> Result<Box<dyn ManagedProcess>, LaunchFailure> {
            self.spawn_calls.fetch_add(1, Ordering::SeqCst);
            if let Some(ref notify) = self.on_spawn_notify {
                notify.notify_waiters();
            }
            let step = self
                .steps
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| {
                    MockLaunchStep::Fail(LaunchFailure::Retryable("no more steps".to_string()))
                });
            match step {
                MockLaunchStep::Fail(err) => Err(err),
                MockLaunchStep::Succeed {
                    delay,
                    healthy,
                    outcomes,
                    ignore_cancel,
                } => {
                    if !delay.is_zero() {
                        if ignore_cancel {
                            tokio::time::sleep(delay).await;
                        } else {
                            tokio::select! {
                                _ = cancel.cancelled() => {
                                    return Err(LaunchFailure::NonRetryable(
                                        NonRetryableReason::ManualStop,
                                        "网关启动已取消".to_string(),
                                    ));
                                }
                                _ = tokio::time::sleep(delay) => {}
                            }
                        }
                    }
                    let pid = self.next_pid.fetch_add(1, Ordering::SeqCst) as u32;
                    self.live_count.fetch_add(1, Ordering::SeqCst);
                    Ok(Box::new(MockProcess {
                        pid,
                        live_count: Arc::clone(&self.live_count),
                        outcomes: StdMutex::new(outcomes.into()),
                        default_healthy: healthy,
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
        tokio::time::advance(Duration::from_secs(secs) + Duration::from_millis(2)).await;
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn supervisor_first_start_failure_enters_1_2_4_backoff_and_recovers() {
        tokio::time::pause();
        let healthy = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let driver = Arc::new(MockGatewayDriver::new(vec![
            MockLaunchStep::Fail(LaunchFailure::Retryable("initial fail 1".to_string())),
            MockLaunchStep::Fail(LaunchFailure::Retryable("retry fail 2".to_string())),
            MockLaunchStep::Succeed {
                delay: Duration::ZERO,
                healthy: Arc::clone(&healthy),
                outcomes: vec![],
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
                retry_in_secs: 1,
                last_error: "initial fail 1".to_string(),
            }
        );
        assert_eq!(driver.spawn_calls.load(Ordering::SeqCst), 1);

        // Advance 1s -> 2nd attempt fails -> enters 2s backoff
        pump_virtual_clock(1).await;
        assert_eq!(driver.spawn_calls.load(Ordering::SeqCst), 2);
        assert_eq!(
            sup.status(),
            GatewayStatus::Backoff {
                retry_in_secs: 2,
                last_error: "retry fail 2".to_string(),
            }
        );

        // Advance 2s -> 3rd attempt succeeds -> Running & ReadyV1 populated
        pump_virtual_clock(2).await;
        assert_eq!(driver.spawn_calls.load(Ordering::SeqCst), 3);
        assert!(matches!(sup.status(), GatewayStatus::Running { port: 18083, .. }));
        assert_eq!(driver.live_count.load(Ordering::SeqCst), 1);
        assert!(sup.last_ready().is_some());

        sup.stop().await;
        assert_eq!(sup.status(), GatewayStatus::Stopped);
        assert_eq!(driver.live_count.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn supervisor_requires_3_consecutive_health_failures_and_caps_at_3_recoveries_per_5min() {
        tokio::time::pause();
        let healthy = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let driver = Arc::new(MockGatewayDriver::new(vec![
            MockLaunchStep::Succeed {
                delay: Duration::ZERO,
                healthy: Arc::clone(&healthy),
                outcomes: vec![
                    // 2 consecutive probe failures followed by Healthy -> must NOT restart
                    HealthCheckOutcome::ProbeFailed("hiccup 1".into()),
                    HealthCheckOutcome::ProbeFailed("hiccup 2".into()),
                    HealthCheckOutcome::Healthy,
                    // 3 consecutive probe failures -> MUST trigger recovery 1 (backoff 1s)
                    HealthCheckOutcome::ProbeFailed("down 1".into()),
                    HealthCheckOutcome::ProbeFailed("down 2".into()),
                    HealthCheckOutcome::ProbeFailed("down 3".into()),
                ],
                ignore_cancel: false,
            },
            // Recovery 1 -> immediate exit -> triggers recovery 2 (backoff 2s)
            MockLaunchStep::Succeed {
                delay: Duration::ZERO,
                healthy: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                outcomes: vec![],
                ignore_cancel: false,
            },
            // Recovery 2 -> immediate exit -> triggers recovery 3 (backoff 4s)
            MockLaunchStep::Succeed {
                delay: Duration::ZERO,
                healthy: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                outcomes: vec![],
                ignore_cancel: false,
            },
            // Recovery 3 -> immediate exit -> 4th recovery within 5 min MUST STOP
            MockLaunchStep::Succeed {
                delay: Duration::ZERO,
                healthy: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                outcomes: vec![],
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

        // 2 probe failures + 1 healthy -> still 1 spawn!
        pump_virtual_clock(10).await;
        pump_virtual_clock(10).await;
        pump_virtual_clock(10).await;
        assert_eq!(driver.spawn_calls.load(Ordering::SeqCst), 1);
        assert!(matches!(sup.status(), GatewayStatus::Running { .. }));

        // 3 consecutive probe failures -> enters recovery 1 (1s backoff)
        pump_virtual_clock(10).await;
        pump_virtual_clock(10).await;
        pump_virtual_clock(10).await;
        assert!(matches!(
            sup.status(),
            GatewayStatus::Backoff { retry_in_secs: 1, .. }
        ));
        pump_virtual_clock(1).await;
        assert_eq!(driver.spawn_calls.load(Ordering::SeqCst), 2);

        // Process 2 exits -> recovery 2 (2s backoff)
        pump_virtual_clock(10).await;
        assert!(matches!(
            sup.status(),
            GatewayStatus::Backoff { retry_in_secs: 2, .. }
        ));
        pump_virtual_clock(2).await;
        assert_eq!(driver.spawn_calls.load(Ordering::SeqCst), 3);

        // Process 3 exits -> recovery 3 (4s backoff)
        pump_virtual_clock(10).await;
        assert!(matches!(
            sup.status(),
            GatewayStatus::Backoff { retry_in_secs: 4, .. }
        ));
        pump_virtual_clock(4).await;
        assert_eq!(driver.spawn_calls.load(Ordering::SeqCst), 4);

        // Process 4 exits within 5-minute window -> exceeds max 3 recoveries -> MUST STOP!
        pump_virtual_clock(10).await;
        assert_eq!(sup.status(), GatewayStatus::Stopped);
        assert!(sup
            .last_stop_reason()
            .unwrap_or_default()
            .contains("恢复次数已达上限"));
        assert_eq!(driver.live_count.load(Ordering::SeqCst), 0);

        // Even after waiting longer, no 5th spawn happens
        pump_virtual_clock(60).await;
        assert_eq!(driver.spawn_calls.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn supervisor_never_restarts_on_non_retryable_reasons() {
        for reason in [
            NonRetryableReason::UnverifiedIdentity,
            NonRetryableReason::Revoked,
            NonRetryableReason::ConfigConflict,
            NonRetryableReason::SignatureMismatch,
        ] {
            tokio::time::pause();
            let driver = Arc::new(MockGatewayDriver::new(vec![MockLaunchStep::Fail(
                LaunchFailure::NonRetryable(reason, "blocked".to_string()),
            )]));
            let sup = GatewaySupervisor::with_driver(driver.clone());
            let err = sup
                .start(
                    Path::new("fake-gw"),
                    18083,
                    Path::new("."),
                    &WebQuotaSecrets::default(),
                    None,
                )
                .await
                .expect_err("non-retryable failure must error");
            assert!(err.contains(reason.as_str()));
            assert_eq!(sup.status(), GatewayStatus::Stopped);
            pump_virtual_clock(30).await;
            assert_eq!(
                driver.spawn_calls.load(Ordering::SeqCst),
                1,
                "reason {:?} must never trigger restart",
                reason
            );
            tokio::time::resume();
        }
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
                    outcomes: vec![],
                    ignore_cancel: false,
                },
                MockLaunchStep::Succeed {
                    delay: Duration::from_secs(2),
                    healthy: Arc::clone(&h2),
                    outcomes: vec![],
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

        // Trigger crash -> 1s backoff -> start 2nd readiness wait (2s)
        pump_virtual_clock(10).await;
        assert!(matches!(
            sup.status(),
            GatewayStatus::Backoff { retry_in_secs: 1, .. }
        ));
        pump_virtual_clock(1).await;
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
        pump_virtual_clock(2).await;
        stop_fut.await.unwrap();

        assert_eq!(sup.status(), GatewayStatus::Stopped);
        assert_eq!(
            driver.live_count.load(Ordering::SeqCst),
            0,
            "stale spawned process must be killed and reaped immediately"
        );

        pump_virtual_clock(60).await;
        assert_eq!(sup.status(), GatewayStatus::Stopped);
        assert_eq!(driver.spawn_calls.load(Ordering::SeqCst), 2);
        assert_eq!(driver.live_count.load(Ordering::SeqCst), 0);
    }
}
