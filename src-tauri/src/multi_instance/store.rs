//! 实例配置持久化、归属标记、路径碰撞防护、二进制指纹与跨进程按 ID 启动锁。

use super::types::{
    BinaryIdentity, InstanceOwnerMarker, InstanceRecord, InstancesStoreFile, OwnershipVerifyState,
    INSTANCES_STORE_FILE, LAUNCH_LOCK_STALE_MS, LOCKS_DIR_NAME, OWNER_MARKER_FILE, SCHEMA_VERSION,
};
use crate::crypto_util::{hex_encode, sha256_context};
use crate::infra::time::now_unix_ms;
use crate::AppError;
use axon_core::atomic_write_bytes;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

const FINGERPRINT_SAMPLE_BYTES: usize = 64 * 1024;

pub fn store_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join(INSTANCES_STORE_FILE)
}

/// 加载 `<data_dir>/multi_instances.json` 并严格执行 `schema_version` 校验。
pub fn load_store(data_dir: &Path) -> Result<InstancesStoreFile, AppError> {
    let path = store_file_path(data_dir);
    if !path.exists() {
        return Ok(InstancesStoreFile::default());
    }
    let bytes = fs::read(&path)?;
    let parsed: InstancesStoreFile = serde_json::from_slice(&bytes)
        .map_err(|e| AppError::Config(format!("多开实例配置损坏 ({}): {}", path.display(), e)))?;
    if parsed.schema_version != SCHEMA_VERSION {
        return Err(AppError::Config(format!(
            "多开实例配置版本不兼容：期望 v{}，实际 v{}（拒绝静默覆写）",
            SCHEMA_VERSION, parsed.schema_version
        )));
    }
    Ok(parsed)
}

/// 原子持久化 `<data_dir>/multi_instances.json`。
pub fn save_store(data_dir: &Path, store: &InstancesStoreFile) -> Result<(), AppError> {
    if store.schema_version != SCHEMA_VERSION {
        return Err(AppError::Config(format!(
            "拒绝写入不匹配的 schema_version: {}",
            store.schema_version
        )));
    }
    let path = store_file_path(data_dir);
    let json = serde_json::to_vec_pretty(store)?;
    atomic_write_bytes(&path, &json)
}

/// 在实例根目录写入受管归属标记 `.axon-instance-owner.json`。
pub fn write_owner_marker(
    root_dir: &Path,
    instance_id: &str,
    adapter_id: &str,
    created_at_ms: u64,
) -> Result<PathBuf, AppError> {
    fs::create_dir_all(root_dir)?;
    let marker = InstanceOwnerMarker {
        schema_version: SCHEMA_VERSION,
        instance_id: instance_id.to_string(),
        adapter_id: adapter_id.to_string(),
        created_at_ms,
    };
    let marker_path = root_dir.join(OWNER_MARKER_FILE);
    let json = serde_json::to_vec_pretty(&marker)?;
    atomic_write_bytes(&marker_path, &json)?;
    Ok(marker_path)
}

/// 只读核验实例根目录的 `.axon-instance-owner.json` 归属标记。
pub fn verify_owner_marker(
    root_dir: &Path,
    expected_instance_id: &str,
    expected_adapter_id: &str,
) -> OwnershipVerifyState {
    if !root_dir.is_dir() {
        return OwnershipVerifyState::RootMissing;
    }
    let marker_path = root_dir.join(OWNER_MARKER_FILE);
    if !marker_path.is_file() {
        return OwnershipVerifyState::MissingMarker;
    }
    // 防止归属标记被篡改为符号链接
    if fs::symlink_metadata(&marker_path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(true)
    {
        return OwnershipVerifyState::Mismatch;
    }
    let Ok(bytes) = fs::read(&marker_path) else {
        return OwnershipVerifyState::Mismatch;
    };
    let Ok(marker) = serde_json::from_slice::<InstanceOwnerMarker>(&bytes) else {
        return OwnershipVerifyState::Mismatch;
    };
    if marker.schema_version == SCHEMA_VERSION
        && marker.instance_id == expected_instance_id
        && marker.adapter_id.eq_ignore_ascii_case(expected_adapter_id)
    {
        OwnershipVerifyState::Verified
    } else {
        OwnershipVerifyState::Mismatch
    }
}

/// 去除 Windows `\\?\` 扩展前缀，供展示或比较统一使用。
pub fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{}", rest))
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

/// 将路径规范化为可比较的绝对路径（即使末尾目录尚未创建也解析最近存在的祖先，消除符号链接别名）。
pub fn normalize_path_for_compare(path: &Path) -> Result<PathBuf, AppError> {
    let raw = path.to_string_lossy();
    if raw.trim().is_empty() {
        return Err(AppError::Security("路径不能为空".into()));
    }
    if raw.contains('\0') || raw.contains('\r') || raw.contains('\n') {
        return Err(AppError::Security("路径包含非法控制字符".into()));
    }
    // 拒绝任何 `..` 路径穿越段
    for comp in path.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(AppError::Security(format!(
                "路径禁止包含上级目录跳转 (..): {}",
                raw
            )));
        }
    }
    if !path.is_absolute() {
        return Err(AppError::Security(format!("路径必须为绝对路径: {}", raw)));
    }
    // Windows 下拒绝 NTFS ADS 冒号流（除盘符 `X:` 外不允许出现 `:`）
    #[cfg(windows)]
    {
        let stripped = raw
            .strip_prefix(r"\\?\")
            .unwrap_or(&raw);
        let after_drive = if stripped.as_bytes().len() >= 2 && stripped.as_bytes()[1] == b':' {
            &stripped[2..]
        } else {
            stripped
        };
        if after_drive.contains(':') {
            return Err(AppError::Security(format!(
                "路径包含非法冒号或 NTFS 备用数据流标记: {}",
                raw
            )));
        }
    }

    // 找到最近存在的祖先进行 canonicalize，剩余段按字面拼接
    let mut existing = path.to_path_buf();
    let mut tail_parts: Vec<std::ffi::OsString> = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name() else {
            break;
        };
        tail_parts.push(name.to_os_string());
        let Some(parent) = existing.parent() else {
            break;
        };
        existing = parent.to_path_buf();
    }

    let mut base = if existing.exists() {
        fs::canonicalize(&existing)
            .map(|p| strip_verbatim_prefix(&p))
            .unwrap_or_else(|_| strip_verbatim_prefix(&existing))
    } else {
        strip_verbatim_prefix(&existing)
    };

    for part in tail_parts.into_iter().rev() {
        base.push(part);
    }

    // 清理冗余 `.`
    let mut clean = PathBuf::new();
    for comp in base.components() {
        if !matches!(comp, Component::CurDir) {
            clean.push(comp.as_os_str());
        }
    }
    Ok(clean)
}

fn path_segments_for_compare(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(|c| match c {
            Component::Prefix(p) => {
                let s = p.as_os_str().to_string_lossy();
                Some(if cfg!(windows) {
                    s.to_ascii_lowercase()
                } else {
                    s.into_owned()
                })
            }
            Component::RootDir => Some("/".to_string()),
            Component::Normal(n) => {
                let s = n.to_string_lossy();
                Some(if cfg!(windows) {
                    s.to_ascii_lowercase()
                } else {
                    s.into_owned()
                })
            }
            Component::CurDir | Component::ParentDir => None,
        })
        .collect()
}

/// 判断两个规范化路径是否相等，或其中一个是另一个的祖先目录（互为父子嵌套）。
pub fn is_same_or_nested(a: &Path, b: &Path) -> bool {
    let seg_a = path_segments_for_compare(a);
    let seg_b = path_segments_for_compare(b);
    if seg_a.is_empty() || seg_b.is_empty() {
        return false;
    }
    let min_len = seg_a.len().min(seg_b.len());
    seg_a[..min_len] == seg_b[..min_len]
}

/// 判断两个规范化路径是否完全相同（Windows 大小写不敏感）。
pub fn is_same_path(a: &Path, b: &Path) -> bool {
    let seg_a = path_segments_for_compare(a);
    let seg_b = path_segments_for_compare(b);
    !seg_a.is_empty() && seg_a == seg_b
}

/// 判断 `path` 是否为系统根目录（例如 `C:\` 或 `/`）。
pub fn is_filesystem_root(path: &Path) -> bool {
    path.parent().is_none()
}

fn protected_exact_roots() -> Vec<PathBuf> {
    let mut list = Vec::new();
    for opt in [
        dirs::home_dir(),
        dirs::desktop_dir(),
        dirs::document_dir(),
        dirs::download_dir(),
        dirs::config_dir(),
        dirs::data_dir(),
        dirs::data_local_dir(),
    ] {
        if let Some(p) = opt {
            if let Ok(norm) = normalize_path_for_compare(&p) {
                list.push(norm);
            }
        }
    }
    #[cfg(windows)]
    {
        for env_key in ["SystemRoot", "WINDIR", "ProgramFiles", "ProgramFiles(x86)", "ProgramData"] {
            if let Some(val) = std::env::var_os(env_key) {
                if let Ok(norm) = normalize_path_for_compare(Path::new(&val)) {
                    list.push(norm);
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        for sys in [
            "/System",
            "/Library",
            "/Applications",
            "/usr",
            "/bin",
            "/sbin",
            "/etc",
            "/var",
            "/opt",
            "/Users",
            "/home",
        ] {
            if let Ok(norm) = normalize_path_for_compare(Path::new(sys)) {
                list.push(norm);
            }
        }
    }
    list
}

fn protected_subtree_roots() -> Vec<PathBuf> {
    let mut list = Vec::new();
    #[cfg(windows)]
    {
        for env_key in ["SystemRoot", "WINDIR", "ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(val) = std::env::var_os(env_key) {
                if let Ok(norm) = normalize_path_for_compare(Path::new(&val)) {
                    list.push(norm);
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        for sys in ["/System", "/usr", "/bin", "/sbin", "/etc"] {
            if let Ok(norm) = normalize_path_for_compare(Path::new(sys)) {
                list.push(norm);
            }
        }
    }
    list
}

/// 严格校验实例隔离根目录：
/// - 禁止系统盘根 / 用户家目录根 / 关键系统目录；
/// - 禁止与 Axon 数据根或安装目录碰撞；
/// - 禁止与目标程序安装目录相同或互为父子嵌套；
/// - 禁止与任意其他实例根目录相同或互为父子嵌套。
pub fn validate_instance_root(
    candidate: &Path,
    axon_data_dir: &Path,
    axon_exe: Option<&Path>,
    target_binary: Option<&Path>,
    existing_instances: &[InstanceRecord],
    exclude_instance_id: Option<&str>,
) -> Result<PathBuf, AppError> {
    let norm = normalize_path_for_compare(candidate)?;

    if is_filesystem_root(&norm) {
        return Err(AppError::Security(format!(
            "禁止将实例隔离目录设为系统盘根目录: {}",
            norm.display()
        )));
    }

    // 禁止指向已存在的符号链接目录本身
    if norm.exists()
        && fs::symlink_metadata(&norm)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
    {
        return Err(AppError::Security(format!(
            "禁止将实例隔离目录指向符号链接: {}",
            norm.display()
        )));
    }

    for exact in protected_exact_roots() {
        if is_same_path(&norm, &exact) {
            return Err(AppError::Security(format!(
                "禁止将实例隔离目录直接设为用户主目录或系统根目录: {}",
                norm.display()
            )));
        }
    }

    for subtree in protected_subtree_roots() {
        if is_same_or_nested(&norm, &subtree) {
            return Err(AppError::Security(format!(
                "禁止将实例隔离目录置于受保护的系统目录内: {}",
                norm.display()
            )));
        }
    }

    if let Ok(norm_data) = normalize_path_for_compare(axon_data_dir) {
        if is_same_path(&norm, &norm_data) {
            return Err(AppError::Security(
                "禁止将实例隔离目录直接设为智枢数据根目录".into(),
            ));
        }
    }

    if let Some(exe) = axon_exe {
        if let Some(exe_dir) = exe.parent() {
            if let Ok(norm_exe_dir) = normalize_path_for_compare(exe_dir) {
                if is_same_or_nested(&norm, &norm_exe_dir) {
                    return Err(AppError::Security(format!(
                        "禁止将实例隔离目录指向智枢程序安装目录: {}",
                        norm_exe_dir.display()
                    )));
                }
            }
        }
    }

    if let Some(bin) = target_binary {
        let install_dir = if bin
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
        {
            Some(bin)
        } else {
            bin.parent()
        };
        if let Some(dir) = install_dir {
            if let Ok(norm_install) = normalize_path_for_compare(dir) {
                if is_same_or_nested(&norm, &norm_install) {
                    return Err(AppError::Security(format!(
                        "禁止将实例隔离目录指向或嵌套在目标程序安装目录内: {}",
                        norm_install.display()
                    )));
                }
            }
        }
    }

    for inst in existing_instances {
        if exclude_instance_id.is_some_and(|ex| ex == inst.instance_id) {
            continue;
        }
        if let Ok(other_norm) = normalize_path_for_compare(Path::new(&inst.root_dir)) {
            if is_same_or_nested(&norm, &other_norm) {
                return Err(AppError::Security(format!(
                    "实例隔离目录与已有实例 #{}（{}）目录重合或互为父子嵌套",
                    inst.display_index, inst.root_dir
                )));
            }
        }
    }

    Ok(norm)
}

/// 独立安全检查：在移入回收站前二次确认该路径绝不是系统根、家目录根或系统子树。
pub fn ensure_safe_to_trash_root(root_dir: &Path, axon_data_dir: &Path) -> Result<PathBuf, AppError> {
    let norm = normalize_path_for_compare(root_dir)?;
    if is_filesystem_root(&norm) {
        return Err(AppError::Security("拒绝回收系统根目录".into()));
    }
    if fs::symlink_metadata(&norm)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(true)
    {
        return Err(AppError::Security("拒绝回收符号链接目录".into()));
    }
    for exact in protected_exact_roots() {
        if is_same_path(&norm, &exact) {
            return Err(AppError::Security("拒绝回收受保护的用户或系统目录".into()));
        }
    }
    for subtree in protected_subtree_roots() {
        if is_same_or_nested(&norm, &subtree) {
            return Err(AppError::Security("拒绝回收系统保护子树".into()));
        }
    }
    if let Ok(norm_data) = normalize_path_for_compare(axon_data_dir) {
        if is_same_path(&norm, &norm_data) {
            return Err(AppError::Security("拒绝回收智枢数据根目录".into()));
        }
    }
    Ok(norm)
}

/// 计算目标程序的轻量身份指纹（规范化路径 + 字节数 + mtime + 头部 64 KiB SHA-256 前缀）。
pub fn compute_binary_identity(binary_path: &Path) -> Result<BinaryIdentity, AppError> {
    let norm = normalize_path_for_compare(binary_path)?;
    // macOS .app bundle 目录取 Info.plist 作为指纹锚点
    let probe_file = if norm.is_dir()
        && norm
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("app"))
    {
        let plist = norm.join("Contents").join("Info.plist");
        if plist.is_file() {
            plist
        } else {
            return Err(AppError::Config(format!(
                "无效的 macOS .app 包（缺少 Contents/Info.plist）: {}",
                norm.display()
            )));
        }
    } else if norm.is_file() {
        norm.clone()
    } else {
        return Err(AppError::Config(format!(
            "目标程序不存在: {}",
            norm.display()
        )));
    };

    let meta = fs::metadata(&probe_file)?;
    let file_size = meta.len();
    let modified_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    let mut ctx = sha256_context();
    ctx.update(&file_size.to_le_bytes());
    let mut f = fs::File::open(&probe_file)?;
    let mut buf = vec![0u8; FINGERPRINT_SAMPLE_BYTES];
    let n = f.read(&mut buf)?;
    ctx.update(&buf[..n]);
    let digest = ctx.finish();
    let sha_prefix = hex_encode(&digest.as_ref()[..8]);

    Ok(BinaryIdentity {
        path: norm.to_string_lossy().into_owned(),
        file_size,
        modified_ms,
        sha256_prefix: Some(sha_prefix),
    })
}

/// 核验磁盘上目标程序与已记录的二进制身份指纹是否一致。
pub fn binary_identity_matches(recorded: &BinaryIdentity, binary_path: &Path) -> bool {
    let Ok(current) = compute_binary_identity(binary_path) else {
        return false;
    };
    let same_path = normalize_path_for_compare(Path::new(&recorded.path))
        .ok()
        .zip(normalize_path_for_compare(Path::new(&current.path)).ok())
        .is_some_and(|(a, b)| is_same_path(&a, &b));
    same_path
        && recorded.file_size == current.file_size
        && recorded.sha256_prefix == current.sha256_prefix
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LockPayload {
    pid: u32,
    created_at_ms: u64,
    instance_id: String,
}

/// 跨进程按实例 ID 启动锁（`<data_dir>/locks/instance-<uuid>.lock`），防重复双击并发启动竞争。
#[derive(Debug)]
pub struct InstanceLaunchLock {
    path: PathBuf,
    created_at_ms: u64,
}

impl InstanceLaunchLock {
    pub fn acquire<F>(
        data_dir: &Path,
        instance_id: &str,
        is_pid_alive: F,
    ) -> Result<Self, AppError>
    where
        F: Fn(u32) -> bool,
    {
        let clean_id = sanitize_id_for_filename(instance_id)?;
        let locks_dir = data_dir.join(LOCKS_DIR_NAME);
        fs::create_dir_all(&locks_dir)?;
        let lock_path = locks_dir.join(format!("instance-{}.lock", clean_id));

        for attempt in 0..2 {
            let now = now_unix_ms();
            let payload = LockPayload {
                pid: std::process::id(),
                created_at_ms: now,
                instance_id: instance_id.to_string(),
            };
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)
            {
                Ok(mut f) => {
                    let bytes = serde_json::to_vec(&payload)?;
                    f.write_all(&bytes)?;
                    let _ = f.sync_all();
                    return Ok(Self {
                        path: lock_path,
                        created_at_ms: now,
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    if attempt == 0 && is_lock_stale(&lock_path, now, &is_pid_alive) {
                        let _ = fs::remove_file(&lock_path);
                        continue;
                    }
                    return Err(AppError::State(format!(
                        "实例 {} 正在启动中（跨进程启动锁生效），请勿重复双击",
                        instance_id
                    )));
                }
                Err(e) => return Err(AppError::Io(e.to_string())),
            }
        }

        Err(AppError::State(format!(
            "实例 {} 启动锁竞争失败，请稍后重试",
            instance_id
        )))
    }

    pub fn lock_path(&self) -> &Path {
        &self.path
    }
}

impl Drop for InstanceLaunchLock {
    fn drop(&mut self) {
        if let Ok(bytes) = fs::read(&self.path) {
            if let Ok(payload) = serde_json::from_slice::<LockPayload>(&bytes) {
                if payload.created_at_ms == self.created_at_ms
                    && payload.pid == std::process::id()
                {
                    let _ = fs::remove_file(&self.path);
                }
            }
        }
    }
}

fn is_lock_stale<F>(lock_path: &Path, now_ms: u64, is_pid_alive: &F) -> bool
where
    F: Fn(u32) -> bool,
{
    let Ok(bytes) = fs::read(lock_path) else {
        return true;
    };
    let Ok(payload) = serde_json::from_slice::<LockPayload>(&bytes) else {
        return true;
    };
    let age = now_ms.saturating_sub(payload.created_at_ms);
    if age >= LAUNCH_LOCK_STALE_MS {
        return true;
    }
    if payload.pid != std::process::id() && !is_pid_alive(payload.pid) {
        return true;
    }
    false
}

pub fn sanitize_id_for_filename(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(AppError::Security(format!("非法标识符: {}", raw)));
    }
    Ok(trimmed.to_string())
}
