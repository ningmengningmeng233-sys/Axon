use crate::security::path_guard::{
    has_multiple_hard_links, is_reparse_point, normalize_win_segment, path_starts_with_ci,
    rel_path_ci, strip_verbatim, CanonicalPath, PathGuard, PathGuardError,
};
use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WritePolicyTier {
    Normal,
    RequireSingleApproval,
    HardBlocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteOpKind {
    CreateOrOverwrite,
    Edit,
    BinaryWrite { append: bool },
    Delete,
    MoveSrc,
    MoveDst,
    ClientManagedWrite,
}

/// 仅由 PathGuard::resolve_checked 或受信任客户端适配器构造，禁止前端传入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedTarget {
    canonical: CanonicalPath,
    workspace_root: PathBuf,
    raw_rel: PathBuf,
    canonical_rel: PathBuf,
    raw_input: String,
}

impl CheckedTarget {
    pub(super) fn from_path_guard(
        canonical: CanonicalPath,
        workspace_root: PathBuf,
        raw_rel: PathBuf,
        canonical_rel: PathBuf,
        raw_input: String,
    ) -> Self {
        Self {
            canonical,
            workspace_root,
            raw_rel,
            canonical_rel,
            raw_input,
        }
    }

    pub fn as_path(&self) -> &Path {
        self.canonical.as_path()
    }

    pub fn canonical(&self) -> &CanonicalPath {
        &self.canonical
    }

    pub fn into_canonical(self) -> CanonicalPath {
        self.canonical
    }

    pub fn workspace_root(&self) -> &Path {
        &self.workspace_root
    }

    pub fn raw_rel(&self) -> &Path {
        &self.raw_rel
    }

    pub fn canonical_rel(&self) -> &Path {
        &self.canonical_rel
    }

    pub fn raw_input(&self) -> &str {
        &self.raw_input
    }

    pub fn rel_to(&self, root: &Path) -> PathBuf {
        self.canonical.rel_to(root)
    }
}

/// 受限工作区外单文件目标，仅用于已登记受信任客户端配置，绝不扩大 AI 工作区。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestrictedTarget {
    canonical_path: PathBuf,
    raw_path: PathBuf,
    allowlisted_kind: &'static str,
}

impl RestrictedTarget {
    pub fn resolve_client_config(
        raw_path: &Path,
        allowlisted_kind: &'static str,
    ) -> Result<Self, PathGuardError> {
        let raw_str = raw_path.to_string_lossy();
        let trimmed = raw_str.trim();
        if trimmed.is_empty() {
            return Err(PathGuardError::OutsideWorkspace(raw_str.into_owned()));
        }
        if trimmed.starts_with(r"\\") || trimmed.starts_with("//") {
            return Err(PathGuardError::UncDisallowed(trimmed.to_string()));
        }
        if !raw_path.is_absolute() {
            return Err(PathGuardError::OutsideWorkspace(trimmed.to_string()));
        }
        if raw_path.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(PathGuardError::OutsideWorkspace(trimmed.to_string()));
        }
        PathGuard::check_ads_and_reserved(trimmed)?;

        let decision = classify_path_with_op(raw_path, WriteOpKind::ClientManagedWrite);
        if decision.tier == WritePolicyTier::HardBlocked {
            return Err(PathGuardError::AxonIgnored(trimmed.to_string()));
        }

        if let Some(parent) = raw_path.parent() {
            if fs::symlink_metadata(parent).is_ok() && is_reparse_point(parent) {
                return Err(PathGuardError::SymlinkEscape(trimmed.to_string()));
            }
        }
        if fs::symlink_metadata(raw_path).is_ok() {
            if is_reparse_point(raw_path) {
                return Err(PathGuardError::SymlinkEscape(trimmed.to_string()));
            }
            if has_multiple_hard_links(raw_path).unwrap_or(true) {
                return Err(PathGuardError::HardLinkDisallowed(trimmed.to_string()));
            }
        }

        let mut cursor = raw_path.to_path_buf();
        let mut missing_tail = Vec::new();
        while !cursor.exists() {
            if fs::symlink_metadata(&cursor).is_ok() {
                return Err(PathGuardError::SymlinkEscape(trimmed.to_string()));
            }
            let Some(name) = cursor.file_name().map(|n| n.to_os_string()) else {
                return Err(PathGuardError::OutsideWorkspace(trimmed.to_string()));
            };
            missing_tail.push(name);
            let Some(parent) = cursor.parent() else {
                return Err(PathGuardError::OutsideWorkspace(trimmed.to_string()));
            };
            cursor = parent.to_path_buf();
        }

        let canonical_ancestor = fs::canonicalize(&cursor)
            .map_err(|_| PathGuardError::OutsideWorkspace(trimmed.to_string()))?;
        let mut final_path = strip_verbatim(&canonical_ancestor);
        for seg in missing_tail.into_iter().rev() {
            final_path.push(seg);
        }

        if let Some(parent) = raw_path.parent() {
            if let Ok(canon_parent) = fs::canonicalize(parent) {
                if !path_starts_with_ci(&final_path, &strip_verbatim(&canon_parent)) {
                    return Err(PathGuardError::SymlinkEscape(trimmed.to_string()));
                }
            }
        }

        if fs::symlink_metadata(&final_path).is_ok() {
            if is_reparse_point(&final_path) {
                return Err(PathGuardError::SymlinkEscape(trimmed.to_string()));
            }
            if has_multiple_hard_links(&final_path).unwrap_or(true) {
                return Err(PathGuardError::HardLinkDisallowed(trimmed.to_string()));
            }
        }

        Ok(Self {
            canonical_path: final_path,
            raw_path: raw_path.to_path_buf(),
            allowlisted_kind,
        })
    }

    pub fn as_path(&self) -> &Path {
        &self.canonical_path
    }

    pub fn raw_path(&self) -> &Path {
        &self.raw_path
    }

    pub fn allowlisted_kind(&self) -> &'static str {
        self.allowlisted_kind
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WritePolicyDecision {
    pub tier: WritePolicyTier,
    pub op: WriteOpKind,
    pub matched_rule: Option<&'static str>,
    pub reason: String,
    pub allow_session_grant: bool,
    pub allow_similar_prefix: bool,
    pub allow_auto_approve: bool,
}

impl WritePolicyDecision {
    fn normal(op: WriteOpKind) -> Self {
        Self {
            tier: WritePolicyTier::Normal,
            op,
            matched_rule: None,
            reason: String::new(),
            allow_session_grant: true,
            allow_similar_prefix: false,
            allow_auto_approve: true,
        }
    }

    fn require_single(op: WriteOpKind, rule: &'static str, reason: String) -> Self {
        Self {
            tier: WritePolicyTier::RequireSingleApproval,
            op,
            matched_rule: Some(rule),
            reason,
            allow_session_grant: false,
            allow_similar_prefix: false,
            allow_auto_approve: false,
        }
    }

    fn hard_blocked(op: WriteOpKind, rule: &'static str, reason: String) -> Self {
        Self {
            tier: WritePolicyTier::HardBlocked,
            op,
            matched_rule: Some(rule),
            reason,
            allow_session_grant: false,
            allow_similar_prefix: false,
            allow_auto_approve: false,
        }
    }
}

fn op_label_zh(op: WriteOpKind) -> &'static str {
    match op {
        WriteOpKind::CreateOrOverwrite => "创建或覆盖",
        WriteOpKind::Edit => "编辑",
        WriteOpKind::BinaryWrite { append: true } => "分块追加写入",
        WriteOpKind::BinaryWrite { append: false } => "写入二进制",
        WriteOpKind::Delete => "删除",
        WriteOpKind::MoveSrc => "移出",
        WriteOpKind::MoveDst => "移入或重命名为",
        WriteOpKind::ClientManagedWrite => "写入受管客户端配置",
    }
}

fn normalized_policy_segments(path: &Path) -> Vec<String> {
    let raw_segs = PathGuard::lexical_segments(path);
    let mut out = Vec::with_capacity(raw_segs.len());
    for (idx, seg) in raw_segs.into_iter().enumerate() {
        let is_drive = cfg!(windows)
            && idx == 0
            && seg.len() == 2
            && seg.as_bytes()[0].is_ascii_alphabetic()
            && seg.as_bytes()[1] == b':';
        let base = if !is_drive {
            seg.split(':').next().unwrap_or(&seg)
        } else {
            seg.as_str()
        };
        let cleaned = normalize_win_segment(base);
        if !cleaned.is_empty() {
            out.push(cleaned.to_string());
        }
    }
    out
}

fn match_hard_blocked_leaf(leaf: &str) -> Option<&'static str> {
    if leaf == "desktop.ini" {
        return Some("desktop.ini");
    }
    for (ext, rule) in [
        (".lnk", "*.lnk"),
        (".url", "*.url"),
        (".library-ms", "*.library-ms"),
        (".searchconnector-ms", "*.searchConnector-ms"),
        (".scf", "*.scf"),
    ] {
        if leaf.ends_with(ext) {
            return Some(rule);
        }
    }
    None
}

fn match_require_single_approval(segments: &[String], op: WriteOpKind) -> Option<(&'static str, &'static str)> {
    let Some(leaf) = segments.last().map(String::as_str) else {
        return None;
    };

    if segments.iter().any(|s| s == ".axon") {
        return Some((".axon/**", "涉及智枢安全规则或屏蔽配置，必须由你单次亲自确认"));
    }
    if segments.iter().any(|s| s == ".lingo") {
        return Some((".lingo/**", "涉及智枢安全规则或屏蔽配置，必须由你单次亲自确认"));
    }
    if segments.iter().any(|s| s == ".git") {
        return Some((".git/**", "涉及 Git 仓库内部配置或钩子文件，必须由你单次亲自确认"));
    }

    // 1. 编辑器配置
    if segments.len() >= 2
        && segments[segments.len() - 2] == ".vscode"
        && matches!(leaf, "tasks.json" | "settings.json" | "launch.json" | "mcp.json")
    {
        return Some((
            ".vscode/{tasks,settings,launch,mcp}.json",
            "涉及编辑器任务、调试或扩展配置，可能自动执行本机命令，必须由你单次亲自确认",
        ));
    }
    if segments.iter().any(|s| s == ".devcontainer") {
        return Some((
            ".devcontainer/**",
            "涉及开发容器配置（可能配置挂载与启动命令），必须由你单次亲自确认",
        ));
    }
    if segments.iter().any(|s| s == ".idea") {
        return Some((
            ".idea/**",
            "涉及 JetBrains IDE 项目配置与运行任务，必须由你单次亲自确认",
        ));
    }

    // 2. AI 工具配置
    if segments.len() >= 2
        && segments[segments.len() - 2] == ".claude"
        && leaf.starts_with("settings")
        && leaf.ends_with(".json")
    {
        return Some((
            ".claude/settings*.json",
            "涉及 AI 客户端权限与钩子配置，必须由你单次亲自确认",
        ));
    }
    if leaf == ".mcp.json" {
        return Some((
            ".mcp.json",
            "涉及 MCP 工具服务声明配置，可能启动外部可执行程序，必须由你单次亲自确认",
        ));
    }
    if segments.iter().any(|s| s == ".cursor") {
        return Some((
            ".cursor/**",
            "涉及 AI 编辑器规则或 MCP 配置，必须由你单次亲自确认",
        ));
    }
    if segments.len() >= 2 && segments[segments.len() - 2] == ".codex" && leaf == "config.toml" {
        return Some((
            ".codex/config.toml",
            "涉及 Codex 客户端配置，可能指定外部代理或 MCP 命令，必须由你单次亲自确认",
        ));
    }
    if segments.len() >= 2 && segments[segments.len() - 2] == ".gemini" && leaf == "settings.json" {
        return Some((
            ".gemini/settings.json",
            "涉及 Gemini 客户端配置，可能指定外部扩展或 MCP 命令，必须由你单次亲自确认",
        ));
    }

    // 3. 仓库钩子
    if leaf == ".envrc" {
        return Some((
            ".envrc",
            "涉及 direnv 自动环境脚本，进入目录即可能自动执行，必须由你单次亲自确认",
        ));
    }
    if segments.iter().any(|s| s == ".husky") {
        return Some((
            ".husky/**",
            "涉及 Husky Git 钩子脚本，提交或切换分支时会自动执行，必须由你单次亲自确认",
        ));
    }
    if segments.iter().any(|s| s == ".githooks") {
        return Some((
            ".githooks/**",
            "涉及仓库自定义 Git 钩子脚本，必须由你单次亲自确认",
        ));
    }
    if leaf == ".pre-commit-config.yaml" {
        return Some((
            ".pre-commit-config.yaml",
            "涉及 pre-commit 自动钩子配置，提交代码时会自动执行，必须由你单次亲自确认",
        ));
    }
    if leaf.starts_with("lefthook.") && leaf.len() > "lefthook.".len() {
        return Some((
            "lefthook.*",
            "涉及 Lefthook Git 钩子配置，提交代码时会自动执行，必须由你单次亲自确认",
        ));
    }

    // 4. 构建与包管理器配置
    if leaf == "mise.toml" {
        return Some((
            "mise.toml",
            "涉及 mise 运行时与自动任务配置，必须由你单次亲自确认",
        ));
    }
    if leaf == ".yarnrc.yml" {
        return Some((
            ".yarnrc.yml",
            "涉及 Yarn 包管理器与插件路径配置，必须由你单次亲自确认",
        ));
    }
    if leaf == ".pnpmfile.cjs" {
        return Some((
            ".pnpmfile.cjs",
            "涉及 pnpm 安装钩子脚本，安装依赖时会自动执行 JS 代码，必须由你单次亲自确认",
        ));
    }
    if segments.len() >= 2 && segments[segments.len() - 2] == ".cargo" && leaf.starts_with("config") {
        return Some((
            ".cargo/config*",
            "涉及 Cargo 构建配置（可覆盖编译器/运行器），必须由你单次亲自确认",
        ));
    }
    if leaf == ".lfsconfig" {
        return Some((
            ".lfsconfig",
            "涉及 Git LFS 远程端点配置，必须由你单次亲自确认",
        ));
    }

    // 目录级删除/移动兜底（防止直接删除或覆盖 .vscode / .claude / .codex / .gemini / .cargo 整个目录绕过子文件检查）
    if matches!(
        op,
        WriteOpKind::Delete | WriteOpKind::MoveSrc | WriteOpKind::MoveDst
    ) && matches!(leaf, ".vscode" | ".claude" | ".codex" | ".gemini" | ".cargo")
    {
        return Some((
            "protected-config-dir",
            "涉及受保护的开发配置目录，可能影响其中的高敏配置文件，必须由你单次亲自确认",
        ));
    }

    None
}

pub fn classify_path_with_op(path: &Path, op: WriteOpKind) -> WritePolicyDecision {
    let segments = normalized_policy_segments(path);
    let leaf = segments.last().map(String::as_str).unwrap_or("");

    // HardBlocked 仅阻止 AI 创建/覆盖/编辑/移入/分块写入/受管写；已有外壳文件的删除或移出仍走原有保护
    if !matches!(op, WriteOpKind::Delete | WriteOpKind::MoveSrc) {
        if let Some(rule) = match_hard_blocked_leaf(leaf) {
            return WritePolicyDecision::hard_blocked(
                op,
                rule,
                format!(
                    "已拦截{}系统快捷方式或桌面外壳文件（{}）：这类文件可能伪装目标路径或触发自动执行，安全策略不允许 AI 创建、修改或移入。",
                    op_label_zh(op),
                    rule
                ),
            );
        }
    }

    if let Some((rule, reason)) = match_require_single_approval(&segments, op) {
        return WritePolicyDecision::require_single(op, rule, reason.to_string());
    }

    if op == WriteOpKind::ClientManagedWrite {
        return WritePolicyDecision::require_single(
            op,
            "ClientManagedWrite",
            "涉及客户端外部配置文件变更，必须由你单次亲自确认".to_string(),
        );
    }

    WritePolicyDecision::normal(op)
}

pub fn evaluate_target(target: &CheckedTarget, op: WriteOpKind) -> WritePolicyDecision {
    let raw_dec = classify_path_with_op(target.raw_rel(), op);
    let canon_dec = classify_path_with_op(target.canonical_rel(), op);
    if canon_dec.tier > raw_dec.tier {
        canon_dec
    } else {
        raw_dec
    }
}

pub fn evaluate_move(src: &CheckedTarget, dst: &CheckedTarget) -> WritePolicyDecision {
    let src_dec = evaluate_target(src, WriteOpKind::MoveSrc);
    let dst_dec = evaluate_target(dst, WriteOpKind::MoveDst);
    if dst_dec.tier >= src_dec.tier {
        dst_dec
    } else {
        src_dec
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreePolicyScan {
    pub decision: WritePolicyDecision,
    pub matched_rel_path: Option<PathBuf>,
    pub contains_executable_script: bool,
}

const MAX_DIR_POLICY_SCAN_ENTRIES: usize = 20_000;

fn scan_directory_tree_policy(
    dir_root: &Path,
    ws_root: &Path,
    op: WriteOpKind,
    move_dst_rel: Option<&Path>,
    best_dec: &mut WritePolicyDecision,
    matched_rel_path: &mut Option<PathBuf>,
    contains_executable_script: &mut bool,
) {
    let Ok(root_meta) = fs::symlink_metadata(dir_root) else {
        return;
    };
    if !root_meta.is_dir() || root_meta.file_type().is_symlink() {
        return;
    }

    let mut stack: Vec<(PathBuf, PathBuf)> = vec![(dir_root.to_path_buf(), PathBuf::new())];
    let mut visited_dirs: HashSet<PathBuf> = HashSet::new();
    if let Ok(canon) = fs::canonicalize(dir_root) {
        visited_dirs.insert(canon);
    }
    let mut scanned = 0usize;

    while let Some((cur_dir, rel_inside_dir)) = stack.pop() {
        let Ok(rd) = fs::read_dir(&cur_dir) else {
            // 不可读目录按 Fail-Closed 升级为单次确认，防止权限隔离目录内受保护配置被静默删除/移走
            if best_dec.tier < WritePolicyTier::RequireSingleApproval {
                *best_dec = WritePolicyDecision::require_single(
                    op,
                    "unreadable-subdir-fail-closed",
                    "目录包含无法读取的子目录，无法确认不含受保护配置，必须由你单次亲自确认".to_string(),
                );
                *matched_rel_path = Some(rel_path_ci(&cur_dir, ws_root));
            }
            continue;
        };

        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for ent in entries {
            scanned += 1;
            if scanned > MAX_DIR_POLICY_SCAN_ENTRIES {
                if best_dec.tier < WritePolicyTier::RequireSingleApproval {
                    *best_dec = WritePolicyDecision::require_single(
                        op,
                        "large-dir-fail-closed",
                        "目录包含过多条目，无法完整确认不含受保护配置，必须由你单次亲自确认".to_string(),
                    );
                }
                return;
            }

            let entry_path = ent.path();
            let entry_rel_inside = rel_inside_dir.join(ent.file_name());
            let ws_rel = rel_path_ci(&entry_path, ws_root);

            if PathGuard::is_executable_script_or_hook(&ws_rel) {
                *contains_executable_script = true;
            }

            let entry_dec = classify_path_with_op(&ws_rel, op);
            if entry_dec.tier > best_dec.tier {
                *best_dec = entry_dec;
                *matched_rel_path = Some(ws_rel.clone());
            }

            if let Some(dst_rel_base) = move_dst_rel {
                let dst_child_rel = dst_rel_base.join(&entry_rel_inside);
                if PathGuard::is_executable_script_or_hook(&dst_child_rel) {
                    *contains_executable_script = true;
                }
                let dst_dec = classify_path_with_op(&dst_child_rel, WriteOpKind::MoveDst);
                if dst_dec.tier > best_dec.tier {
                    *best_dec = dst_dec;
                    *matched_rel_path = Some(dst_child_rel);
                }
            }

            if best_dec.tier == WritePolicyTier::HardBlocked {
                return;
            }

            let Ok(meta) = fs::symlink_metadata(&entry_path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                if let Ok(canon_link) = fs::canonicalize(&entry_path) {
                    if path_starts_with_ci(&canon_link, ws_root) {
                        let link_rel = rel_path_ci(&canon_link, ws_root);
                        if PathGuard::is_executable_script_or_hook(&link_rel) {
                            *contains_executable_script = true;
                        }
                        let link_dec = classify_path_with_op(&link_rel, op);
                        if link_dec.tier > best_dec.tier {
                            *best_dec = link_dec;
                            *matched_rel_path = Some(link_rel);
                        }
                    } else if best_dec.tier < WritePolicyTier::RequireSingleApproval {
                        *best_dec = WritePolicyDecision::require_single(
                            op,
                            "symlink-target-fail-closed",
                            "目录内包含指向外部路径的符号链接，必须由你单次亲自确认".to_string(),
                        );
                        *matched_rel_path = Some(ws_rel);
                    }
                } else if best_dec.tier < WritePolicyTier::RequireSingleApproval {
                    *best_dec = WritePolicyDecision::require_single(
                        op,
                        "dangling-symlink-fail-closed",
                        "目录内包含悬空符号链接，必须由你单次亲自确认".to_string(),
                    );
                    *matched_rel_path = Some(ws_rel);
                }
                continue;
            }

            if meta.is_dir() {
                if let Ok(canon_dir) = fs::canonicalize(&entry_path) {
                    if visited_dirs.insert(canon_dir) {
                        stack.push((entry_path, entry_rel_inside));
                    }
                }
            }
        }
    }
}

pub fn evaluate_target_with_tree(target: &CheckedTarget, op: WriteOpKind) -> TreePolicyScan {
    let mut best_dec = evaluate_target(target, op);
    let mut matched_rel_path = if best_dec.tier != WritePolicyTier::Normal {
        Some(target.canonical_rel().to_path_buf())
    } else {
        None
    };
    let mut contains_executable_script =
        PathGuard::is_executable_script_or_hook(target.canonical_rel())
            || PathGuard::is_executable_script_or_hook(target.raw_rel());

    if best_dec.tier < WritePolicyTier::HardBlocked
        && matches!(op, WriteOpKind::Delete | WriteOpKind::MoveSrc | WriteOpKind::MoveDst)
    {
        scan_directory_tree_policy(
            target.as_path(),
            target.workspace_root(),
            op,
            None,
            &mut best_dec,
            &mut matched_rel_path,
            &mut contains_executable_script,
        );
    }

    TreePolicyScan {
        decision: best_dec,
        matched_rel_path,
        contains_executable_script,
    }
}

pub fn evaluate_move_with_tree(src: &CheckedTarget, dst: &CheckedTarget) -> TreePolicyScan {
    let mut best_dec = evaluate_move(src, dst);
    let mut matched_rel_path = if best_dec.tier != WritePolicyTier::Normal {
        let src_dec = evaluate_target(src, WriteOpKind::MoveSrc);
        let dst_dec = evaluate_target(dst, WriteOpKind::MoveDst);
        if dst_dec.tier >= src_dec.tier {
            Some(dst.canonical_rel().to_path_buf())
        } else {
            Some(src.canonical_rel().to_path_buf())
        }
    } else {
        None
    };
    let mut contains_executable_script =
        PathGuard::is_executable_script_or_hook(src.canonical_rel())
            || PathGuard::is_executable_script_or_hook(src.raw_rel())
            || PathGuard::is_executable_script_or_hook(dst.canonical_rel())
            || PathGuard::is_executable_script_or_hook(dst.raw_rel());

    if best_dec.tier < WritePolicyTier::HardBlocked {
        scan_directory_tree_policy(
            src.as_path(),
            src.workspace_root(),
            WriteOpKind::MoveSrc,
            Some(dst.canonical_rel()),
            &mut best_dec,
            &mut matched_rel_path,
            &mut contains_executable_script,
        );
    }
    if best_dec.tier < WritePolicyTier::HardBlocked {
        scan_directory_tree_policy(
            dst.as_path(),
            dst.workspace_root(),
            WriteOpKind::MoveDst,
            None,
            &mut best_dec,
            &mut matched_rel_path,
            &mut contains_executable_script,
        );
    }

    TreePolicyScan {
        decision: best_dec,
        matched_rel_path,
        contains_executable_script,
    }
}

/// 供 ApprovalGate 判定是否命中不可自动放行的开发配置/高敏目标（包含工作区配置与客户端配置）。
/// 注意：Delete 操作下的外壳文件（*.lnk / desktop.ini）不属于 RequireSingleApproval（可走原有删除审批），
/// 而非 Delete 的外壳文件始终属于 HardBlocked（不可绕过）。
pub fn is_single_approval_or_blocked_path(path: &Path, is_delete: bool) -> bool {
    let op = if is_delete {
        WriteOpKind::Delete
    } else {
        WriteOpKind::CreateOrOverwrite
    };
    classify_path_with_op(path, op).tier != WritePolicyTier::Normal
}

/// 供 CheckpointStore 恢复前检查是否试图利用快照恢复重建 HardBlocked 系统外壳文件。
pub fn is_hard_blocked_target_path(path: &Path) -> bool {
    let segments = normalized_policy_segments(path);
    segments
        .last()
        .is_some_and(|leaf| match_hard_blocked_leaf(leaf).is_some())
}
