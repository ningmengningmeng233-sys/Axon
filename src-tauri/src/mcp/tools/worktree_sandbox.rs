//! Worktree 沙盒与零污染安全合入引擎（借鉴 MIT `rein1t/agy-agent-team` 合并预演与 9 维确认机制）。
//!
//! 核心安全不变式：
//! 1. 全部 Git 子进程强制注入 `SAFE_GIT_FLAGS` 并清空 `GIT_*` 环境变量（注入 `GIT_NO_LAZY_FETCH=1` 等），
//!    杜绝恶意仓库通过 `core.hooksPath` / `core.fsmonitor` / `diff.external` / LFS filter 触发 RCE。
//! 2. `preview_merge` 严格只读，使用 `git merge-tree --write-tree` 零污染预演冲突与 unified diff，
//!    并仅在无冲突且工作树干净时签发 9 维上下文绑定的一次性 `confirmation_id`（5 分钟 TTL）。
//! 3. `apply_merge` 强制持仓库级互斥锁 + 一次性消费并复核全部 9 维上下文（过期/重放/任一维度漂移均拒签）；
//!    MCP 侧额外强制走 `ApprovalGate` 桌面审批（禁会话免批）；合入与丢弃均**绝不自动删除原分支**。

use crate::log_vault::{redact_str, ActivityStatus};
use crate::security::{
    approval::{ApprovalFingerprint, ApprovalKind, VerifiedApprovalFacts},
    cmd_guard::RiskLevel,
};
use crate::token_stats::estimate_tokens;
use crate::AppError;
use rmcp::{model::CallToolResult, schemars, ErrorData};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use super::{
    hash_serialized_args, normalize_ai_reason, now_unix_ms, truncate_utf8_bytes, AxonMcpService,
};

/// 全部 Git 子进程强制注入的安全只读/防钩子 RCE 参数组（与 `batch_search.rs` 共用）。
pub const SAFE_GIT_FLAGS: [&str; 18] = [
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.pager=cat",
    "-c",
    "diff.external=",
    "-c",
    "core.quotepath=false",
    "-c",
    "color.ui=false",
    "-c",
    "core.hooksPath=",
    "-c",
    "filter.lfs.smudge=",
    "-c",
    "filter.lfs.clean=",
    "-c",
    "filter.lfs.process=",
];

/// 一次性 9 维合入确认令牌 TTL（5 分钟）。
pub const WORKTREE_CONFIRMATION_TTL_MS: u64 = 5 * 60 * 1000;
const MAX_PENDING_CONFIRMATIONS: usize = 128;
const MAX_UNIFIED_DIFF_BYTES: usize = 48 * 1024;
const PREFLIGHT_TIMEOUT_MS: u64 = 5_000;
const MERGE_TIMEOUT_MS: u64 = 15_000;

/// 为任意 `git` 子进程注入安全参数并清空继承的 `GIT_*` 环境变量。
pub fn configure_safe_git_command(cmd: &mut Command, repo_root: &Path) {
    let git_env_keys: Vec<std::ffi::OsString> = std::env::vars_os()
        .filter_map(|(k, _)| {
            let lower = k.to_string_lossy().to_ascii_lowercase();
            if lower.starts_with("git_") {
                Some(k)
            } else {
                None
            }
        })
        .collect();
    for k in git_env_keys {
        cmd.env_remove(k);
    }
    cmd.env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0");
    cmd.arg("-C").arg(repo_root).args(SAFE_GIT_FLAGS);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
pub struct WorktreeSandboxArgs {
    /// 操作类型："create" | "preview_merge" | "apply_merge" | "discard" | "list"
    pub action: String,
    /// 可选分支名（create 时指定新分支名；preview_merge/apply_merge/discard 也可按分支名定位沙盒）
    #[serde(default)]
    pub branch_name: Option<String>,
    /// 可选沙盒 ID（用于 preview_merge / apply_merge / discard 精确指定沙盒）
    #[serde(default)]
    pub sandbox_id: Option<String>,
    /// 一次性 9 维合入确认令牌（action="apply_merge" 必填，由 preview_merge 签发，5 分钟有效）
    #[serde(default)]
    pub confirmation_id: Option<String>,
    /// 用一句中文说明你要做什么、为什么（会展示给桌面用户确认）
    #[serde(default)]
    pub reason: Option<String>,
}

/// 与前端 `WorktreeSandboxItemDto` 严格同名同型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeSandboxItemDto {
    pub id: String,
    pub branch: String,
    pub path: String,
    pub base_head: String,
    pub changed_files: usize,
}

/// 与前端 `WorktreeMergePreviewDto` 严格同名同型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeMergePreviewDto {
    pub sandbox_id: String,
    pub branch: String,
    pub has_conflicts: bool,
    pub conflict_files: Vec<String>,
    pub changed_files: Vec<String>,
    pub unified_diff: String,
    pub confirmation_id: Option<String>,
}

/// 桌面 IPC 变更操作回包（`{ ok: boolean; message: string }`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeActionResultDto {
    pub ok: bool,
    pub message: String,
}

/// 9 维上下文绑定快照：任一维度变化都会使一次性合入确认令牌失效。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeConfirmationBinding {
    /// 维度 1：当前工作区 ID
    pub workspace_id: String,
    /// 维度 2：规范化后的主工作区根路径
    pub workspace_root: String,
    /// 维度 3：目标沙盒 ID
    pub sandbox_id: String,
    /// 维度 4：目标沙盒分支名
    pub branch: String,
    /// 维度 5：规范化后的沙盒 worktree 路径
    pub worktree_path: String,
    /// 维度 6：预演时的主工作区 HEAD OID
    pub main_head: String,
    /// 维度 7：预演时的沙盒 worktree HEAD OID
    pub worktree_head: String,
    /// 维度 8：`git merge-tree --write-tree` 产出的合并结果树 OID
    pub merge_tree_oid: String,
    /// 维度 9：规范排序后的变更文件列表 SHA-256 摘要
    pub changed_files_digest: String,
}

impl WorktreeConfirmationBinding {
    pub fn diff_dimension(&self, other: &Self) -> Option<&'static str> {
        if self.workspace_id != other.workspace_id {
            return Some("workspace_id");
        }
        if self.workspace_root != other.workspace_root {
            return Some("workspace_root");
        }
        if self.sandbox_id != other.sandbox_id {
            return Some("sandbox_id");
        }
        if self.branch != other.branch {
            return Some("branch");
        }
        if self.worktree_path != other.worktree_path {
            return Some("worktree_path");
        }
        if self.main_head != other.main_head {
            return Some("main_head");
        }
        if self.worktree_head != other.worktree_head {
            return Some("worktree_head");
        }
        if self.merge_tree_oid != other.merge_tree_oid {
            return Some("merge_tree_oid");
        }
        if self.changed_files_digest != other.changed_files_digest {
            return Some("changed_files_digest");
        }
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfirmationError {
    InvalidOrConsumed,
    Expired,
    ContextDrifted(&'static str),
}

impl ConfirmationError {
    pub fn message(&self) -> String {
        match self {
            Self::InvalidOrConsumed => {
                "合入确认令牌无效或已被使用，请重新执行 preview_merge 生成新确认令牌".to_string()
            }
            Self::Expired => {
                "合入确认令牌已过期（超过 5 分钟 TTL），请重新执行 preview_merge 预演".to_string()
            }
            Self::ContextDrifted(dim) => format!(
                "合入前上下文发生漂移（变化维度：{}），已拒绝合入，请重新执行 preview_merge",
                dim
            ),
        }
    }
}

#[derive(Debug, Clone)]
struct ConfirmationRecord {
    binding: WorktreeConfirmationBinding,
    created_at_ms: u64,
    expires_at_ms: u64,
}

#[derive(Default)]
pub struct WorktreeConfirmationStore {
    records: HashMap<String, ConfirmationRecord>,
}

impl WorktreeConfirmationStore {
    pub fn issue(&mut self, binding: WorktreeConfirmationBinding, now_ms: u64) -> String {
        self.prune(now_ms);
        let mut raw = [0u8; 16];
        crate::crypto_util::random_bytes(&mut raw);
        let id = format!("wtc_{}", crate::crypto_util::hex_encode(&raw));
        let expires_at_ms = now_ms.saturating_add(WORKTREE_CONFIRMATION_TTL_MS);
        self.records.insert(
            id.clone(),
            ConfirmationRecord {
                binding,
                created_at_ms: now_ms,
                expires_at_ms,
            },
        );
        id
    }

    pub fn consume_and_verify(
        &mut self,
        id: &str,
        current: &WorktreeConfirmationBinding,
        now_ms: u64,
    ) -> Result<(), ConfirmationError> {
        let trimmed = id.trim();
        if !is_valid_confirmation_id_format(trimmed) {
            return Err(ConfirmationError::InvalidOrConsumed);
        }
        // 消费即删除：无论后续是否因过期或漂移失败，同一令牌绝不允许重放。
        let Some(rec) = self.records.remove(trimmed) else {
            return Err(ConfirmationError::InvalidOrConsumed);
        };
        if rec.expires_at_ms <= now_ms {
            return Err(ConfirmationError::Expired);
        }
        if let Some(dim) = rec.binding.diff_dimension(current) {
            return Err(ConfirmationError::ContextDrifted(dim));
        }
        Ok(())
    }

    fn prune(&mut self, now_ms: u64) {
        self.records.retain(|_, rec| rec.expires_at_ms > now_ms);
        while self.records.len() >= MAX_PENDING_CONFIRMATIONS {
            let oldest_key = self
                .records
                .iter()
                .min_by_key(|(_, r)| r.created_at_ms)
                .map(|(k, _)| k.clone());
            if let Some(k) = oldest_key {
                self.records.remove(&k);
            } else {
                break;
            }
        }
    }
}

fn is_valid_confirmation_id_format(s: &str) -> bool {
    let Some(hex_part) = s.strip_prefix("wtc_") else {
        return false;
    };
    hex_part.len() == 32 && hex_part.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[derive(Debug, Clone)]
struct SandboxMeta {
    id: String,
    branch: String,
    path: PathBuf,
    base_head: String,
}

#[derive(Debug, Clone)]
struct GitRunOutput {
    ok: bool,
    exit_code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn canonical_path_key(p: &Path) -> String {
    let real = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let s = real.to_string_lossy().replace('\\', "/");
    let trimmed = s.trim_end_matches('/');
    #[cfg(windows)]
    {
        trimmed
            .strip_prefix("//?/")
            .unwrap_or(trimmed)
            .to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        trimmed.to_string()
    }
}

fn is_git_oid(s: &str) -> bool {
    let t = s.trim();
    (t.len() == 40 || t.len() == 64) && t.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn validate_sandbox_branch_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err("分支名不能为空且长度不得超过 128 字符".into());
    }
    if trimmed.starts_with('-')
        || trimmed.starts_with('.')
        || trimmed.starts_with('/')
        || trimmed.ends_with('.')
        || trimmed.ends_with('/')
        || trimmed.ends_with(".lock")
        || trimmed.contains("..")
        || trimmed.contains("//")
        || trimmed.contains("@{")
        || trimmed.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\')
        })
    {
        return Err(format!("非法 Git 分支名：{}", trimmed));
    }
    Ok(trimmed.to_string())
}

fn compute_changed_files_digest(files: &[String]) -> String {
    let mut sorted: Vec<String> = files
        .iter()
        .map(|s| s.replace('\\', "/"))
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    sorted.sort();
    let joined = sorted.join("\n");
    crate::crypto_util::sha256_hex(joined.as_bytes())
}

fn run_safe_git_sync(repo_root: &Path, args: &[&str], _timeout_ms: u64) -> Result<GitRunOutput, String> {
    let mut cmd = Command::new("git");
    configure_safe_git_command(&mut cmd, repo_root);
    cmd.args(args);
    let out = cmd
        .output()
        .map_err(|e| format!("执行 Git 子进程失败: {}", redact_str(&e.to_string())))?;
    Ok(GitRunOutput {
        ok: out.status.success(),
        exit_code: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: redact_str(&String::from_utf8_lossy(&out.stderr)),
    })
}

#[derive(Debug, Clone)]
struct ListedWorktree {
    path: PathBuf,
    branch: String,
    head: String,
    prunable: bool,
}

fn parse_worktree_list_porcelain_z(stdout: &str) -> Vec<ListedWorktree> {
    let mut out = Vec::new();
    for block in stdout.split("\0\0") {
        let mut path_opt: Option<PathBuf> = None;
        let mut branch = String::new();
        let mut head = String::new();
        let mut prunable = false;
        for field in block.split('\0') {
            if let Some(p) = field.strip_prefix("worktree ") {
                if !p.is_empty() {
                    path_opt = Some(PathBuf::from(p));
                }
            } else if let Some(b) = field.strip_prefix("branch ") {
                branch = b.strip_prefix("refs/heads/").unwrap_or(b).to_string();
            } else if let Some(h) = field.strip_prefix("HEAD ") {
                head = h.trim().to_string();
            } else if field.starts_with("prunable") {
                prunable = true;
            }
        }
        if let Some(path) = path_opt {
            if branch.is_empty() {
                branch = "(detached)".to_string();
            }
            out.push(ListedWorktree {
                path,
                branch,
                head,
                prunable,
            });
        }
    }
    out
}

fn parse_merge_tree_conflicts(combined: &str) -> Vec<String> {
    let mut set = HashSet::new();
    let mut out = Vec::new();
    for raw_line in combined.lines() {
        let line = raw_line.trim();
        let candidate = if let Some(idx) = line.find("Merge conflict in ") {
            Some(line[idx + "Merge conflict in ".len()..].trim())
        } else if line.starts_with("CONFLICT (") {
            line.rsplit_once(' ').map(|(_, f)| f.trim())
        } else {
            None
        };
        if let Some(file) = candidate {
            let norm = file.replace('\\', "/").trim_matches('"').to_string();
            if !norm.is_empty() && set.insert(norm.clone()) {
                out.push(norm);
            }
        }
    }
    out
}

/// 跨进程 + 进程内仓库合入锁（锁目录落在 OS 临时目录，绝不污染仓库 `git status`）。
struct RepoMergeLockGuard {
    _in_proc: std::sync::MutexGuard<'static, ()>,
    lock_dir: Option<PathBuf>,
}

impl Drop for RepoMergeLockGuard {
    fn drop(&mut self) {
        if let Some(ref dir) = self.lock_dir {
            let _ = std::fs::remove_dir(dir);
        }
    }
}

fn acquire_repo_merge_lock(repo_root: &Path) -> Result<RepoMergeLockGuard, AppError> {
    let repo_key = canonical_path_key(repo_root);
    let digest = crate::crypto_util::sha256_hex(repo_key.as_bytes());
    let lock_root = std::env::temp_dir().join("axon-worktree-merge-locks");
    std::fs::create_dir_all(&lock_root)
        .map_err(|e| AppError::Io(format!("创建仓库合入锁目录失败: {}", e)))?;
    let lock_dir = lock_root.join(format!("{}.lock", digest));

    // 进程内互斥锁，序列化本进程对仓库合入临界区的访问
    static GLOBAL_MERGE_MUTEX: Mutex<()> = Mutex::new(());
    let in_proc = GLOBAL_MERGE_MUTEX
        .lock()
        .unwrap_or_else(|p| p.into_inner());

    // 跨进程原子 mkdir 锁（含 120s 僵死锁清理）
    for attempt in 0..8 {
        match std::fs::create_dir(&lock_dir) {
            Ok(()) => {
                return Ok(RepoMergeLockGuard {
                    _in_proc: in_proc,
                    lock_dir: Some(lock_dir),
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if let Ok(meta) = std::fs::metadata(&lock_dir) {
                    if let Ok(modified) = meta.modified() {
                        if SystemTime::now()
                            .duration_since(modified)
                            .unwrap_or(Duration::ZERO)
                            > Duration::from_secs(120)
                        {
                            let _ = std::fs::remove_dir(&lock_dir);
                            continue;
                        }
                    }
                }
                if attempt == 7 {
                    return Err(AppError::State(
                        "同一仓库已有另一场合入正在进行，请稍后重试".into(),
                    ));
                }
                std::thread::sleep(Duration::from_millis(80));
            }
            Err(e) => {
                return Err(AppError::Io(format!("无法获取仓库合入互斥锁: {}", e)));
            }
        }
    }
    Err(AppError::State(
        "同一仓库已有另一场合入正在进行，请稍后重试".into(),
    ))
}

fn deterministic_sandbox_id(path: &Path) -> String {
    let key = canonical_path_key(path);
    let hex = crate::crypto_util::sha256_hex(key.as_bytes());
    format!("wt_{}", &hex[..12])
}

#[derive(Debug, Clone)]
struct ComputedPreflight {
    preview: WorktreeMergePreviewDto,
    binding: Option<WorktreeConfirmationBinding>,
    can_merge: bool,
    block_reason: Option<String>,
}

/// 挂在 `McpToolsInner` 上的受管 Worktree 沙盒状态管理器（供 MCP 与桌面 IPC 共用）。
#[derive(Default)]
pub struct WorktreeSandboxManager {
    sandboxes: Mutex<HashMap<String, SandboxMeta>>,
    confirmations: Mutex<WorktreeConfirmationStore>,
}

impl WorktreeSandboxManager {
    pub fn new() -> Self {
        Self::default()
    }

    fn ensure_git_repo(repo_root: &Path) -> Result<(), AppError> {
        if !repo_root.join(".git").exists() {
            return Err(AppError::State(
                "当前工作区不是 Git 仓库（缺少 .git）".into(),
            ));
        }
        Ok(())
    }

    fn resolve_linked_worktrees(&self, repo_root: &Path) -> Result<Vec<SandboxMeta>, AppError> {
        Self::ensure_git_repo(repo_root)?;
        let res = run_safe_git_sync(
            repo_root,
            &["worktree", "list", "--porcelain", "-z"],
            PREFLIGHT_TIMEOUT_MS,
        )
        .map_err(AppError::Io)?;
        if !res.ok {
            return Err(AppError::Io(format!(
                "无法列出仓库 worktree: {}",
                res.stderr.trim()
            )));
        }

        let main_key = canonical_path_key(repo_root);
        let main_head = run_safe_git_sync(repo_root, &["rev-parse", "HEAD"], PREFLIGHT_TIMEOUT_MS)
            .ok()
            .filter(|r| r.ok)
            .map(|r| r.stdout.trim().to_string())
            .unwrap_or_default();

        let listed = parse_worktree_list_porcelain_z(&res.stdout);
        let mut reg = self.sandboxes.lock().unwrap_or_else(|p| p.into_inner());
        let mut active_ids = HashSet::new();
        let mut result = Vec::new();

        for item in listed {
            if item.prunable || !item.path.is_dir() {
                continue;
            }
            let item_key = canonical_path_key(&item.path);
            if item_key == main_key {
                continue;
            }
            // 优先匹配已登记记录，否则确定性推导 ID
            let existing = reg
                .values()
                .find(|m| canonical_path_key(&m.path) == item_key)
                .cloned();
            let meta = match existing {
                Some(mut m) => {
                    m.branch = item.branch.clone();
                    m.path = item.path.clone();
                    m
                }
                None => SandboxMeta {
                    id: deterministic_sandbox_id(&item.path),
                    branch: item.branch.clone(),
                    path: item.path.clone(),
                    base_head: if is_git_oid(&main_head) {
                        main_head.clone()
                    } else {
                        item.head.clone()
                    },
                },
            };
            active_ids.insert(meta.id.clone());
            reg.insert(meta.id.clone(), meta.clone());
            result.push(meta);
        }

        // 清理已不存在的旧登记
        reg.retain(|id, m| active_ids.contains(id) && m.path.is_dir());
        result.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(result)
    }

    fn locate_sandbox(
        &self,
        repo_root: &Path,
        sandbox_id: Option<&str>,
        branch_name: Option<&str>,
    ) -> Result<SandboxMeta, AppError> {
        let all = self.resolve_linked_worktrees(repo_root)?;
        if let Some(id) = sandbox_id.map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(found) = all.iter().find(|m| m.id == id) {
                return Ok(found.clone());
            }
            return Err(AppError::State(format!(
                "未找到指定 Worktree 沙盒：{}",
                id
            )));
        }
        if let Some(branch) = branch_name.map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(found) = all.iter().find(|m| m.branch == branch) {
                return Ok(found.clone());
            }
            return Err(AppError::State(format!(
                "未找到分支 '{}' 对应的 Worktree 沙盒",
                branch
            )));
        }
        Err(AppError::Config(
            "请提供 sandbox_id 或 branch_name 以指定目标 Worktree 沙盒".into(),
        ))
    }

    pub fn list_sandboxes(&self, repo_root: &Path) -> Result<Vec<WorktreeSandboxItemDto>, AppError> {
        let metas = self.resolve_linked_worktrees(repo_root)?;
        let main_head = run_safe_git_sync(repo_root, &["rev-parse", "HEAD"], PREFLIGHT_TIMEOUT_MS)
            .ok()
            .filter(|r| r.ok)
            .map(|r| r.stdout.trim().to_string())
            .unwrap_or_default();

        let mut items = Vec::with_capacity(metas.len());
        for m in metas {
            let mut changed_set = HashSet::new();
            // 1. 统计相对主仓 HEAD 的提交变更文件
            if is_git_oid(&main_head) {
                if let Ok(wt_head_res) =
                    run_safe_git_sync(&m.path, &["rev-parse", "HEAD"], PREFLIGHT_TIMEOUT_MS)
                {
                    let wt_head = wt_head_res.stdout.trim();
                    if wt_head_res.ok && is_git_oid(wt_head) && wt_head != main_head {
                        let range = format!("{}...{}", main_head, wt_head);
                        if let Ok(diff_res) = run_safe_git_sync(
                            repo_root,
                            &[
                                "diff",
                                "--name-only",
                                "--no-renames",
                                "--no-ext-diff",
                                "--no-textconv",
                                "-z",
                                &range,
                                "--",
                            ],
                            PREFLIGHT_TIMEOUT_MS,
                        ) {
                            if diff_res.ok {
                                for f in diff_res.stdout.split('\0').filter(|s| !s.is_empty()) {
                                    changed_set.insert(f.replace('\\', "/"));
                                }
                            }
                        }
                    }
                }
            }
            // 2. 统计 worktree 未提交的脏文件
            if let Ok(st_res) = run_safe_git_sync(
                &m.path,
                &[
                    "status",
                    "--porcelain",
                    "--no-renames",
                    "-z",
                    "--untracked-files=normal",
                ],
                PREFLIGHT_TIMEOUT_MS,
            ) {
                if st_res.ok {
                    for rec in st_res.stdout.split('\0').filter(|s| s.len() > 3) {
                        changed_set.insert(rec[3..].replace('\\', "/"));
                    }
                }
            }
            items.push(WorktreeSandboxItemDto {
                id: m.id,
                branch: m.branch,
                path: m.path.display().to_string(),
                base_head: m.base_head,
                changed_files: changed_set.len(),
            });
        }
        Ok(items)
    }

    pub fn create_sandbox(
        &self,
        workspace_id: &str,
        repo_root: &Path,
        branch_name: Option<&str>,
    ) -> Result<WorktreeSandboxItemDto, AppError> {
        Self::ensure_git_repo(repo_root)?;
        let head_res = run_safe_git_sync(repo_root, &["rev-parse", "HEAD"], PREFLIGHT_TIMEOUT_MS)
            .map_err(AppError::Io)?;
        let base_head = head_res.stdout.trim().to_string();
        if !head_res.ok || !is_git_oid(&base_head) {
            return Err(AppError::State(format!(
                "无法读取主工作区 HEAD（仓库可能尚无提交）: {}",
                head_res.stderr.trim()
            )));
        }

        let mut rand_bytes = [0u8; 6];
        crate::crypto_util::random_bytes(&mut rand_bytes);
        let short_hex = crate::crypto_util::hex_encode(&rand_bytes);
        let sandbox_id = format!("wt_{}", short_hex);
        let branch = match branch_name.map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => validate_sandbox_branch_name(raw).map_err(AppError::Config)?,
            None => format!("sandbox/{}", short_hex),
        };

        let base_dir = std::env::temp_dir()
            .join("axon-worktrees")
            .join(workspace_id);
        std::fs::create_dir_all(&base_dir)
            .map_err(|e| AppError::Io(format!("创建沙盒父目录失败: {}", e)))?;
        let wt_path = base_dir.join(&sandbox_id);
        let wt_path_str = wt_path.to_string_lossy().into_owned();

        let add_res = run_safe_git_sync(
            repo_root,
            &["worktree", "add", "-b", &branch, &wt_path_str, "HEAD"],
            MERGE_TIMEOUT_MS,
        )
        .map_err(AppError::Io)?;
        if !add_res.ok {
            return Err(AppError::Io(format!(
                "创建 Worktree 沙盒失败: {}",
                add_res.stderr.trim()
            )));
        }

        let canonical_wt = std::fs::canonicalize(&wt_path).unwrap_or(wt_path);
        let meta = SandboxMeta {
            id: sandbox_id.clone(),
            branch: branch.clone(),
            path: canonical_wt.clone(),
            base_head: base_head.clone(),
        };
        self.sandboxes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(sandbox_id.clone(), meta);

        Ok(WorktreeSandboxItemDto {
            id: sandbox_id,
            branch,
            path: canonical_wt.display().to_string(),
            base_head,
            changed_files: 0,
        })
    }

    fn compute_preflight(
        &self,
        workspace_id: &str,
        repo_root: &Path,
        meta: &SandboxMeta,
    ) -> Result<ComputedPreflight, AppError> {
        // 核验目标仍是真实目录、非符号链接且归属于本仓库
        let lmeta = std::fs::symlink_metadata(&meta.path)
            .map_err(|_| AppError::State("目标 Worktree 沙盒目录已不存在".into()))?;
        if lmeta.file_type().is_symlink() || !lmeta.is_dir() {
            return Err(AppError::Security(
                "目标 Worktree 沙盒路径不是受信任的真实目录".into(),
            ));
        }

        let main_head_res =
            run_safe_git_sync(repo_root, &["rev-parse", "HEAD"], PREFLIGHT_TIMEOUT_MS)
                .map_err(AppError::Io)?;
        let wt_head_res =
            run_safe_git_sync(&meta.path, &["rev-parse", "HEAD"], PREFLIGHT_TIMEOUT_MS)
                .map_err(AppError::Io)?;
        let main_head = main_head_res.stdout.trim().to_string();
        let wt_head = wt_head_res.stdout.trim().to_string();
        if !main_head_res.ok || !wt_head_res.ok || !is_git_oid(&main_head) || !is_git_oid(&wt_head)
        {
            return Err(AppError::Io("无法读取主工作区或沙盒 HEAD OID".into()));
        }

        let status_args = [
            "status",
            "--porcelain",
            "--no-renames",
            "-z",
            "--untracked-files=normal",
            "--ignore-submodules=none",
        ];
        let main_st = run_safe_git_sync(repo_root, &status_args, PREFLIGHT_TIMEOUT_MS)
            .map_err(AppError::Io)?;
        let wt_st = run_safe_git_sync(&meta.path, &status_args, PREFLIGHT_TIMEOUT_MS)
            .map_err(AppError::Io)?;
        let main_dirty = !main_st.stdout.is_empty();
        let worktree_dirty = !wt_st.stdout.is_empty();
        let wt_dirty_files: Vec<String> = wt_st
            .stdout
            .split('\0')
            .filter(|s| s.len() > 3)
            .map(|s| s[3..].replace('\\', "/"))
            .collect();

        if main_head == wt_head {
            let reason = if worktree_dirty {
                "沙盒内存在未提交改动，请先在沙盒分支提交后再预演与合入"
            } else {
                "沙盒相对主工作区 HEAD 暂无新提交，无需合入"
            };
            return Ok(ComputedPreflight {
                preview: WorktreeMergePreviewDto {
                    sandbox_id: meta.id.clone(),
                    branch: meta.branch.clone(),
                    has_conflicts: false,
                    conflict_files: Vec::new(),
                    changed_files: wt_dirty_files,
                    unified_diff: String::new(),
                    confirmation_id: None,
                },
                binding: None,
                can_merge: false,
                block_reason: Some(reason.to_string()),
            });
        }

        // 零污染预演：git merge-tree --write-tree <main_head> <wt_head>
        let mt_res = run_safe_git_sync(
            repo_root,
            &["merge-tree", "--write-tree", &main_head, &wt_head],
            PREFLIGHT_TIMEOUT_MS,
        )
        .map_err(AppError::Io)?;

        if !mt_res.ok && mt_res.exit_code != Some(1) {
            return Err(AppError::Io(format!(
                "git merge-tree 预演失败: {}",
                mt_res.stderr.trim()
            )));
        }

        let has_conflicts = !mt_res.ok;
        let conflict_files = if has_conflicts {
            let combined = format!("{}\n{}", mt_res.stdout, mt_res.stderr);
            parse_merge_tree_conflicts(&combined)
        } else {
            Vec::new()
        };

        let mut changed_files: Vec<String> = Vec::new();
        let mut unified_diff = String::new();
        let mut merge_tree_oid = String::new();

        if !has_conflicts {
            let first_line = mt_res.stdout.lines().next().unwrap_or("").trim();
            if !is_git_oid(first_line) {
                return Err(AppError::Io(
                    "无法解析 git merge-tree 输出的合并树 OID".into(),
                ));
            }
            merge_tree_oid = first_line.to_string();

            let names_res = run_safe_git_sync(
                repo_root,
                &[
                    "diff",
                    "--name-only",
                    "--no-renames",
                    "--no-ext-diff",
                    "--no-textconv",
                    "-z",
                    &main_head,
                    &merge_tree_oid,
                    "--",
                ],
                PREFLIGHT_TIMEOUT_MS,
            )
            .map_err(AppError::Io)?;
            if names_res.ok {
                let mut set = HashSet::new();
                for f in names_res.stdout.split('\0').filter(|s| !s.is_empty()) {
                    let norm = f.replace('\\', "/");
                    if set.insert(norm.clone()) {
                        changed_files.push(norm);
                    }
                }
            }
            changed_files.sort();

            if let Ok(diff_res) = run_safe_git_sync(
                repo_root,
                &[
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    &main_head,
                    &merge_tree_oid,
                    "--",
                ],
                PREFLIGHT_TIMEOUT_MS,
            ) {
                if diff_res.ok {
                    unified_diff = truncate_utf8_bytes(&redact_str(&diff_res.stdout), MAX_UNIFIED_DIFF_BYTES);
                }
            }
        } else {
            let range = format!("{}...{}", main_head, wt_head);
            if let Ok(names_res) = run_safe_git_sync(
                repo_root,
                &[
                    "diff",
                    "--name-only",
                    "--no-renames",
                    "--no-ext-diff",
                    "--no-textconv",
                    "-z",
                    &range,
                    "--",
                ],
                PREFLIGHT_TIMEOUT_MS,
            ) {
                if names_res.ok {
                    let mut set = HashSet::new();
                    for f in names_res.stdout.split('\0').filter(|s| !s.is_empty()) {
                        let norm = f.replace('\\', "/");
                        if set.insert(norm.clone()) {
                            changed_files.push(norm);
                        }
                    }
                }
            }
            changed_files.sort();
            if let Ok(diff_res) = run_safe_git_sync(
                repo_root,
                &["diff", "--no-ext-diff", "--no-textconv", &range, "--"],
                PREFLIGHT_TIMEOUT_MS,
            ) {
                if diff_res.ok {
                    unified_diff = truncate_utf8_bytes(&redact_str(&diff_res.stdout), MAX_UNIFIED_DIFF_BYTES);
                }
            }
        }

        let block_reason = if has_conflicts {
            Some(format!(
                "检测到合并冲突（{} 个文件），请先在沙盒分支手工解决冲突",
                conflict_files.len().max(1)
            ))
        } else if main_dirty {
            Some("主工作区存在未提交改动，请先清理或提交主工作区后再合入".to_string())
        } else if worktree_dirty {
            Some("沙盒 Worktree 存在未提交改动，请先提交后再合入".to_string())
        } else if changed_files.is_empty() {
            Some("沙盒相对主工作区无净内容变更，无需合入".to_string())
        } else {
            None
        };

        let can_merge = block_reason.is_none();
        let binding = if can_merge {
            Some(WorktreeConfirmationBinding {
                workspace_id: workspace_id.to_string(),
                workspace_root: canonical_path_key(repo_root),
                sandbox_id: meta.id.clone(),
                branch: meta.branch.clone(),
                worktree_path: canonical_path_key(&meta.path),
                main_head,
                worktree_head: wt_head,
                merge_tree_oid,
                changed_files_digest: compute_changed_files_digest(&changed_files),
            })
        } else {
            None
        };

        Ok(ComputedPreflight {
            preview: WorktreeMergePreviewDto {
                sandbox_id: meta.id.clone(),
                branch: meta.branch.clone(),
                has_conflicts,
                conflict_files,
                changed_files,
                unified_diff,
                confirmation_id: None,
            },
            binding,
            can_merge,
            block_reason,
        })
    }

    pub fn preview_merge(
        &self,
        workspace_id: &str,
        repo_root: &Path,
        sandbox_id: Option<&str>,
        branch_name: Option<&str>,
    ) -> Result<WorktreeMergePreviewDto, AppError> {
        let meta = self.locate_sandbox(repo_root, sandbox_id, branch_name)?;
        let mut computed = self.compute_preflight(workspace_id, repo_root, &meta)?;
        if computed.can_merge {
            if let Some(binding) = computed.binding.take() {
                let id = self
                    .confirmations
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .issue(binding, now_unix_ms());
                computed.preview.confirmation_id = Some(id);
            }
        }
        Ok(computed.preview)
    }

    pub fn apply_merge_verified(
        &self,
        workspace_id: &str,
        repo_root: &Path,
        sandbox_id: Option<&str>,
        branch_name: Option<&str>,
        confirmation_id: &str,
    ) -> Result<WorktreeActionResultDto, AppError> {
        let trimmed_conf = confirmation_id.trim();
        if trimmed_conf.is_empty() {
            return Err(AppError::Config(
                "apply_merge 必须提供由 preview_merge 签发的一次性 confirmation_id".into(),
            ));
        }

        let _lock = acquire_repo_merge_lock(repo_root)?;
        let meta = self.locate_sandbox(repo_root, sandbox_id, branch_name)?;
        let computed = self.compute_preflight(workspace_id, repo_root, &meta)?;

        // 即使预检不通过也先尝试消费传入的 confirmation_id，避免已暴露令牌残留在内存里被重放
        let current_binding = match computed.binding {
            Some(b) => b,
            None => {
                let dummy = WorktreeConfirmationBinding {
                    workspace_id: String::new(),
                    workspace_root: String::new(),
                    sandbox_id: String::new(),
                    branch: String::new(),
                    worktree_path: String::new(),
                    main_head: String::new(),
                    worktree_head: String::new(),
                    merge_tree_oid: String::new(),
                    changed_files_digest: String::new(),
                };
                let _ = self
                    .confirmations
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .consume_and_verify(trimmed_conf, &dummy, now_unix_ms());
                return Err(AppError::State(
                    computed
                        .block_reason
                        .unwrap_or_else(|| "当前沙盒状态不满足合入前置条件，请重新预演".into()),
                ));
            }
        };

        self.confirmations
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .consume_and_verify(trimmed_conf, &current_binding, now_unix_ms())
            .map_err(|e| AppError::Security(e.message()))?;

        // 安全合入：在主工作区使用确定的 worktree_head OID 执行 --no-ff 合并，绝不删除原分支！
        let merge_msg = format!("Merge worktree sandbox '{}'", meta.branch);
        let merge_res = run_safe_git_sync(
            repo_root,
            &[
                "merge",
                "--no-ff",
                "--no-edit",
                "-m",
                &merge_msg,
                &current_binding.worktree_head,
            ],
            MERGE_TIMEOUT_MS,
        )
        .map_err(AppError::Io)?;
        if !merge_res.ok {
            // 失败时尝试干净中止未完成合并（绝不 force reset），并返回脱敏错误
            let _ = run_safe_git_sync(repo_root, &["merge", "--abort"], PREFLIGHT_TIMEOUT_MS);
            return Err(AppError::Io(format!(
                "执行安全合入失败（原分支已保留）：{}",
                merge_res.stderr.trim()
            )));
        }

        Ok(WorktreeActionResultDto {
            ok: true,
            message: format!(
                "已安全合入沙盒分支 '{}'（{} 个文件），原分支与历史记录已完整保留",
                meta.branch,
                computed.preview.changed_files.len()
            ),
        })
    }

    pub fn discard_sandbox(
        &self,
        repo_root: &Path,
        sandbox_id: Option<&str>,
        branch_name: Option<&str>,
    ) -> Result<WorktreeActionResultDto, AppError> {
        let _lock = acquire_repo_merge_lock(repo_root)?;
        let meta = self.locate_sandbox(repo_root, sandbox_id, branch_name)?;
        let wt_str = meta.path.to_string_lossy().into_owned();

        // 仅移除 worktree 目录，绝对禁止删除原 Git 分支！
        let rm_res = run_safe_git_sync(
            repo_root,
            &["worktree", "remove", "--force", &wt_str],
            MERGE_TIMEOUT_MS,
        )
        .map_err(AppError::Io)?;
        if !rm_res.ok {
            return Err(AppError::Io(format!(
                "移除 Worktree 沙盒目录失败（原分支已保留）：{}",
                rm_res.stderr.trim()
            )));
        }

        self.sandboxes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&meta.id);

        Ok(WorktreeActionResultDto {
            ok: true,
            message: format!(
                "已移除 Worktree 沙盒 '{}'（分支 '{}' 仍保留，未自动删除）",
                meta.id, meta.branch
            ),
        })
    }
}

impl AxonMcpService {
    pub(super) async fn handle_worktree_sandbox(
        &self,
        args: WorktreeSandboxArgs,
    ) -> Result<CallToolResult, ErrorData> {
        let ws = self.current_workspace();
        let action = args.action.trim().to_ascii_lowercase();
        let args_tokens = estimate_tokens(&args.action)
            + args.branch_name.as_deref().map(estimate_tokens).unwrap_or(0)
            + args.sandbox_id.as_deref().map(estimate_tokens).unwrap_or(0);
        self.notify_legal_tool_call(&ws, "worktree_sandbox");
        let root = ws.path_guard.canonical_root().to_path_buf();
        let ws_id = ws.workspace_id.clone();

        match action.as_str() {
            "list" => {
                let mgr = Arc::clone(&self.inner.worktree_sandboxes);
                let res = tokio::task::spawn_blocking(move || mgr.list_sandboxes(&root)).await;
                match res {
                    Ok(Ok(items)) => {
                        self.record_activity(
                            &ws,
                            "worktree_sandbox",
                            format!("listed {} worktree sandboxes", items.len()),
                            ActivityStatus::Success,
                            None,
                            None,
                        );
                        self.finish_json(
                            "worktree_sandbox",
                            args_tokens,
                            serde_json::json!({ "sandboxes": items }),
                            false,
                            0,
                        )
                    }
                    Ok(Err(e)) => self.finish_app_err(
                        &ws,
                        "worktree_sandbox",
                        args_tokens,
                        e,
                        Some(ActivityStatus::Failed),
                    ),
                    Err(e) => self.finish_err(
                        &ws,
                        "worktree_sandbox",
                        args_tokens,
                        format!("沙盒列举任务异常: {}", e),
                        Some(ActivityStatus::Failed),
                    ),
                }
            }
            "preview_merge" => {
                let mgr = Arc::clone(&self.inner.worktree_sandboxes);
                let sid = args.sandbox_id.clone();
                let branch = args.branch_name.clone();
                let res = tokio::task::spawn_blocking(move || {
                    mgr.preview_merge(&ws_id, &root, sid.as_deref(), branch.as_deref())
                })
                .await;
                match res {
                    Ok(Ok(preview)) => {
                        self.record_activity(
                            &ws,
                            "worktree_sandbox",
                            format!(
                                "previewed merge for {} (conflicts={}, files={})",
                                preview.branch,
                                preview.has_conflicts,
                                preview.changed_files.len()
                            ),
                            ActivityStatus::Success,
                            None,
                            None,
                        );
                        let val = serde_json::to_value(&preview).unwrap_or_default();
                        self.finish_json("worktree_sandbox", args_tokens, val, false, 0)
                    }
                    Ok(Err(e)) => self.finish_app_err(
                        &ws,
                        "worktree_sandbox",
                        args_tokens,
                        e,
                        Some(ActivityStatus::Failed),
                    ),
                    Err(e) => self.finish_err(
                        &ws,
                        "worktree_sandbox",
                        args_tokens,
                        format!("沙盒合并预演任务异常: {}", e),
                        Some(ActivityStatus::Failed),
                    ),
                }
            }
            "create" => {
                if let Err(e) = self.check_mutation_allowed(&ws) {
                    return self.finish_app_err(
                        &ws,
                        "worktree_sandbox",
                        args_tokens,
                        e,
                        Some(ActivityStatus::Denied),
                    );
                }
                let auto_write = self
                    .inner
                    .policy
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .auto_approve_normal_writes
                    && ws.path_guard.auto_writes;
                if !auto_write && !self.inner.approval_gate.is_workspace_full_auto(&ws.workspace_id)
                {
                    let branch_label = args
                        .branch_name
                        .as_deref()
                        .unwrap_or("(自动生成 sandbox 分支)");
                    let fp = ApprovalFingerprint {
                        workspace_id: ws.workspace_id.clone(),
                        tool_name: "worktree_sandbox".to_string(),
                        canonical_args_hash: hash_serialized_args(&args),
                    };
                    let facts = VerifiedApprovalFacts {
                        action_label: "创建 Git Worktree 隔离沙盒".to_string(),
                        files_preview: vec![branch_label.to_string()],
                        total_files: 1,
                        risk_level: RiskLevel::Yellow,
                        risk_reason: format!(
                            "将在受管临时目录创建分支 '{}' 的隔离 worktree，不修改主工作区文件",
                            branch_label
                        ),
                        raw_command: Some(format!("git worktree add -b {} <sandbox> HEAD", branch_label)),
                        raw_diff: None,
                    };
                    if let Err(e) = self
                        .request_approval_inner(
                            &ws,
                            ApprovalKind::Command(RiskLevel::Yellow),
                            format!("创建 Worktree 沙盒: {}", branch_label),
                            format!("branch={}", branch_label),
                            None,
                            false,
                            None,
                            None,
                            normalize_ai_reason(args.reason.as_deref()),
                            facts,
                            Some(fp),
                        )
                        .await
                    {
                        return self.finish_app_err(
                            &ws,
                            "worktree_sandbox",
                            args_tokens,
                            e,
                            Some(ActivityStatus::Denied),
                        );
                    }
                    if let Err(e) = self.reverify_workspace_after_approval(&ws) {
                        return self.finish_app_err(
                            &ws,
                            "worktree_sandbox",
                            args_tokens,
                            e,
                            Some(ActivityStatus::Denied),
                        );
                    }
                }
                let mgr = Arc::clone(&self.inner.worktree_sandboxes);
                let branch = args.branch_name.clone();
                let res = tokio::task::spawn_blocking(move || {
                    mgr.create_sandbox(&ws_id, &root, branch.as_deref())
                })
                .await;
                match res {
                    Ok(Ok(item)) => {
                        self.record_activity(
                            &ws,
                            "worktree_sandbox",
                            format!("created worktree sandbox {} ({})", item.id, item.branch),
                            ActivityStatus::Success,
                            None,
                            None,
                        );
                        let val = serde_json::to_value(&item).unwrap_or_default();
                        self.finish_json("worktree_sandbox", args_tokens, val, false, 0)
                    }
                    Ok(Err(e)) => self.finish_app_err(
                        &ws,
                        "worktree_sandbox",
                        args_tokens,
                        e,
                        Some(ActivityStatus::Failed),
                    ),
                    Err(e) => self.finish_err(
                        &ws,
                        "worktree_sandbox",
                        args_tokens,
                        format!("创建沙盒任务异常: {}", e),
                        Some(ActivityStatus::Failed),
                    ),
                }
            }
            "apply_merge" => {
                if let Err(e) = self.check_mutation_allowed(&ws) {
                    return self.finish_app_err(
                        &ws,
                        "worktree_sandbox",
                        args_tokens,
                        e,
                        Some(ActivityStatus::Denied),
                    );
                }
                let conf_id = match args
                    .confirmation_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    Some(id) => id.to_string(),
                    None => {
                        return self.finish_err(
                            &ws,
                            "worktree_sandbox",
                            args_tokens,
                            "apply_merge 必须提供由 preview_merge 签发的一次性 confirmation_id",
                            Some(ActivityStatus::Denied),
                        );
                    }
                };
                // 先在审批前拉取最新只读摘要用于弹窗向用户展示 Diff，不消耗 confirmation_id
                let mgr_pre = Arc::clone(&self.inner.worktree_sandboxes);
                let root_pre = root.clone();
                let ws_id_pre = ws_id.clone();
                let sid_pre = args.sandbox_id.clone();
                let branch_pre = args.branch_name.clone();
                let pre_info = tokio::task::spawn_blocking(move || {
                    let meta = mgr_pre.locate_sandbox(
                        &root_pre,
                        sid_pre.as_deref(),
                        branch_pre.as_deref(),
                    )?;
                    mgr_pre.compute_preflight(&ws_id_pre, &root_pre, &meta)
                })
                .await;
                let computed = match pre_info {
                    Ok(Ok(c)) => c,
                    Ok(Err(e)) => {
                        return self.finish_app_err(
                            &ws,
                            "worktree_sandbox",
                            args_tokens,
                            e,
                            Some(ActivityStatus::Failed),
                        );
                    }
                    Err(e) => {
                        return self.finish_err(
                            &ws,
                            "worktree_sandbox",
                            args_tokens,
                            format!("合入预检异常: {}", e),
                            Some(ActivityStatus::Failed),
                        );
                    }
                };
                if !computed.can_merge {
                    return self.finish_err(
                        &ws,
                        "worktree_sandbox",
                        args_tokens,
                        computed
                            .block_reason
                            .unwrap_or_else(|| "沙盒当前无法合入，请重新执行 preview_merge".into()),
                        Some(ActivityStatus::Denied),
                    );
                }

                // 强制走桌面审批（allow_session_grant = false，绝不免批跳过）
                let fp = ApprovalFingerprint {
                    workspace_id: ws.workspace_id.clone(),
                    tool_name: "worktree_sandbox".to_string(),
                    canonical_args_hash: hash_serialized_args(&args),
                };
                let diff_snippet = if computed.preview.unified_diff.is_empty() {
                    None
                } else {
                    Some(truncate_utf8_bytes(&computed.preview.unified_diff, 16 * 1024))
                };
                let facts = VerifiedApprovalFacts {
                    action_label: format!("合入 Worktree 沙盒分支 '{}'", computed.preview.branch),
                    files_preview: computed
                        .preview
                        .changed_files
                        .iter()
                        .take(5)
                        .cloned()
                        .collect(),
                    total_files: computed.preview.changed_files.len(),
                    risk_level: RiskLevel::Red,
                    risk_reason: format!(
                        "即将把沙盒 '{}' ({} 个变更文件) 合入主工作区（原分支保留，不自动删除）；确认令牌：{}",
                        computed.preview.branch,
                        computed.preview.changed_files.len(),
                        conf_id
                    ),
                    raw_command: Some(format!("git merge --no-ff {}", computed.preview.branch)),
                    raw_diff: diff_snippet.clone(),
                };
                if let Err(e) = self
                    .request_approval_inner(
                        &ws,
                        ApprovalKind::Command(RiskLevel::Red),
                        format!("确认合入 Worktree 沙盒: {}", computed.preview.branch),
                        format!(
                            "sandbox_id={}, branch={}, confirmation_id={}",
                            computed.preview.sandbox_id, computed.preview.branch, conf_id
                        ),
                        diff_snippet,
                        false,
                        None,
                        None,
                        normalize_ai_reason(args.reason.as_deref()),
                        facts,
                        Some(fp),
                    )
                    .await
                {
                    return self.finish_app_err(
                        &ws,
                        "worktree_sandbox",
                        args_tokens,
                        e,
                        Some(ActivityStatus::Denied),
                    );
                }
                if let Err(e) = self.reverify_workspace_after_approval(&ws) {
                    return self.finish_app_err(
                        &ws,
                        "worktree_sandbox",
                        args_tokens,
                        e,
                        Some(ActivityStatus::Denied),
                    );
                }

                let mgr = Arc::clone(&self.inner.worktree_sandboxes);
                let sid = args.sandbox_id.clone();
                let branch = args.branch_name.clone();
                let res = tokio::task::spawn_blocking(move || {
                    mgr.apply_merge_verified(
                        &ws_id,
                        &root,
                        sid.as_deref(),
                        branch.as_deref(),
                        &conf_id,
                    )
                })
                .await;
                match res {
                    Ok(Ok(outcome)) => {
                        self.record_activity(
                            &ws,
                            "worktree_sandbox",
                            outcome.message.clone(),
                            ActivityStatus::Success,
                            None,
                            None,
                        );
                        let val = serde_json::to_value(&outcome).unwrap_or_default();
                        self.finish_json("worktree_sandbox", args_tokens, val, false, 0)
                    }
                    Ok(Err(e)) => self.finish_app_err(
                        &ws,
                        "worktree_sandbox",
                        args_tokens,
                        e,
                        Some(ActivityStatus::Failed),
                    ),
                    Err(e) => self.finish_err(
                        &ws,
                        "worktree_sandbox",
                        args_tokens,
                        format!("合入任务执行异常: {}", e),
                        Some(ActivityStatus::Failed),
                    ),
                }
            }
            "discard" => {
                if let Err(e) = self.check_mutation_allowed(&ws) {
                    return self.finish_app_err(
                        &ws,
                        "worktree_sandbox",
                        args_tokens,
                        e,
                        Some(ActivityStatus::Denied),
                    );
                }
                let target_label = args
                    .sandbox_id
                    .as_deref()
                    .or(args.branch_name.as_deref())
                    .unwrap_or("(未指定)");
                let fp = ApprovalFingerprint {
                    workspace_id: ws.workspace_id.clone(),
                    tool_name: "worktree_sandbox".to_string(),
                    canonical_args_hash: hash_serialized_args(&args),
                };
                let facts = VerifiedApprovalFacts {
                    action_label: format!("丢弃 Worktree 沙盒 '{}'", target_label),
                    files_preview: vec![target_label.to_string()],
                    total_files: 1,
                    risk_level: RiskLevel::Yellow,
                    risk_reason: "仅移除隔离 Worktree 目录，保留原 Git 分支及其提交历史".to_string(),
                    raw_command: Some(format!("git worktree remove --force {}", target_label)),
                    raw_diff: None,
                };
                if let Err(e) = self
                    .request_approval_inner(
                        &ws,
                        ApprovalKind::Command(RiskLevel::Yellow),
                        format!("确认丢弃 Worktree 沙盒: {}", target_label),
                        format!("discard sandbox={}", target_label),
                        None,
                        false,
                        None,
                        None,
                        normalize_ai_reason(args.reason.as_deref()),
                        facts,
                        Some(fp),
                    )
                    .await
                {
                    return self.finish_app_err(
                        &ws,
                        "worktree_sandbox",
                        args_tokens,
                        e,
                        Some(ActivityStatus::Denied),
                    );
                }
                if let Err(e) = self.reverify_workspace_after_approval(&ws) {
                    return self.finish_app_err(
                        &ws,
                        "worktree_sandbox",
                        args_tokens,
                        e,
                        Some(ActivityStatus::Denied),
                    );
                }
                let mgr = Arc::clone(&self.inner.worktree_sandboxes);
                let sid = args.sandbox_id.clone();
                let branch = args.branch_name.clone();
                let res = tokio::task::spawn_blocking(move || {
                    mgr.discard_sandbox(&root, sid.as_deref(), branch.as_deref())
                })
                .await;
                match res {
                    Ok(Ok(outcome)) => {
                        self.record_activity(
                            &ws,
                            "worktree_sandbox",
                            outcome.message.clone(),
                            ActivityStatus::Success,
                            None,
                            None,
                        );
                        let val = serde_json::to_value(&outcome).unwrap_or_default();
                        self.finish_json("worktree_sandbox", args_tokens, val, false, 0)
                    }
                    Ok(Err(e)) => self.finish_app_err(
                        &ws,
                        "worktree_sandbox",
                        args_tokens,
                        e,
                        Some(ActivityStatus::Failed),
                    ),
                    Err(e) => self.finish_err(
                        &ws,
                        "worktree_sandbox",
                        args_tokens,
                        format!("丢弃沙盒任务异常: {}", e),
                        Some(ActivityStatus::Failed),
                    ),
                }
            }
            other => self.finish_err(
                &ws,
                "worktree_sandbox",
                args_tokens,
                format!(
                    "不支持的 action '{}'：仅允许 create | preview_merge | apply_merge | discard | list",
                    other
                ),
                Some(ActivityStatus::Failed),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_binding() -> WorktreeConfirmationBinding {
        WorktreeConfirmationBinding {
            workspace_id: "ws_1".into(),
            workspace_root: "/repo".into(),
            sandbox_id: "wt_abc123".into(),
            branch: "sandbox/test".into(),
            worktree_path: "/tmp/axon-worktrees/ws_1/wt_abc123".into(),
            main_head: "1111111111111111111111111111111111111111".into(),
            worktree_head: "2222222222222222222222222222222222222222".into(),
            merge_tree_oid: "3333333333333333333333333333333333333333".into(),
            changed_files_digest: "deadbeef".into(),
        }
    }

    #[test]
    fn safe_git_flags_contain_all_required_hardening_overrides() {
        let joined = SAFE_GIT_FLAGS.join(" ");
        for required in [
            "-c core.fsmonitor=false",
            "-c core.pager=cat",
            "-c diff.external=",
            "-c core.quotepath=false",
            "-c color.ui=false",
            "-c core.hooksPath=",
            "-c filter.lfs.smudge=",
            "-c filter.lfs.clean=",
            "-c filter.lfs.process=",
        ] {
            assert!(
                joined.contains(required),
                "SAFE_GIT_FLAGS missing required flag: {}",
                required
            );
        }
        assert_eq!(SAFE_GIT_FLAGS.len(), 18);
    }

    #[test]
    fn nine_dim_confirmation_rejects_expired_replayed_and_every_single_dimension_drift() {
        let mut store = WorktreeConfirmationStore::default();
        let base = sample_binding();
        let now = 1_700_000_000_000u64;

        // 1. 正常消费成功，二次重放立即拒签
        let tok1 = store.issue(base.clone(), now);
        assert!(is_valid_confirmation_id_format(&tok1));
        assert_eq!(
            store.consume_and_verify(&tok1, &base, now + 1000),
            Ok(())
        );
        assert_eq!(
            store.consume_and_verify(&tok1, &base, now + 1000),
            Err(ConfirmationError::InvalidOrConsumed)
        );

        // 2. 过期（>= 5 分钟 TTL）拒签
        let tok_exp = store.issue(base.clone(), now);
        assert_eq!(
            store.consume_and_verify(&tok_exp, &base, now + WORKTREE_CONFIRMATION_TTL_MS),
            Err(ConfirmationError::Expired)
        );
        // 过期消费后已被删除，再次尝试返回 InvalidOrConsumed
        assert_eq!(
            store.consume_and_verify(&tok_exp, &base, now + 100),
            Err(ConfirmationError::InvalidOrConsumed)
        );

        // 3. 逐一验证全部 9 个维度发生漂移时均精准拒签
        let drifted_cases: [(&str, Box<dyn Fn(&mut WorktreeConfirmationBinding)>); 9] = [
            ("workspace_id", Box::new(|b| b.workspace_id = "ws_2".into())),
            (
                "workspace_root",
                Box::new(|b| b.workspace_root = "/repo2".into()),
            ),
            ("sandbox_id", Box::new(|b| b.sandbox_id = "wt_other".into())),
            ("branch", Box::new(|b| b.branch = "sandbox/other".into())),
            (
                "worktree_path",
                Box::new(|b| b.worktree_path = "/tmp/other".into()),
            ),
            (
                "main_head",
                Box::new(|b| b.main_head = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
            ),
            (
                "worktree_head",
                Box::new(|b| b.worktree_head = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into()),
            ),
            (
                "merge_tree_oid",
                Box::new(|b| b.merge_tree_oid = "cccccccccccccccccccccccccccccccccccccccc".into()),
            ),
            (
                "changed_files_digest",
                Box::new(|b| b.changed_files_digest = "cafebabe".into()),
            ),
        ];
        for (expected_dim, mutate) in drifted_cases {
            let tok = store.issue(base.clone(), now);
            let mut mutated = base.clone();
            mutate(&mut mutated);
            assert_eq!(
                store.consume_and_verify(&tok, &mutated, now + 1000),
                Err(ConfirmationError::ContextDrifted(expected_dim)),
                "expected drift rejection on dimension {}",
                expected_dim
            );
            // 漂移拒签后令牌必须已作废，无法拿回原绑定重放
            assert_eq!(
                store.consume_and_verify(&tok, &base, now + 1000),
                Err(ConfirmationError::InvalidOrConsumed)
            );
        }
    }

    #[test]
    fn validate_branch_name_rejects_flag_injection_and_traversal() {
        assert!(validate_sandbox_branch_name("feat/v2.5-sandbox").is_ok());
        for bad in [
            "",
            "-D",
            "--force",
            "../escape",
            "bad branch",
            "a..b",
            "foo.lock",
            "ref@{0}",
        ] {
            assert!(
                validate_sandbox_branch_name(bad).is_err(),
                "expected branch validation to reject {:?}",
                bad
            );
        }
    }

    #[test]
    fn worktree_lifecycle_preview_apply_merge_and_discard_preserves_original_branch() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();

        let git = |dir: &Path, args: &[&str]| {
            let out = run_safe_git_sync(dir, args, 10_000).unwrap();
            assert!(
                out.ok,
                "git {:?} failed: stdout={} stderr={}",
                args, out.stdout, out.stderr
            );
            out.stdout
        };

        git(&repo, &["init"]);
        git(&repo, &["config", "user.email", "test@axon.local"]);
        git(&repo, &["config", "user.name", "Axon Test"]);
        git(&repo, &["config", "core.autocrlf", "false"]);
        std::fs::write(repo.join("hello.txt"), "v1\n").unwrap();
        git(&repo, &["add", "hello.txt"]);
        git(&repo, &["commit", "-m", "init"]);

        let mgr = WorktreeSandboxManager::new();
        let ws_id = format!("ws_test_{}", uuid::Uuid::new_v4());
        let created = mgr
            .create_sandbox(&ws_id, &repo, Some("feat/sandbox-demo"))
            .unwrap();
        assert_eq!(created.branch, "feat/sandbox-demo");

        // 在沙盒内提交新文件
        let wt_dir = PathBuf::from(&created.path);
        std::fs::write(wt_dir.join("added.txt"), "from sandbox\n").unwrap();
        git(&wt_dir, &["add", "added.txt"]);
        git(&wt_dir, &["commit", "-m", "add file in sandbox"]);

        let listed = mgr.list_sandboxes(&repo).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, created.id);
        assert_eq!(listed[0].changed_files, 1);

        // 零污染预演：签发 confirmation_id，主工作区仍然没有 added.txt
        let preview = mgr
            .preview_merge(&ws_id, &repo, Some(&created.id), None)
            .unwrap();
        assert!(!preview.has_conflicts);
        assert_eq!(preview.changed_files, vec!["added.txt".to_string()]);
        assert!(preview.unified_diff.contains("from sandbox"));
        assert!(!repo.join("added.txt").exists());
        let conf_id = preview.confirmation_id.expect("confirmation_id issued");

        // 安全合入
        let merged = mgr
            .apply_merge_verified(&ws_id, &repo, Some(&created.id), None, &conf_id)
            .unwrap();
        assert!(merged.ok);
        assert_eq!(
            std::fs::read_to_string(repo.join("added.txt"))
                .unwrap()
                .replace("\r\n", "\n"),
            "from sandbox\n"
        );

        // 重复使用同一 confirmation_id 必遭拒签
        let replay = mgr.apply_merge_verified(&ws_id, &repo, Some(&created.id), None, &conf_id);
        assert!(replay.is_err());

        // 丢弃沙盒目录，但原分支 feat/sandbox-demo 必须保留！
        let discarded = mgr
            .discard_sandbox(&repo, Some(&created.id), None)
            .unwrap();
        assert!(discarded.ok);
        let branches = git(&repo, &["branch", "--list", "feat/sandbox-demo"]);
        assert!(
            branches.contains("feat/sandbox-demo"),
            "original branch must NEVER be auto-deleted; branches={}",
            branches
        );
        let _ = std::fs::remove_dir_all(std::env::temp_dir().join("axon-worktrees").join(&ws_id));
    }
}
