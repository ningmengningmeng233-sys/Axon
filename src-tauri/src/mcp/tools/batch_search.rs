//! 受限只读批量搜索工具（借鉴 MIT `INK-Q/agy-fast` 与 `dsh-agy-bridge` 稀疏回传）。
//! - 单次最多 8 条只读查询（`text` | `regex` | `glob` | `git`）。
//! - `git` 严格锁定 4 个无参只读子命令（`status` / `branch` / `log_stat` / `diff_stat`），杜绝任意参数注入。
//! - 请求内全部查询共享同一个 `SearchBudget` 与并发阻塞信号量，回包稀疏裁剪并通过 Head-Tail 折叠严控总体积 `<= 16 KiB`。

use crate::fs_ops::search::{
    SearchEngine, WalkBudget, DEFAULT_WALK_MAX_DIRS, DEFAULT_WALK_MAX_FILES, DEFAULT_WALK_TIMEOUT,
};
use crate::log_vault::{redact_str, ActivityStatus};
use crate::security::{approval_input::validate_path_input, path_guard::PathGuard};
use crate::token_stats::estimate_tokens;
use rmcp::{model::CallToolResult, schemars, ErrorData};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use super::AxonMcpService;

pub const MAX_BATCH_QUERIES: usize = 8;
pub const MAX_BATCH_OUTPUT_BYTES: usize = 16 * 1024; // 16 KiB
pub const TRUNCATE_REASON_SHARED_BUDGET: &str = "shared_budget_exhausted";
pub const TRUNCATE_REASON_HEAD_TAIL_16K: &str = "head_tail_16kib_cap";

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

fn is_empty_str(s: &str) -> bool {
    s.is_empty()
}

/// 单次 `batch_search` 请求级共享遍历预算。
#[derive(Debug, Clone)]
pub struct SearchBudget {
    pub started_at: Instant,
    pub timeout: Duration,
    pub max_dirs: usize,
    pub max_files: usize,
    pub used_files: usize,
    pub cancel: Arc<AtomicBool>,
}

impl SearchBudget {
    pub fn with_cancel(cancel: Arc<AtomicBool>) -> Self {
        Self {
            started_at: Instant::now(),
            timeout: DEFAULT_WALK_TIMEOUT,
            max_dirs: DEFAULT_WALK_MAX_DIRS,
            max_files: DEFAULT_WALK_MAX_FILES,
            used_files: 0,
            cancel,
        }
    }

    pub fn new_bounded(
        timeout: Duration,
        max_dirs: usize,
        max_files: usize,
        cancel: Arc<AtomicBool>,
    ) -> Self {
        Self {
            started_at: Instant::now(),
            timeout,
            max_dirs,
            max_files,
            used_files: 0,
            cancel,
        }
    }

    pub fn exhausted_reason(&self) -> Option<&'static str> {
        if self.cancel.load(Ordering::Relaxed) {
            return Some("cancelled");
        }
        if self.started_at.elapsed() >= self.timeout {
            return Some(TRUNCATE_REASON_SHARED_BUDGET);
        }
        if self.used_files >= self.max_files {
            return Some(TRUNCATE_REASON_SHARED_BUDGET);
        }
        None
    }

    pub fn next_walk_budget(&self) -> WalkBudget {
        WalkBudget {
            timeout: self.timeout.saturating_sub(self.started_at.elapsed()),
            max_dirs: self.max_dirs,
            max_files: self.max_files.saturating_sub(self.used_files),
            cancel: Some(Arc::clone(&self.cancel)),
        }
    }

    pub fn record_scanned_files(&mut self, scanned: usize) {
        self.used_files = self.used_files.saturating_add(scanned);
    }
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
pub struct BatchSearchQuery {
    /// 可选查询标签（回包中原样透传以对齐结果）
    #[serde(default)]
    pub id: Option<String>,
    /// 查询类型："text" | "regex" | "glob" | "git"
    pub kind: String,
    /// 搜索文本/正则/glob 模式；当 kind="git" 时仅允许 "status" | "branch" | "log_stat" | "diff_stat"
    #[serde(default)]
    pub query: Option<String>,
    /// kind="text"|"regex" 时的可选文件 glob 过滤
    #[serde(default)]
    pub glob: Option<String>,
    /// kind="text"|"regex" 时是否仅返回命中文件路径
    #[serde(default)]
    pub files_only: Option<bool>,
    /// 单条查询结果上限（默认 50，上限 200）
    #[serde(default)]
    pub max_results: Option<usize>,
    /// 上下文行数（0..=3，默认 0）
    #[serde(default)]
    pub context_lines: Option<usize>,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
pub struct BatchSearchArgs {
    /// workspace_info 列出的已授权工作区根目录；留空使用当前主工作区
    #[serde(default)]
    pub workspace_root: Option<String>,
    /// 只读批量查询列表（1..=8 条）
    pub queries: Vec<BatchSearchQuery>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchQueryResult {
    pub index: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub kind: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub count: usize,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub files: Vec<String>,
    #[serde(skip_serializing_if = "is_empty_str", default)]
    pub output: String,
    #[serde(skip_serializing_if = "is_false", default)]
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub truncated_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchSearchResponse {
    pub count: usize,
    #[serde(skip_serializing_if = "is_zero", default)]
    pub scanned_files: usize,
    #[serde(skip_serializing_if = "is_false", default)]
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub truncated_reason: Option<String>,
    pub results: Vec<BatchQueryResult>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SafeGitSubcommand {
    Status,
    Branch,
    LogStat,
    DiffStat,
}

impl SafeGitSubcommand {
    fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim() {
            "status" => Ok(Self::Status),
            "branch" => Ok(Self::Branch),
            "log_stat" => Ok(Self::LogStat),
            "diff_stat" => Ok(Self::DiffStat),
            other => Err(format!(
                "不允许的 git 查询子命令 '{}'：仅允许固定只读命令 status | branch | log_stat | diff_stat",
                other
            )),
        }
    }

    fn fixed_args(&self) -> &'static [&'static str] {
        match self {
            Self::Status => &["status", "--short", "--branch"],
            Self::Branch => &["branch", "--list", "-vv", "--no-color"],
            Self::LogStat => &["log", "-n", "10", "--stat", "--oneline", "--no-color"],
            Self::DiffStat => &["diff", "--stat", "--no-color"],
        }
    }
}

impl AxonMcpService {
    pub(super) async fn handle_batch_search(
        &self,
        args: BatchSearchArgs,
    ) -> Result<CallToolResult, ErrorData> {
        if let Some(root) = args.workspace_root.as_deref() {
            let cur_ws = self.current_workspace();
            if let Err(e) = validate_path_input(root) {
                return self.finish_err(
                    &cur_ws,
                    "batch_search",
                    0,
                    e,
                    Some(ActivityStatus::Denied),
                );
            }
        }
        let ws = self
            .current_workspace()
            .for_path(args.workspace_root.as_deref().unwrap_or("."));
        if let Some(root) = args.workspace_root.as_deref() {
            if !ws.path_guard.matches_root(root) || ws.path_guard.validate_read(root).is_err() {
                return self.finish_err(
                    &ws,
                    "batch_search",
                    0,
                    "请选择 workspace_info 中已授权的工作区根目录",
                    Some(ActivityStatus::Denied),
                );
            }
        }

        let args_tokens: u64 = args
            .queries
            .iter()
            .map(|q| {
                estimate_tokens(&q.kind)
                    + q.query.as_deref().map(estimate_tokens).unwrap_or(0)
                    + q.glob.as_deref().map(estimate_tokens).unwrap_or(0)
            })
            .sum();

        if args.queries.is_empty() || args.queries.len() > MAX_BATCH_QUERIES {
            return self.finish_err(
                &ws,
                "batch_search",
                args_tokens,
                format!(
                    "batch_search 单次查询数量必须在 1..={} 条之间（当前 {} 条）",
                    MAX_BATCH_QUERIES,
                    args.queries.len()
                ),
                Some(ActivityStatus::Failed),
            );
        }

        self.notify_legal_tool_call(&ws, "batch_search");

        static BATCH_SEARCH_CONCURRENCY: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
        let sem = BATCH_SEARCH_CONCURRENCY
            .get_or_init(|| Arc::new(tokio::sync::Semaphore::new(4)))
            .clone();
        let _permit = match sem.acquire_owned().await {
            Ok(p) => p,
            Err(_) => {
                return self.finish_err(
                    &ws,
                    "batch_search",
                    args_tokens,
                    "批量搜索并发信号量不可用",
                    Some(ActivityStatus::Failed),
                );
            }
        };

        struct CancelOnDrop(Arc<AtomicBool>);
        impl Drop for CancelOnDrop {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let _cancel_guard = CancelOnDrop(Arc::clone(&cancel_flag));
        let guard = Arc::clone(&ws.path_guard);
        let queries = args.queries;
        let query_len = queries.len();

        let batch_res = tokio::task::spawn_blocking(move || {
            let mut shared_budget = SearchBudget::with_cancel(cancel_flag);
            execute_batch_queries_with_budget(
                &guard,
                &queries,
                &mut shared_budget,
                MAX_BATCH_OUTPUT_BYTES,
            )
        })
        .await;

        let resp = match batch_res {
            Ok(r) => r,
            Err(e) => {
                return self.finish_err(
                    &ws,
                    "batch_search",
                    args_tokens,
                    format!("批量搜索任务执行异常: {}", e),
                    Some(ActivityStatus::Failed),
                );
            }
        };

        self.record_activity(
            &ws,
            "batch_search",
            format!(
                "batch searched {} queries (scanned={}, truncated={})",
                query_len, resp.scanned_files, resp.truncated
            ),
            ActivityStatus::Success,
            None,
            None,
        );
        self.emit_progress(format!("批量检索 {} 项", query_len), "read", 2800);
        let val = serde_json::to_value(&resp).unwrap_or_default();
        self.finish_json("batch_search", args_tokens, val, false, 0)
    }
}

pub fn execute_batch_queries_with_budget(
    guard: &PathGuard,
    queries: &[BatchSearchQuery],
    budget: &mut SearchBudget,
    max_total_bytes: usize,
) -> BatchSearchResponse {
    let mut results = Vec::with_capacity(queries.len());
    let mut any_truncated = false;
    let mut top_reason: Option<String> = None;

    for (idx, q) in queries.iter().take(MAX_BATCH_QUERIES).enumerate() {
        let kind_norm = q.kind.trim().to_ascii_lowercase();
        let clean_id = q
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(64).collect::<String>());

        if let Some(exhausted) = budget.exhausted_reason() {
            any_truncated = true;
            if top_reason.is_none() {
                top_reason = Some(exhausted.to_string());
            }
            results.push(BatchQueryResult {
                index: idx,
                id: clean_id,
                kind: kind_norm,
                count: 0,
                files: Vec::new(),
                output: String::new(),
                truncated: true,
                truncated_reason: Some(exhausted.to_string()),
                error: None,
            });
            continue;
        }

        let item_res = match kind_norm.as_str() {
            "text" | "regex" => {
                let is_regex = kind_norm == "regex";
                let pat = q.query.as_deref().unwrap_or("");
                if pat.is_empty() {
                    BatchQueryResult {
                        index: idx,
                        id: clean_id,
                        kind: kind_norm,
                        count: 0,
                        files: Vec::new(),
                        output: String::new(),
                        truncated: false,
                        truncated_reason: None,
                        error: Some("query 不能为空".to_string()),
                    }
                } else {
                    let max_res = q.max_results.unwrap_or(50).clamp(1, 200);
                    let ctx_lines = q.context_lines.unwrap_or(0).min(3);
                    let files_only = q.files_only.unwrap_or(false);
                    let walk = budget.next_walk_budget();
                    match SearchEngine::search_text_with_budget(
                        guard,
                        pat,
                        q.glob.as_deref(),
                        is_regex,
                        ctx_lines,
                        files_only,
                        max_res,
                        &walk,
                    ) {
                        Ok(outcome) => {
                            budget.record_scanned_files(outcome.scanned_files);
                            if outcome.truncated {
                                any_truncated = true;
                            }
                            let (files, output) = if files_only {
                                let list: Vec<String> = outcome
                                    .matches_text
                                    .lines()
                                    .filter(|l| !l.is_empty())
                                    .map(ToString::to_string)
                                    .collect();
                                (list, String::new())
                            } else {
                                (Vec::new(), outcome.matches_text)
                            };
                            BatchQueryResult {
                                index: idx,
                                id: clean_id,
                                kind: kind_norm,
                                count: outcome.match_count,
                                files,
                                output,
                                truncated: outcome.truncated,
                                truncated_reason: outcome.truncated_reason,
                                error: None,
                            }
                        }
                        Err(e) => BatchQueryResult {
                            index: idx,
                            id: clean_id,
                            kind: kind_norm,
                            count: 0,
                            files: Vec::new(),
                            output: String::new(),
                            truncated: false,
                            truncated_reason: None,
                            error: Some(e.to_string()),
                        },
                    }
                }
            }
            "glob" => {
                let pat = q
                    .query
                    .as_deref()
                    .or(q.glob.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let max_res = q.max_results.unwrap_or(50).clamp(1, 200);
                let walk = budget.next_walk_budget();
                match SearchEngine::find_files_with_budget(guard, pat, max_res, &walk) {
                    Ok(outcome) => {
                        budget.record_scanned_files(outcome.scanned_files);
                        if outcome.truncated {
                            any_truncated = true;
                        }
                        let files: Vec<String> =
                            outcome.files.into_iter().map(|f| f.rel_path).collect();
                        BatchQueryResult {
                            index: idx,
                            id: clean_id,
                            kind: kind_norm,
                            count: files.len(),
                            files,
                            output: String::new(),
                            truncated: outcome.truncated,
                            truncated_reason: outcome.truncated_reason,
                            error: None,
                        }
                    }
                    Err(e) => BatchQueryResult {
                        index: idx,
                        id: clean_id,
                        kind: kind_norm,
                        count: 0,
                        files: Vec::new(),
                        output: String::new(),
                        truncated: false,
                        truncated_reason: None,
                        error: Some(e.to_string()),
                    },
                }
            }
            "git" => {
                if q.glob.as_deref().is_some_and(|g| !g.trim().is_empty()) {
                    BatchQueryResult {
                        index: idx,
                        id: clean_id,
                        kind: kind_norm,
                        count: 0,
                        files: Vec::new(),
                        output: String::new(),
                        truncated: false,
                        truncated_reason: None,
                        error: Some("git 查询不接受 glob 或额外参数".to_string()),
                    }
                } else {
                    let raw_sub = q.query.as_deref().unwrap_or("");
                    match SafeGitSubcommand::parse(raw_sub) {
                        Ok(sub) => match run_fixed_readonly_git(guard, sub) {
                            Ok(text) => {
                                let line_cnt =
                                    text.lines().filter(|l| !l.trim().is_empty()).count();
                                BatchQueryResult {
                                    index: idx,
                                    id: clean_id,
                                    kind: kind_norm,
                                    count: line_cnt,
                                    files: Vec::new(),
                                    output: text,
                                    truncated: false,
                                    truncated_reason: None,
                                    error: None,
                                }
                            }
                            Err(msg) => BatchQueryResult {
                                index: idx,
                                id: clean_id,
                                kind: kind_norm,
                                count: 0,
                                files: Vec::new(),
                                output: String::new(),
                                truncated: false,
                                truncated_reason: None,
                                error: Some(msg),
                            },
                        },
                        Err(msg) => BatchQueryResult {
                            index: idx,
                            id: clean_id,
                            kind: kind_norm,
                            count: 0,
                            files: Vec::new(),
                            output: String::new(),
                            truncated: false,
                            truncated_reason: None,
                            error: Some(msg),
                        },
                    }
                }
            }
            other => BatchQueryResult {
                index: idx,
                id: clean_id,
                kind: other.to_string(),
                count: 0,
                files: Vec::new(),
                output: String::new(),
                truncated: false,
                truncated_reason: None,
                error: Some(
                    "不支持的 kind：仅允许 \"text\" | \"regex\" | \"glob\" | \"git\"".to_string(),
                ),
            },
        };
        results.push(item_res);
    }

    let mut resp = BatchSearchResponse {
        count: results.len(),
        scanned_files: budget.used_files,
        truncated: any_truncated,
        truncated_reason: top_reason,
        results,
    };

    enforce_batch_16k_head_tail_budget(&mut resp, max_total_bytes);
    resp
}

fn run_fixed_readonly_git(guard: &PathGuard, sub: SafeGitSubcommand) -> Result<String, String> {
    let root = guard.canonical_root();
    if !root.join(".git").exists() {
        return Err("当前工作区不是 Git 仓库（缺少 .git）".to_string());
    }
    let mut cmd = std::process::Command::new("git");
    super::worktree_sandbox::configure_safe_git_command(&mut cmd, root);
    cmd.args(sub.fixed_args());
    let out = cmd
        .output()
        .map_err(|e| format!("执行只读 git 命令失败: {}", e))?;
    if !out.status.success() {
        let stderr = redact_str(&String::from_utf8_lossy(&out.stderr));
        return Err(format!("git 返回非零状态: {}", stderr.trim()));
    }
    let raw_text = String::from_utf8_lossy(&out.stdout);
    let mut filtered = Vec::new();
    for line in raw_text.lines() {
        if sub == SafeGitSubcommand::Status && !line.starts_with("## ") && line.len() > 3 {
            let candidate = line[3..].trim().trim_matches('"');
            let rel = candidate.rsplit(" -> ").next().unwrap_or(candidate);
            if guard.is_ignored(Path::new(rel)) {
                continue;
            }
        }
        filtered.push(redact_str(line));
    }
    Ok(filtered.join("\n"))
}

pub fn fold_head_tail_text(text: &str, max_bytes: usize) -> (String, bool) {
    if text.len() <= max_bytes {
        return (text.to_string(), false);
    }
    let marker_overhead = 48usize;
    if max_bytes <= marker_overhead + 16 {
        let mut end = max_bytes;
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        return (text[..end].to_string(), true);
    }
    let usable = max_bytes - marker_overhead;
    let head_budget = (usable * 3) / 5;
    let tail_budget = usable - head_budget;

    let mut head_end = head_budget.min(text.len());
    while head_end > 0 && !text.is_char_boundary(head_end) {
        head_end -= 1;
    }
    if let Some(nl) = text[..head_end].rfind('\n') {
        if nl > head_end / 2 {
            head_end = nl;
        }
    }

    let mut tail_start = text.len().saturating_sub(tail_budget).max(head_end);
    while tail_start < text.len() && !text.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    if let Some(nl) = text[tail_start..].find('\n') {
        if nl < tail_budget / 2 && tail_start + nl + 1 < text.len() {
            tail_start += nl + 1;
        }
    }

    let omitted = tail_start.saturating_sub(head_end);
    let folded = format!(
        "{}\n... [folded {} bytes] ...\n{}",
        &text[..head_end],
        omitted,
        &text[tail_start..]
    );
    if folded.len() <= max_bytes {
        (folded, true)
    } else {
        let mut cut = max_bytes;
        while cut > 0 && !folded.is_char_boundary(cut) {
            cut -= 1;
        }
        (folded[..cut].to_string(), true)
    }
}

fn pretty_json_len<T: Serialize>(val: &T) -> usize {
    serde_json::to_string_pretty(val)
        .map(|s| s.len())
        .unwrap_or(usize::MAX)
}

fn enforce_batch_16k_head_tail_budget(resp: &mut BatchSearchResponse, max_bytes: usize) {
    if pretty_json_len(resp) <= max_bytes {
        return;
    }
    resp.truncated = true;
    resp.truncated_reason = Some(TRUNCATE_REASON_HEAD_TAIL_16K.to_string());

    for per_item_cap in [4096usize, 2048, 1024, 512, 256, 128, 48] {
        for r in &mut resp.results {
            if r.output.len() > per_item_cap {
                let (folded, did_fold) = fold_head_tail_text(&r.output, per_item_cap);
                if did_fold {
                    r.output = folded;
                    r.truncated = true;
                    if r.truncated_reason.is_none() {
                        r.truncated_reason = Some(TRUNCATE_REASON_HEAD_TAIL_16K.to_string());
                    }
                }
            }
            let file_cap = (per_item_cap / 32).max(2);
            if r.files.len() > file_cap {
                let head = file_cap / 2;
                let tail = file_cap - head;
                let omitted = r.files.len() - file_cap;
                let mut next = Vec::with_capacity(file_cap + 1);
                next.extend_from_slice(&r.files[..head]);
                next.push(format!("... ({} files folded) ...", omitted));
                next.extend_from_slice(&r.files[r.files.len() - tail..]);
                r.files = next;
                r.truncated = true;
                if r.truncated_reason.is_none() {
                    r.truncated_reason = Some(TRUNCATE_REASON_HEAD_TAIL_16K.to_string());
                }
            }
        }
        if pretty_json_len(resp) <= max_bytes {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::handler::server::wrapper::Parameters;

    #[tokio::test]
    async fn batch_search_enforces_8_query_limit_git_whitelist_gitignore_and_sparse_16k_cap() {
        let parent = tempfile::tempdir().unwrap();
        let ws = parent.path().join("non_git_ws");
        std::fs::create_dir_all(ws.join("src")).unwrap();
        std::fs::write(ws.join(".gitignore"), "ignored.log\n").unwrap();
        std::fs::write(ws.join(".env"), "NEEDLE_SECRET=123\n").unwrap();
        std::fs::write(ws.join("ignored.log"), "NEEDLE_ALPHA should be ignored\n").unwrap();
        std::fs::write(
            ws.join("src/lib.rs"),
            "pub fn alpha_entry() {}\npub fn beta_helper() {}\nNEEDLE_ALPHA_HIT\n",
        )
        .unwrap();

        let svc = AxonMcpService::new_for_test(&ws);

        // 1. > 8 queries rejected
        let nine_queries: Vec<BatchSearchQuery> = (0..9)
            .map(|i| BatchSearchQuery {
                id: Some(format!("q{}", i)),
                kind: "text".into(),
                query: Some("alpha".into()),
                glob: None,
                files_only: None,
                max_results: None,
                context_lines: None,
            })
            .collect();
        let res_over = svc
            .batch_search(Parameters(BatchSearchArgs {
                workspace_root: None,
                queries: nine_queries,
            }))
            .await
            .unwrap();
        assert_eq!(res_over.is_error, Some(true));

        // 2. Mixed text + regex + glob + illegal git injection attempt
        let res_mix = svc
            .batch_search(Parameters(BatchSearchArgs {
                workspace_root: None,
                queries: vec![
                    BatchSearchQuery {
                        id: Some("q_text".into()),
                        kind: "text".into(),
                        query: Some("NEEDLE".into()),
                        glob: None,
                        files_only: None,
                        max_results: Some(20),
                        context_lines: None,
                    },
                    BatchSearchQuery {
                        id: None, // must be sparsely omitted in JSON
                        kind: "regex".into(),
                        query: Some("fn\\s+[a-z_]+_entry".into()),
                        glob: Some("*.rs".into()),
                        files_only: Some(true),
                        max_results: Some(10),
                        context_lines: None,
                    },
                    BatchSearchQuery {
                        id: Some("q_glob".into()),
                        kind: "glob".into(),
                        query: Some("*.rs".into()),
                        glob: None,
                        files_only: None,
                        max_results: Some(10),
                        context_lines: None,
                    },
                    BatchSearchQuery {
                        id: Some("q_git_inject".into()),
                        kind: "git".into(),
                        query: Some("log -p --upload-pack=evil".into()),
                        glob: None,
                        files_only: None,
                        max_results: None,
                        context_lines: None,
                    },
                ],
            }))
            .await
            .unwrap();
        assert_ne!(res_mix.is_error, Some(true));
        let txt = &res_mix.content[0].as_text().unwrap().text;
        assert!(!txt.contains("ignored.log"), "non-git .gitignore must be honored");
        assert!(!txt.contains("NEEDLE_SECRET"), "PathGuard .env ignore must be honored");

        let parsed: serde_json::Value = serde_json::from_str(txt).unwrap();
        let arr = parsed["results"].as_array().unwrap();
        assert_eq!(arr.len(), 4);
        assert!(arr[0]["output"].as_str().unwrap().contains("src/lib.rs"));
        // Sparse pruning: index 1 had id=None, output="", truncated=false, error=None -> all omitted!
        assert!(arr[1].get("id").is_none());
        assert!(arr[1].get("output").is_none());
        assert!(arr[1].get("truncated").is_none());
        assert!(arr[1].get("error").is_none());
        assert_eq!(arr[1]["files"], serde_json::json!(["src/lib.rs"]));
        assert_eq!(arr[2]["files"], serde_json::json!(["src/lib.rs"]));
        // Git injection rejected strictly
        assert!(arr[3]["error"]
            .as_str()
            .unwrap()
            .contains("不允许的 git 查询子命令"));
    }

    #[test]
    fn shared_search_budget_and_16kib_head_tail_folding_work_deterministically() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..30 {
            let mut body = String::new();
            for line in 0..40 {
                body.push_str(&format!(
                    "LINE_{:02}_FILE_{:02}_SHARED_HEAVY_PAYLOAD_MATCH_TOKEN_{}\n",
                    line,
                    i,
                    "X".repeat(80)
                ));
            }
            std::fs::write(dir.path().join(format!("f_{:02}.txt", i)), body).unwrap();
        }
        let guard = PathGuard::new(dir.path()).unwrap();

        // 1. Shared budget exhaustion across queries: max_files = 4 -> q0 consumes 4, q1 immediately stops with shared_budget_exhausted
        let cancel = Arc::new(AtomicBool::new(false));
        let mut tight_budget =
            SearchBudget::new_bounded(Duration::from_secs(10), 100, 4, Arc::clone(&cancel));
        let queries = vec![
            BatchSearchQuery {
                id: Some("first".into()),
                kind: "glob".into(),
                query: Some("*.txt".into()),
                glob: None,
                files_only: None,
                max_results: Some(50),
                context_lines: None,
            },
            BatchSearchQuery {
                id: Some("second".into()),
                kind: "text".into(),
                query: Some("MATCH_TOKEN".into()),
                glob: None,
                files_only: None,
                max_results: Some(50),
                context_lines: None,
            },
        ];
        let tight_resp =
            execute_batch_queries_with_budget(&guard, &queries, &mut tight_budget, MAX_BATCH_OUTPUT_BYTES);
        assert!(tight_resp.truncated);
        assert_eq!(tight_resp.results[1].count, 0);
        assert_eq!(
            tight_resp.results[1].truncated_reason.as_deref(),
            Some(TRUNCATE_REASON_SHARED_BUDGET)
        );

        // 2. Large multi-query output Head-Tail folded strictly <= 16 KiB
        let mut full_budget = SearchBudget::with_cancel(cancel);
        let heavy_queries: Vec<BatchSearchQuery> = (0..6)
            .map(|i| BatchSearchQuery {
                id: Some(format!("heavy_{}", i)),
                kind: "text".into(),
                query: Some("SHARED_HEAVY_PAYLOAD_MATCH_TOKEN".into()),
                glob: None,
                files_only: None,
                max_results: Some(200),
                context_lines: None,
            })
            .collect();
        let heavy_resp = execute_batch_queries_with_budget(
            &guard,
            &heavy_queries,
            &mut full_budget,
            MAX_BATCH_OUTPUT_BYTES,
        );
        let serialized = serde_json::to_string_pretty(&heavy_resp).unwrap();
        assert!(
            serialized.len() <= MAX_BATCH_OUTPUT_BYTES,
            "batch_search output {} bytes exceeded 16 KiB cap",
            serialized.len()
        );
        assert!(heavy_resp.truncated);
        assert!(serialized.contains("folded"));
    }

    #[test]
    fn readonly_git_injects_safe_git_flags_blocking_malicious_diff_external() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("safe_git_repo");
        std::fs::create_dir_all(&repo).unwrap();

        let run_raw = |args: &[&str]| {
            let mut c = std::process::Command::new("git");
            c.arg("-C").arg(&repo).args(args);
            let out = c.output().unwrap();
            assert!(out.status.success(), "git {:?} failed", args);
        };
        run_raw(&["init"]);
        run_raw(&["config", "user.email", "t@axon.local"]);
        run_raw(&["config", "user.name", "Axon"]);
        // 故意注入无效/恶意 diff.external 指向不存在的程序；若未注入 SAFE_GIT_FLAGS，git diff 会直接失败
        run_raw(&["config", "diff.external", "nonexistent_evil_hook_bin_999"]);
        std::fs::write(repo.join("a.txt"), "v1\n").unwrap();
        run_raw(&["add", "a.txt"]);
        run_raw(&["commit", "-m", "init"]);
        std::fs::write(repo.join("a.txt"), "v2\n").unwrap();

        let guard = PathGuard::new(&repo).unwrap();
        let diff_out = run_fixed_readonly_git(&guard, SafeGitSubcommand::DiffStat)
            .expect("SAFE_GIT_FLAGS must override malicious diff.external");
        assert!(diff_out.contains("a.txt"));
        let status_out = run_fixed_readonly_git(&guard, SafeGitSubcommand::Status)
            .expect("SAFE_GIT_FLAGS readonly status should succeed");
        assert!(status_out.contains("a.txt"));
    }
}
