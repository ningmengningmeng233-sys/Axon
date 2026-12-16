use crate::config::atomic_write_bytes;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const SUPPORTED_INSTANCE_SCHEMA_VERSION: u32 = 1;
const MAX_OWNED_CONVERSATIONS: usize = 512;

pub fn sanitize_instance_id(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("实例 ID 不能为空".to_string());
    }
    if trimmed.len() > 64 {
        return Err("实例 ID 长度不能超过 64 个字符".to_string());
    }
    if trimmed.contains("..") || trimmed.contains('/') || trimmed.contains('\\') {
        return Err("实例 ID 包含非法路径字符".to_string());
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err("实例 ID 仅允许字母、数字、下划线与连字符".to_string());
    }
    Ok(trimmed.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstancePaths {
    pub instance_id: String,
    pub root: PathBuf,
    pub config_dir: PathBuf,
    pub config_file: PathBuf,
    pub db_dir: PathBuf,
    pub db_file: PathBuf,
    pub tmp_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub locks_dir: PathBuf,
    pub lock_file: PathBuf,
    pub conversations_file: PathBuf,
}

impl InstancePaths {
    pub fn from_state_root(state_root: &Path, instance_id: &str) -> Result<Self, String> {
        let id = sanitize_instance_id(instance_id)?;
        let root = state_root
            .join("fusion")
            .join("v1")
            .join("instances")
            .join(&id);
        let config_dir = root.join("config");
        let db_dir = root.join("db");
        let tmp_dir = root.join("tmp");
        let logs_dir = root.join("logs");
        let locks_dir = root.join("locks");
        Ok(Self {
            config_file: config_dir.join("instance.json"),
            db_file: db_dir.join("gemini.db"),
            lock_file: locks_dir.join(format!("instance-{}.lock", id)),
            conversations_file: root.join("conversations.json"),
            instance_id: id,
            root,
            config_dir,
            db_dir,
            tmp_dir,
            logs_dir,
            locks_dir,
        })
    }

    pub fn ensure_dirs(&self) -> Result<(), String> {
        for dir in [
            &self.root,
            &self.config_dir,
            &self.db_dir,
            &self.tmp_dir,
            &self.logs_dir,
            &self.locks_dir,
        ] {
            fs::create_dir_all(dir)
                .map_err(|e| format!("创建实例隔离目录 {} 失败: {}", dir.display(), e))?;
            restrict_dir_perms(dir);
        }
        Ok(())
    }
}

pub(crate) fn restrict_dir_perms(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
    }
}

pub(crate) fn restrict_file_perms(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InstanceConfigDoc {
    pub schema_version: u32,
    pub listen_host: String,
    pub gateway_port: Option<u16>,
    pub relay_port: Option<u16>,
    pub proxy_url: Option<String>,
    pub reuse_existing: Option<bool>,
    pub gateway_exe: Option<String>,
}

impl Default for InstanceConfigDoc {
    fn default() -> Self {
        Self {
            schema_version: SUPPORTED_INSTANCE_SCHEMA_VERSION,
            listen_host: "127.0.0.1".to_string(),
            gateway_port: None,
            relay_port: None,
            proxy_url: None,
            reuse_existing: None,
            gateway_exe: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NonSecretOverrides {
    pub listen_host: Option<String>,
    pub gateway_port: Option<u16>,
    pub relay_port: Option<u16>,
    pub proxy_url: Option<String>,
    pub reuse_existing: Option<bool>,
    pub gateway_exe: Option<String>,
}

impl NonSecretOverrides {
    pub fn from_env_map(env: &HashMap<String, String>) -> Self {
        let non_empty = |k: &str| {
            env.get(k)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        };
        let parse_port = |k: &str| non_empty(k).and_then(|s| s.parse::<u16>().ok());
        let parse_bool = |k: &str| {
            non_empty(k).and_then(|s| match s.to_ascii_lowercase().as_str() {
                "1" | "true" | "yes" | "on" => Some(true),
                "0" | "false" | "no" | "off" => Some(false),
                _ => None,
            })
        };
        Self {
            listen_host: non_empty("WEBQUOTA_LISTEN_HOST"),
            gateway_port: parse_port("WEBQUOTA_GATEWAY_PORT"),
            relay_port: parse_port("WEBQUOTA_RELAY_PORT"),
            proxy_url: non_empty("WEBQUOTA_PROXY_URL"),
            reuse_existing: parse_bool("WEBQUOTA_REUSE_EXISTING"),
            gateway_exe: non_empty("WEBQUOTA_GATEWAY_EXE"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveInstanceConfig {
    pub instance_id: String,
    pub schema_version: u32,
    pub read_only: bool,
    pub listen_host: String,
    pub gateway_port: u16,
    pub relay_port: u16,
    pub proxy_url: String,
    pub reuse_existing: bool,
}

pub fn is_loopback_listen_host(host: &str) -> bool {
    let h = host.trim().to_ascii_lowercase();
    h == "127.0.0.1" || h == "localhost" || h == "::1" || h == "[::1]"
}

impl EffectiveInstanceConfig {
    /// Merge non-secret parameters strictly in order:
    /// `CLI > Env > Instance Config > Restricted Auto-Discovery`.
    /// Rejects arbitrary executable path overrides and non-loopback listen hosts.
    pub fn resolve(
        instance_id: &str,
        cli: &NonSecretOverrides,
        env: &NonSecretOverrides,
        instance_doc: Option<&InstanceConfigDoc>,
        discovery_gateway_port: u16,
        discovery_relay_port: u16,
    ) -> Result<Self, String> {
        let clean_id = sanitize_instance_id(instance_id)?;
        let doc = instance_doc.cloned().unwrap_or_default();
        let schema_version = if doc.schema_version == 0 {
            SUPPORTED_INSTANCE_SCHEMA_VERSION
        } else {
            doc.schema_version
        };
        let read_only = schema_version > SUPPORTED_INSTANCE_SCHEMA_VERSION;

        if cli.gateway_exe.is_some() || env.gateway_exe.is_some() || doc.gateway_exe.is_some() {
            return Err("安全策略禁止通过 CLI/环境变量/实例配置覆盖任意网关可执行路径".to_string());
        }

        let listen_host = cli
            .listen_host
            .as_deref()
            .or(env.listen_host.as_deref())
            .or(Some(doc.listen_host.as_str()))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("127.0.0.1")
            .to_string();

        if !is_loopback_listen_host(&listen_host) {
            return Err(format!(
                "安全策略拒绝非本机回环监听地址 '{}': 仅允许 127.0.0.1 / localhost",
                listen_host
            ));
        }

        let gateway_port = cli
            .gateway_port
            .or(env.gateway_port)
            .or(doc.gateway_port)
            .unwrap_or(discovery_gateway_port);

        let relay_port = cli
            .relay_port
            .or(env.relay_port)
            .or(doc.relay_port)
            .unwrap_or(discovery_relay_port);

        let proxy_url = cli
            .proxy_url
            .clone()
            .or_else(|| env.proxy_url.clone())
            .or_else(|| doc.proxy_url.clone())
            .unwrap_or_else(|| "auto".to_string());

        let reuse_existing = cli
            .reuse_existing
            .or(env.reuse_existing)
            .or(doc.reuse_existing)
            .unwrap_or(true);

        Ok(Self {
            instance_id: clean_id,
            schema_version,
            read_only,
            listen_host,
            gateway_port,
            relay_port,
            proxy_url,
            reuse_existing,
        })
    }
}

pub fn load_instance_config(paths: &InstancePaths) -> Result<(InstanceConfigDoc, bool), String> {
    if !paths.config_file.is_file() {
        return Ok((InstanceConfigDoc::default(), false));
    }
    let raw = fs::read_to_string(&paths.config_file)
        .map_err(|e| format!("读取实例配置失败: {}", e))?;
    let doc: InstanceConfigDoc = serde_json::from_slice(raw.as_bytes())
        .map_err(|e| format!("解析实例配置失败: {}", e))?;
    let read_only = doc.schema_version > SUPPORTED_INSTANCE_SCHEMA_VERSION;
    Ok((doc, read_only))
}

pub fn save_instance_config(paths: &InstancePaths, doc: &InstanceConfigDoc) -> Result<(), String> {
    if paths.config_file.is_file() {
        let (existing, read_only) = load_instance_config(paths)?;
        if read_only || existing.schema_version > SUPPORTED_INSTANCE_SCHEMA_VERSION {
            return Err(format!(
                "实例配置为未知大版本 schema_version={}，已进入只读保护模式，禁止覆盖写入",
                existing.schema_version
            ));
        }
    }
    if doc.schema_version > SUPPORTED_INSTANCE_SCHEMA_VERSION {
        return Err(format!(
            "不支持写入高版本配置 schema_version={}",
            doc.schema_version
        ));
    }
    if !is_loopback_listen_host(&doc.listen_host) {
        return Err("实例配置仅允许本机回环监听地址".to_string());
    }
    if doc.gateway_exe.is_some() {
        return Err("实例配置禁止保存自定义可执行路径".to_string());
    }
    paths.ensure_dirs()?;
    let bytes = serde_json::to_vec(doc)
        .map_err(|e| format!("序列化实例配置失败: {}", e))?;
    atomic_write_bytes(&paths.config_file, &bytes)
        .map_err(|e| format!("写入实例配置失败: {}", e))?;
    restrict_file_perms(&paths.config_file);
    Ok(())
}

/// Computes an opaque 12-hex-char user hash so the Windows named kernel mutex
/// never leaks the raw OS username.
pub fn current_user_hash() -> String {
    let raw_user = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "unknown-user".to_string());
    let digest = crate::crypto_util::sha256_bytes(raw_user.trim().as_bytes());
    crate::crypto_util::hex_encode(&digest[..6])
}

pub fn windows_instance_mutex_name(user_hash: &str, instance_id: &str) -> Result<String, String> {
    let clean_id = sanitize_instance_id(instance_id)?;
    let clean_hash: String = user_hash
        .trim()
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .take(16)
        .collect();
    if clean_hash.is_empty() {
        return Err("userHash 无效".to_string());
    }
    Ok(format!("Local\\LingoHub.WQ.{}.{}", clean_hash, clean_id))
}

/// Cross-session file lock (`LockFileEx` / `flock`) + Windows same-session kernel mutex
/// (`Local\LingoHub.WQ.<userHash>.<instanceId>`).
pub struct InstanceLockGuard {
    _file: File,
    #[allow(dead_code)]
    lock_path: PathBuf,
    pub mutex_name: String,
    #[cfg(windows)]
    mutex_owner: Option<WindowsMutexOwner>,
}

#[cfg(windows)]
struct WindowsMutexOwner {
    release_tx: Option<std::sync::mpsc::SyncSender<()>>,
    join_handle: Option<std::thread::JoinHandle<()>>,
}

#[cfg(windows)]
impl WindowsMutexOwner {
    fn try_acquire(mutex_name: String) -> Result<Option<Self>, String> {
        let (init_tx, init_rx) = std::sync::mpsc::sync_channel::<Result<bool, String>>(1);
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel::<()>(1);
        let join_handle = std::thread::Builder::new()
            .name("wq-mutex-owner".to_string())
            .spawn(move || {
                use windows::core::PCWSTR;
                use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
                use windows::Win32::System::Threading::{
                    CreateMutexW, ReleaseMutex, WaitForSingleObject,
                };

                let wide: Vec<u16> = mutex_name.encode_utf16().chain(std::iter::once(0)).collect();
                let handle = match unsafe { CreateMutexW(None, false, PCWSTR(wide.as_ptr())) } {
                    Ok(h) => h,
                    Err(e) => {
                        let _ = init_tx.send(Err(format!("创建内核互斥锁失败: {}", e)));
                        return;
                    }
                };
                let wait_rc = unsafe { WaitForSingleObject(handle, 0) };
                if wait_rc != WAIT_OBJECT_0 {
                    let _ = unsafe { CloseHandle(handle) };
                    let _ = init_tx.send(Ok(false));
                    return;
                }
                let _ = init_tx.send(Ok(true));
                let _ = release_rx.recv();
                unsafe {
                    let _ = ReleaseMutex(handle);
                    let _ = CloseHandle(handle);
                }
            })
            .map_err(|e| format!("创建内核互斥锁守护线程失败: {}", e))?;

        match init_rx.recv() {
            Ok(Ok(true)) => Ok(Some(Self {
                release_tx: Some(release_tx),
                join_handle: Some(join_handle),
            })),
            Ok(Ok(false)) => {
                let _ = join_handle.join();
                Ok(None)
            }
            Ok(Err(err)) => {
                let _ = join_handle.join();
                Err(err)
            }
            Err(_) => {
                let _ = join_handle.join();
                Err("内核互斥锁守护线程异常退出".to_string())
            }
        }
    }
}

#[cfg(windows)]
impl Drop for WindowsMutexOwner {
    fn drop(&mut self) {
        if let Some(tx) = self.release_tx.take() {
            let _ = tx.send(());
        }
        if let Some(jh) = self.join_handle.take() {
            let _ = jh.join();
        }
    }
}

impl InstanceLockGuard {
    pub fn try_acquire(paths: &InstancePaths) -> Result<Option<Self>, String> {
        paths.ensure_dirs()?;
        let user_hash = current_user_hash();
        let mutex_name = windows_instance_mutex_name(&user_hash, &paths.instance_id)?;

        #[cfg(windows)]
        let mutex_owner = match WindowsMutexOwner::try_acquire(mutex_name.clone())? {
            Some(owner) => Some(owner),
            None => return Ok(None),
        };

        let mut opts = OpenOptions::new();
        opts.read(true).write(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let file = opts
            .open(&paths.lock_file)
            .map_err(|e| format!("打开实例锁文件失败: {}", e))?;

        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows::Win32::Foundation::HANDLE;
            use windows::Win32::Storage::FileSystem::{
                LockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
            };
            use windows::Win32::System::IO::OVERLAPPED;

            let mut overlapped = OVERLAPPED::default();
            let res = unsafe {
                LockFileEx(
                    HANDLE(file.as_raw_handle()),
                    LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
                    None,
                    1,
                    0,
                    &mut overlapped,
                )
            };
            if res.is_err() {
                return Ok(None);
            }
        }

        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
            if rc != 0 {
                return Ok(None);
            }
        }

        Ok(Some(Self {
            _file: file,
            lock_path: paths.lock_file.clone(),
            mutex_name,
            #[cfg(windows)]
            mutex_owner,
        }))
    }
}

impl Drop for InstanceLockGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows::Win32::Foundation::HANDLE;
            use windows::Win32::Storage::FileSystem::UnlockFileEx;
            use windows::Win32::System::IO::OVERLAPPED;

            let mut overlapped = OVERLAPPED::default();
            unsafe {
                let _ = UnlockFileEx(
                    HANDLE(self._file.as_raw_handle()),
                    None,
                    1,
                    0,
                    &mut overlapped,
                );
            }
            self.mutex_owner = None;
        }
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            unsafe {
                let _ = libc::flock(self._file.as_raw_fd(), libc::LOCK_UN);
            }
        }
    }
}

/// Same-window rapid click deduplication (`requestId + epoch`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClickAcquireOutcome {
    Leader,
    Coalesced,
}

#[derive(Debug)]
struct DedupEntry {
    in_flight: bool,
    expires_at: Instant,
}

pub struct ClickDeduplicator {
    ttl: Duration,
    entries: Mutex<HashMap<(String, u64), DedupEntry>>,
    in_flight_instance: Mutex<HashSet<String>>,
}

impl Default for ClickDeduplicator {
    fn default() -> Self {
        Self::new(Duration::from_secs(5))
    }
}

impl ClickDeduplicator {
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            entries: Mutex::new(HashMap::new()),
            in_flight_instance: Mutex::new(HashSet::new()),
        }
    }

    pub fn try_begin(
        self: &Arc<Self>,
        instance_id: &str,
        request_id: &str,
        epoch: u64,
    ) -> Option<ClickLeaderGuard> {
        let clean_req = request_id.trim();
        let now = Instant::now();

        if !clean_req.is_empty() {
            let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
            guard.retain(|_, v| v.in_flight || v.expires_at > now);
            let key = (clean_req.to_string(), epoch);
            if guard.contains_key(&key) {
                return None;
            }
            guard.insert(
                key.clone(),
                DedupEntry {
                    in_flight: true,
                    expires_at: now + self.ttl,
                },
            );
        }

        let mut inst_guard = self
            .in_flight_instance
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if inst_guard.contains(instance_id) {
            if !clean_req.is_empty() {
                let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
                guard.remove(&(clean_req.to_string(), epoch));
            }
            return None;
        }
        inst_guard.insert(instance_id.to_string());

        Some(ClickLeaderGuard {
            dedup: Arc::clone(self),
            instance_id: instance_id.to_string(),
            request_key: if clean_req.is_empty() {
                None
            } else {
                Some((clean_req.to_string(), epoch))
            },
        })
    }
}

pub struct ClickLeaderGuard {
    dedup: Arc<ClickDeduplicator>,
    instance_id: String,
    request_key: Option<(String, u64)>,
}

impl Drop for ClickLeaderGuard {
    fn drop(&mut self) {
        if let Ok(mut inst) = self.dedup.in_flight_instance.lock() {
            inst.remove(&self.instance_id);
        }
        if let Some(ref key) = self.request_key {
            if let Ok(mut guard) = self.dedup.entries.lock() {
                if let Some(entry) = guard.get_mut(key) {
                    entry.in_flight = false;
                    entry.expires_at = Instant::now() + self.dedup.ttl;
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnedConversationRecord {
    pub conversation_id: String,
    pub instance_id: String,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanupStatus {
    Ok,
    PartialFailed,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationCleanupReport {
    pub status: CleanupStatus,
    pub attempted: usize,
    pub cleaned: usize,
    pub failed: usize,
    pub message: Option<String>,
}

pub struct OwnConversationTracker {
    instance_id: String,
    persist_path: Option<PathBuf>,
    owned: Mutex<Vec<OwnedConversationRecord>>,
}

impl OwnConversationTracker {
    pub fn new(instance_id: String, persist_path: Option<PathBuf>) -> Self {
        let loaded = persist_path
            .as_ref()
            .filter(|p| p.is_file())
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_slice::<Vec<OwnedConversationRecord>>(s.as_bytes()).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.instance_id == instance_id)
            .collect();
        Self {
            instance_id,
            persist_path,
            owned: Mutex::new(loaded),
        }
    }

    pub fn record_owned(&self, conversation_id: &str) {
        let cid = conversation_id.trim();
        if cid.is_empty() || cid.len() > 128 {
            return;
        }
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let snapshot = {
            let mut guard = self.owned.lock().unwrap_or_else(|p| p.into_inner());
            if guard.iter().any(|r| r.conversation_id == cid) {
                return;
            }
            guard.push(OwnedConversationRecord {
                conversation_id: cid.to_string(),
                instance_id: self.instance_id.clone(),
                created_at_ms: now_ms,
            });
            while guard.len() > MAX_OWNED_CONVERSATIONS {
                guard.remove(0);
            }
            guard.clone()
        };
        self.persist_snapshot(&snapshot);
    }

    pub fn owned_ids(&self) -> Vec<String> {
        self.owned
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .map(|r| r.conversation_id.clone())
            .collect()
    }

    fn persist_snapshot(&self, snapshot: &[OwnedConversationRecord]) {
        let Some(ref path) = self.persist_path else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(bytes) = serde_json::to_vec(snapshot) {
            let _ = atomic_write_bytes(path, &bytes);
        }
    }

    /// Cleans up ONLY conversations explicitly tracked as created by this instance.
    /// Never enumerates or touches pre-existing/other-instance conversations.
    pub async fn cleanup_owned(
        &self,
        gateway_base: &str,
        admin_token: &str,
        client: &reqwest::Client,
    ) -> ConversationCleanupReport {
        let to_clean = self.owned_ids();
        if to_clean.is_empty() {
            return ConversationCleanupReport {
                status: CleanupStatus::None,
                attempted: 0,
                cleaned: 0,
                failed: 0,
                message: None,
            };
        }
        if admin_token.trim().is_empty() {
            return ConversationCleanupReport {
                status: CleanupStatus::PartialFailed,
                attempted: to_clean.len(),
                cleaned: 0,
                failed: to_clean.len(),
                message: Some("本次临时会话未能自动清理".to_string()),
            };
        }

        let clean_base = gateway_base.trim_end_matches('/');
        let auth = format!("Bearer {}", admin_token.trim());
        let mut cleaned_ids = HashSet::new();
        let mut failed = 0usize;

        for cid in &to_clean {
            let url = format!("{}/admin/api/conversations/{}", clean_base, cid);
            let ok = match client
                .delete(&url)
                .header(reqwest::header::AUTHORIZATION, &auth)
                .send()
                .await
            {
                Ok(resp) if resp.status().is_success() || resp.status().as_u16() == 404 => true,
                _ => false,
            };
            if ok {
                cleaned_ids.insert(cid.clone());
            } else {
                failed += 1;
            }
        }

        if !cleaned_ids.is_empty() {
            let snapshot = {
                let mut guard = self.owned.lock().unwrap_or_else(|p| p.into_inner());
                guard.retain(|r| !cleaned_ids.contains(&r.conversation_id));
                guard.clone()
            };
            self.persist_snapshot(&snapshot);
        }

        if failed == 0 {
            ConversationCleanupReport {
                status: CleanupStatus::Ok,
                attempted: to_clean.len(),
                cleaned: cleaned_ids.len(),
                failed: 0,
                message: None,
            }
        } else {
            ConversationCleanupReport {
                status: CleanupStatus::PartialFailed,
                attempted: to_clean.len(),
                cleaned: cleaned_ids.len(),
                failed,
                message: Some("本次临时会话未能自动清理".to_string()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{extract::Path as AxumPath, http::StatusCode, routing::delete, Router};

    #[test]
    fn instance_paths_are_strictly_isolated_and_reject_traversal() {
        let state_root = tempfile::tempdir().unwrap();
        let a = InstancePaths::from_state_root(state_root.path(), "alpha-01").unwrap();
        let b = InstancePaths::from_state_root(state_root.path(), "beta_02").unwrap();
        a.ensure_dirs().unwrap();
        b.ensure_dirs().unwrap();

        assert_ne!(a.root, b.root);
        assert_ne!(a.db_file, b.db_file);
        assert_ne!(a.config_file, b.config_file);
        assert_ne!(a.logs_dir, b.logs_dir);
        assert_ne!(a.tmp_dir, b.tmp_dir);
        assert_ne!(a.lock_file, b.lock_file);
        assert!(a.root.ends_with(Path::new("fusion").join("v1").join("instances").join("alpha-01")));

        assert!(sanitize_instance_id("../evil").is_err());
        assert!(sanitize_instance_id("a/b").is_err());
        assert!(sanitize_instance_id("").is_err());
        assert!(sanitize_instance_id("bad space").is_err());
    }

    #[test]
    fn config_precedence_cli_over_env_over_instance_over_discovery_and_blocks_unsafe_overrides() {
        let mut env_map = HashMap::new();
        env_map.insert("WEBQUOTA_GATEWAY_PORT".to_string(), "19101".to_string());
        env_map.insert("WEBQUOTA_PROXY_URL".to_string(), "http://127.0.0.1:7890".to_string());
        let env = NonSecretOverrides::from_env_map(&env_map);

        let doc = InstanceConfigDoc {
            schema_version: 1,
            listen_host: "127.0.0.1".to_string(),
            gateway_port: Some(19201),
            relay_port: Some(19202),
            proxy_url: Some("none".to_string()),
            reuse_existing: Some(false),
            gateway_exe: None,
        };

        let cli = NonSecretOverrides {
            gateway_port: Some(19301),
            ..Default::default()
        };

        let eff = EffectiveInstanceConfig::resolve("inst1", &cli, &env, Some(&doc), 18083, 18084)
            .unwrap();
        assert_eq!(eff.gateway_port, 19301); // CLI beats Env & Instance
        assert_eq!(eff.proxy_url, "http://127.0.0.1:7890"); // Env beats Instance
        assert_eq!(eff.relay_port, 19202); // Instance beats Discovery
        assert!(!eff.reuse_existing);
        assert!(!eff.read_only);

        // Non-loopback host must be rejected
        let bad_host_cli = NonSecretOverrides {
            listen_host: Some("0.0.0.0".to_string()),
            ..Default::default()
        };
        assert!(
            EffectiveInstanceConfig::resolve("inst1", &bad_host_cli, &env, Some(&doc), 18083, 18084)
                .is_err()
        );

        // Arbitrary executable path override must be rejected
        let bad_exe_cli = NonSecretOverrides {
            gateway_exe: Some("C:\\evil\\gw.exe".to_string()),
            ..Default::default()
        };
        assert!(
            EffectiveInstanceConfig::resolve("inst1", &bad_exe_cli, &env, Some(&doc), 18083, 18084)
                .is_err()
        );
    }

    #[test]
    fn unknown_major_schema_version_is_strictly_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let paths = InstancePaths::from_state_root(dir.path(), "future-inst").unwrap();
        paths.ensure_dirs().unwrap();
        fs::write(
            &paths.config_file,
            r#"{"schema_version": 99, "listen_host": "127.0.0.1", "gateway_port": 18888}"#,
        )
        .unwrap();

        let (doc, read_only) = load_instance_config(&paths).unwrap();
        assert!(read_only);
        assert_eq!(doc.schema_version, 99);

        let eff = EffectiveInstanceConfig::resolve(
            "future-inst",
            &NonSecretOverrides::default(),
            &NonSecretOverrides::default(),
            Some(&doc),
            18083,
            18084,
        )
        .unwrap();
        assert!(eff.read_only);

        let write_attempt = save_instance_config(&paths, &InstanceConfigDoc::default());
        assert!(write_attempt.is_err(), "unknown major version must block writes");
    }

    #[test]
    fn instance_lock_prevents_concurrent_ownership_and_releases_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let paths = InstancePaths::from_state_root(dir.path(), "lock-test").unwrap();
        let guard1 = InstanceLockGuard::try_acquire(&paths)
            .unwrap()
            .expect("first lock acquire must succeed");
        assert!(guard1.mutex_name.starts_with("Local\\LingoHub.WQ."));
        assert!(guard1.mutex_name.ends_with(".lock-test"));

        let second = InstanceLockGuard::try_acquire(&paths).unwrap();
        assert!(second.is_none(), "second lock acquire must contend and return None");

        drop(guard1);
        let after_drop = InstanceLockGuard::try_acquire(&paths).unwrap();
        assert!(after_drop.is_some(), "lock must be acquirable after first guard drops");
    }

    #[test]
    fn click_deduplicator_coalesces_20_rapid_clicks_to_one_leader() {
        let dedup = Arc::new(ClickDeduplicator::new(Duration::from_secs(5)));
        let mut leaders = 0usize;
        let mut guards = Vec::new();
        for _ in 0..20 {
            if let Some(g) = dedup.try_begin("default", "req-click-1", 1) {
                leaders += 1;
                guards.push(g);
            }
        }
        assert_eq!(leaders, 1, "20 rapid clicks must yield strictly 1 leader");

        // Even with different request_id while leader is in_flight for same instance, coalesced:
        assert!(dedup.try_begin("default", "req-click-2", 1).is_none());

        drop(guards);
        // Same (request_id, epoch) within TTL still deduplicated:
        assert!(dedup.try_begin("default", "req-click-1", 1).is_none());
        // New request_id or new epoch succeeds once previous leader finished:
        assert!(dedup.try_begin("default", "req-click-2", 2).is_some());
    }

    #[tokio::test]
    async fn own_conversation_tracker_only_deletes_owned_and_reports_partial_failure() {
        let dir = tempfile::tempdir().unwrap();
        let conv_path = dir.path().join("conversations.json");
        let tracker = OwnConversationTracker::new("inst-a".to_string(), Some(conv_path));
        tracker.record_owned("conv-owned-1");
        tracker.record_owned("conv-owned-fail");

        let deleted = Arc::new(Mutex::new(Vec::<String>::new()));
        let deleted_clone = Arc::clone(&deleted);
        let app = Router::new().route(
            "/admin/api/conversations/{id}",
            delete(move |AxumPath(id): AxumPath<String>| {
                let d = Arc::clone(&deleted_clone);
                async move {
                    d.lock().unwrap().push(id.clone());
                    if id == "conv-owned-fail" {
                        StatusCode::INTERNAL_SERVER_ERROR
                    } else {
                        StatusCode::OK
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let report = tracker
            .cleanup_owned(&format!("http://{}", addr), "adm-tok", &client)
            .await;
        assert_eq!(report.status, CleanupStatus::PartialFailed);
        assert_eq!(report.attempted, 2);
        assert_eq!(report.cleaned, 1);
        assert_eq!(report.failed, 1);
        assert_eq!(report.message.as_deref(), Some("本次临时会话未能自动清理"));
        assert_eq!(tracker.owned_ids(), vec!["conv-owned-fail".to_string()]);
        let calls = deleted.lock().unwrap().clone();
        assert!(!calls.contains(&"conv-old-foreign".to_string()));

        srv.abort();
    }

    #[test]
    fn instance_lock_guard_can_drop_across_threads_and_reacquire_cleanly() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = InstancePaths::from_state_root(tmp.path(), "cross-thread-lock").unwrap();
        let guard = InstanceLockGuard::try_acquire(&paths)
            .unwrap()
            .expect("first acquire must succeed");

        assert!(
            InstanceLockGuard::try_acquire(&paths).unwrap().is_none(),
            "second acquire while held must return None"
        );

        // Drop the guard on a completely different OS thread (simulating Tokio worker handoff).
        let jh = std::thread::spawn(move || {
            drop(guard);
        });
        jh.join().unwrap();

        // Must re-acquire cleanly without hanging or leaking mutex ownership.
        let reacquired = InstanceLockGuard::try_acquire(&paths)
            .unwrap()
            .expect("reacquire after cross-thread drop must succeed");
        drop(reacquired);
    }
}
