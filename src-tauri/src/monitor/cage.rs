use crate::monitor::cage_trust::{
    open_locked_regular_file, read_file_identity_no_reparse, verify_cage_executable_trust,
    FileIdentity, OwnedWinHandle, TrustFailureReason,
};
use crate::monitor::limits::now_unix_ms;
use crate::token_stats::days_from_civil;
use crate::webquota::client_tx::{FusionError, FusionErrorCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Read;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use win32job::{ExtendedLimitInfo, Job};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    INVALID_FILE_ATTRIBUTES,
};
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY_CURRENT_USER, REG_VALUE_TYPE, RRF_RT_REG_SZ,
};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

pub const MAX_TOTAL_CLI_OUTPUT_BYTES: usize = 262_144;
pub const MAX_TOTAL_QUERY_TIMEOUT: Duration = Duration::from_secs(5);
pub const MAX_REPORTED_OPEN_TTL_MS: i64 = 60_000;

const CAGE_UNINSTALL_SUBKEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Uninstall\ClaudeCage";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CageEnvironmentState {
    Unknown,
    Unavailable,
    Locked,
    Missing,
    ActionRequired,
    Stopped,
    Starting,
    Running,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CageNetworkState {
    Unknown,
    Paused,
    Checking,
    Closed,
    Fault,
    ReportedOpen,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CageView {
    pub environment: CageEnvironmentState,
    pub network: CageNetworkState,
    pub checked_at: i64,
    pub expires_at: Option<i64>,
}

impl CageView {
    pub fn unknown(checked_at: i64) -> Self {
        Self {
            environment: CageEnvironmentState::Unknown,
            network: CageNetworkState::Unknown,
            checked_at,
            expires_at: None,
        }
    }

    pub fn is_expired(&self, now_ms: i64) -> bool {
        matches!(self.expires_at, Some(until_ms) if until_ms <= now_ms)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CageProbeReason {
    Ok,
    NotInstalled,
    InvalidPathOrReparse,
    TrustFailed(TrustFailureReason),
    IdentityChanged,
    ProtocolInvalid,
    OutputLimitExceeded,
    Timeout,
    Cancelled,
    SpawnFailed,
}

impl CageProbeReason {
    pub fn sanitized_message(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::NotInstalled => "未检测到 Cage 安装信息",
            Self::InvalidPathOrReparse => "Cage 安装路径未通过本地安全路径校验",
            Self::TrustFailed(r) => r.sanitized_reason(),
            Self::IdentityChanged => "Cage 可执行文件身份在校验与调用期间发生变更",
            Self::ProtocolInvalid => "Cage 响应不符合只读状态协议",
            Self::OutputLimitExceeded => "Cage 输出超出只读安全字节上限",
            Self::Timeout => "Cage 状态查询超时",
            Self::Cancelled => "Cage 状态查询已取消",
            Self::SpawnFailed => "无法启动受限 Cage 只读查询进程",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CageProbeOutcome {
    pub view: CageView,
    pub reason: CageProbeReason,
}

/// Coordinates single-flight execution, monotonic `seq`, and cancellation so
/// out-of-order or late results (e.g. from non-abortable WinVerifyTrust) are
/// discarded cleanly.
pub struct CageQueryCoordinator {
    in_flight: AtomicBool,
    next_seq: AtomicU64,
    latest_committed_seq: AtomicU64,
    cancel_epoch: AtomicU64,
    active_cancel_flag: std::sync::Mutex<Option<Arc<AtomicBool>>>,
}

impl Default for CageQueryCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

impl CageQueryCoordinator {
    pub fn new() -> Self {
        Self {
            in_flight: AtomicBool::new(false),
            next_seq: AtomicU64::new(0),
            latest_committed_seq: AtomicU64::new(0),
            cancel_epoch: AtomicU64::new(0),
            active_cancel_flag: std::sync::Mutex::new(None),
        }
    }

    pub fn try_begin(&self) -> Result<CageQueryTicket<'_>, FusionError> {
        if self
            .in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(FusionError::new(
                FusionErrorCode::Busy,
                "Cage 状态查询正在进行中，请稍候再试",
                true,
                "wait",
            ));
        }

        let seq = self.next_seq.fetch_add(1, Ordering::AcqRel) + 1;
        let epoch = self.cancel_epoch.load(Ordering::Acquire);
        let cancel_flag = Arc::new(AtomicBool::new(false));
        {
            let mut g = self
                .active_cancel_flag
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            *g = Some(Arc::clone(&cancel_flag));
        }

        Ok(CageQueryTicket {
            coordinator: self,
            seq,
            epoch,
            cancel_flag,
        })
    }

    #[cfg(test)]
    pub fn current_seq(&self) -> u64 {
        self.next_seq.load(Ordering::Acquire)
    }

    /// Cancels any active query (signaling CLI child termination and bumping the
    /// cancel epoch so any late WinVerifyTrust result is discarded).
    pub fn cancel_active(&self) {
        self.cancel_epoch.fetch_add(1, Ordering::AcqRel);
        let flag = self
            .active_cancel_flag
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if let Some(f) = flag {
            f.store(true, Ordering::Release);
        }
    }

    /// Commits a result only if its `epoch` matches the current cancel epoch
    /// and its `seq` is strictly newer than any previously committed `seq`.
    pub fn accept_result(&self, seq: u64, epoch: u64, view: CageView) -> Option<CageView> {
        if epoch != self.cancel_epoch.load(Ordering::Acquire) {
            return None;
        }
        let mut prev = self.latest_committed_seq.load(Ordering::Acquire);
        loop {
            if seq <= prev {
                return None;
            }
            match self.latest_committed_seq.compare_exchange_weak(
                prev,
                seq,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    if epoch != self.cancel_epoch.load(Ordering::Acquire) {
                        return None;
                    }
                    return Some(view);
                }
                Err(actual) => prev = actual,
            }
        }
    }
}

pub struct CageQueryTicket<'a> {
    coordinator: &'a CageQueryCoordinator,
    pub seq: u64,
    pub epoch: u64,
    cancel_flag: Arc<AtomicBool>,
}

impl<'a> CageQueryTicket<'a> {
    pub fn is_cancelled(&self) -> bool {
        self.cancel_flag.load(Ordering::Acquire)
            || self.epoch != self.coordinator.cancel_epoch.load(Ordering::Acquire)
    }

    pub fn cancel_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancel_flag)
    }

    pub fn accept(&self, view: CageView) -> Option<CageView> {
        self.coordinator.accept_result(self.seq, self.epoch, view)
    }
}

impl Drop for CageQueryTicket<'_> {
    fn drop(&mut self) {
        {
            let mut g = self
                .coordinator
                .active_cancel_flag
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            *g = None;
        }
        self.coordinator.in_flight.store(false, Ordering::Release);
    }
}

/// Validates that a raw registry `InstallLocation` string is a clean, local
/// drive-letter absolute path without UNC prefixes, device prefixes, `..`, `.`,
/// NTFS ADS colons, quotes, or control characters.
pub fn validate_install_location_syntax(raw: &str) -> Result<PathBuf, CageProbeReason> {
    if raw.is_empty() {
        return Err(CageProbeReason::NotInstalled);
    }
    if raw.contains('\0') || raw.chars().any(|c| c.is_control() || matches!(c, '"' | '<' | '>' | '|' | '*' | '?')) {
        return Err(CageProbeReason::InvalidPathOrReparse);
    }
    let trimmed = raw.trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        return Err(CageProbeReason::InvalidPathOrReparse);
    }
    if trimmed.starts_with(r"\\") || trimmed.starts_with("//") {
        return Err(CageProbeReason::InvalidPathOrReparse);
    }

    let bytes = trimmed.as_bytes();
    if bytes.len() < 2 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
        return Err(CageProbeReason::InvalidPathOrReparse);
    }
    if bytes.len() == 2 {
        // Bare drive like "C:" without separator is relative to current directory on Windows.
        return Err(CageProbeReason::InvalidPathOrReparse);
    }
    if bytes[2] != b'\\' && bytes[2] != b'/' {
        return Err(CageProbeReason::InvalidPathOrReparse);
    }
    // Reject any colon after drive prefix (blocks NTFS ADS such as `foo:stream`).
    if trimmed[2..].contains(':') {
        return Err(CageProbeReason::InvalidPathOrReparse);
    }
    // Reject empty segments (double slashes), `.`, or `..` before Path::components() normalizes `.`.
    for raw_seg in trimmed[3..].split(['\\', '/']) {
        if raw_seg.is_empty() || raw_seg == "." || raw_seg == ".." {
            return Err(CageProbeReason::InvalidPathOrReparse);
        }
    }

    let path = PathBuf::from(trimmed);
    let mut saw_root = false;
    let mut saw_normal = false;
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => match p.kind() {
                Prefix::Disk(_) => {}
                _ => return Err(CageProbeReason::InvalidPathOrReparse),
            },
            Component::RootDir => saw_root = true,
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if s.is_empty() || s.ends_with('.') || s.ends_with(' ') {
                    return Err(CageProbeReason::InvalidPathOrReparse);
                }
                saw_normal = true;
            }
            Component::CurDir | Component::ParentDir => {
                return Err(CageProbeReason::InvalidPathOrReparse);
            }
        }
    }

    if !saw_root || !saw_normal {
        return Err(CageProbeReason::InvalidPathOrReparse);
    }
    Ok(path)
}

/// Joins the fixed `resources\cage.exe` relative executable path onto a
/// validated `InstallLocation`.
pub fn join_cage_executable(install_location: &Path) -> PathBuf {
    install_location.join("resources").join("cage.exe")
}

/// Checks every path prefix on disk (below the drive root) for existence,
/// directory/file type, and absence of `FILE_ATTRIBUTE_REPARSE_POINT` (symlinks/junctions).
pub fn validate_path_chain_no_reparse(
    path: &Path,
    expect_regular_file: bool,
) -> Result<(), CageProbeReason> {
    let mut prefix = PathBuf::new();
    let components: Vec<Component<'_>> = path.components().collect();
    if components.len() < 3 {
        return Err(CageProbeReason::InvalidPathOrReparse);
    }

    for (idx, comp) in components.iter().enumerate() {
        prefix.push(comp.as_os_str());
        match comp {
            Component::Prefix(_) | Component::RootDir => continue,
            Component::Normal(_) => {}
            Component::CurDir | Component::ParentDir => {
                return Err(CageProbeReason::InvalidPathOrReparse);
            }
        }

        let is_last = idx + 1 == components.len();
        let attrs = get_file_attributes_raw(&prefix)?;
        if (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
            return Err(CageProbeReason::InvalidPathOrReparse);
        }
        let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
        if is_last && expect_regular_file {
            if is_dir {
                return Err(CageProbeReason::InvalidPathOrReparse);
            }
        } else if !is_dir {
            return Err(CageProbeReason::InvalidPathOrReparse);
        }
    }

    Ok(())
}

fn get_file_attributes_raw(path: &Path) -> Result<u32, CageProbeReason> {
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    wide.push(0);
    let attrs = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    if attrs == INVALID_FILE_ATTRIBUTES {
        return Err(CageProbeReason::InvalidPathOrReparse);
    }
    Ok(attrs)
}

/// Reads `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\ClaudeCage`
/// value `InstallLocation` (`REG_SZ` only). Never reads `UninstallString`,
/// never searches `PATH`, never scans disk.
pub fn discover_install_location_from_hkcu() -> Result<Option<PathBuf>, CageProbeReason> {
    let subkey: Vec<u16> = CAGE_UNINSTALL_SUBKEY
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let value_name = w!("InstallLocation");

    let mut reg_type = REG_VALUE_TYPE::default();
    let mut byte_len: u32 = 0;

    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            value_name,
            RRF_RT_REG_SZ,
            Some(&mut reg_type),
            None,
            Some(&mut byte_len),
        )
    };

    if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        return Ok(None);
    }
    if status != ERROR_SUCCESS && status != ERROR_MORE_DATA {
        return Err(CageProbeReason::InvalidPathOrReparse);
    }
    if byte_len == 0 || byte_len > 32_768 || (byte_len % 2) != 0 {
        return Err(CageProbeReason::InvalidPathOrReparse);
    }

    let mut buf = vec![0u16; (byte_len as usize) / 2];
    let status2 = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            value_name,
            RRF_RT_REG_SZ,
            Some(&mut reg_type),
            Some(buf.as_mut_ptr().cast()),
            Some(&mut byte_len),
        )
    };
    if status2 != ERROR_SUCCESS {
        return Err(CageProbeReason::InvalidPathOrReparse);
    }

    let used_u16 = (byte_len as usize) / 2;
    let slice = &buf[..used_u16.min(buf.len())];
    let trimmed = if slice.last() == Some(&0) {
        &slice[..slice.len() - 1]
    } else {
        slice
    };
    if trimmed.contains(&0) {
        return Err(CageProbeReason::InvalidPathOrReparse);
    }
    let raw = String::from_utf16(trimmed).map_err(|_| CageProbeReason::InvalidPathOrReparse)?;
    if raw.trim().is_empty() {
        return Ok(None);
    }
    let parsed = validate_install_location_syntax(&raw)?;
    Ok(Some(parsed))
}

/// Lightweight check for UI candidate visibility: reads HKCU `InstallLocation`
/// and validates it is a non-reparse local directory without launching any process.
pub fn has_cage_candidate() -> bool {
    let Ok(Some(install_dir)) = discover_install_location_from_hkcu() else {
        return false;
    };
    validate_path_chain_no_reparse(&install_dir, false).is_ok()
}

#[derive(Debug, Clone)]
pub struct CliCallOutput {
    pub exit_code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

pub trait CageExecutionBackend {
    fn verify_trust(
        &self,
        exe_path: &Path,
        expected_identity: Option<&FileIdentity>,
        deadline: Instant,
        cancel_flag: &Arc<AtomicBool>,
    ) -> Result<FileIdentity, CageProbeReason>;

    fn check_identity(&self, exe_path: &Path) -> Result<FileIdentity, CageProbeReason>;

    fn run_cli(
        &self,
        exe_path: &Path,
        args: &[&str],
        remaining_bytes: usize,
        deadline: Instant,
        cancel_flag: &Arc<AtomicBool>,
    ) -> Result<CliCallOutput, CageProbeReason>;
}

pub struct WindowsCageBackend;

impl CageExecutionBackend for WindowsCageBackend {
    fn verify_trust(
        &self,
        exe_path: &Path,
        expected_identity: Option<&FileIdentity>,
        deadline: Instant,
        cancel_flag: &Arc<AtomicBool>,
    ) -> Result<FileIdentity, CageProbeReason> {
        validate_path_chain_no_reparse(exe_path, true)?;
        let path_owned = exe_path.to_path_buf();
        let expected_copy = expected_identity.copied();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let res = verify_cage_executable_trust(&path_owned, expected_copy.as_ref());
            let _ = tx.send(res);
        });

        loop {
            if cancel_flag.load(Ordering::Acquire) {
                return Err(CageProbeReason::Cancelled);
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(CageProbeReason::Timeout);
            }
            let slice = (deadline - now).min(Duration::from_millis(20));
            match rx.recv_timeout(slice) {
                Ok(Ok(id)) => return Ok(id),
                Ok(Err(reason)) => return Err(CageProbeReason::TrustFailed(reason)),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(CageProbeReason::TrustFailed(TrustFailureReason::OtherUntrusted));
                }
            }
        }
    }

    fn check_identity(&self, exe_path: &Path) -> Result<FileIdentity, CageProbeReason> {
        validate_path_chain_no_reparse(exe_path, true)?;
        read_file_identity_no_reparse(exe_path).map_err(CageProbeReason::TrustFailed)
    }

    fn run_cli(
        &self,
        exe_path: &Path,
        args: &[&str],
        remaining_bytes: usize,
        deadline: Instant,
        cancel_flag: &Arc<AtomicBool>,
    ) -> Result<CliCallOutput, CageProbeReason> {
        run_restricted_cli_process(exe_path, args, remaining_bytes, deadline, cancel_flag)
    }
}

/// Executes a single restricted Windows CLI invocation (`CREATE_NO_WINDOW`,
/// `Stdio::null()` stdin, `CLAUDE_CAGE_*` removed, no shell, concurrent bounded
/// `stdout + stderr` reader, timeout/cancel process tree kill & reap).
pub fn run_restricted_cli_process(
    exe_path: &Path,
    args: &[&str],
    remaining_bytes: usize,
    deadline: Instant,
    cancel_flag: &Arc<AtomicBool>,
) -> Result<CliCallOutput, CageProbeReason> {
    if cancel_flag.load(Ordering::Acquire) {
        return Err(CageProbeReason::Cancelled);
    }
    if Instant::now() >= deadline {
        return Err(CageProbeReason::Timeout);
    }

    let mut cmd = Command::new(exe_path);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW.0)
        .env_remove("CLAUDE_CAGE_CONFIG")
        .env_remove("CLAUDE_CAGE_JOB");

    for (key, _) in std::env::vars_os() {
        let lower = key.to_string_lossy().to_ascii_lowercase();
        if lower.starts_with("claude_cage_") || lower.starts_with("cage_") {
            cmd.env_remove(key);
        }
    }

    let mut child = cmd.spawn().map_err(|_| CageProbeReason::SpawnFailed)?;
    let mut job_guard = attach_kill_on_close_job(&child);

    let Some(stdout_pipe) = child.stdout.take() else {
        drop(job_guard.take());
        kill_and_reap(&mut child);
        return Err(CageProbeReason::SpawnFailed);
    };
    let Some(stderr_pipe) = child.stderr.take() else {
        drop(job_guard.take());
        kill_and_reap(&mut child);
        return Err(CageProbeReason::SpawnFailed);
    };

    let shared_count = Arc::new(AtomicUsize::new(0));
    let overflowed = Arc::new(AtomicBool::new(false));
    let (pipe_tx, pipe_rx) = mpsc::channel::<(bool, Vec<u8>)>();

    let out_handle = spawn_bounded_reader(
        stdout_pipe,
        true,
        remaining_bytes,
        Arc::clone(&shared_count),
        Arc::clone(&overflowed),
        pipe_tx.clone(),
    );
    let err_handle = spawn_bounded_reader(
        stderr_pipe,
        false,
        remaining_bytes,
        Arc::clone(&shared_count),
        Arc::clone(&overflowed),
        pipe_tx,
    );

    let mut stdout_buf = Vec::new();
    let mut stderr_buf = Vec::new();
    let mut pipes_done = 0u8;

    loop {
        if cancel_flag.load(Ordering::Acquire) {
            drop(job_guard.take());
            kill_and_reap(&mut child);
            let _ = out_handle.join();
            let _ = err_handle.join();
            return Err(CageProbeReason::Cancelled);
        }
        if overflowed.load(Ordering::Acquire) {
            drop(job_guard.take());
            kill_and_reap(&mut child);
            let _ = out_handle.join();
            let _ = err_handle.join();
            return Err(CageProbeReason::OutputLimitExceeded);
        }
        if pipes_done >= 2 {
            break;
        }
        let now = Instant::now();
        if now >= deadline {
            drop(job_guard.take());
            kill_and_reap(&mut child);
            let _ = out_handle.join();
            let _ = err_handle.join();
            return Err(CageProbeReason::Timeout);
        }

        let wait_slice = (deadline - now).min(Duration::from_millis(15));
        match pipe_rx.recv_timeout(wait_slice) {
            Ok((is_stdout, data)) => {
                if is_stdout {
                    stdout_buf = data;
                } else {
                    stderr_buf = data;
                }
                pipes_done += 1;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    let _ = out_handle.join();
    let _ = err_handle.join();

    if overflowed.load(Ordering::Acquire)
        || stdout_buf.len().saturating_add(stderr_buf.len()) > remaining_bytes
    {
        drop(job_guard.take());
        kill_and_reap(&mut child);
        return Err(CageProbeReason::OutputLimitExceeded);
    }

    // Reap the process while still enforcing deadline & cancellation.
    let status = loop {
        if cancel_flag.load(Ordering::Acquire) {
            drop(job_guard.take());
            kill_and_reap(&mut child);
            return Err(CageProbeReason::Cancelled);
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    drop(job_guard.take());
                    kill_and_reap(&mut child);
                    return Err(CageProbeReason::Timeout);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => {
                drop(job_guard.take());
                kill_and_reap(&mut child);
                return Err(CageProbeReason::SpawnFailed);
            }
        }
    };
    drop(job_guard.take());

    Ok(CliCallOutput {
        exit_code: status.code().unwrap_or(-1),
        stdout: stdout_buf,
        stderr: stderr_buf,
    })
}

fn spawn_bounded_reader<R: Read + Send + 'static>(
    mut reader: R,
    is_stdout: bool,
    limit: usize,
    shared_count: Arc<AtomicUsize>,
    overflowed: Arc<AtomicBool>,
    tx: mpsc::Sender<(bool, Vec<u8>)>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            if overflowed.load(Ordering::Acquire) {
                break;
            }
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    let prev = shared_count.fetch_add(n, Ordering::AcqRel);
                    if prev.saturating_add(n) > limit {
                        overflowed.store(true, Ordering::Release);
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        let _ = tx.send((is_stdout, buf));
    })
}

fn attach_kill_on_close_job(child: &Child) -> Option<Job> {
    let job = Job::create().ok()?;
    let mut info = ExtendedLimitInfo::new();
    info.limit_kill_on_job_close();
    job.set_extended_limit_info(&info).ok()?;
    job.assign_process(child.as_raw_handle() as isize).ok()?;
    Some(job)
}

fn kill_and_reap(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Validates `cage agent capabilities` single JSON object reply:
/// - `exit_code == 0`
/// - `protocol == 1`
/// - `status == "completed"`
/// - `data.operations` contains an entry with `name == "status" && mutates == false`
pub fn validate_capabilities_reply(exit_code: i32, stdout: &[u8]) -> Result<(), CageProbeReason> {
    if exit_code != 0 {
        return Err(CageProbeReason::ProtocolInvalid);
    }
    let val: Value =
        serde_json::from_slice(stdout).map_err(|_| CageProbeReason::ProtocolInvalid)?;
    let obj = val.as_object().ok_or(CageProbeReason::ProtocolInvalid)?;
    if obj.get("protocol").and_then(|v| v.as_i64()) != Some(1) {
        return Err(CageProbeReason::ProtocolInvalid);
    }
    if obj.get("status").and_then(|v| v.as_str()) != Some("completed") {
        return Err(CageProbeReason::ProtocolInvalid);
    }
    let ops = obj
        .get("data")
        .and_then(|d| d.get("operations"))
        .and_then(|o| o.as_array())
        .ok_or(CageProbeReason::ProtocolInvalid)?;

    let has_readonly_status = ops.iter().any(|op| {
        let Some(op_obj) = op.as_object() else {
            return false;
        };
        op_obj.get("name").and_then(|v| v.as_str()) == Some("status")
            && op_obj.get("mutates").and_then(|v| v.as_bool()) == Some(false)
    });

    if !has_readonly_status {
        return Err(CageProbeReason::ProtocolInvalid);
    }
    Ok(())
}

/// Strict RFC 3339 / RFC 3339Nano timestamp parser returning UTC Unix milliseconds.
/// Rejects malformed dates, out-of-range fields, missing timezone designators,
/// or trailing non-RFC3339 bytes.
pub fn parse_rfc3339_utc_ms(raw: &str) -> Option<i64> {
    let s = raw.trim();
    let bytes = s.as_bytes();
    if bytes.len() < 20 {
        return None;
    }
    let year: i64 = parse_ascii_digits(&bytes[0..4])? as i64;
    if bytes[4] != b'-' {
        return None;
    }
    let month: u32 = parse_ascii_digits(&bytes[5..7])?;
    if bytes[7] != b'-' {
        return None;
    }
    let day: u32 = parse_ascii_digits(&bytes[8..10])?;
    if !(1..=12).contains(&month) {
        return None;
    }
    let max_day = days_in_month(year, month);
    if !(1..=max_day).contains(&day) {
        return None;
    }

    if bytes[10] != b'T' && bytes[10] != b't' {
        return None;
    }
    let hour: i64 = parse_ascii_digits(&bytes[11..13])? as i64;
    if bytes[13] != b':' {
        return None;
    }
    let minute: i64 = parse_ascii_digits(&bytes[14..16])? as i64;
    if bytes[16] != b':' {
        return None;
    }
    let second: i64 = parse_ascii_digits(&bytes[17..19])? as i64;
    if !(0..=23).contains(&hour) || !(0..=59).contains(&minute) || !(0..=59).contains(&second) {
        return None;
    }

    let mut pos = 19usize;
    let mut millis: i64 = 0;
    if bytes.get(pos) == Some(&b'.') {
        pos += 1;
        let frac_start = pos;
        while pos < bytes.len() && bytes[pos].is_ascii_digit() {
            pos += 1;
        }
        let frac_len = pos - frac_start;
        if frac_len == 0 || frac_len > 9 {
            return None;
        }
        let frac_digits = &bytes[frac_start..pos];
        let d0 = (frac_digits[0] - b'0') as i64;
        let d1 = frac_digits.get(1).map(|b| (b - b'0') as i64).unwrap_or(0);
        let d2 = frac_digits.get(2).map(|b| (b - b'0') as i64).unwrap_or(0);
        millis = d0 * 100 + d1 * 10 + d2;
    }

    let tz_offset_secs: i64 = match bytes.get(pos).copied() {
        Some(b'Z') | Some(b'z') => {
            pos += 1;
            0
        }
        Some(sign @ (b'+' | b'-')) => {
            pos += 1;
            if pos + 5 > bytes.len() || bytes[pos + 2] != b':' {
                return None;
            }
            let tz_h = parse_ascii_digits(&bytes[pos..pos + 2])? as i64;
            let tz_m = parse_ascii_digits(&bytes[pos + 3..pos + 5])? as i64;
            if !(0..=23).contains(&tz_h) || !(0..=59).contains(&tz_m) {
                return None;
            }
            pos += 5;
            let mag = tz_h * 3600 + tz_m * 60;
            if sign == b'-' {
                -mag
            } else {
                mag
            }
        }
        _ => return None,
    };

    if pos != bytes.len() {
        return None;
    }

    let days = days_from_civil(year, month, day);
    let total_secs = days
        .checked_mul(86_400)?
        .checked_add(hour * 3_600 + minute * 60 + second - tz_offset_secs)?;
    total_secs.checked_mul(1_000)?.checked_add(millis)
}

fn parse_ascii_digits(slice: &[u8]) -> Option<u32> {
    if slice.is_empty() || !slice.iter().all(|b| b.is_ascii_digit()) {
        return None;
    }
    std::str::from_utf8(slice).ok()?.parse::<u32>().ok()
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let is_leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
            if is_leap {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Maps `cage agent call status` output onto sanitized `CageView` following the
/// exact priority order in `SPEC.md` §3.4.
pub fn map_status_reply_to_cage_view(
    exit_code: i32,
    stdout: &[u8],
    checked_at_ms: i64,
) -> (CageView, CageProbeReason) {
    let Ok(val) = serde_json::from_slice::<Value>(stdout) else {
        return (CageView::unknown(checked_at_ms), CageProbeReason::ProtocolInvalid);
    };
    let Some(obj) = val.as_object() else {
        return (CageView::unknown(checked_at_ms), CageProbeReason::ProtocolInvalid);
    };

    // Priority 1: protocol == 1 required.
    if obj.get("protocol").and_then(|v| v.as_i64()) != Some(1) {
        return (CageView::unknown(checked_at_ms), CageProbeReason::ProtocolInvalid);
    }

    let Some(status) = obj.get("status").and_then(|v| v.as_str()) else {
        return (CageView::unknown(checked_at_ms), CageProbeReason::ProtocolInvalid);
    };

    match status {
        "error" => {
            if exit_code == 0 {
                return (CageView::unknown(checked_at_ms), CageProbeReason::ProtocolInvalid);
            }
            let err_obj = obj.get("error").and_then(|e| e.as_object());
            let err_code = err_obj
                .and_then(|e| e.get("code"))
                .and_then(|c| c.as_str())
                .unwrap_or("");
            let http_status = err_obj
                .and_then(|e| e.get("http_status"))
                .and_then(|h| h.as_i64());

            // Priority 2: service_unavailable -> stopped + unknown
            if err_code == "service_unavailable" {
                return (
                    CageView {
                        environment: CageEnvironmentState::Stopped,
                        network: CageNetworkState::Unknown,
                        checked_at: checked_at_ms,
                        expires_at: None,
                    },
                    CageProbeReason::Ok,
                );
            }

            // Priority 3: error.code == "account_locked" (exit 3) -> locked + unknown
            if err_code == "account_locked" {
                return (
                    CageView {
                        environment: CageEnvironmentState::Locked,
                        network: CageNetworkState::Unknown,
                        checked_at: checked_at_ms,
                        expires_at: None,
                    },
                    CageProbeReason::Ok,
                );
            }

            // Priority 4: error.code == "account_missing" (even if accompanied by HTTP 423) -> missing + unknown
            if err_code == "account_missing" {
                return (
                    CageView {
                        environment: CageEnvironmentState::Missing,
                        network: CageNetworkState::Unknown,
                        checked_at: checked_at_ms,
                        expires_at: None,
                    },
                    CageProbeReason::Ok,
                );
            }

            // Priority 5: user_action_required OR exit 3 OR HTTP 423 -> action_required + unknown
            if err_code == "user_action_required" || exit_code == 3 || http_status == Some(423) {
                return (
                    CageView {
                        environment: CageEnvironmentState::ActionRequired,
                        network: CageNetworkState::Unknown,
                        checked_at: checked_at_ms,
                        expires_at: None,
                    },
                    CageProbeReason::Ok,
                );
            }

            if err_obj.is_some() {
                return (
                    CageView {
                        environment: CageEnvironmentState::Unavailable,
                        network: CageNetworkState::Unknown,
                        checked_at: checked_at_ms,
                        expires_at: None,
                    },
                    CageProbeReason::Ok,
                );
            }
            (CageView::unknown(checked_at_ms), CageProbeReason::ProtocolInvalid)
        }
        "completed" => {
            if exit_code != 0 {
                return (CageView::unknown(checked_at_ms), CageProbeReason::ProtocolInvalid);
            }
            let Some(data) = obj.get("data").and_then(|d| d.as_object()) else {
                return (CageView::unknown(checked_at_ms), CageProbeReason::ProtocolInvalid);
            };

            // Priority 3 (lockedAgentRead exit 0 path): data.account_locked == true -> locked + unknown
            if data.get("account_locked").and_then(|v| v.as_bool()) == Some(true) {
                return (
                    CageView {
                        environment: CageEnvironmentState::Locked,
                        network: CageNetworkState::Unknown,
                        checked_at: checked_at_ms,
                        expires_at: None,
                    },
                    CageProbeReason::Ok,
                );
            }

            let Some(vm_running) = data.get("vm_running").and_then(|v| v.as_bool()) else {
                return (CageView::unknown(checked_at_ms), CageProbeReason::ProtocolInvalid);
            };
            let Some(ready) = data.get("ready").and_then(|v| v.as_bool()) else {
                return (CageView::unknown(checked_at_ms), CageProbeReason::ProtocolInvalid);
            };

            let network_open = data
                .get("network_open")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let network_paused = data
                .get("network_paused")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let network_error = data
                .get("network_error")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let job_running = data
                .get("job")
                .and_then(|j| j.get("running"))
                .and_then(|r| r.as_bool())
                .unwrap_or(false);

            let gate = data
                .get("safety")
                .and_then(|s| s.get("gate"))
                .and_then(|g| g.as_object());
            let gate_mode = gate
                .and_then(|g| g.get("mode"))
                .and_then(|m| m.as_str())
                .unwrap_or("");
            let gate_policy_verified = gate
                .and_then(|g| g.get("policy_verified"))
                .and_then(|p| p.as_bool())
                .unwrap_or(false);
            let gate_fault = gate
                .and_then(|g| g.get("fault"))
                .and_then(|f| f.as_bool())
                .unwrap_or(false);
            let gate_until_ms = gate
                .and_then(|g| g.get("until"))
                .and_then(|u| u.as_str())
                .and_then(parse_rfc3339_utc_ms);

            // Priority 6: environment state
            let environment = if vm_running && ready {
                CageEnvironmentState::Running
            } else if vm_running || job_running {
                CageEnvironmentState::Starting
            } else {
                CageEnvironmentState::Stopped
            };

            // Priority 6: network state (strict green gate)
            let (network, expires_at) = if gate_fault {
                (CageNetworkState::Fault, None)
            } else if network_paused {
                (CageNetworkState::Paused, None)
            } else if !network_error.is_empty() {
                (CageNetworkState::Fault, None)
            } else if gate_mode == "checking" {
                (CageNetworkState::Checking, None)
            } else if vm_running
                && ready
                && network_open
                && !network_paused
                && network_error.is_empty()
                && gate_mode == "open"
                && gate_policy_verified
                && !gate_fault
            {
                match gate_until_ms {
                    Some(until_ms) if until_ms > checked_at_ms => (
                        CageNetworkState::ReportedOpen,
                        Some(checked_at_ms.saturating_add(MAX_REPORTED_OPEN_TTL_MS).min(until_ms)),
                    ),
                    // Missing, unparseable, or expired `gate.until` MUST force downgrade!
                    _ => (CageNetworkState::Closed, None),
                }
            } else {
                (CageNetworkState::Closed, None)
            };

            (
                CageView {
                    environment,
                    network,
                    checked_at: checked_at_ms,
                    expires_at,
                },
                CageProbeReason::Ok,
            )
        }
        _ => (CageView::unknown(checked_at_ms), CageProbeReason::ProtocolInvalid),
    }
}

/// Executes the full verified read-only probe against a pre-resolved `exe_path`
/// using the supplied backend and coordinator (enforcing single-flight, `seq`,
/// TOCTOU identity pinning across Verify -> Call 1 -> Call 2, <=256 KiB combined
/// output cap, and <=5s total timeout).
pub fn execute_cage_probe_with_backend<B: CageExecutionBackend>(
    backend: &B,
    coordinator: &CageQueryCoordinator,
    exe_path: &Path,
    timeout: Duration,
    now_fn: impl Fn() -> i64,
) -> Result<CageProbeOutcome, FusionError> {
    let ticket = coordinator.try_begin()?;
    let deadline = Instant::now() + timeout;
    let cancel_flag = ticket.cancel_flag();

    let checked_at = now_fn();
    let fail = |reason: CageProbeReason| -> Result<CageProbeOutcome, FusionError> {
        let view = ticket
            .accept(CageView::unknown(checked_at))
            .unwrap_or_else(|| CageView::unknown(checked_at));
        Ok(CageProbeOutcome { view, reason })
    };

    // Hold a non-writable/non-deletable handle across Verify -> Call 1 -> Call 2
    // when running on a real filesystem path, while still allowing CreateProcessW
    // (`FILE_SHARE_READ`) and verifying `FileIdentity` at every boundary.
    let _pinned_lock: Option<OwnedWinHandle> = open_locked_regular_file(exe_path)
        .ok()
        .map(|(h, _)| h);

    // Step 1: Offline Authenticode verification + initial identity capture.
    let verified_id = match backend.verify_trust(exe_path, None, deadline, &cancel_flag) {
        Ok(id) => id,
        Err(reason) => return fail(reason),
    };
    if ticket.is_cancelled() {
        return fail(CageProbeReason::Cancelled);
    }

    // Step 2: Re-verify file identity before Call 1 (`agent capabilities`).
    match backend.check_identity(exe_path) {
        Ok(id) if id == verified_id => {}
        Ok(_) => return fail(CageProbeReason::IdentityChanged),
        Err(reason) => return fail(reason),
    }

    let cap_out = match backend.run_cli(
        exe_path,
        &["agent", "capabilities"],
        MAX_TOTAL_CLI_OUTPUT_BYTES,
        deadline,
        &cancel_flag,
    ) {
        Ok(out) => out,
        Err(reason) => return fail(reason),
    };
    let used_bytes = cap_out
        .stdout
        .len()
        .saturating_add(cap_out.stderr.len());
    if used_bytes > MAX_TOTAL_CLI_OUTPUT_BYTES {
        return fail(CageProbeReason::OutputLimitExceeded);
    }
    if let Err(reason) = validate_capabilities_reply(cap_out.exit_code, &cap_out.stdout) {
        return fail(reason);
    }
    if ticket.is_cancelled() {
        return fail(CageProbeReason::Cancelled);
    }

    // Step 3: Re-verify file identity before Call 2 (`agent call status`).
    match backend.check_identity(exe_path) {
        Ok(id) if id == verified_id => {}
        Ok(_) => return fail(CageProbeReason::IdentityChanged),
        Err(reason) => return fail(reason),
    }

    let remaining_bytes = MAX_TOTAL_CLI_OUTPUT_BYTES.saturating_sub(used_bytes);
    let status_out = match backend.run_cli(
        exe_path,
        &["agent", "call", "status"],
        remaining_bytes,
        deadline,
        &cancel_flag,
    ) {
        Ok(out) => out,
        Err(reason) => return fail(reason),
    };
    let status_bytes = status_out
        .stdout
        .len()
        .saturating_add(status_out.stderr.len());
    if used_bytes.saturating_add(status_bytes) > MAX_TOTAL_CLI_OUTPUT_BYTES {
        return fail(CageProbeReason::OutputLimitExceeded);
    }

    let final_checked_at = now_fn();
    let (mapped_view, reason) =
        map_status_reply_to_cage_view(status_out.exit_code, &status_out.stdout, final_checked_at);
    let Some(accepted_view) = ticket.accept(mapped_view) else {
        return Ok(CageProbeOutcome {
            view: CageView::unknown(final_checked_at),
            reason: CageProbeReason::Cancelled,
        });
    };

    Ok(CageProbeOutcome {
        view: accepted_view,
        reason,
    })
}

/// Top-level Windows entry point for one-shot read-only Cage status probe.
/// Discovers `InstallLocation` strictly from HKCU uninstall key, appends
/// `resources\cage.exe`, verifies offline Authenticode + OIDs, pins file
/// identity across both restricted CLI calls, and returns sanitized `CageView`.
pub fn query_cage_status_once(coordinator: &CageQueryCoordinator) -> Result<CageView, FusionError> {
    let checked_at = now_unix_ms() as i64;
    let install_dir = match discover_install_location_from_hkcu() {
        Ok(Some(dir)) => dir,
        Ok(None) | Err(_) => return Ok(CageView::unknown(checked_at)),
    };
    if validate_path_chain_no_reparse(&install_dir, false).is_err() {
        return Ok(CageView::unknown(checked_at));
    }
    let exe_path = join_cage_executable(&install_dir);
    if validate_path_chain_no_reparse(&exe_path, true).is_err() {
        return Ok(CageView::unknown(checked_at));
    }

    let outcome = execute_cage_probe_with_backend(
        &WindowsCageBackend,
        coordinator,
        &exe_path,
        MAX_TOTAL_QUERY_TIMEOUT,
        || now_unix_ms() as i64,
    )?;
    Ok(outcome.view)
}

/// Strictly enforces that Cage IPC commands are invoked ONLY from the bundled
/// `dashboard` window (`dashboard.html`) and NEVER from `ball`, `main`,
/// `edge-dock`, `ball-menu`, `approve`, or any remote URL.
pub fn verify_cage_label_and_url(
    label: &str,
    url_str: &str,
    is_dev: bool,
) -> Result<(), FusionError> {
    if label != "dashboard" {
        return Err(FusionError::new(
            FusionErrorCode::Denied,
            "当前窗口无权读取本机环境状态，仅限本机仪表板使用",
            false,
            "open_dashboard",
        ));
    }

    let parsed = reqwest::Url::parse(url_str.trim()).map_err(|_| {
        FusionError::new(
            FusionErrorCode::Denied,
            "调用来源地址无效，已拒绝读取本机环境状态",
            false,
            "reload_window",
        )
    })?;

    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(FusionError::new(
            FusionErrorCode::Denied,
            "调用来源包含非预期认证信息，已拒绝执行",
            false,
            "reload_window",
        ));
    }

    let scheme = parsed.scheme();
    let host = parsed.host_str();
    let port = parsed.port();

    let bundled_prod = (scheme == "tauri" && host == Some("localhost") && port.is_none())
        || ((scheme == "http" || scheme == "https")
            && host == Some("tauri.localhost")
            && port.is_none());
    let dev_local = is_dev && scheme == "http" && host == Some("localhost") && port == Some(1420);

    if !bundled_prod && !dev_local {
        return Err(FusionError::new(
            FusionErrorCode::Denied,
            "仅允许随包内置仪表板页面读取本机环境状态",
            false,
            "reload_window",
        ));
    }

    if parsed.path() != "/dashboard.html" {
        return Err(FusionError::new(
            FusionErrorCode::Denied,
            "当前页面与内置仪表板路径不匹配，已拒绝执行",
            false,
            "reload_window",
        ));
    }

    Ok(())
}

pub fn verify_cage_command_window(window: &tauri::WebviewWindow) -> Result<(), FusionError> {
    let label = window.label();
    let url = window.url().map_err(|_| {
        FusionError::new(
            FusionErrorCode::Denied,
            "无法校验仪表板窗口来源，已拒绝执行",
            false,
            "reload_window",
        )
    })?;
    verify_cage_label_and_url(label, url.as_str(), cfg!(debug_assertions))
}

pub fn cage_candidate_with<F: FnOnce() -> bool>(
    label: &str,
    url_str: &str,
    is_dev: bool,
    probe: F,
) -> Result<bool, FusionError> {
    verify_cage_label_and_url(label, url_str, is_dev)?;
    Ok(probe())
}

pub fn cage_status_once_with<F: FnOnce() -> Result<CageView, FusionError>>(
    label: &str,
    url_str: &str,
    is_dev: bool,
    probe: F,
) -> Result<CageView, FusionError> {
    verify_cage_label_and_url(label, url_str, is_dev)?;
    probe()
}

pub fn cage_candidate_for_window(
    label: &str,
    url_str: &str,
    is_dev: bool,
) -> Result<bool, FusionError> {
    cage_candidate_with(label, url_str, is_dev, has_cage_candidate)
}

pub fn cage_status_once_for_window(
    label: &str,
    url_str: &str,
    is_dev: bool,
    coordinator: &CageQueryCoordinator,
) -> Result<CageView, FusionError> {
    cage_status_once_with(label, url_str, is_dev, || {
        query_cage_status_once(coordinator)
    })
}
